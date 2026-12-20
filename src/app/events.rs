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

//! The main loop's event sources, and handlers for everything except keys.
//!
//! Handlers are synchronous and never draw.  They return a `Flow` telling the
//! main loop what to do next.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::pin::Pin;
use std::time::{Duration, Instant};
use std::{io, thread};

use crossterm::event::{self, Event};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::time::{self, Interval, MissedTickBehavior, Sleep};

use super::startup::ProbeEvents;
use super::updates::Update;
use super::{scale, screensaver, term_size, App};
use crate::cli::{Args, PingMode};
use crate::constants::{FAST_TICK_MS, SESSION_SAVE_SECS, SUMMARY_JSON_DEFAULT_SECS, UI_TICK_MS};
use crate::signals::Signal;
use crate::state::TargetState;
use crate::types::{InitResolveResult, ProbeResult, ProbeStarted, ResolveResult};
use crate::ui::DialogMode;

/// What the main loop does after handling an event.
#[derive(Clone, Copy, Debug, PartialEq)]
#[must_use]
pub enum Flow {
    /// Wait for the next event, without drawing.
    Idle,
    /// Draw a frame first.
    Redraw,
    /// Leave the main loop, without drawing.
    Quit,
}

/// Everything the main loop waits on.  Separate from `App`, so that waiting
/// doesn't borrow it.
pub struct EventSources {
    pub signals: UnboundedReceiver<Signal>,
    /// Key and resize events (see `read_terminal_events`).
    pub keys: UnboundedReceiver<io::Result<Event>>,
    pub probes: ProbeEvents,
    pub timers: Timers,
    /// Ends at the --duration deadline.  Only meaningful if there is one.
    pub deadline: Pin<Box<Sleep>>,
}

impl EventSources {
    /// Start reading keys, and claim signals: from here on the first one is
    /// handled by the main loop (see signals.rs).  Without `read_keys`, `keys`
    /// is closed.
    pub fn new(
        probes: ProbeEvents,
        timers: Timers,
        stop_at: Option<time::Instant>,
        read_keys: bool,
    ) -> Self {
        let keys = if read_keys {
            read_terminal_events()
        } else {
            mpsc::unbounded_channel().1
        };
        let deadline = Box::pin(time::sleep_until(
            stop_at.unwrap_or_else(time::Instant::now),
        ));
        Self {
            signals: crate::signals::claim(),
            keys,
            probes,
            timers,
            deadline,
        }
    }
}

/// Read key and resize events on a thread of their own.
///
/// This polls in short slices rather than waiting, as crossterm's
/// `EventStream` does.  Whatever is polling holds crossterm's lock on the
/// terminal input, and opening an inline viewport needs that lock to read the
/// terminal's reply when ratatui asks where the cursor is.  `EventStream` only
/// let go when it had an event, so that only worked straight after one.  The
/// thread stops when the receiver is dropped.
fn read_terminal_events() -> UnboundedReceiver<io::Result<Event>> {
    const SLICE: Duration = Duration::from_millis(50);
    let (tx, rx) = mpsc::unbounded_channel();
    thread::spawn(move || {
        while !tx.is_closed() {
            let event = match event::poll(SLICE) {
                Ok(false) => continue,
                Ok(true) => event::read(),
                Err(e) => Err(e),
            };
            let failed = event.is_err();
            if tx.send(event).is_err() {
                break;
            }
            if failed {
                // Don't spin if the terminal has gone.
                thread::sleep(SLICE);
            }
        }
    });
    rx
}

/// How long to wait for the hangup signal after the terminal fails (see
/// `App::on_terminal_error`).
const HANGUP_WAIT: Duration = Duration::from_secs(1);

/// How often to check whether a resize has settled (see `Tui::resize_settled`).
const RESIZE_CHECK: Duration = Duration::from_millis(50);

pub struct Timers {
    /// Checks for hostnames that are due another DNS lookup.
    pub resolve_check: Interval,
    pub ui: Interval,
    pub fast: Interval,
    pub graph: Interval,
    /// Redraws once a resize has settled; only polled while one is pending.
    pub resize: Interval,
    pub stats: Interval,
    pub session: Interval,
    pub summary_json: Interval,
}

impl Timers {
    /// Start the timers.  `resolve_check` is started earlier (see
    /// `start_resolve_check`).
    pub async fn start(args: &Args, resolve_check: Interval) -> Self {
        let mut ui = time::interval(Duration::from_millis(UI_TICK_MS));
        ui.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut fast = time::interval(Duration::from_millis(FAST_TICK_MS));
        fast.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut resize = time::interval(RESIZE_CHECK);
        resize.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Self {
            resolve_check,
            ui,
            fast,
            graph: graph_timer(Duration::from_millis(args.graph_interval)),
            resize,
            stats: delayed_interval(60).await,
            session: delayed_interval(SESSION_SAVE_SECS).await,
            summary_json: delayed_interval(
                args.summary_json_interval
                    .unwrap_or(SUMMARY_JSON_DEFAULT_SECS),
            )
            .await,
        }
    }

    /// Its ticks are counted from when the targets were set up, so start this
    /// right after that.
    pub async fn start_resolve_check() -> Interval {
        delayed_interval(1).await
    }
}

/// Ticks just ahead of the UI tick whenever the two would coincide, so that a
/// frame always includes the newest graph sample.
fn graph_timer(period: Duration) -> Interval {
    let lead = (period / 2).min(Duration::from_millis(50));
    time::interval_at(time::Instant::now() + period - lead, period)
}

/// An interval that first ticks after `secs`, not immediately.
async fn delayed_interval(secs: u64) -> Interval {
    let mut interval = time::interval(Duration::from_secs(secs));
    interval.tick().await; // consume the initial immediate tick
    interval
}

impl App {
    /// Quit like the matching key: SIGINT keeps the view on screen like
    /// Ctrl-C, SIGTERM/SIGHUP clear it like 'q'.
    pub fn on_signal(&mut self, sig: Signal) -> Flow {
        crate::logfile::write(&format!("{} received, shutting down", sig.name()));
        self.keep_display = sig == Signal::Int;
        self.exit_signal = Some(sig);
        Flow::Quit
    }

    /// Drawing to or reading from the terminal failed.  Usually it has gone,
    /// and the hangup signal that says so is on its way: wait a moment for it,
    /// so the exit code says what happened.  Either way, shutdown then leaves
    /// the terminal alone.
    pub async fn on_terminal_error(
        &mut self,
        err: io::Error,
        signals: &mut UnboundedReceiver<Signal>,
    ) {
        crate::logfile::write(&format!("terminal error: {err}"));
        if let Ok(Some(sig)) = time::timeout(HANGUP_WAIT, signals.recv()).await {
            let _ = self.on_signal(sig); // Already quitting.
        }
        self.terminal_error = Some(err);
    }

    // ── Probes ───────────────────────────────────────────────────────────────

    /// The --duration deadline passed, so no new probes are sent.  Quit once
    /// every probe in flight has reported (bounded by --timeout).
    pub fn on_deadline(&mut self, started: &mut UnboundedReceiver<ProbeStarted>) -> Flow {
        self.deadline_passed = true;
        self.apply_updates();
        // Record probes sent just before the deadline so they count as in flight.
        while let Ok(started) = started.try_recv() {
            let _ = self.on_probe_started(Some(started));
        }
        if self.in_flight_drained() {
            Flow::Quit
        } else {
            Flow::Idle
        }
    }

    /// A probe was sent: advance the timeline.  `None` means the channel
    /// closed.
    pub fn on_probe_started(&mut self, started: Option<ProbeStarted>) -> Flow {
        let Some(started) = started else {
            return Flow::Quit;
        };
        if self.probes.slot_for(started.task_id).is_some() {
            self.stats.probes_sent += 1;
            self.submit(Update::Started(started));
        }
        Flow::Idle
    }

    /// `None` means the channel closed.
    pub fn on_probe_result(&mut self, result: Option<ProbeResult>) -> Flow {
        let Some(result) = result else {
            return Flow::Quit;
        };
        // Ignore results from unknown tasks.
        if self.probes.slot_for(result.task_id).is_none() {
            return Flow::Idle;
        }
        if result.outcome.is_ok() {
            self.stats.packets_received += 1;
        }
        self.stats.bytes_sent += result.bytes_sent;
        self.stats.bytes_received += result.bytes_received;
        // Alerts don't wait for the display.
        if self.is_slow(result.outcome) || (result.outcome.is_err() && self.args.alert) {
            if self.headless {
                eprint!("\x07");
            } else {
                print!("\x07");
            }
        }
        self.submit(Update::Result(result));
        if self.count_reached() || (self.deadline_passed && self.in_flight_drained()) {
            Flow::Quit
        } else {
            Flow::Idle
        }
    }

    /// Whether this is a reply at or over --warn-rtt.
    fn is_slow(&self, outcome: Result<f64, ()>) -> bool {
        matches!((outcome, self.args.warn_rtt), (Ok(rtt), Some(max)) if rtt >= max)
    }

    /// Record a probe sent at `at` (see `updates`).
    pub fn record_probe_started(&mut self, at: Instant, started: &ProbeStarted) {
        if let Some(slot) = self.probes.slot_for(started.task_id) {
            let state = &mut self.states[slot];
            state.probe_interval_ms = self.targets[slot].interval; // pauses, grading span
            let target = &self.targets[slot];
            let has_port = !matches!(target.mode, PingMode::Icmp | PingMode::Exec);
            state.port = has_port.then_some(target.port);
            let timeout = self.targets[slot].timeout;
            state.probe_timeout_ms = timeout.min(crate::constants::MAX_PROBE_TIMEOUT_SECS) * 1000.0;
            state.record_sent_at(at, started.seq);
        }
    }

    /// Record a result that came in at `at` (see `updates`).
    pub fn record_probe_result(&mut self, at: Instant, result: &ProbeResult) {
        let &ProbeResult {
            seq,
            outcome,
            dup,
            bytes_sent,
            bytes_received,
            ..
        } = result;
        let Some(slot) = self.probes.slot_for(result.task_id) else {
            return;
        };
        let slow = self.is_slow(outcome);
        let (state, target) = (&mut self.states[slot], &self.targets[slot]);
        state.warn_rtt = self.args.warn_rtt; // for the `slow` status grade
        let first_reply = state.last_up.is_none();
        state.record_result_at(at, seq, outcome, self.args.window, dup);
        state.bytes_sent += bytes_sent;
        state.bytes_received += bytes_received;
        let epoch_ms = crate::output::epoch_ms_at(at);
        if outcome.is_err() {
            state.last_drop_ms = Some(epoch_ms);
            if state.last_outage_at == Some(at) {
                state.last_outage_ms = Some(epoch_ms);
            }
        }
        if first_reply && state.last_up.is_some() {
            // The single view's history rows appear with the first reply:
            // show the scale ruler with them, as Up/Down does.
            state.ruler_requested_at = Some(crate::time::Instant::now());
        }
        if let Some(file) = &mut self.output_file {
            file.write_row(&crate::output::ProbeEvent {
                state,
                host: target.hostname.as_deref(),
                port: target.port,
                mode: &target.mode,
                seq,
                dup,
                outcome,
                epoch_ms,
            });
        }
        if slow {
            state.threshold_flash = 6;
        }
    }

    /// --count is per target: done once every target has that many results
    /// (drops included).  Targets whose initial DNS lookup failed never probe,
    /// so they count as done rather than holding the session open forever.
    fn count_reached(&self) -> bool {
        self.args.count.is_some_and(|n| {
            self.states
                .iter()
                .zip(self.waiting_results())
                .zip(self.dns.never_resolved())
                .all(|((s, waiting), &never_resolved)| {
                    never_resolved || s.total_sent + waiting >= n
                })
        })
    }

    fn in_flight_drained(&self) -> bool {
        self.states.iter().all(|s| s.pending_map.is_empty())
    }

    // ── DNS ──────────────────────────────────────────────────────────────────

    /// A startup lookup finished (multi-target only), for every slot sharing it.
    pub fn on_initial_resolve(&mut self, result: InitResolveResult) -> Flow {
        match result {
            InitResolveResult::Err { slots, msg } => {
                crate::logfile::write(&format!("dns: {}", msg));
                for slot in slots {
                    self.dns.set_first_lookup_pending(slot, false);
                    self.states[slot].resolving = false;
                    self.states[slot].resolve_error = Some(msg.clone());
                    self.dns.set_never_resolved(slot, true);
                }
                if self.count_reached() {
                    return Flow::Quit;
                }
            }
            InitResolveResult::Ok {
                slots,
                ip,
                hostname,
                label,
            } => {
                for slot in slots {
                    self.dns.set_first_lookup_pending(slot, false);
                    let (state, target) = (&mut self.states[slot], &mut self.targets[slot]);
                    state.resolving = false;
                    if !state.custom_label {
                        state.label = label.clone();
                    }
                    state.current_ip = Some(ip);
                    *target.ip.lock().unwrap() = ip;
                    target.hostname = hostname.clone();
                    self.probes.start_staggered(slot, target);
                }
            }
        }
        Flow::Idle
    }

    /// Look up every hostname that's due.
    pub fn on_resolve_check(&mut self) -> Flow {
        self.dns.refresh(false, &self.targets, &mut self.states);
        Flow::Idle
    }

    /// A repeat lookup finished, for every slot sharing it.
    pub fn on_resolved(&mut self, result: ResolveResult) -> Flow {
        self.stats.re_resolves += 1;
        for slot in result.indices {
            let state = &mut self.states[slot];
            state.resolving = false;
            if let Some(ip) = result.new_ip {
                // A first address is the target starting up, not a re-resolve.
                if state.current_ip.is_some() {
                    state.re_resolved_at = Some(crate::time::Instant::now());
                }
                if state.current_ip != Some(ip) {
                    // These came from the old address.
                    self.apply_updates();
                    self.change_ip(slot, ip, &result.new_label);
                }
            } else if let Some(host) = &self.targets[slot].hostname {
                // Restore the error so the UI shows it.
                state.resolve_error = Some(format!("cannot resolve '{}'", host));
                crate::logfile::write(&format!("dns: re-resolve failed for '{}'", host));
            }
        }
        Flow::Idle
    }

    fn change_ip(&mut self, slot: usize, new_ip: IpAddr, label: &str) {
        let (state, target) = (&mut self.states[slot], &self.targets[slot]);
        let old_ip = state.current_ip;
        state.prev_ip = old_ip;
        *target.ip.lock().unwrap() = new_ip;
        state.current_ip = Some(new_ip);
        if !state.custom_label {
            state.label = label.to_string();
        }
        state.last_scale = 0.0;
        state.trail = VecDeque::new();
        state.bar_ema = 0.0;
        state.resolve_notice = 8;
        if let Some(old_ip) = old_ip {
            state.ip_changes += 1;
            state.ip_changed_at = Some(crate::time::Instant::now());
            if let Some(host) = &target.hostname {
                crate::logfile::write(&format!(
                    "dns: '{}' changed from {} to {}",
                    host, old_ip, new_ip
                ));
            }
        } else {
            // First success after the initial lookup failed.  No probe task was
            // ever started for this slot, so start one now.
            self.dns.set_never_resolved(slot, false);
            self.probes.start_staggered(slot, target);
        }
    }

    // ── Ticks ────────────────────────────────────────────────────────────────

    /// Add a sample to each graph's history, independent of the probe rate.
    pub fn on_graph_tick(&mut self) -> Flow {
        self.submit(Update::GraphSample);
        Flow::Idle
    }

    /// The 1 Hz tick: countdowns, aging, sorting and the RTT bars.
    pub fn on_ui_tick(&mut self, now: Instant) -> Flow {
        self.tick_count += 1;
        self.data_clock_on_ui_tick(now);
        // Advance the logo's waiting phase (1 Hz is enough resolution).
        self.fullscreen_logo.tick();
        self.dismiss_expired_toast(now);
        if self.frozen {
            return Flow::Idle;
        }

        match &mut self.dialog {
            DialogMode::Warning { dismiss_at, .. } if now >= *dismiss_at => {
                self.dialog = DialogMode::None;
            }
            _ => {}
        }
        sync_and_tick_scale_anim(&mut self.states);
        // Age samples out of the stats window even when no results are
        // arriving (a target that's down only produces a drop per timeout).
        for s in &mut self.states {
            s.expire_window_and_regrade(now, self.args.window);
        }
        self.sorting.tick(
            &self.states,
            &self.targets,
            self.args.reverse_sort,
            self.args.is_window(),
            now,
        );
        self.update_bars();

        // The fast tick owns frame pacing while it's running; an extra draw
        // here would collide with its next frame.
        if self.fast_mode_active() {
            Flow::Idle
        } else {
            Flow::Redraw
        }
    }

    /// The ~200 ms tick, running only while `fast_mode_active`: animations,
    /// dialog countdowns, and the fast frame cadence.  New data only shows on
    /// the ones that coincide with the data clock (see `updates`).
    pub fn on_fast_tick(&mut self, now: Instant) -> Flow {
        self.data_clock_on_fast_tick(now);
        self.dismiss_expired_toast(now);
        match &mut self.dialog {
            DialogMode::Help { logo, .. } | DialogMode::About { logo, .. } => logo.tick(),
            _ => {}
        }
        self.fullscreen_logo.tick();
        if !self.frozen {
            // Expire the graph dissolve animation in every view, so the flag
            // can't stay armed (and pin the fast cadence) in screensaver modes.
            // The frame this tick requests is what starts a scale change that
            // was queued behind the animation that just ended.
            scale::expire_graph_anims(&mut self.states, now);
            self.sorting.step(now);
            self.step_screensaver();
        }
        Flow::Redraw
    }

    /// Advance the active screensaver, if any, with the same animation-locked
    /// scale the next frame is drawn with.
    fn step_screensaver(&mut self) {
        let shared_scale = self.current_scale(&self.states);
        if let Some(saver) = &mut self.saver {
            saver.step(&screensaver::StepCtx {
                states: &self.states,
                args: &self.args,
                term: term_size(),
                show_headers: self.show_headers,
                show_col_keys: self.show_col_keys,
                shared_scale,
                sort_mode: self.sorting.mode(),
            });
        }
    }

    /// Close a timed-out toast.  They time out even while frozen.
    fn dismiss_expired_toast(&mut self, now: Instant) {
        if self.dialog.toast_dismiss_at().is_some_and(|at| now >= at) {
            self.dialog = DialogMode::None;
        }
    }

    /// Update each RTT bar's smoothed position and its trail.
    fn update_bars(&mut self) {
        const EMA_ALPHA: f64 = 0.3;
        const TRAIL_LEN: usize = 12;
        let shared_scale = self.current_scale(&self.states);
        if shared_scale <= 0.0 {
            return;
        }
        for s in &mut self.states {
            if s.waiting || s.last_was_drop || s.last_rtt <= 0.0 {
                continue;
            }
            s.bar_ema = if s.bar_ema <= 0.0 {
                s.last_rtt
            } else {
                EMA_ALPHA * s.last_rtt + (1.0 - EMA_ALPHA) * s.bar_ema
            };
            let frac = (s.bar_ema / shared_scale).clamp(0.0, 1.0) as f32;
            s.trail.push_front(frac);
            s.trail.truncate(TRAIL_LEN);
        }
    }
}

fn sync_and_tick_scale_anim(states: &mut [TargetState]) {
    for s in states.iter_mut() {
        s.scale_anim = s.scale_anim.and_then(|n| n.checked_sub(1));
        if s.scale_anim.is_none() {
            s.bar_anim_start = None;
        }
        s.threshold_flash = s.threshold_flash.saturating_sub(1);
        s.drop_flash = s.drop_flash.saturating_sub(1);
        s.resolve_notice = s.resolve_notice.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::screensaver::Screensaver;
    use crate::cli::ViewMode;
    use crate::ui::LogoAnim;
    use tokio::sync::mpsc;

    const HOUR: Duration = Duration::from_secs(3600);

    /// An app whose slots are probed by the task with the same id.  The tasks
    /// never get to send anything.  Needs a tokio runtime.
    fn probing_app(flags: &[&str], n: usize) -> App {
        let mut app = App::for_test(flags, n);
        for slot in 0..n {
            app.probes.start(slot, &app.targets[slot], HOUR);
        }
        app
    }

    fn started(task_id: usize, seq: usize) -> ProbeStarted {
        ProbeStarted { task_id, seq }
    }

    fn result(task_id: usize, seq: usize, outcome: Result<f64, ()>) -> ProbeResult {
        ProbeResult {
            task_id,
            seq,
            outcome,
            dup: false,
            bytes_sent: 10,
            bytes_received: 20,
        }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn probed_ip(app: &App, slot: usize) -> IpAddr {
        *app.targets[slot].ip.lock().unwrap()
    }

    fn toast(dismiss_at: Instant) -> DialogMode {
        DialogMode::FreezeNotice {
            dismiss_at,
            now_frozen: true,
        }
    }

    fn warning(dismiss_at: Instant) -> DialogMode {
        DialogMode::Warning {
            dismiss_at,
            message: String::new(),
        }
    }

    fn is_open(app: &App) -> bool {
        !matches!(app.dialog, DialogMode::None)
    }

    // ── Signals and probes ───────────────────────────────────────────────────

    #[test]
    fn only_sigint_keeps_the_view_on_screen() {
        for (sig, keep) in [
            (Signal::Int, true),
            (Signal::Term, false),
            (Signal::Hup, false),
        ] {
            let mut app = App::for_test(&[], 1);
            assert_eq!(app.on_signal(sig), Flow::Quit);
            assert_eq!((app.keep_display, app.exit_signal), (keep, Some(sig)));
        }
    }

    #[test]
    fn closed_probe_channels_quit() {
        let mut app = App::for_test(&[], 1);
        assert_eq!(app.on_probe_started(None), Flow::Quit);
        assert_eq!(app.on_probe_result(None), Flow::Quit);
    }

    #[tokio::test]
    async fn results_go_to_their_tasks_slot_and_are_counted() {
        let mut app = probing_app(&[], 2);
        let sent = |app: &App| [app.states[0].total_sent, app.states[1].total_sent];
        let before = sent(&app);

        assert_eq!(app.on_probe_started(Some(started(1, 9))), Flow::Idle);
        app.apply_updates();
        assert_eq!(app.states[1].pending_map.len(), 1);
        assert_eq!(app.on_probe_result(Some(result(1, 9, Ok(5.0)))), Flow::Idle);
        app.apply_updates();
        assert!(app.states[1].pending_map.is_empty());
        assert_eq!(app.states[1].last_rtt, 5.0);
        assert_eq!(
            app.on_probe_result(Some(result(1, 10, Err(())))),
            Flow::Idle
        );
        app.apply_updates();
        assert_eq!(app.states[1].drops, 1);

        assert_eq!(sent(&app), [before[0], before[1] + 2]);
        let s = &app.stats;
        assert_eq!((s.probes_sent, s.packets_received), (1, 1));
        assert_eq!((s.bytes_sent, s.bytes_received), (20, 40));
        let bytes = |i: usize| (app.states[i].bytes_sent, app.states[i].bytes_received);
        assert_eq!([bytes(0), bytes(1)], [(0, 0), (20, 40)]);
    }

    #[tokio::test]
    async fn loss_events_and_outages_are_counted_over_the_whole_run() {
        let mut app = probing_app(&["--window", "10"], 1);
        let mut at = Instant::now();
        // One lost, then three in a row (an outage), well apart.
        for (i, lost) in [true, false, true, true, true, false].iter().enumerate() {
            at += Duration::from_secs(60);
            let outcome = if *lost { Err(()) } else { Ok(5.0) };
            app.record_probe_started(at, &started(0, 10 + i));
            app.record_probe_result(at, &result(0, 10 + i, outcome));
            let s = &app.states[0];
            assert_eq!(s.last_outage_ms.is_some(), i >= 4, "{i}");
        }
        let s = &app.states[0];
        assert_eq!((s.drop_events, s.outages, s.cur_drop_streak), (2, 1, 0));
        assert!(s.last_drop_ms.is_some());
    }

    #[tokio::test]
    async fn the_first_reply_shows_the_scale_ruler_and_later_ones_dont() {
        let mut app = probing_app(&[], 1);
        // for_test's targets have already replied: start this one fresh.
        app.states[0] = TargetState::new("t".to_string());
        let mut probe = |seq, outcome| {
            let _ = app.on_probe_started(Some(started(0, seq)));
            let _ = app.on_probe_result(Some(result(0, seq, outcome)));
            app.states[0].ruler_requested_at
        };
        // A drop first: no reply yet, so no ruler.
        assert_eq!(probe(0, Err(())), None);
        let first = probe(1, Ok(5.0));
        assert!(first.is_some(), "the first reply asks for the ruler");
        assert_eq!(probe(2, Ok(6.0)), first, "only the first");
    }

    #[tokio::test]
    async fn messages_from_unknown_tasks_are_ignored() {
        let mut app = probing_app(&["--count", "1"], 1);
        assert_eq!(app.on_probe_started(Some(started(7, 0))), Flow::Idle);
        // Not even a reason to check whether --count has been reached.
        assert_eq!(app.on_probe_result(Some(result(7, 0, Ok(1.0)))), Flow::Idle);
        let s = &app.stats;
        assert_eq!((s.probes_sent, s.packets_received, s.bytes_sent), (0, 0, 0));
    }

    #[tokio::test]
    async fn slow_replies_flash_from_the_threshold_up() {
        for (outcome, flash) in [(Ok(99.0), 0), (Ok(100.0), 6)] {
            let mut app = probing_app(&["--warn-rtt", "100"], 1);
            let _ = app.on_probe_result(Some(result(0, 9, outcome)));
            assert_eq!(app.states[0].threshold_flash, flash, "{outcome:?}");
            assert_eq!(app.states[0].warn_rtt, Some(100.0));
        }
    }

    // ── When to quit ─────────────────────────────────────────────────────────

    #[tokio::test]
    async fn count_needs_every_target_and_includes_drops() {
        // Each target starts with 5 results.
        let mut app = probing_app(&["--count", "6"], 2);
        assert_eq!(app.on_probe_result(Some(result(0, 9, Ok(1.0)))), Flow::Idle);
        assert_eq!(
            app.on_probe_result(Some(result(0, 10, Ok(1.0)))),
            Flow::Idle
        );
        assert_eq!(app.on_probe_result(Some(result(1, 9, Err(())))), Flow::Quit);
    }

    #[tokio::test]
    async fn count_does_not_wait_for_targets_that_never_resolved() {
        let failed = || InitResolveResult::Err {
            slots: vec![1],
            msg: "no such host".to_string(),
        };
        for (count, flow) in [("5", Flow::Quit), ("6", Flow::Idle)] {
            let mut app = probing_app(&["--count", count], 2);
            app.states[1] = TargetState::new("unresolved".to_string());
            app.states[1].resolving = true;
            assert_eq!(app.on_initial_resolve(failed()), flow, "--count {count}");
        }
        let mut app = probing_app(&[], 2);
        assert_eq!(app.on_initial_resolve(failed()), Flow::Idle, "no --count");
    }

    #[tokio::test]
    async fn deadline_waits_for_probes_in_flight() {
        let mut app = probing_app(&[], 2);
        let (_tx, mut rx) = mpsc::unbounded_channel();
        for task in 0..2 {
            let _ = app.on_probe_started(Some(started(task, 9)));
        }
        assert_eq!(app.on_deadline(&mut rx), Flow::Idle);
        assert!(app.deadline_passed);
        assert_eq!(app.on_probe_result(Some(result(0, 9, Ok(1.0)))), Flow::Idle);
        assert_eq!(app.on_probe_result(Some(result(1, 9, Err(())))), Flow::Quit);
    }

    #[tokio::test]
    async fn deadline_counts_probes_whose_start_is_still_queued() {
        let mut app = probing_app(&[], 1);
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(started(0, 9)).unwrap();
        assert_eq!(app.on_deadline(&mut rx), Flow::Idle);
        assert_eq!(app.stats.probes_sent, 1);
        assert_eq!(app.on_probe_result(Some(result(0, 9, Ok(1.0)))), Flow::Quit);
    }

    #[tokio::test]
    async fn deadline_quits_at_once_if_nothing_is_in_flight() {
        let mut app = probing_app(&[], 1);
        let (_tx, mut rx) = mpsc::unbounded_channel();
        assert_eq!(app.on_deadline(&mut rx), Flow::Quit);
    }

    #[tokio::test]
    async fn drained_probes_only_quit_after_the_deadline() {
        let mut app = probing_app(&[], 1);
        let _ = app.on_probe_started(Some(started(0, 9)));
        assert_eq!(app.on_probe_result(Some(result(0, 9, Ok(1.0)))), Flow::Idle);
    }

    // ── DNS ──────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn initial_resolve_starts_one_probe_per_slot() {
        let mut app = App::for_test(&[], 3);
        for s in &mut app.states {
            (s.resolving, s.current_ip) = (true, None);
        }
        (app.states[2].label, app.states[2].custom_label) = ("mine".to_string(), true);
        let resolved = InitResolveResult::Ok {
            slots: vec![0, 2],
            ip: ip("192.0.2.9"),
            hostname: Some("h".to_string()),
            label: "h (192.0.2.9)".to_string(),
        };
        assert_eq!(app.on_initial_resolve(resolved), Flow::Idle);

        for slot in [0, 2] {
            assert!(!app.states[slot].resolving);
            assert_eq!(app.states[slot].current_ip, Some(ip("192.0.2.9")));
            assert_eq!(probed_ip(&app, slot), ip("192.0.2.9"));
            assert_eq!(app.targets[slot].hostname.as_deref(), Some("h"));
        }
        assert_eq!(app.states[0].label, "h (192.0.2.9)");
        assert_eq!(app.states[2].label, "mine");
        assert!(app.states[1].resolving, "not part of this lookup");
        let tasks: Vec<_> = (0..3).map(|id| app.probes.slot_for(id)).collect();
        assert_eq!(tasks, [Some(0), Some(2), None]);
    }

    fn lookup(new_ip: Option<&str>) -> ResolveResult {
        ResolveResult {
            indices: vec![0],
            new_ip: new_ip.map(ip),
            new_label: "new label".to_string(),
        }
    }

    #[tokio::test]
    async fn recovering_from_a_failed_first_lookup_starts_exactly_one_probe() {
        let mut app = App::for_test(&[], 1);
        (app.states[0].resolving, app.states[0].current_ip) = (true, None);
        let failed = InitResolveResult::Err {
            slots: vec![0],
            msg: "no such host".to_string(),
        };
        let _ = app.on_initial_resolve(failed);
        assert!(!app.states[0].resolving);
        assert_eq!(app.states[0].resolve_error.as_deref(), Some("no such host"));
        assert_eq!(app.dns.never_resolved(), [true]);

        let _ = app.on_resolved(lookup(None));
        assert_eq!(app.dns.never_resolved(), [true]);
        assert_eq!(app.probes.slot_for(0), None, "still nothing to probe");

        for _ in 0..2 {
            assert_eq!(app.on_resolved(lookup(Some("192.0.2.9"))), Flow::Idle);
        }
        assert_eq!(app.dns.never_resolved(), [false]);
        assert_eq!(
            app.states[0].ip_changes, 0,
            "a first address isn't a change"
        );
        let tasks = [app.probes.slot_for(0), app.probes.slot_for(1)];
        assert_eq!(tasks, [Some(0), None]);
        assert_eq!(app.stats.re_resolves, 3);
    }

    #[tokio::test]
    async fn targets_that_recover_together_are_still_staggered() {
        let mut app = App::for_test(&[], 2);
        let (probes, _results, mut started) = crate::app::probes::tests::manager(2);
        app.probes = probes;
        for s in &mut app.states {
            (s.resolving, s.current_ip) = (true, None);
        }
        let before = std::time::Instant::now();
        let _ = app.on_resolved(ResolveResult {
            indices: vec![0, 1],
            new_ip: Some(ip("127.0.0.1")),
            new_label: "h".to_string(),
        });

        // Slot 1 waits 100 ms; slot 0 doesn't, and is probed again after 1 s.
        while started.recv().await.unwrap().task_id != 1 {}
        assert!(before.elapsed() >= Duration::from_millis(100));
    }

    #[tokio::test]
    async fn a_changed_address_is_probed_by_the_existing_task() {
        let mut app = probing_app(&[], 1);
        app.states[0].resolving = true;
        app.states[0].bar_ema = 5.0;
        app.states[0].trail.push_front(0.5);
        let _ = app.on_resolved(lookup(Some("192.0.2.9")));

        let s = &app.states[0];
        assert!(!s.resolving && s.trail.is_empty());
        assert_eq!(
            (s.prev_ip, s.current_ip),
            (Some(ip("192.0.2.1")), Some(ip("192.0.2.9")))
        );
        assert_eq!((s.ip_changes, s.bar_ema, s.resolve_notice), (1, 0.0, 8));
        assert!(s.ip_changed_at.is_some());
        assert_eq!(s.label, "new label");
        assert_eq!(probed_ip(&app, 0), ip("192.0.2.9"));
        assert_eq!(app.probes.slot_for(1), None, "no second task");
    }

    #[tokio::test]
    async fn an_unchanged_address_only_ends_the_lookup() {
        let mut app = probing_app(&[], 1);
        app.states[0].resolving = true;
        app.states[0].bar_ema = 5.0;
        let _ = app.on_resolved(lookup(Some("192.0.2.1")));
        let s = &app.states[0];
        assert!(!s.resolving);
        assert_eq!((s.ip_changes, s.bar_ema, &*s.label), (0, 5.0, "t"));
        assert!(s.re_resolved_at.is_some() && s.ip_changed_at.is_none());
    }

    #[tokio::test]
    async fn a_failed_repeat_lookup_keeps_the_address_and_shows_an_error() {
        let mut app = probing_app(&[], 1);
        app.targets[0].hostname = Some("h".to_string());
        app.states[0].resolving = true;
        let _ = app.on_resolved(lookup(None));
        let s = &app.states[0];
        assert!(!s.resolving);
        assert_eq!(s.current_ip, Some(ip("192.0.2.1")));
        assert_eq!(s.resolve_error.as_deref(), Some("cannot resolve 'h'"));
        assert!(s.re_resolved_at.is_none());
    }

    // ── Ticks ────────────────────────────────────────────────────────────────

    #[test]
    fn ui_tick_leaves_drawing_to_the_fast_tick_while_it_runs() {
        let mut app = App::for_test(&[], 2);
        assert_eq!(app.on_ui_tick(Instant::now()), Flow::Redraw);
        app.dialog = DialogMode::Explain { scroll: 0 };
        assert_eq!(app.on_ui_tick(Instant::now()), Flow::Idle);
        assert_eq!(app.on_fast_tick(Instant::now()), Flow::Redraw);
        assert_eq!(app.tick_count, 2, "only UI ticks count");
    }

    #[test]
    fn toasts_expire_on_either_tick_even_while_frozen() {
        let now = Instant::now();
        let ticks: [fn(&mut App, Instant) -> Flow; 2] = [App::on_ui_tick, App::on_fast_tick];
        for tick in ticks {
            for frozen in [false, true] {
                let mut app = App::for_test(&[], 1);
                app.frozen = frozen;
                app.dialog = toast(now + HOUR);
                let _ = tick(&mut app, now);
                assert!(is_open(&app));
                let _ = tick(&mut app, now + HOUR);
                assert!(!is_open(&app), "frozen={frozen}");
            }
        }
    }

    #[test]
    fn warnings_expire_only_on_unfrozen_ui_ticks() {
        let now = Instant::now();
        let mut app = App::for_test(&[], 1);
        app.dialog = warning(now);
        let _ = app.on_fast_tick(now);
        assert!(is_open(&app));
        app.frozen = true;
        assert_eq!(app.on_ui_tick(now), Flow::Idle);
        assert!(is_open(&app));
        app.frozen = false;
        assert_eq!(app.on_ui_tick(now), Flow::Redraw);
        assert!(!is_open(&app));
    }

    #[test]
    fn the_menu_never_closes_by_itself() {
        let now = Instant::now();
        let mut app = App::for_test(&[], 1);
        app.dialog = DialogMode::Help {
            logo: LogoAnim::new(),
            cursor: crate::ui::HelpItem::ViewMenu,
        };
        let _ = app.on_ui_tick(now + HOUR);
        let _ = app.on_fast_tick(now + HOUR);
        assert!(is_open(&app));
    }

    #[test]
    fn freezing_stops_the_ui_tick_but_not_its_count() {
        let mut app = App::for_test(&[], 1);
        app.states[0].drop_flash = 3;
        app.frozen = true;
        assert_eq!(app.on_ui_tick(Instant::now()), Flow::Idle);
        assert_eq!((app.states[0].drop_flash, app.tick_count), (3, 1));
        assert!(app.states[0].trail.is_empty());

        app.frozen = false;
        let _ = app.on_ui_tick(Instant::now());
        assert_eq!((app.states[0].drop_flash, app.tick_count), (2, 2));
        assert_eq!(app.states[0].trail.len(), 1);
    }

    #[test]
    fn ui_tick_ages_samples_out_of_the_window() {
        let mut app = App::for_test(&["--window", "60s"], 1);
        assert!(!app.states[0].window.is_empty());
        let _ = app.on_ui_tick(Instant::now() + HOUR);
        assert!(app.states[0].window.is_empty());
    }

    #[test]
    fn ui_tick_runs_due_sorts() {
        use crate::cli::SortMode;
        let mut app = App::for_test(&[], 2);
        for seq in 5..20 {
            app.states[0].record_sent(seq);
            app.states[0].record_result(seq, Ok(500.0), app.args.window, false);
        }
        let now = Instant::now();
        app.sorting.set_mode(SortMode::Avg, now);
        let _ = app.on_ui_tick(now);
        app.frozen = true;
        let _ = app.on_fast_tick(now);
        assert_eq!(app.sorting.order(), [0, 1], "rows hold still while frozen");
        app.frozen = false;
        let _ = app.on_fast_tick(now);
        assert_eq!(app.sorting.order(), [1, 0]);
    }

    #[test]
    fn bars_smooth_towards_the_latest_reply_and_keep_a_short_trail() {
        let mut app = App::for_test(&[], 4);
        app.scale.jump_to(100.0); // so that no bar is at its limit
        app.states[1].waiting = true;
        app.states[2].last_was_drop = true;
        app.states[3].last_rtt = 0.0;
        app.update_bars();
        assert_eq!(app.states[0].bar_ema, 10.0, "starts at the reply");
        app.states[0].last_rtt = 20.0;
        app.update_bars();
        assert!((app.states[0].bar_ema - 13.0).abs() < 1e-9);
        for _ in 0..20 {
            app.update_bars();
        }
        assert_eq!(app.states[0].trail.len(), 12);
        assert!(
            app.states[0].trail[0] > app.states[0].trail[11],
            "newest first"
        );
        assert!(app.states[1..].iter().all(|s| s.trail.is_empty()));
    }

    #[test]
    fn graph_tick_skips_targets_still_waiting() {
        let mut app = App::for_test(&[], 2);
        app.states[1].waiting = true;
        let before: Vec<_> = app.states.iter().map(|s| s.graph_history.len()).collect();
        assert_eq!(app.on_graph_tick(), Flow::Idle);
        app.apply_updates();
        assert_eq!(app.states[0].graph_history.len(), before[0] + 1);
        assert_eq!(app.states[1].graph_history.len(), before[1]);
    }

    #[test]
    fn fast_tick_expires_graph_animations_unless_frozen() {
        let now = Instant::now();
        let mut app = App::for_test(&[], 1);
        app.states[0].graph_anim_start = Some(now);
        app.frozen = true;
        let _ = app.on_fast_tick(now + HOUR);
        assert!(app.states[0].graph_anim_start.is_some());
        app.frozen = false;
        let _ = app.on_fast_tick(now + HOUR);
        assert!(app.states[0].graph_anim_start.is_none());
    }

    #[test]
    fn screensavers_step_only_while_unfrozen() {
        let now = Instant::now();
        let mut app = App::for_test(&[], 2);
        app.saver = Screensaver::new(ViewMode::Radar, &app.states, &app.args, (80, 24));
        let angle = |app: &App| match &app.saver {
            Some(Screensaver::Radar(r)) => r.angle,
            _ => unreachable!(),
        };
        let before = angle(&app);
        // The sweep moves with real time.
        std::thread::sleep(Duration::from_millis(5));
        app.frozen = true;
        let _ = app.on_fast_tick(now);
        assert_eq!(angle(&app), before);
        app.frozen = false;
        let _ = app.on_fast_tick(now);
        assert_ne!(angle(&app), before);
    }

    // ── Timers ───────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn delayed_intervals_skip_the_immediate_tick() {
        let start = time::Instant::now();
        let mut interval = delayed_interval(1).await;
        assert!(start.elapsed() < Duration::from_millis(500));
        interval.tick().await;
        assert!(start.elapsed() >= Duration::from_secs(1));
    }
}
