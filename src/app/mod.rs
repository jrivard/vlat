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

use std::{
    convert::Infallible,
    io::{self, IsTerminal},
    process,
    time::{Duration, Instant},
};

use crate::{
    cli::{Args, PingMode, ViewMode},
    constants::WARNING_DISMISS_SECS,
    output::OutputFile,
    session::{RuntimeSettings, SessionCtx},
    signals::Signal,
    state::TargetState,
    ui::{ColWidthsStabilizer, DialogMode, LogoAnim},
};

mod defaults;
mod error;
mod events;
mod exec_check;
mod full_stats;
mod input;
mod probes;
mod render;
mod scale;
mod screensaver;
mod shutdown;
mod sorting;
mod startup;
mod summary;
mod summary_json;
mod targets;
pub(crate) mod tui;
mod updates;
mod views;

pub use error::RunError;

pub use full_stats::print_full_stats;
pub use summary::{fmt_thousands, print_saved_summary, saved_target_state};
pub use summary_json::print_saved_json;

use events::{EventSources, Flow, Timers};
use probes::{DnsRefresher, ProbeManager};
use scale::ScaleController;
use screensaver::Screensaver;
use sorting::SortController;
use startup::{Slots, Startup};
use targets::TargetConfig;
use tui::{fit_history_rows, inline_height, single_height, term_size, Tui};
use updates::UpdateQueue;

fn mode_label_str(mode: &PingMode, port: u16, args: &Args) -> String {
    mode_label_str_vis(mode, port, args, args.column_vis.port)
}

/// Like `mode_label_str` but with an explicit port-column visibility, so the
/// automatic rule can be evaluated regardless of the current override.
fn mode_label_str_vis(mode: &PingMode, port: u16, args: &Args, port_vis: Option<bool>) -> String {
    // Port suffix: auto (None) = only when the port differs from the mode default;
    // forced on/off via --columns port / the 'c' dialog. icmp and exec have no port.
    let with_port = |name: &str, is_default: bool| -> String {
        match port_vis {
            Some(false) => name.to_string(),
            Some(true) => format!("{}:{}", name, port),
            None => {
                if is_default {
                    name.to_string()
                } else {
                    format!("{}:{}", name, port)
                }
            }
        }
    };
    match mode {
        PingMode::Icmp => "icmp".to_string(),
        PingMode::Udp => with_port("udp", port == args.udp_port),
        PingMode::Tcp => with_port("tcp", port == args.tcp_port),
        PingMode::Http => with_port("http", port == 80),
        PingMode::Https => with_port("https", port == 443),
        PingMode::Dns => with_port("dns", true),
        PingMode::Tls => with_port("tls", port == 443),
        PingMode::Ntp => with_port("ntp", port == crate::constants::DEFAULT_NTP_PORT),
        PingMode::Ssh => with_port("ssh", port == crate::constants::DEFAULT_SSH_PORT),
        PingMode::Smtp => with_port("smtp", port == crate::constants::DEFAULT_SMTP_PORT),
        PingMode::Smtps => with_port("smtps", port == crate::constants::DEFAULT_SMTPS_PORT),
        PingMode::Exec => "exec".to_string(),
        PingMode::Quic => with_port("quic", port == crate::constants::DEFAULT_QUIC_PORT),
    }
}

/// Effective on/off state of the 5 identity columns (mode, name, port, addr, resolve)
/// shown in the 'c' dialog: forced overrides applied on top of the automatic rules.
fn identity_column_states(
    args: &Args,
    states: &[crate::state::TargetState],
    mode_labels: &[String],
    targets: &[TargetConfig],
) -> [bool; 5] {
    let vis = &args.column_vis;
    let mode = crate::ui::mode_badge_visible(vis, mode_labels);
    let auto_name = states
        .iter()
        .any(|s| s.custom_label || s.host.parse::<std::net::IpAddr>().is_err());
    // Ports are part of the mode badge.
    let auto_port = mode
        && targets
            .iter()
            .any(|t| mode_label_str_vis(&t.mode, t.port, args, None).contains(':'));
    [
        mode,
        vis.name.unwrap_or(auto_name),
        vis.port.unwrap_or(auto_port),
        vis.addr.unwrap_or(true),
        vis.show_resolve(),
    ]
}

/// Everything the main loop works on, apart from its `EventSources`.
struct App {
    args: Args,
    session_ctx: SessionCtx,
    stats: RunStats,

    // Targets: one entry per slot, index-aligned.
    target_count: usize,
    targets: Vec<TargetConfig>,
    mode_labels: Vec<String>,
    states: Vec<TargetState>,
    /// How many samples each target's graph history keeps: enough to back the
    /// full --span display.  --window governs rolling stats, --span the graph;
    /// memory is bounded by whichever is larger (--span is capped at 24h by
    /// the parser).
    graph_max_entries: usize,

    probes: ProbeManager,
    /// Probe data on its way to `states`.
    updates: UpdateQueue,
    dns: DnsRefresher,
    output_file: Option<OutputFile>,

    // What's on screen.
    tui: Tui,
    fullscreen_view: ViewMode,
    /// Whether any view other than single has been active this run, including
    /// at startup.  If not, exiting replaces the view with its summary, since
    /// the view's own last line already says everything worth keeping.
    used_other_view: bool,
    /// The graph view is showing just this target.
    fullscreen_target: Option<usize>,
    /// The graph view is showing every target.
    fullscreen_all: bool,
    /// The active screensaver view (worm, radar, ...), if any.
    saver: Option<Screensaver>,
    show_headers: bool,
    show_col_keys: bool,
    /// Until when the single view shows its Up/Down history hint.
    history_hint_until: Option<std::time::Instant>,
    dialog: DialogMode,
    /// The main menu row last selected, where the menu opens next.
    menu_cursor: crate::ui::HelpItem,
    /// Something opened from the main menu is showing: the menu's logo, to
    /// pick up where it was when the menu comes back once that closes.
    menu_return: Option<crate::ui::LogoAnim>,
    sorting: SortController,
    /// The shared chart scale and its one-at-a-time animation schedule.
    scale: ScaleController,
    col_widths_stabilizer: ColWidthsStabilizer,
    fullscreen_logo: LogoAnim,
    tick_count: u64,

    // While frozen, the display uses these copies from when it was frozen.
    frozen: bool,
    states_snapshot: Vec<TargetState>,
    saver_snapshot: Option<Screensaver>,

    /// Nothing is shown and no keys are read: stdout is only for the
    /// --summary-json snapshot, and isn't a terminal.
    headless: bool,

    // How the run ends.
    /// The --duration deadline has passed.
    deadline_passed: bool,
    /// Leave the view on screen, with the summary below it.
    keep_display: bool,
    exit_signal: Option<Signal>,
    /// Drawing to or reading from the terminal failed.
    terminal_error: Option<io::Error>,
}

/// Totals for the debug log.
#[derive(Default)]
struct RunStats {
    probes_sent: u64,
    packets_received: u64,
    bytes_sent: u64,
    bytes_received: u64,
    re_resolves: u64,
    ui_updates: u64,
}

impl RunStats {
    fn log(&self, title: &str) {
        crate::logfile::write(&format!(
            "{}: probes_sent={} packets_received={} bytes_sent={} bytes_received={} re_resolves={} ui_updates={}",
            title,
            self.probes_sent,
            self.packets_received,
            self.bytes_sent,
            self.bytes_received,
            self.re_resolves,
            self.ui_updates,
        ));
    }
}

impl App {
    /// Open the terminal in the starting view, then start the first probes.
    /// Exits the process if the terminal is too small for it.
    fn start(
        mut args: Args,
        session_ctx: SessionCtx,
        mut startup: Startup,
    ) -> Result<Self, RunError> {
        let first_probes = std::mem::take(&mut startup.first_probes);
        let states = &startup.slots.states;
        let target_count = startup.target_count;
        if args.summary_json_to_stdout() && !io::stdout().is_terminal() {
            let mut app = Self::new(args, session_ctx, startup, None, Tui::detached());
            app.headless = true;
            app.probes.start_first(first_probes, &app.targets);
            return Ok(app);
        }
        startup::check_terminal_size(&args, states, &startup.slots.mode_labels)?;

        let saver = Screensaver::view_from_args(&args)
            .and_then(|v| Screensaver::new(v, states, &args, term_size()));
        if args.view == ViewMode::List {
            args.list = true;
        }
        if args.view == ViewMode::Single {
            if target_count == 1 {
                args.single = true;
            } else {
                args.single = false;
                args.list = true;
            }
        }

        args.history_rows = fit_history_rows(args.history_rows, term_size().1);

        // The inline viewport starts at content height and grows when a dialog
        // first needs the room, so there are no blank lines in normal operation.
        let content_rows = target_count as u16 * 4;
        let start_h = if args.single {
            single_height(args.history_rows)
        } else if args.list {
            inline_height(target_count, args.keys)
        } else {
            content_rows
        };
        let start_fullscreen = args.fullscreen || saver.is_some();
        let tui = Tui::start(start_fullscreen, start_h, content_rows)?;

        let mut app = Self::new(args, session_ctx, startup, saver, tui);
        // If we're showing a startup dialog, ensure the viewport is tall enough now.
        if !matches!(app.dialog, DialogMode::None) {
            app.tui.ensure_dialog_space(3)?;
        }
        // Last, so that nothing above can fail with a probe already running.
        app.probes.start_first(first_probes, &app.targets);
        Ok(app)
    }

    fn new(
        args: Args,
        session_ctx: SessionCtx,
        startup: Startup,
        saver: Option<Screensaver>,
        tui: Tui,
    ) -> Self {
        let Startup {
            target_count,
            slots:
                Slots {
                    targets,
                    mode_labels,
                    states,
                },
            probes,
            first_probes: _, // Started by `start`.
            dns,
            output_file,
            warn_elevated_exec,
        } = startup;
        let fullscreen_view = args.view.at_startup(target_count);
        let dialog = if warn_elevated_exec {
            DialogMode::Warning {
                dismiss_at: Instant::now() + Duration::from_secs(WARNING_DISMISS_SECS),
                message: "WARNING: exec probes running as root \u{2014} shell commands inherit elevated privileges".to_string(),
            }
        } else {
            DialogMode::None
        };
        Self {
            session_ctx,
            stats: RunStats::default(),
            target_count,
            targets,
            mode_labels,
            graph_max_entries: args.graph_history_cap(),
            probes,
            updates: UpdateQueue::new(Instant::now()),
            dns,
            output_file,
            tui,
            fullscreen_view,
            used_other_view: fullscreen_view != ViewMode::Single,
            fullscreen_target: None,
            fullscreen_all: args.fullscreen && target_count > 1,
            show_headers: true,
            menu_cursor: crate::ui::HelpItem::ViewMenu,
            menu_return: None,
            show_col_keys: args.keys,
            history_hint_until: (fullscreen_view == ViewMode::Single).then(|| {
                std::time::Instant::now()
                    + std::time::Duration::from_secs(crate::constants::HISTORY_HINT_SECS)
            }),
            dialog,
            sorting: SortController::new(
                args.sort,
                states.len(),
                args.interval,
                args.window,
                Instant::now(),
            ),
            scale: ScaleController::new(),
            col_widths_stabilizer: ColWidthsStabilizer::new(),
            fullscreen_logo: LogoAnim::new_cycling(3, 10 * 60, 30 * 60),
            tick_count: 0,
            frozen: false,
            states_snapshot: states.clone(),
            saver_snapshot: saver.clone(),
            headless: false,
            deadline_passed: false,
            keep_display: false,
            exit_signal: None,
            terminal_error: None,
            states,
            saver,
            args,
        }
    }

    /// Save the session: settings (including runtime view/sort/keys toggles)
    /// plus per-target summary stats.  Called every SESSION_SAVE_SECS and at
    /// exit.  Returns whether it was saved.
    fn save_session(&self) -> bool {
        self.session_ctx.save(
            &self.args,
            &self.runtime_settings(),
            &self.states,
            &self.mode_labels,
        )
    }

    /// The settings that aren't kept in `args`.
    fn runtime_settings(&self) -> RuntimeSettings {
        RuntimeSettings {
            view: self.fullscreen_view,
            sort: *self.sorting.mode(),
            keys: self.show_col_keys,
        }
    }

    /// The --summary-json snapshot of the run so far.
    fn summary_json(&self, running: bool) -> io::Result<String> {
        let run = self.session_ctx.snapshot(
            &self.args,
            &self.runtime_settings(),
            &self.states,
            &self.mode_labels,
        );
        let name = self.session_ctx.name.clone();
        summary_json::to_json(&run, name.or_else(|| run.targets_name()), running)
    }

    /// Write the --summary-json "current state" snapshot, if enabled,
    /// overwriting the last one.  Called at startup, on a timer, and at exit.
    /// On stdout it's only printed at exit (see `print_summary_json`).
    fn save_summary_json(&self, running: bool) {
        let Some(path) = &self.args.summary_json else {
            return;
        };
        if self.args.summary_json_to_stdout() {
            return;
        }
        let json = self.summary_json(running);
        if let Err(e) = json.and_then(|json| summary_json::write_file(path, &json)) {
            crate::logfile::write(&format!("summary-json: write to {} failed: {}", path, e));
        }
    }
}

/// Run until it's time to quit, then exit the process with vlat's exit code.
/// Returns only if the run can't start, or stops with an error.
pub async fn run(mut args: Args, session_ctx: SessionCtx) -> Result<Infallible, RunError> {
    let (startup, probe_events) = startup::prepare(&mut args).await?;
    let resolve_check = Timers::start_resolve_check().await;
    let mut app = App::start(args, session_ctx, startup)?;

    let timers = Timers::start(&app.args, resolve_check).await;
    app.save_summary_json(true);

    let mut events = EventSources::new(probe_events, timers, app.probes.stop_at(), !app.headless);
    if let Err(e) = main_loop(&mut app, &mut events).await {
        app.on_terminal_error(e, &mut events.signals).await;
    }

    // Exit without dropping anything, such as tasks still waiting on a probe.
    process::exit(app.shutdown()?)
}

/// Run until it's time to quit.  Fails if drawing to or reading from the
/// terminal fails.
async fn main_loop(app: &mut App, events: &mut EventSources) -> io::Result<()> {
    // Handlers never draw.  They change state and return a `Flow`, and the
    // loop then draws at most one frame, always through App::render.
    loop {
        let flow = tokio::select! {
            Some(sig) = events.signals.recv() => app.on_signal(sig),

            _ = &mut events.deadline, if app.probes.stop_at().is_some() && !app.deadline_passed => {
                app.on_deadline(&mut events.probes.started)
            }

            event = events.keys.recv(), if !app.headless => app.on_terminal_event(event)?,

            started = events.probes.started.recv() => app.on_probe_started(started),
            result = events.probes.results.recv() => app.on_probe_result(result),

            result = events.probes.init_resolved.recv(), if events.probes.init_resolves > 0 => {
                events.probes.init_resolves -= 1;
                result.map_or(Flow::Idle, |r| app.on_initial_resolve(r))
            }
            _ = events.timers.resolve_check.tick() => app.on_resolve_check(),
            result = events.probes.resolved.recv() => {
                result.map_or(Flow::Idle, |r| app.on_resolved(r))
            }

            _ = events.timers.graph.tick(), if !app.frozen => app.on_graph_tick(),
            _ = events.timers.ui.tick() => app.on_ui_tick(Instant::now()),
            _ = events.timers.fast.tick(), if app.fast_mode_active() => {
                app.on_fast_tick(Instant::now())
            }
            _ = events.timers.resize.tick(), if app.tui.resize_pending() => {
                if app.tui.resize_settled() {
                    app.tui.finish_resize()?;
                    app.request_scale_ruler();
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }

            _ = events.timers.stats.tick() => {
                app.stats.log("stats");
                Flow::Idle
            }
            // This and the summary are also saved at exit, below.
            _ = events.timers.session.tick(), if app.session_ctx.enabled => {
                app.save_session();
                Flow::Idle
            }
            _ = events.timers.summary_json.tick(), if app.args.summary_json.is_some() => {
                app.save_summary_json(true);
                Flow::Idle
            }
        };
        match flow {
            Flow::Idle => {}
            Flow::Redraw if app.headless => {}
            // Nothing is drawn while a resize is pending (see Tui::finish_resize).
            Flow::Redraw if app.tui.check_resize() => {}
            Flow::Redraw => {
                app.render()?;
            }
            Flow::Quit => return Ok(()),
        }
    }
}

#[cfg(test)]
impl App {
    /// An app that isn't attached to a terminal (so it can't draw or switch
    /// views), with `n` targets that have each replied in 10 ms.
    fn for_test(flags: &[&str], n: usize) -> Self {
        let argv = ["vlat", "192.0.2.1"].iter().chain(flags);
        let args = <Args as clap::Parser>::parse_from(argv);
        let mut slots = Slots::default();
        for _ in 0..n {
            let mut state = TargetState::new("t".to_string());
            state.current_ip = Some("192.0.2.1".parse().unwrap());
            for seq in 0..5 {
                state.record_sent(seq);
                state.record_result(seq, Ok(10.0), args.window, false);
            }
            slots.targets.push(probes::tests::target(None, 0));
            slots.mode_labels.push("tcp".to_string());
            slots.states.push(state);
        }
        let startup = Startup {
            target_count: n,
            slots,
            probes: probes::tests::manager(n).0,
            first_probes: Vec::new(),
            dns: DnsRefresher::new(n, None, Instant::now()).0,
            output_file: None,
            warn_elevated_exec: false,
        };
        Self::new(
            args,
            SessionCtx::new(false, None),
            startup,
            None,
            Tui::detached(),
        )
    }
}
