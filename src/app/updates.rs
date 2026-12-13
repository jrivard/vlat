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

//! The data clock: when new probe data reaches the screen.
//!
//! Frames are drawn at 1 or 5 Hz depending on what needs animating, and
//! targets' probes are staggered.  If results were shown as they came in, each
//! fast frame would update a different few targets.  Instead, with more than
//! one target, whatever changes the data waits in an `UpdateQueue` and is
//! applied for every target at once: each second, or as often as the fastest
//! target is probed.  Everything keeps the time it arrived at, so stats and
//! logs don't depend on when that is.
//!
//! The ticks that draw also run this clock, so new data never waits for a
//! later frame.

use std::time::{Duration, Instant};

use super::App;
use crate::constants::{FAST_TICK_MS, UI_TICK_MS};
use crate::types::{ProbeResult, ProbeStarted};

/// How far a tick can be from its nominal time.
const TICK_SLACK: Duration = Duration::from_millis(FAST_TICK_MS / 4);

/// Something that changes the targets' data.
pub enum Update {
    Started(ProbeStarted),
    Result(ProbeResult),
    /// The graph timer ticked.
    GraphSample,
}

pub struct UpdateQueue {
    /// In the order they arrived, with when.
    waiting: Vec<(Instant, Update)>,
    /// When the queue was last applied: what's on screen is as of then.
    applied_at: Instant,
    /// When a fast tick should next apply it.
    next: Instant,
}

impl UpdateQueue {
    pub fn new(now: Instant) -> Self {
        Self {
            waiting: Vec::new(),
            applied_at: now,
            next: now,
        }
    }
}

impl App {
    /// Whether updates wait for the data clock.  A single target has nothing
    /// to keep in step with, and after the --duration deadline only the last
    /// replies are left to wait for.
    fn batching(&self) -> bool {
        self.target_count > 1 && !self.deadline_passed
    }

    /// Apply `update`, now or when the data clock next ticks.
    pub fn submit(&mut self, update: Update) {
        let now = Instant::now();
        if self.batching() {
            self.updates.waiting.push((now, update));
        } else {
            self.apply_update(now, update);
            self.release_trace_points(0);
        }
    }

    /// Apply everything that's waiting.
    pub fn apply_updates(&mut self) {
        for (at, update) in std::mem::take(&mut self.updates.waiting) {
            self.apply_update(at, update);
        }
    }

    fn apply_update(&mut self, at: Instant, update: Update) {
        match update {
            Update::Started(started) => self.record_probe_started(at, &started),
            Update::Result(result) => {
                self.record_probe_result(at, &result);
                // Before the next result, as these views show every one.
                if let Some(saver) = self.saver.as_mut().filter(|_| !self.frozen) {
                    saver.probe_resolved(&self.states);
                }
            }
            Update::GraphSample => {
                for s in &mut self.states {
                    s.flush_to_graph(self.graph_max_entries); // Skips waiting targets.
                }
            }
        }
    }

    /// One tick of the data clock.
    fn run_data_clock(&mut self, now: Instant) {
        self.updates.applied_at = now;
        self.apply_updates();
        self.release_trace_points(1);
    }

    fn release_trace_points(&mut self, keep: usize) {
        if let Some(saver) = self.saver.as_mut().filter(|_| !self.frozen) {
            saver.release_points(keep);
        }
    }

    /// How often the data clock ticks: as often as the fastest target is
    /// probed, within the rates frames are drawn at.
    fn data_period(&self) -> Duration {
        let fastest = self.targets.iter().map(|t| t.interval).min();
        Duration::from_millis(
            fastest
                .unwrap_or(UI_TICK_MS)
                .clamp(FAST_TICK_MS, UI_TICK_MS),
        )
    }

    /// The UI tick always ticks the data clock, unless a fast tick just did
    /// so on its behalf (the two coincide, in either order).
    pub fn data_clock_on_ui_tick(&mut self, now: Instant) {
        if !self.batching() {
            return;
        }
        if now.saturating_duration_since(self.updates.applied_at) > TICK_SLACK {
            self.run_data_clock(now);
        }
        self.updates.next = now + self.data_period();
    }

    pub fn data_clock_on_fast_tick(&mut self, now: Instant) {
        if self.batching() && now + TICK_SLACK >= self.updates.next {
            self.run_data_clock(now);
            self.updates.next = (self.updates.next + self.data_period()).max(now);
        }
    }

    /// The time the data on screen is as of.  Judging by anything later would
    /// make a target look overdue while its reply waits in the queue.
    pub fn data_time(&self) -> Instant {
        if self.batching() {
            self.updates.applied_at
        } else {
            Instant::now()
        }
    }

    /// How many results are waiting, per slot.
    pub fn waiting_results(&self) -> Vec<u64> {
        let mut counts = vec![0; self.states.len()];
        for (_, update) in &self.updates.waiting {
            if let Update::Result(r) = update {
                if let Some(slot) = self.probes.slot_for(r.task_id) {
                    counts[slot] += 1;
                }
            }
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::screensaver::Screensaver;
    use crate::cli::ViewMode;

    const HOUR: Duration = Duration::from_secs(3600);

    fn app(n: usize, interval: u64) -> App {
        let mut app = App::for_test(&[], n);
        for slot in 0..n {
            app.targets[slot].interval = interval;
            app.probes.start(slot, &app.targets[slot], HOUR);
        }
        app
    }

    fn reply(app: &mut App, task_id: usize, seq: usize, outcome: Result<f64, ()>) {
        let _ = app.on_probe_started(Some(ProbeStarted { task_id, seq }));
        let _ = app.on_probe_result(Some(ProbeResult {
            task_id,
            seq,
            outcome,
            dup: false,
            bytes_sent: 0,
            bytes_received: 0,
        }));
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn last(app: &App) -> Vec<f64> {
        app.states.iter().map(|s| s.last_rtt).collect()
    }

    #[tokio::test]
    async fn fast_frames_show_every_targets_result_at_once() {
        let mut app = app(2, 1000);
        app.saver = Screensaver::new(ViewMode::Ekg, &app.states, &app.args, (80, 24));
        let t0 = Instant::now() + HOUR;
        let _ = app.on_ui_tick(t0);
        reply(&mut app, 0, 9, Ok(20.0));
        let _ = app.on_fast_tick(t0 + ms(200));
        reply(&mut app, 1, 9, Ok(30.0));
        for t in [400, 600, 800] {
            let _ = app.on_fast_tick(t0 + ms(t));
            assert_eq!(last(&app), [10.0, 10.0], "{t} ms");
        }
        // Whichever of the coinciding ticks comes first.
        let _ = app.on_fast_tick(t0 + ms(998));
        assert_eq!(last(&app), [20.0, 30.0]);
        reply(&mut app, 0, 10, Ok(40.0));
        let _ = app.on_ui_tick(t0 + ms(1001));
        assert_eq!(last(&app), [20.0, 30.0], "already ticked");
        let _ = app.on_ui_tick(t0 + ms(2000));
        assert_eq!(last(&app), [40.0, 30.0]);
    }

    #[tokio::test]
    async fn one_target_updates_straight_away() {
        let mut app = app(1, 1000);
        reply(&mut app, 0, 9, Ok(20.0));
        assert_eq!(last(&app), [20.0]);
    }

    #[tokio::test]
    async fn fast_probes_speed_up_the_clock() {
        for (interval, expect) in [
            (50, vec![200, 400, 600, 800, 1000]),
            (500, vec![600, 1000]),
            (5000, vec![1000]),
        ] {
            let mut app = app(2, interval);
            let t0 = Instant::now() + HOUR;
            app.data_clock_on_ui_tick(t0);
            let mut ticked = Vec::new();
            for t in [200, 400, 600, 800, 1000] {
                app.data_clock_on_fast_tick(t0 + ms(t));
                if app.updates.applied_at == t0 + ms(t) {
                    ticked.push(t);
                }
            }
            assert_eq!(ticked, expect, "interval {interval}");
        }
    }

    #[tokio::test]
    async fn graph_samples_keep_their_place_between_results() {
        let mut app = app(2, 1000);
        let _ = app.on_graph_tick();
        let before = app.states[0].graph_history.len();
        for rtt in [20.0, 30.0] {
            reply(&mut app, 0, rtt as usize, Ok(rtt));
            let _ = app.on_graph_tick();
        }
        assert_eq!(app.states[0].graph_history.len(), before);
        app.apply_updates();
        let hist = &app.states[0].graph_history;
        let newest: Vec<_> = hist.iter().rev().take(2).map(|s| s.rtt()).collect();
        assert_eq!(newest, [Some(30.0), Some(20.0)]);
    }

    #[tokio::test]
    async fn results_keep_their_arrival_time() {
        let mut app = app(2, 1000);
        reply(&mut app, 0, 9, Ok(20.0));
        let arrived = app.updates.waiting[1].0;
        std::thread::sleep(ms(5));
        app.apply_updates();
        assert_eq!(app.states[0].last_up, Some(arrived));
    }

    #[tokio::test]
    async fn a_waiting_reply_does_not_make_its_target_overdue() {
        let mut app = app(2, 1000);
        let t0 = Instant::now();
        app.data_clock_on_ui_tick(t0 + ms(1000));
        assert_eq!(app.data_time(), t0 + ms(1000));
        app.data_clock_on_fast_tick(t0 + ms(1200));
        assert_eq!(app.data_time(), t0 + ms(1000));
    }

    #[tokio::test]
    async fn ekg_draws_every_result_of_a_batch_in_step() {
        let mut app = app(2, 1000);
        app.saver = Screensaver::new(ViewMode::Ekg, &app.states, &app.args, (80, 24));
        let t0 = Instant::now() + HOUR;
        let _ = app.on_fast_tick(t0); // Fills in the trace so far.
        let len = |app: &App| match &app.saver {
            Some(Screensaver::Ekg(e)) => e.traces[0].len(),
            _ => unreachable!(),
        };
        let start = len(&app);
        // Replies either side of a tick: none, then two, then one, then none.
        let mut drawn = Vec::new();
        let mut seq = 9;
        for (i, n) in [1, 0, 2, 1, 0, 1].into_iter().enumerate() {
            for _ in 0..n {
                reply(&mut app, 0, seq, Ok(seq as f64));
                seq += 1;
            }
            let _ = app.on_ui_tick(t0 + ms(1000 * (i as u64 + 1)));
            drawn.push(len(&app) - start);
        }
        assert_eq!(drawn, [1, 1, 2, 3, 4, 5], "one late step, then steady");
        let Some(Screensaver::Ekg(e)) = &app.saver else {
            unreachable!()
        };
        let rtts: Vec<_> = e.traces[0].iter().skip(start).copied().collect();
        assert_eq!(rtts, [9.0, 10.0, 11.0, 12.0, 13.0].map(Some));
    }
}
