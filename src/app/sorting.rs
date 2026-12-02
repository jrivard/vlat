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
//! Name order is a full sort.  Every other mode makes a single bubble pass
//! from the top per interval, so rows drift rather than jump: a target rises
//! at most one position per pass, but one that ranks badly keeps being carried
//! down until it meets a worse one (or one that can't be compared yet).

use std::net::IpAddr;
use std::time::{Duration, Instant};

use super::targets::TargetConfig;
use crate::cli::{PingMode, SortMode};
use crate::state::TargetState;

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
    /// Per slot: when it last moved, and whether it moved up.
    arrows: Vec<Option<(Instant, bool)>>,
    last_pass: Instant,
    mode_changed: Option<Instant>,
    interval: Duration,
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
            arrows: vec![None; n_targets],
            last_pass: now,
            mode_changed: None,
            interval: Duration::ZERO,
        };
        sorting.set_window(probe_interval_ms, window_secs);
        sorting
    }

    /// Set how often to sort, for this probe interval and stats window.  The
    /// next pass is still timed from the last one.
    pub fn set_window(&mut self, probe_interval_ms: u64, window_secs: u64) {
        // Sort interval: every 5 probe intervals, at most 20x per window (prevents
        // thrashing on noisy nets with short windows), clamped to [2 s, 30 s] - so a
        // long window (1h -> 3 min, 24h -> 72 min) can't make sorting sluggish.
        let interval_ms = (probe_interval_ms * 5)
            .max(window_secs * 1_000 / 20)
            .clamp(2_000, 30_000);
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

    pub fn arrows(&self) -> &[Option<(Instant, bool)>] {
        &self.arrows
    }

    /// When the user last picked a mode; `None` if they haven't.
    pub fn mode_changed(&self) -> Option<Instant> {
        self.mode_changed
    }

    /// Switch modes.  `None` restores the original order at once; any other
    /// mode starts from the current order on the next tick.
    pub fn set_mode(&mut self, mode: SortMode, now: Instant) {
        self.mode = mode;
        self.mode_changed = Some(now);
        if self.mode == SortMode::None {
            self.order = (0..self.order.len()).collect();
            self.arrows = vec![None; self.arrows.len()];
        } else {
            self.run_next_tick(now);
        }
    }

    /// Make the next tick run a pass (e.g. the direction changed).
    pub fn run_next_tick(&mut self, now: Instant) {
        if self.mode != SortMode::None {
            self.last_pass = now - self.interval;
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
        if self.mode == SortMode::None
            || states.len() <= 1
            || now.saturating_duration_since(self.last_pass) < self.interval
        {
            return;
        }
        let mode = self.mode.clone();
        let waiting = |slot: usize| states[slot].waiting;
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
            }
            // Most recently responded (host up) to top; never-up targets sink
            // to the bottom.
            SortMode::Seen => self.bubble_pass(reverse, now, waiting, |slot| {
                states[slot]
                    .last_up
                    .map(|t| now.saturating_duration_since(t).as_secs_f64())
                    .unwrap_or(f64::MAX)
            }),
            // Never dropped first, then longest since the last drop; most
            // recent drop (or currently down) to bottom.
            SortMode::Lost => self.bubble_pass(reverse, now, waiting, |slot| {
                states[slot]
                    .last_drop_at
                    .map(|t| -now.saturating_duration_since(t).as_secs_f64())
                    .unwrap_or(f64::NEG_INFINITY)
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
            | SortMode::Srtt => self.bubble_pass(
                reverse,
                now,
                |slot| states[slot].total_sent < 3 || waiting(slot),
                |slot| stat_key(&states[slot], &mode, window),
            ),
        }
        self.last_pass = now;
    }

    /// One bubble-sort pass from the top, lowest `key` first (highest when
    /// `reverse`).  A pair with a `pinned` slot in it is never swapped.
    fn bubble_pass(
        &mut self,
        reverse: bool,
        now: Instant,
        pinned: impl Fn(usize) -> bool,
        key: impl Fn(usize) -> f64,
    ) {
        for i in 0..self.order.len().saturating_sub(1) {
            let (a, b) = (self.order[i], self.order[i + 1]);
            if pinned(a) || pinned(b) {
                continue;
            }
            let (ka, kb) = (key(a), key(b));
            if if reverse { ka < kb } else { ka > kb } {
                self.order.swap(i, i + 1);
                self.arrows[b] = Some((now, true));
                self.arrows[a] = Some((now, false));
            }
        }
    }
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
            let mut c = due(mode.clone(), start, now);
            for _ in 0..3 {
                c.run_next_tick(now);
                c.tick(states, &targets, reverse, window, now);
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
            assert_eq!(c.order(), expected, "reverse={reverse}");
            assert!(c.arrows().iter().all(Option::is_none));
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
        assert_eq!(c.order(), (0..n).collect::<Vec<_>>());
    }

    #[test]
    fn a_pass_raises_a_target_one_position() {
        // Slot 3 is best but starts last.
        let now = Instant::now();
        let states = flat(now, &[20.0, 30.0, 40.0, 10.0]);
        let mut order = vec![0, 1, 2, 3];
        for expected in [[0, 1, 3, 2], [0, 3, 1, 2], [3, 0, 1, 2], [3, 0, 1, 2]] {
            order = pass(SortMode::Avg, &order, &states, false, now);
            assert_eq!(order, expected);
        }
    }

    #[test]
    fn a_pass_can_sink_a_target_all_the_way() {
        // Slot 0 is worst but starts first; each swap carries it further down.
        let now = Instant::now();
        let states = flat(now, &[40.0, 10.0, 20.0, 30.0]);
        let order = [0, 1, 2, 3];
        assert_eq!(
            pass(SortMode::Avg, &order, &states, false, now),
            [1, 2, 3, 0],
            "worst sinks to the bottom in one pass"
        );
        // Reversed, the roles swap: the lowest value is what sinks.
        let states = flat(now, &[10.0, 40.0, 30.0, 20.0]);
        assert_eq!(
            pass(SortMode::Avg, &order, &states, true, now),
            [1, 2, 3, 0]
        );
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
    fn swaps_set_arrows_only_on_targets_that_moved() {
        let now = Instant::now();
        let states = flat(now, &[10.0, 30.0, 20.0]);
        let mut c = due(SortMode::Avg, &[0, 1, 2], now);
        c.tick(&states, &icmp_targets(3), false, true, now);
        assert_eq!(c.order(), [0, 2, 1]);
        assert_eq!(c.arrows(), [None, Some((now, false)), Some((now, true))]);
    }

    #[test]
    fn waiting_targets_block_swaps_in_every_bubble_mode() {
        let start = Instant::now();
        let now = start + secs(100);
        // Slot 0 is worst and slot 2 best by every bubble mode's measure.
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
                pass(mode.clone(), &[0, 1, 2], &states, false, now),
                [0, 1, 2],
                "{mode:?}: nothing crosses a waiting target"
            );
            states[1].waiting = false;
            assert_ne!(
                pass(mode.clone(), &[0, 1, 2], &states, false, now),
                [0, 1, 2],
                "{mode:?}: control, sorts once it has replied"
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
            assert_eq!(
                pass(mode.clone(), &[0, 1], &states, false, now),
                [1, 0],
                "{mode:?}"
            );
            assert_eq!(
                pass(mode.clone(), &[1, 0], &states, true, now),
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
        assert_eq!(interval(100, 0), secs(2), "floor");
        assert_eq!(interval(1_000, 0), secs(5), "5 probes");
        assert_eq!(interval(1_000, 200), secs(10), "1/20 of the window");
        assert_eq!(interval(1_000, 86_400), secs(30), "ceiling");
    }

    #[test]
    fn changing_the_window_changes_the_interval() {
        let mut c = SortController::new(SortMode::Avg, 2, 1_000, 60, Instant::now());
        assert_eq!(c.interval, secs(5));
        c.set_window(1_000, 3_600);
        assert_eq!(c.interval, secs(30));
        c.set_window(1_000, 300);
        assert_eq!(c.interval, secs(15));
        c.set_window(1_000, 0);
        assert_eq!(c.interval, secs(5));
    }

    #[test]
    fn passes_wait_for_the_interval() {
        let start = Instant::now();
        let states = flat(start, &[30.0, 20.0, 10.0]);
        let targets = icmp_targets(3);
        let mut c = SortController::new(SortMode::Avg, 3, 1000, 60, start);
        let mut tick = |ms| {
            let now = start + Duration::from_millis(ms);
            c.tick(&states, &targets, false, true, now);
            c.order().to_vec()
        };
        assert_eq!(tick(4_999), [0, 1, 2], "not due yet");
        assert_eq!(tick(5_000), [1, 2, 0]);
        assert_eq!(tick(9_999), [1, 2, 0], "interval restarts after a pass");
        assert_eq!(tick(10_000), [2, 1, 0]);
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
        assert_eq!(c.order(), [1, 0]);

        c.tick(&states, &targets, true, true, now);
        assert_eq!(c.order(), [1, 0], "not due");
        c.run_next_tick(now);
        c.tick(&states, &targets, true, true, now);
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
        assert_eq!(c.order(), [1, 0]);
        assert!(c.arrows().iter().all(Option::is_some));

        c.set_mode(SortMode::None, now);
        assert_eq!(c.order(), [0, 1]);
        assert_eq!(c.arrows(), [None, None]);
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
