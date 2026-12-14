// vlat - A colorful, pretty and over-engineered yet easy to use ping monitoring utility.
// Copyright (C) 2026  Jason D. Rivard <code@jrivard.org>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Target sort order: the active mode, the display order it produces, and
//! when the next pass runs.
//!
//! Each pass works out where every target belongs, and the display order then
//! glides there: one target at a time, a row or so per step, within a
//! time cap however much has to move.  The first pass, and the one after the
//! user changes the sort, order strictly by value.  Later ones move a target only past those it
//! beats by a clear margin, on two passes in a row, so near-ties keep their
//! places (and can sit slightly out of strict order) instead of trading them.
//! Targets that can't be ranked yet keep their positions throughout.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use super::targets::TargetConfig;
use crate::cli::{PingMode, SortMode};
use crate::constants::{
    FAST_TICK_MS, SORT_FIRST_RESULTS, SORT_GLIDE_SECS, SORT_GLIDE_USER_SECS, SORT_MARK_SECS,
    SORT_STEP_MS,
};
use crate::state::TargetState;
use crate::ui::SortArrow;

/// Position of `mode` in `HELP_SORTS`.
pub fn sort_idx(mode: &SortMode) -> usize {
    match mode {
        SortMode::None => 0,
        SortMode::Name => 1,
        SortMode::Avg => 2,
        SortMode::Loss => 3,
        SortMode::Jitter => 4,
        SortMode::Mtr => 5,
        SortMode::Std => 6,
        SortMode::P01 => 7,
        SortMode::P10 => 8,
        SortMode::P50 => 9,
        SortMode::P95 => 10,
        SortMode::P99 => 11,
        SortMode::Cv => 12,
        SortMode::Jitpct => 13,
        SortMode::Srtt => 14,
        SortMode::Seen => 15,
        SortMode::Lost => 16,
    }
}

/// The mode at position `idx` in `HELP_SORTS`.
pub fn sort_mode_at_idx(idx: usize) -> SortMode {
    match idx {
        0 => SortMode::None,
        1 => SortMode::Name,
        2 => SortMode::Avg,
        3 => SortMode::Loss,
        4 => SortMode::Jitter,
        5 => SortMode::Mtr,
        6 => SortMode::Std,
        7 => SortMode::P01,
        8 => SortMode::P10,
        9 => SortMode::P50,
        10 => SortMode::P95,
        11 => SortMode::P99,
        12 => SortMode::Cv,
        13 => SortMode::Jitpct,
        14 => SortMode::Srtt,
        15 => SortMode::Seen,
        _ => SortMode::Lost,
    }
}

/// Owns the sort mode and display order.  Call `tick` regularly; it runs a
/// pass only when one is due.
pub struct SortController {
    mode: SortMode,
    /// Target slots in display order.
    order: Vec<usize>,
    /// The steps still to take to reach the order the last pass decided on.
    glide: VecDeque<Step>,
    /// When the next of them is due.
    next_step: Instant,
    /// Per slot: the arrow it got when it last moved, rather than just being
    /// shifted by others moving past it.
    arrows: Vec<Option<SortArrow>>,
    /// Per slot: its key on the last pass, `None` if it wasn't ranked.
    prev_keys: Vec<Option<f64>>,
    /// No pass has ranked anything yet.
    first: bool,
    /// The user changed the sort since the last pass.
    asked: bool,
    last_pass: Instant,
    mode_changed: Option<Instant>,
    interval: Duration,
    probe_interval: Duration,
}

/// One frame of a glide: put `slot` at index `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    slot: usize,
    to: usize,
    up: bool,
    /// The first step of this target's move.
    starts: bool,
}

/// How much lower one key must be than another to count as clearly better:
/// `rel` of the larger one plus `abs`.
#[derive(Clone, Copy)]
struct Margin {
    rel: f64,
    abs: f64,
}

impl Margin {
    fn beats(self, a: f64, b: f64) -> bool {
        b - a > self.rel * a.abs().max(b.abs()) + self.abs
    }
}

impl SortController {
    pub fn new(
        mode: SortMode,
        n_targets: usize,
        probe_interval_ms: u64,
        window_secs: u64,
        now: Instant,
    ) -> Self {
        let mut sorting = Self {
            mode,
            order: (0..n_targets).collect(),
            glide: VecDeque::new(),
            next_step: now,
            arrows: vec![None; n_targets],
            prev_keys: vec![None; n_targets],
            first: true,
            asked: false,
            last_pass: now,
            mode_changed: None,
            interval: Duration::ZERO,
            probe_interval: Duration::ZERO,
        };
        sorting.set_window(probe_interval_ms, window_secs);
        sorting
    }

    /// Set how often to sort, for this probe interval and stats window.  The
    /// next pass is still timed from the last one.
    pub fn set_window(&mut self, probe_interval_ms: u64, window_secs: u64) {
        // Sort interval: every 5 probe intervals, at most 20x per window, clamped to
        // [10 s, 30 s] - so fast probes can't keep the rows moving, and a long window
        // (1h -> 3 min, 24h -> 72 min) can't make sorting sluggish.
        let interval_ms = (probe_interval_ms * 5)
            .max(window_secs * 1_000 / 20)
            .clamp(10_000, 30_000);
        self.probe_interval = Duration::from_millis(probe_interval_ms);
        self.interval = Duration::from_millis(interval_ms);
    }

    #[cfg(test)]
    pub fn interval(&self) -> Duration {
        self.interval
    }

    pub fn mode(&self) -> &SortMode {
        &self.mode
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn arrows(&self) -> &[Option<SortArrow>] {
        &self.arrows
    }

    /// Whether targets are still on their way to their places: call `step` on
    /// every fast tick.
    pub fn gliding(&self) -> bool {
        !self.glide.is_empty()
    }

    /// When the user last picked a mode; `None` if they haven't.
    pub fn mode_changed(&self) -> Option<Instant> {
        self.mode_changed
    }

    /// Switch modes.  `None` heads back to the original order at once; any other
    /// mode starts from the order on screen on the next tick.
    pub fn set_mode(&mut self, mode: SortMode, now: Instant) {
        self.mode = mode;
        self.mode_changed = Some(now);
        if self.mode == SortMode::None {
            self.glide_to((0..self.order.len()).collect(), SORT_GLIDE_USER_SECS, now);
        } else {
            self.run_next_tick(now);
        }
    }

    /// The user changed the sort (e.g. its direction): make the next tick run a
    /// strict pass.
    pub fn run_next_tick(&mut self, now: Instant) {
        if self.mode != SortMode::None {
            self.last_pass = now - self.interval;
            self.asked = true;
            self.prev_keys.fill(None);
            self.glide.clear();
        }
    }

    /// Run a sort pass if one is due.  `window` picks stats-window values over
    /// lifetime ones, matching what the columns show.
    pub fn tick(
        &mut self,
        states: &[TargetState],
        targets: &[TargetConfig],
        reverse: bool,
        window: bool,
        now: Instant,
    ) {
        if self.mode == SortMode::None || states.len() <= 1 || self.gliding() {
            return;
        }
        let due = now.saturating_duration_since(self.last_pass) >= self.interval;
        if !due && !(self.first && self.can_sort_early(states)) {
            return;
        }
        let mode = self.mode;
        let was_first = self.first;
        let old = self.order.clone();
        let waiting = |slot: usize| states[slot].waiting;
        let down = |slot: usize| states[slot].is_currently_down();
        // Ages of targets that are all up (or all down) differ by up to a probe
        // or so from one moment to the next.
        let age_margin = Margin {
            rel: 0.0,
            abs: (self.probe_interval * 2).as_secs_f64().max(5.0),
        };
        match mode {
            SortMode::None => unreachable!(),
            SortMode::Name => {
                // Full stable sort.
                let key = |&slot: &usize| name_key(&states[slot], &targets[slot]);
                if reverse {
                    self.order.sort_by_key(|s| std::cmp::Reverse(key(s)));
                } else {
                    self.order.sort_by_key(key);
                }
                self.first = false;
            }
            // Most recently responded (host up) to top; never-up targets sink
            // to the bottom.
            SortMode::Seen => self.rank_pass(reverse, age_margin, waiting, down, |slot| {
                states[slot]
                    .last_up
                    .map(|t| now.saturating_duration_since(t).as_secs_f64())
                    .unwrap_or(f64::MAX)
            }),
            // Never dropped first, then longest since the last drop; most
            // recent drop (or currently down) to bottom.
            SortMode::Lost => self.rank_pass(reverse, age_margin, waiting, down, |slot| {
                states[slot]
                    .last_drop_at
                    .map(|t| -now.saturating_duration_since(t).as_secs_f64())
                    .unwrap_or(f64::MIN)
            }),
            // Lowest to top.  Targets with < 3 results or still waiting stay put.
            SortMode::Mtr
            | SortMode::Avg
            | SortMode::Loss
            | SortMode::Std
            | SortMode::Jitter
            | SortMode::P50
            | SortMode::P95
            | SortMode::P99
            | SortMode::P01
            | SortMode::P10
            | SortMode::Cv
            | SortMode::Jitpct
            | SortMode::Srtt => self.rank_pass(
                reverse,
                stat_margin(&mode),
                |slot| states[slot].total_sent < 3 || waiting(slot),
                down,
                |slot| stat_key(&states[slot], &mode, window),
            ),
        }
        let new = std::mem::replace(&mut self.order, old);
        let secs = if self.asked || was_first {
            SORT_GLIDE_USER_SECS
        } else {
            SORT_GLIDE_SECS
        };
        self.glide_to(new, secs, now);
        self.last_pass = now;
        self.asked = false;
    }

    /// Whether the first pass can run before its interval is up: names are known
    /// from the start, and the rest once half the targets have some results.
    fn can_sort_early(&self, states: &[TargetState]) -> bool {
        let ready = |s: &&TargetState| !s.waiting && s.total_sent >= SORT_FIRST_RESULTS;
        self.mode == SortMode::Name || states.iter().filter(ready).count() * 2 >= states.len()
    }

    /// Head for the order `new`, to be reached within `secs`.  With too many
    /// targets to move for that, go there at once.
    fn glide_to(&mut self, new: Vec<usize>, secs: u64, now: Instant) {
        self.glide.clear();
        if new == self.order {
            return;
        }
        self.arrows.fill(None);
        let moves = moves(&self.order, &new);
        let max_steps = (secs * 1_000 / SORT_STEP_MS) as usize;
        if moves.len() <= max_steps {
            self.glide = steps(&moves, max_steps);
            self.next_step = now;
        } else {
            for m in moves {
                self.arrows[m.slot] = Some(SortArrow {
                    since: now,
                    until: now + Duration::from_secs(SORT_MARK_SECS),
                    up: m.to < m.from,
                });
            }
            self.order = new;
        }
    }

    /// Take the glide's next step, if one is due.
    pub fn step(&mut self, now: Instant) {
        if now < self.next_step {
            return;
        }
        let Some(step) = self.glide.pop_front() else {
            return;
        };
        // Due by the tick nearest to it, as ticks can come a little early.
        self.next_step = now + Duration::from_millis(SORT_STEP_MS - FAST_TICK_MS / 2);
        self.order.retain(|&slot| slot != step.slot);
        self.order.insert(step.to, step.slot);
        if step.starts {
            // Only the row that's moving is marked.
            self.arrows.fill(None);
        }
        let since = self.arrows[step.slot].map_or(now, |arrow| arrow.since);
        self.arrows[step.slot] = Some(SortArrow {
            since,
            until: now + Duration::from_secs(SORT_MARK_SECS),
            up: step.up,
        });
    }

    /// Reorder the targets that aren't `pinned` among the positions they hold,
    /// lowest `key` first (highest when `reverse`).  Except on the first pass
    /// and ones the user asked for, a target passes only those it beats by
    /// `margin` now and did last time; `urgent` targets, and ones not ranked
    /// last time, needn't wait for that.
    fn rank_pass(
        &mut self,
        reverse: bool,
        margin: Margin,
        pinned: impl Fn(usize) -> bool,
        urgent: impl Fn(usize) -> bool,
        key: impl Fn(usize) -> f64,
    ) {
        let sign = if reverse { -1.0 } else { 1.0 };
        let keys: Vec<Option<f64>> = (0..self.order.len())
            .map(|slot| (!pinned(slot)).then(|| sign * key(slot)))
            .collect();
        let ranked = |slot: &usize| keys[*slot].is_some();
        let old: Vec<usize> = self.order.iter().copied().filter(ranked).collect();

        let mut new = Vec::with_capacity(old.len());
        if self.first || self.asked {
            new.clone_from(&old);
            new.sort_by(|&a, &b| keys[a].unwrap_or(0.0).total_cmp(&keys[b].unwrap_or(0.0)));
        } else {
            let beats = |a: usize, b: usize| {
                let clearly = |keys: &[Option<f64>]| match (keys[a], keys[b]) {
                    (Some(ka), Some(kb)) => margin.beats(ka, kb),
                    _ => true,
                };
                clearly(&keys) && (urgent(a) || urgent(b) || clearly(&self.prev_keys))
            };
            // Above the first one it beats, else below everything so far.
            for &slot in &old {
                let at = new.iter().position(|&other| beats(slot, other));
                new.insert(at.unwrap_or(new.len()), slot);
            }
        }

        let mut next = new.into_iter();
        for place in self.order.iter_mut().filter(|slot| ranked(slot)) {
            *place = next.next().expect("as many places as ranked targets");
        }
        self.first &= old.is_empty();
        self.prev_keys = keys;
    }
}

/// A target going from one index to another, everything between shifting by one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Move {
    slot: usize,
    from: usize,
    to: usize,
}

/// The moves that turn `old` into `new` when made in order: only `movers`, the
/// ones that end up highest first.
fn moves(old: &[usize], new: &[usize]) -> Vec<Move> {
    let movers = movers(old, new);
    let mut order = old.to_vec();
    let mut moves = Vec::with_capacity(movers.len());
    // Everything above a mover in `new` is in place by its turn, so it goes
    // right below the target it follows there.
    let mut above = None;
    for &slot in new {
        if movers.contains(&slot) {
            let index = |order: &[usize], slot| order.iter().position(|&s| s == slot);
            let from = index(&order, slot).expect("the same targets in both orders");
            order.remove(from);
            let to = above.and_then(|a| index(&order, a)).map_or(0, |i| i + 1);
            order.insert(to, slot);
            if from != to {
                moves.push(Move { slot, from, to });
            }
        }
        above = Some(slot);
    }
    debug_assert_eq!(order, new);
    moves
}

/// `moves`, at most `max_steps` of them, cut into that many steps or fewer: a
/// row per step if that fits, else as few rows as do.
fn steps(moves: &[Move], max_steps: usize) -> VecDeque<Step> {
    let mut rows = 1;
    while moves
        .iter()
        .map(|m| m.from.abs_diff(m.to).div_ceil(rows))
        .sum::<usize>()
        > max_steps
    {
        rows += 1;
    }
    let mut steps = VecDeque::new();
    for m in moves {
        let mut at = m.from;
        while at != m.to {
            let up = m.to < m.from;
            let next = if up {
                at.saturating_sub(rows).max(m.to)
            } else {
                (at + rows).min(m.to)
            };
            steps.push_back(Step {
                slot: m.slot,
                to: next,
                up,
                starts: at == m.from,
            });
            at = next;
        }
    }
    steps
}

/// The fewest targets whose moving explains `old` becoming `new`: all but a
/// longest run that kept its relative order.  When two trade places, the one
/// that rose.
fn movers(old: &[usize], new: &[usize]) -> Vec<usize> {
    if old == new {
        return Vec::new();
    }
    let mut new_pos = vec![0; new.iter().max().map_or(0, |m| m + 1)];
    for (i, &slot) in new.iter().enumerate() {
        new_pos[slot] = i;
    }
    let pos: Vec<usize> = old.iter().map(|&slot| new_pos[slot]).collect();
    // Longest increasing subsequence: per element, the length of the best run
    // ending there and the element before it.
    let mut runs: Vec<(usize, Option<usize>)> = Vec::with_capacity(pos.len());
    let mut best = 0;
    for i in 0..pos.len() {
        let mut run = (1, None);
        for j in 0..i {
            if pos[j] < pos[i] && runs[j].0 + 1 > run.0 {
                run = (runs[j].0 + 1, Some(j));
            }
        }
        runs.push(run);
        if run.0 > runs[best].0 {
            best = i;
        }
    }
    let mut stayed = vec![false; old.len()];
    let mut at = Some(best);
    while let Some(i) = at {
        stayed[i] = true;
        at = runs[i].1;
    }
    old.iter()
        .zip(stayed)
        .filter_map(|(&slot, stayed)| (!stayed).then_some(slot))
        .collect()
}

/// What counts as a clear difference in a numeric mode: 5%, plus a little in
/// the stat's own unit so that values near zero don't trade places over noise.
fn stat_margin(mode: &SortMode) -> Margin {
    let abs = match mode {
        SortMode::Loss => 0.1,                  // percentage points
        SortMode::Cv | SortMode::Jitpct => 1.0, // percentage points
        _ => 0.1,                               // ms
    };
    Margin { rel: 0.05, abs }
}

/// Name order: mode type, then display name (label > hostname), then IP.
fn name_key(state: &TargetState, target: &TargetConfig) -> (u8, String, u128) {
    let type_ord = match target.mode {
        PingMode::Icmp => 0,
        PingMode::Udp => 1,
        PingMode::Tcp => 2,
        PingMode::Tls => 3,
        PingMode::Ssh => 4,
        PingMode::Http => 5,
        PingMode::Https => 6,
        PingMode::Dns => 7,
        PingMode::Ntp => 8,
        PingMode::Smtp => 9,
        PingMode::Smtps => 10,
        PingMode::Exec => 11,
        PingMode::Quic => 12,
    };
    let display = if state.custom_label {
        state.label.to_lowercase()
    } else if let Some(ref h) = target.hostname {
        h.to_lowercase()
    } else {
        String::new()
    };
    let ip_num = match state.current_ip {
        Some(IpAddr::V4(a)) => u32::from(a) as u128,
        Some(IpAddr::V6(a)) => u128::from(a),
        None => u128::MAX,
    };
    (type_ord, display, ip_num)
}

/// Sort key for the numeric modes, from the same window-or-lifetime stats the
/// columns show.  Nothing to rank yet, or (except for loss itself, which ranks
/// as-is) every probe lost, is the highest key.
fn stat_key(s: &TargetState, mode: &SortMode, window: bool) -> f64 {
    let loss = if window {
        s.win_loss_pct()
    } else {
        s.life_loss_pct()
    };
    if loss >= 100.0 && *mode != SortMode::Loss {
        return f64::MAX;
    }
    s.sort_stat(mode, window).unwrap_or(f64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::HELP_SORTS;
    use clap::ValueEnum;
    use std::sync::{Arc, Mutex};

    /// Every numeric stat mode (all but none/name/seen/lost).
    const STAT_MODES: [SortMode; 13] = [
        SortMode::Mtr,
        SortMode::Avg,
        SortMode::Loss,
        SortMode::Std,
        SortMode::Jitter,
        SortMode::P50,
        SortMode::P95,
        SortMode::P99,
        SortMode::P01,
        SortMode::P10,
        SortMode::Cv,
        SortMode::Jitpct,
        SortMode::Srtt,
    ];
    const WINDOW_SECS: u64 = 3600;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// A target whose probes all resolved at `at`, drops first.
    fn probed(at: Instant, drops: usize, rtts: &[f64]) -> TargetState {
        let mut s = TargetState::new("t".to_string());
        let outcomes = std::iter::repeat_n(Err(()), drops).chain(rtts.iter().copied().map(Ok));
        for (seq, outcome) in outcomes.enumerate() {
            s.record_sent_at(at, seq);
            s.record_result_at(at, seq, outcome, WINDOW_SECS, false);
        }
        s
    }

    /// Targets with constant RTTs, one per value.
    fn flat(at: Instant, rtts: &[f64]) -> Vec<TargetState> {
        rtts.iter().map(|&r| probed(at, 0, &[r; 5])).collect()
    }

    fn target(mode: PingMode, hostname: Option<&str>) -> TargetConfig {
        TargetConfig {
            mode,
            port: 0,
            ip: Arc::new(Mutex::new("0.0.0.0".parse().unwrap())),
            hostname: hostname.map(str::to_string),
            interval: 1000,
            timeout: 1.0,
            resolve_interval: 0,
            ip_prefs: (false, false),
            http_path: Arc::new(String::new()),
            exec_cmd: Arc::new(String::new()),
        }
    }

    fn icmp_targets(n: usize) -> Vec<TargetConfig> {
        (0..n).map(|_| target(PingMode::Icmp, None)).collect()
    }

    /// Take every step of the glide.
    fn land(c: &mut SortController, now: Instant) {
        while c.gliding() {
            c.next_step = now;
            c.step(now);
        }
    }

    /// Whether `slot`'s arrow points up, if it has one.
    fn arrow_up(c: &SortController, slot: usize) -> Option<bool> {
        c.arrows[slot].map(|a| a.up)
    }

    /// A controller showing `order`, with a pass due at `now`.
    fn due(mode: SortMode, order: &[usize], now: Instant) -> SortController {
        let mut c = SortController::new(mode, order.len(), 1000, 60, now);
        c.order = order.to_vec();
        c.run_next_tick(now);
        c
    }

    /// One pass at `now`, starting from `order`.
    fn pass(
        mode: SortMode,
        order: &[usize],
        states: &[TargetState],
        reverse: bool,
        now: Instant,
    ) -> Vec<usize> {
        let mut c = due(mode, order, now);
        c.tick(states, &icmp_targets(states.len()), reverse, true, now);
        land(&mut c, now);
        c.order
    }

    /// Enough passes from each starting order to settle; all must agree.
    fn settled(
        mode: &SortMode,
        states: &[TargetState],
        reverse: bool,
        window: bool,
        now: Instant,
    ) -> Vec<usize> {
        let targets = icmp_targets(states.len());
        let results: Vec<Vec<usize>> = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ]
        .iter()
        .map(|start| {
            let mut c = due(*mode, start, now);
            for _ in 0..3 {
                c.run_next_tick(now);
                c.tick(states, &targets, reverse, window, now);
                land(&mut c, now);
            }
            c.order
        })
        .collect();
        assert!(
            results.iter().all(|r| *r == results[0]),
            "{mode:?} depends on the starting order: {results:?}"
        );
        results[0].clone()
    }

    #[test]
    fn picker_rows_round_trip_for_every_mode() {
        assert_eq!(HELP_SORTS.len(), SortMode::value_variants().len());
        for mode in SortMode::value_variants() {
            let idx = sort_idx(mode);
            assert_eq!(sort_mode_at_idx(idx), *mode);
            assert_eq!(HELP_SORTS[idx].0, mode.as_str());
        }
    }

    #[test]
    fn every_stat_mode_orders_lowest_first_and_reverses() {
        const STEADY: usize = 0; // slow but smooth, no loss
        const SPIKY: usize = 1; // fast with 1-in-10 spikes, a little loss
        const LOSSY: usize = 2; // in between, half its probes lost
        let now = Instant::now();
        let cycle = |c: &[f64]| c.iter().copied().cycle().take(40).collect::<Vec<_>>();
        let states = [
            probed(now, 0, &cycle(&[30.0, 31.0])),
            probed(
                now,
                4,
                &cycle(&[90.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0]),
            ),
            probed(now, 40, &cycle(&[20.0, 24.0])),
        ];
        for mode in &STAT_MODES {
            let expected = match mode {
                // 18 / 22 / 30.5 ms, and likewise for the low percentiles.
                SortMode::Avg | SortMode::P01 | SortMode::P10 | SortMode::P50 | SortMode::Srtt => {
                    [SPIKY, LOSSY, STEADY]
                }
                // Spikes are more than 5% of the samples: 24 / 31 / 90 ms.
                SortMode::P95 | SortMode::P99 => [LOSSY, STEADY, SPIKY],
                // avg / (1 - loss): 19.8 / 30.5 / 44 ms.
                SortMode::Mtr => [SPIKY, STEADY, LOSSY],
                // 0 / 9 / 50 %.
                SortMode::Loss => [STEADY, SPIKY, LOSSY],
                SortMode::Std | SortMode::Jitter | SortMode::Cv => [STEADY, LOSSY, SPIKY],
                // Medians ignore the spikes: 0 / 3 / 18 %.
                SortMode::Jitpct => [SPIKY, STEADY, LOSSY],
                SortMode::None | SortMode::Name | SortMode::Seen | SortMode::Lost => {
                    unreachable!("not a stat mode")
                }
            };
            let mut reversed = expected;
            reversed.reverse();
            for window in [true, false] {
                assert_eq!(
                    settled(mode, &states, false, window, now),
                    expected,
                    "{mode:?} window={window}"
                );
                assert_eq!(
                    settled(mode, &states, true, window, now),
                    reversed,
                    "{mode:?} reversed window={window}"
                );
            }
        }
    }

    #[test]
    fn window_and_lifetime_stats_can_rank_differently() {
        let old = Instant::now();
        let now = old + secs(WINDOW_SECS + 60);
        // Slot 0 was slow before the window and is fast within it.
        let mut improved = probed(old, 0, &[200.0; 20]);
        for seq in 20..25 {
            improved.record_sent_at(now, seq);
            improved.record_result_at(now, seq, Ok(10.0), WINDOW_SECS, false);
        }
        let states = [
            improved,
            probed(now, 0, &[50.0; 5]),
            probed(now, 0, &[300.0; 5]),
        ];
        assert_eq!(
            settled(&SortMode::Avg, &states, false, true, now),
            [0, 1, 2]
        );
        assert_eq!(
            settled(&SortMode::Avg, &states, false, false, now),
            [1, 0, 2]
        );
    }

    #[test]
    fn seen_puts_latest_reply_first_and_never_up_last() {
        let start = Instant::now();
        let now = start + secs(100);
        let states = [
            probed(start, 3, &[]),
            probed(start + secs(10), 0, &[5.0]),
            probed(start + secs(90), 0, &[5.0]),
        ];
        let seen = SortMode::Seen;
        assert_eq!(settled(&seen, &states, false, true, now), [2, 1, 0]);
        assert_eq!(settled(&seen, &states, true, true, now), [0, 1, 2]);
    }

    #[test]
    fn lost_puts_never_dropped_first_and_latest_drop_last() {
        let start = Instant::now();
        let now = start + secs(100);
        let states = [
            probed(start + secs(90), 1, &[5.0]),
            probed(start, 0, &[5.0]),
            probed(start + secs(10), 1, &[5.0]),
        ];
        let lost = SortMode::Lost;
        assert_eq!(settled(&lost, &states, false, true, now), [1, 2, 0]);
        assert_eq!(settled(&lost, &states, true, true, now), [0, 2, 1]);
    }

    #[test]
    fn name_sorts_by_type_then_name_then_ip_in_one_pass() {
        let now = Instant::now();
        let mut states: Vec<TargetState> =
            (0..6).map(|_| TargetState::new("x".to_string())).collect();
        let targets = [
            target(PingMode::Tcp, Some("aaa")),
            target(PingMode::Icmp, Some("Zeta")),
            target(PingMode::Icmp, Some("zzz")), // custom label wins over this
            target(PingMode::Icmp, None),
            target(PingMode::Icmp, None),
            target(PingMode::Icmp, None),
        ];
        states[2].label = "Beta".to_string();
        states[2].custom_label = true;
        // Numeric, not textual: 10.0.0.9 before 10.0.0.10; no address last.
        states[3].current_ip = Some("10.0.0.10".parse().unwrap());
        states[4].current_ip = Some("10.0.0.9".parse().unwrap());
        assert!(
            states.iter().all(|s| s.waiting),
            "waiting doesn't pin names"
        );

        for (reverse, expected) in [(false, [4, 3, 5, 2, 1, 0]), (true, [0, 1, 2, 5, 3, 4])] {
            let mut c = due(SortMode::Name, &[0, 1, 2, 3, 4, 5], now);
            c.tick(&states, &targets, reverse, true, now);
            land(&mut c, now);
            assert_eq!(c.order(), expected, "reverse={reverse}");
        }
    }

    #[test]
    fn name_orders_every_probe_type() {
        let now = Instant::now();
        use PingMode::*;
        let types = [
            Icmp, Udp, Tcp, Tls, Ssh, Http, Https, Dns, Ntp, Smtp, Smtps, Exec, Quic,
        ];
        let n = types.len();
        assert_eq!(n, PingMode::value_variants().len());
        // Names run the other way, so only the type can produce this order.
        let targets: Vec<TargetConfig> = types
            .iter()
            .enumerate()
            .map(|(i, m)| target(m.clone(), Some(&format!("{:02}", n - i))))
            .collect();
        let states: Vec<TargetState> = (0..n).map(|_| TargetState::new("x".into())).collect();
        let start: Vec<usize> = (0..n).rev().collect();
        let mut c = due(SortMode::Name, &start, now);
        c.tick(&states, &targets, false, true, now);
        land(&mut c, now);
        assert_eq!(c.order(), (0..n).collect::<Vec<_>>());
    }

    /// A controller whose first, strict pass over `rtts` already ran at `now`.
    fn sorted_once(rtts: &[f64], now: Instant) -> SortController {
        let slots: Vec<usize> = (0..rtts.len()).collect();
        let mut c = due(SortMode::Avg, &slots, now);
        repass(&mut c, rtts, now);
        c
    }

    /// The next regular pass, with the targets now averaging `rtts`.
    fn repass(c: &mut SortController, rtts: &[f64], now: Instant) -> Vec<usize> {
        c.last_pass = now - c.interval;
        c.tick(
            &flat(now, rtts),
            &icmp_targets(rtts.len()),
            false,
            true,
            now,
        );
        land(c, now);
        c.order.clone()
    }

    /// Slots marked as having moved.
    fn marked(c: &SortController) -> Vec<usize> {
        (0..c.arrows.len())
            .filter(|&s| c.arrows[s].is_some())
            .collect()
    }

    #[test]
    fn one_pass_sorts_everything() {
        let now = Instant::now();
        let states = flat(now, &[40.0, 20.0, 30.0, 10.0]);
        for (reverse, expected) in [(false, [3, 1, 2, 0]), (true, [0, 2, 1, 3])] {
            assert_eq!(
                pass(SortMode::Avg, &[0, 1, 2, 3], &states, reverse, now),
                expected
            );
        }
    }

    #[test]
    fn near_ties_hold_their_places_until_the_user_changes_the_sort() {
        let now = Instant::now();
        let mut c = sorted_once(&[10.0, 10.2, 50.0], now);
        let close = [10.4, 10.2, 50.0];
        for _ in 0..3 {
            assert_eq!(repass(&mut c, &close, now), [0, 1, 2]);
        }
        // Sub-millisecond targets: 50% apart, but only 0.05 ms.
        let mut lan = sorted_once(&[0.10, 0.12], now);
        for _ in 0..3 {
            assert_eq!(repass(&mut lan, &[0.15, 0.10], now), [0, 1]);
        }
        c.run_next_tick(now);
        assert_eq!(repass(&mut c, &close, now), [1, 0, 2]);
        assert_eq!(marked(&c), [1], "the user's change is marked too");
    }

    #[test]
    fn a_clear_lead_must_last_two_passes() {
        let now = Instant::now();
        let before = [10.0, 20.0, 30.0];
        let after = [10.0, 20.0, 5.0];
        let mut c = sorted_once(&before, now);
        assert_eq!(repass(&mut c, &after, now), [0, 1, 2], "first sight");
        assert_eq!(repass(&mut c, &before, now), [0, 1, 2], "a blip");
        assert_eq!(repass(&mut c, &after, now), [0, 1, 2], "starts over");
        assert_eq!(repass(&mut c, &after, now), [2, 0, 1]);
        assert_eq!(marked(&c), [2], "not the ones it passed");
        assert_eq!(arrow_up(&c, 2), Some(true));
    }

    #[test]
    fn one_sinking_target_is_the_only_one_marked() {
        let now = Instant::now();
        let mut c = sorted_once(&[10.0, 20.0, 30.0, 40.0], now);
        let after = [90.0, 20.0, 30.0, 40.0];
        repass(&mut c, &after, now);
        assert_eq!(repass(&mut c, &after, now), [1, 2, 3, 0]);
        assert_eq!(marked(&c), [0]);
        assert_eq!(arrow_up(&c, 0), Some(false));
    }

    /// The orders `glide_to` goes through to turn `old` into `new`.
    fn frames(old: &[usize], new: &[usize], secs: u64) -> Vec<Vec<usize>> {
        let now = Instant::now();
        let mut c = SortController::new(SortMode::Avg, old.len(), 1000, 60, now);
        c.order = old.to_vec();
        c.glide_to(new.to_vec(), secs, now);
        let mut frames = Vec::new();
        while c.gliding() {
            c.next_step = now;
            c.step(now);
            frames.push(c.order.clone());
        }
        assert_eq!(c.order, new);
        frames
    }

    #[test]
    fn targets_glide_one_at_a_time_a_row_per_step() {
        assert_eq!(
            frames(&[0, 1, 2, 3, 4], &[3, 1, 2, 4, 0], SORT_GLIDE_SECS),
            [
                // 3 rises to the top, then 0 sinks to the bottom.
                [0, 1, 3, 2, 4],
                [0, 3, 1, 2, 4],
                [3, 0, 1, 2, 4],
                [3, 1, 0, 2, 4],
                [3, 1, 2, 0, 4],
                [3, 1, 2, 4, 0],
            ]
        );
    }

    #[test]
    fn steps_keep_their_pace_whatever_the_ticks_do() {
        let start = Instant::now();
        let mut c = SortController::new(SortMode::Avg, 5, 1000, 60, start);
        c.glide_to(vec![4, 0, 1, 2, 3], SORT_GLIDE_SECS, start);
        let ticks_per_step = SORT_STEP_MS / crate::constants::FAST_TICK_MS;
        // Every tick comes a little early.
        let tick = Duration::from_millis(crate::constants::FAST_TICK_MS - 5);
        for i in 0..ticks_per_step * 4 {
            c.step(start + tick * i as u32);
            let taken = 4 - c.glide.len() as u64;
            assert_eq!(taken, i / ticks_per_step + 1, "tick {i}");
        }
    }

    #[test]
    fn a_glide_never_outlasts_its_cap() {
        let max = |secs: u64| (secs * 1_000 / SORT_STEP_MS) as usize;
        for n in 2..=60 {
            let old: Vec<usize> = (0..n).collect();
            let reversed: Vec<usize> = (0..n).rev().collect();
            for secs in [SORT_GLIDE_SECS, SORT_GLIDE_USER_SECS] {
                let len = frames(&old, &reversed, secs).len();
                assert!(len <= max(secs), "{n} targets: {len} steps in {secs}s");
                // More targets than steps: all at once.
                assert_eq!(len == 0, n - 1 > max(secs), "{n} targets in {secs}s");
            }
        }
    }

    #[test]
    fn moving_everything_at_once_still_marks_what_moved() {
        let now = Instant::now();
        let mut c = SortController::new(SortMode::Avg, 100, 1000, 60, now);
        c.glide_to((0..100).rev().collect(), SORT_GLIDE_SECS, now);
        assert!(!c.gliding());
        assert_eq!(marked(&c).len(), 99);
    }

    #[test]
    fn only_the_row_that_is_moving_is_marked() {
        let now = Instant::now();
        let mut c = SortController::new(SortMode::Avg, 5, 1000, 60, now);
        c.glide_to(vec![3, 1, 2, 4, 0], SORT_GLIDE_SECS, now);
        let at = |step: u64| now + Duration::from_millis(step * SORT_STEP_MS);
        for (step, slot) in (0..).zip([3, 3, 3, 0, 0, 0]) {
            c.step(at(step));
            assert_eq!(marked(&c), [slot], "step {step}");
        }
        // The last one for a while after it lands.
        let last = SortArrow {
            since: at(3),
            until: at(5) + secs(SORT_MARK_SECS),
            up: false,
        };
        assert_eq!(c.arrows[0], Some(last));
    }

    #[test]
    fn a_new_sort_takes_over_from_what_is_on_screen() {
        let now = Instant::now();
        let targets = icmp_targets(4);
        let states = flat(now, &[40.0, 10.0, 20.0, 30.0]);
        let mut c = due(SortMode::Avg, &[0, 1, 2, 3], now);
        c.tick(&states, &targets, false, true, now);
        c.step(now);
        assert_eq!(c.order(), [1, 0, 2, 3]);

        // No pass until the glide is over, however late.
        c.tick(&states, &targets, false, true, now + secs(3600));
        assert_eq!(c.last_pass, now);

        c.set_mode(SortMode::None, now);
        assert_eq!(c.order(), [1, 0, 2, 3], "nothing jumps");
        land(&mut c, now);
        assert_eq!(c.order(), [0, 1, 2, 3]);
    }

    #[test]
    fn the_first_sort_is_early_and_quick() {
        let start = Instant::now();
        let targets = icmp_targets(3);
        let mut c = SortController::new(SortMode::Avg, 3, 1000, 60, start);
        let mut states = flat(start, &[30.0, 20.0, 10.0]);
        states[0].waiting = true;
        states[1] = probed(start, 0, &[20.0; 3]);
        c.tick(&states, &targets, false, true, start + secs(3));
        assert_eq!(c.order(), [0, 1, 2], "only one has enough results");

        states[1] = probed(start, 0, &[20.0; 5]);
        c.tick(&states, &targets, false, true, start + secs(5));
        assert!(c.gliding());
        land(&mut c, start + secs(5));
        assert_eq!(c.order(), [0, 2, 1], "doesn't hold out for the last one");
        assert_eq!(marked(&c), [2]);

        // The late one glides to its place on the next pass.
        states[0].waiting = false;
        c.tick(&states, &targets, false, true, start + secs(14));
        assert!(!c.gliding(), "not due");
        c.tick(&states, &targets, false, true, start + secs(15));
        assert!(c.gliding());
        land(&mut c, start + secs(15));
        assert_eq!(c.order(), [2, 1, 0]);
    }

    #[test]
    fn a_first_pass_with_nothing_to_rank_does_not_count() {
        let start = Instant::now();
        let targets = icmp_targets(2);
        let mut c = SortController::new(SortMode::Avg, 2, 1000, 60, start);
        let mut states = flat(start, &[20.0, 10.0]);
        states.iter_mut().for_each(|s| s.waiting = true);
        c.tick(&states, &targets, false, true, start + secs(10));
        states.iter_mut().for_each(|s| s.waiting = false);
        c.tick(&states, &targets, false, true, start + secs(11));
        land(&mut c, start + secs(11));
        assert_eq!(c.order(), [1, 0]);
    }

    #[test]
    fn the_first_sort_has_the_shorter_cap() {
        let start = Instant::now();
        let n = 10;
        let rtts: Vec<f64> = (0..n).rev().map(|i| 10.0 * (i + 1) as f64).collect();
        let mut c = SortController::new(SortMode::Avg, n, 1000, 60, start);
        c.tick(&flat(start, &rtts), &icmp_targets(n), false, true, start);
        assert!(c.gliding());
        assert!(c.glide.len() as u64 * SORT_STEP_MS <= SORT_GLIDE_USER_SECS * 1_000);
    }

    #[test]
    fn a_target_going_down_moves_at_once() {
        let now = Instant::now();
        let mut c = sorted_once(&[10.0, 20.0], now);
        let mut states = flat(now, &[10.0, 20.0]);
        states[0] = probed(now, 5, &[]);
        assert!(states[0].is_currently_down());
        states[0].waiting = false;
        c.last_pass = now - c.interval;
        c.tick(&states, &icmp_targets(2), false, true, now);
        land(&mut c, now);
        assert_eq!(c.order(), [1, 0]);
    }

    #[test]
    fn a_newly_ranked_target_is_placed_at_once() {
        let now = Instant::now();
        let mut states = flat(now, &[20.0, 30.0, 10.0]);
        states[2].waiting = true;
        let mut c = due(SortMode::Avg, &[0, 1, 2], now);
        c.tick(&states, &icmp_targets(3), false, true, now);
        assert_eq!(c.order(), [0, 1, 2]);
        assert_eq!(repass(&mut c, &[20.0, 30.0, 10.0], now), [2, 0, 1]);
        assert_eq!(marked(&c), [2]);
    }

    #[test]
    fn targets_that_are_up_do_not_trade_places_by_last_reply() {
        let now = Instant::now();
        let at = |ms| now - Duration::from_millis(ms);
        let states = |a, b| [probed(at(a), 0, &[5.0; 5]), probed(at(b), 0, &[5.0; 5])];
        let mut c = due(SortMode::Seen, &[0, 1], now);
        for (a, b) in [(100, 900), (900, 100), (900, 100), (900, 100)] {
            c.last_pass = now - c.interval;
            c.tick(&states(a, b), &icmp_targets(2), false, true, now);
            land(&mut c, now);
            assert_eq!(c.order(), [0, 1]);
        }
    }

    #[test]
    fn movers_are_the_fewest_that_explain_the_change() {
        assert!(movers(&[0, 1, 2], &[0, 1, 2]).is_empty());
        assert!(movers(&[], &[]).is_empty());
        assert_eq!(movers(&[4, 7], &[7, 4]), [7], "the one that rose");
        assert_eq!(movers(&[0, 1, 2, 3], &[3, 0, 1, 2]), [3]);
        assert_eq!(movers(&[0, 1, 2, 3], &[1, 2, 3, 0]), [0]);
        assert_eq!(movers(&[0, 1, 2, 3, 4], &[4, 1, 2, 3, 0]), [0, 4]);
    }

    #[test]
    fn equal_keys_do_not_swap() {
        let now = Instant::now();
        let states = flat(now, &[10.0, 10.0, 10.0]);
        for reverse in [false, true] {
            assert_eq!(
                pass(SortMode::Avg, &[2, 0, 1], &states, reverse, now),
                [2, 0, 1],
                "reverse={reverse}"
            );
        }
    }

    #[test]
    fn waiting_targets_keep_their_positions_in_every_ranked_mode() {
        let start = Instant::now();
        let now = start + secs(100);
        // Slot 0 is worst and slot 2 best by every ranked mode's measure.
        let cycle = |a: f64, b: f64| [a, b].into_iter().cycle().take(40).collect::<Vec<_>>();
        let mut states = [
            probed(start + secs(50), 40, &cycle(100.0, 200.0)),
            probed(start + secs(70), 0, &cycle(50.0, 60.0)),
            probed(start + secs(90), 0, &cycle(10.0, 10.0)),
        ];
        // Lost ranks slot 0 worst because only it has dropped.
        let modes = STAT_MODES
            .into_iter()
            .chain([SortMode::Seen, SortMode::Lost]);
        for mode in modes {
            states[1].waiting = true;
            assert_eq!(
                pass(mode, &[0, 2, 1], &states, false, now),
                [2, 0, 1],
                "{mode:?}: the others sort around a waiting target"
            );
            states[1].waiting = false;
            assert_eq!(
                pass(mode, &[0, 2, 1], &states, false, now)[2],
                0,
                "{mode:?}: control, it moves once it has replied"
            );
        }
    }

    #[test]
    fn stat_modes_need_three_results_but_seen_and_lost_do_not() {
        let start = Instant::now();
        let now = start + secs(100);
        let states = |n: usize| {
            [
                probed(start, 1, &vec![50.0; n - 1]),
                probed(start + secs(10), 0, &vec![10.0; n]),
            ]
        };
        let run = |mode, n| pass(mode, &[0, 1], &states(n), false, now);
        assert_eq!(run(SortMode::Avg, 2), [0, 1], "too few to rank");
        assert_eq!(run(SortMode::Avg, 3), [1, 0]);
        assert_eq!(run(SortMode::Seen, 2), [1, 0]);
        assert_eq!(run(SortMode::Lost, 2), [1, 0]);
    }

    #[test]
    fn all_lost_targets_rank_last_in_every_stat_mode() {
        let now = Instant::now();
        // Slot 0 is down but has an srtt from before the drops left the window.
        let mut down = probed(now, 5, &[]);
        down.srtt = 1.0;
        let states = [down, probed(now, 0, &[50.0, 60.0].repeat(10))];
        for mode in STAT_MODES {
            assert_eq!(pass(mode, &[0, 1], &states, false, now), [1, 0], "{mode:?}");
            assert_eq!(
                pass(mode, &[1, 0], &states, true, now),
                [0, 1],
                "{mode:?} reversed"
            );
        }
    }

    #[test]
    fn interval_follows_probes_and_window_within_limits() {
        let interval = |probe_ms, window| {
            SortController::new(SortMode::Avg, 2, probe_ms, window, Instant::now()).interval
        };
        assert_eq!(interval(1_000, 0), secs(10), "floor");
        assert_eq!(interval(3_000, 0), secs(15), "5 probes");
        assert_eq!(interval(1_000, 400), secs(20), "1/20 of the window");
        assert_eq!(interval(1_000, 86_400), secs(30), "ceiling");
    }

    #[test]
    fn changing_the_window_changes_the_interval() {
        let mut c = SortController::new(SortMode::Avg, 2, 1_000, 60, Instant::now());
        assert_eq!(c.interval, secs(10));
        c.set_window(1_000, 3_600);
        assert_eq!(c.interval, secs(30));
        c.set_window(1_000, 300);
        assert_eq!(c.interval, secs(15));
        c.set_window(1_000, 0);
        assert_eq!(c.interval, secs(10));
    }

    #[test]
    fn passes_wait_for_the_interval() {
        let start = Instant::now();
        let states = flat(start, &[30.0, 20.0, 10.0]);
        let targets = icmp_targets(3);
        let mut c = SortController::new(SortMode::Avg, 3, 1000, 60, start);
        let mut tick = |at| {
            c.tick(&states, &targets, false, true, start + secs(at));
            land(&mut c, start + secs(at));
            c.last_pass
        };
        assert_eq!(tick(1), start + secs(1), "the first is early");
        assert_eq!(tick(10), start + secs(1), "not due yet");
        assert_eq!(tick(11), start + secs(11));
        assert_eq!(tick(20), start + secs(11), "restarts after a pass");
        assert_eq!(tick(21), start + secs(21));
    }

    #[test]
    fn changing_mode_or_direction_sorts_on_the_next_tick() {
        let now = Instant::now();
        let states = flat(now, &[20.0, 10.0]);
        let targets = icmp_targets(2);
        let mut c = SortController::new(SortMode::None, 2, 1000, 60, now);
        assert_eq!(c.mode_changed(), None);

        c.set_mode(SortMode::Avg, now);
        assert_eq!((c.mode(), c.mode_changed()), (&SortMode::Avg, Some(now)));
        assert_eq!(c.order(), [0, 1], "order changes on the tick, not before");
        c.tick(&states, &targets, false, true, now);
        land(&mut c, now);
        assert_eq!(c.order(), [1, 0]);

        c.tick(&states, &targets, true, true, now);
        assert_eq!(c.order(), [1, 0], "not due");
        c.run_next_tick(now);
        c.tick(&states, &targets, true, true, now);
        land(&mut c, now);
        assert_eq!(c.order(), [0, 1]);
        assert_eq!(c.mode_changed(), Some(now), "direction isn't a mode change");
    }

    #[test]
    fn mode_none_restores_the_original_order_and_never_sorts() {
        let now = Instant::now();
        let states = flat(now, &[20.0, 10.0]);
        let targets = icmp_targets(2);
        let mut c = due(SortMode::Avg, &[0, 1], now);
        c.tick(&states, &targets, false, true, now);
        land(&mut c, now);
        assert_eq!(c.order(), [1, 0]);

        c.set_mode(SortMode::None, now);
        land(&mut c, now);
        assert_eq!(c.order(), [0, 1]);
        c.run_next_tick(now);
        c.tick(&states, &targets, false, true, now + secs(3600));
        assert_eq!(c.order(), [0, 1]);
    }

    #[test]
    fn empty_and_single_target_lists_are_left_alone() {
        let now = Instant::now();
        for n in [0, 1] {
            let states = flat(now, &vec![10.0; n]);
            let mut c = due(SortMode::Name, &(0..n).collect::<Vec<_>>(), now);
            c.tick(&states, &icmp_targets(n), false, true, now);
            assert_eq!(c.order().len(), n);
        }
    }
}
