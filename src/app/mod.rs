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

use crossterm::{cursor, execute, terminal};
use futures::StreamExt;
use std::{
    io, process,
    time::{Duration, Instant},
};

use crate::{
    cli::{Args, PingMode, ViewMode},
    constants::WARNING_DISMISS_SECS,
    output::{write_summary_json_snapshot, OutputFile},
    session::{RuntimeSettings, SessionCtx},
    signals::Signal,
    state::TargetState,
    ui::{ColWidthsStabilizer, DialogMode, LogoAnim},
};

mod defaults;
mod events;
mod exec_check;
mod input;
mod probes;
mod render;
mod scale;
mod screensaver;
mod sorting;
mod startup;
mod summary;
mod targets;
mod tui;
mod views;

pub use summary::print_saved_summary;

use events::{EventSources, Flow, Timers};
use probes::{DnsRefresher, ProbeManager};
use scale::ScaleController;
use screensaver::Screensaver;
use sorting::SortController;
use startup::{Slots, Startup};
use summary::{buffer_content_rows, dump_buffer_ansi, print_summary, summary_width, SummaryOpts};
use targets::TargetConfig;
use tui::{inline_height, term_size, Tui};
use views::{view_cli_name, FullscreenView};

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
    let auto_mode = !mode_labels.iter().all(|m| m == "icmp");
    let auto_name = states
        .iter()
        .any(|s| s.custom_label || s.host.parse::<std::net::IpAddr>().is_err());
    let auto_port = targets
        .iter()
        .any(|t| mode_label_str_vis(&t.mode, t.port, args, None).contains(':'));
    let auto_resolve = states.iter().any(|s| s.ip_changes > 1);
    [
        vis.mode.unwrap_or(auto_mode),
        vis.name.unwrap_or(auto_name),
        vis.port.unwrap_or(auto_port),
        vis.addr.unwrap_or(true),
        vis.resolve.unwrap_or(auto_resolve),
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
    /// Targets removed at runtime - kept for the end-of-session summary.
    deleted_states: Vec<TargetState>,
    deleted_mode_labels: Vec<String>,
    /// How many samples each target's graph history keeps: enough to back the
    /// full --span display.  --window governs rolling stats, --span the graph;
    /// memory is bounded by whichever is larger (--span is capped at 24h by
    /// the parser).
    graph_max_entries: usize,

    probes: ProbeManager,
    dns: DnsRefresher,
    output_file: Option<OutputFile>,

    // What's on screen.
    tui: Tui,
    fullscreen_view: FullscreenView,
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
    dialog: DialogMode,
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

    // How the run ends.
    /// The --duration deadline has passed.
    deadline_passed: bool,
    /// Leave the view on screen, with the summary below it.
    keep_display: bool,
    exit_signal: Option<Signal>,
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
    /// Open the terminal in the starting view.  Exits the process if the
    /// terminal is too small for it.
    fn start(mut args: Args, session_ctx: SessionCtx, startup: Startup) -> io::Result<Self> {
        let states = &startup.slots.states;
        let target_count = startup.target_count;
        startup::check_terminal_size(&args, states, &startup.slots.mode_labels);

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

        // The inline viewport starts at content height and grows when a dialog
        // first needs the room, so there are no blank lines in normal operation.
        let content_rows = target_count as u16 * 4;
        let start_h = if args.list || args.single {
            let history_rows = if args.single { args.history_rows } else { 0 };
            inline_height(target_count, args.keys, history_rows)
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
            dns,
            output_file,
            warn_elevated_exec,
        } = startup;
        let fullscreen_view = FullscreenView::at_startup(&args.view, target_count);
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
            deleted_states: Vec::new(),
            deleted_mode_labels: Vec::new(),
            graph_max_entries: args.graph_history_cap(),
            probes,
            dns,
            output_file,
            tui,
            fullscreen_view,
            used_other_view: fullscreen_view != FullscreenView::Single,
            fullscreen_target: None,
            fullscreen_all: args.fullscreen && target_count > 1,
            show_headers: true,
            show_col_keys: args.keys,
            dialog,
            sorting: SortController::new(
                args.sort.clone(),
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
            deadline_passed: false,
            keep_display: false,
            exit_signal: None,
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
    fn runtime_settings(&self) -> RuntimeSettings<'_> {
        RuntimeSettings {
            view: view_cli_name(self.fullscreen_view),
            sort: self.sorting.mode().as_str(),
            keys: self.show_col_keys,
        }
    }

    /// Write the --summary-json "current state" snapshot, if enabled,
    /// overwriting the last one.  Called at startup, on a timer, and at exit.
    fn save_summary_json(&self) {
        let Some(path) = &self.args.summary_json else {
            return;
        };
        if let Err(e) = write_summary_json_snapshot(
            path,
            &self.states,
            &self.mode_labels,
            &self.deleted_states,
            &self.deleted_mode_labels,
        ) {
            crate::logfile::write(&format!("summary-json: write to {} failed: {}", path, e));
        }
    }
}

#[expect(clippy::too_many_lines)]
pub async fn run(
    mut args: Args,
    session_ctx: SessionCtx,
) -> Result<(), Box<dyn std::error::Error>> {
    let (startup, probe_events) = startup::prepare(&mut args).await?;
    let resolve_check = Timers::start_resolve_check().await;
    let mut app = App::start(args, session_ctx, startup)?;

    let timers = Timers::start(&app.args, resolve_check).await;
    app.save_summary_json();

    let mut events = EventSources::new(probe_events, timers, app.probes.stop_at());

    // Handlers never draw.  They change state and return a `Flow`, and the
    // loop then draws at most one frame, always through App::render.
    loop {
        let flow = tokio::select! {
            Some(sig) = events.signals.recv() => app.on_signal(sig),

            _ = &mut events.deadline, if app.probes.stop_at().is_some() && !app.deadline_passed => {
                app.on_deadline(&mut events.probes.started)
            }

            event = events.keys.next() => app.on_terminal_event(event)?,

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
                app.save_summary_json();
                Flow::Idle
            }
        };
        match flow {
            Flow::Idle => {}
            Flow::Redraw => {
                app.render()?;
            }
            Flow::Quit => break,
        }
    }

    // From here on a signal (e.g. a second Ctrl-C from `timeout`) exits immediately.
    crate::signals::release();

    // Final session snapshot so the run is restartable up to the moment it ended.
    let session_saved = app.save_session();
    // Final --summary-json snapshot with the run's last-known stats.
    app.save_summary_json();

    app.probes.stop();

    // SIGHUP: the terminal is usually gone - restore what we can, print nothing.
    if let Some(sig @ crate::signals::Signal::Hup) = app.exit_signal {
        app.tui.close();
        crate::signals::restore_terminal();
        crate::logfile::write("vlat stopped (terminal hung up)");
        process::exit(sig.exit_code());
    }
    // Close any open dialog and do one final draw so the screen is clean, and so the
    // frame we are about to snapshot/preserve matches whatever the user was just looking at.
    app.dialog = DialogMode::None;
    // IMPORTANT (regression guard): use the exact same renderer as the live loop
    // (`App::render`) for this final frame.  This MUST dispatch to every view -
    // list, graph (single + multi), worm, radar, ekg, bars, pong - and honour the
    // `frozen` snapshot.  A previous version re-implemented the dispatch here by hand
    // and only handled list/graph, so Ctrl-C from any screensaver view snapshotted a
    // *list* frame instead of the view on screen ("Ctrl-C preserve view doesn't work
    // in fullscreen views").  Routing through App::render means new views are covered
    // automatically and can never regress this path again.
    let final_frame = app.render()?.buffer.clone();
    // A session that spent its whole life in the single-target view, never switching
    // to any other view, replaces the view with its summary rather than printing it
    // below. Single is always inline (never the alternate screen), so it has its own
    // exit branch below (which still honours keep_display) rather than threading
    // through the others. (Which summary prints - the three-line single-target one
    // or the table - is print_summary's call, by target count, in every view.)
    let single_only_session = app.fullscreen_view == FullscreenView::Single && !app.used_other_view;
    // The buffer's own area carries the viewport's absolute y-offset, which the
    // single-view-only exit path needs too (to anchor its one-line summary right
    // after the command invocation, not just when keep_display is set).
    let inline_viewport_top =
        if !app.tui.in_alt_screen() && (app.keep_display || single_only_session) {
            final_frame.area.y
        } else {
            0
        };
    // How many rows the rendered frame actually fills, measured from the buffer rather
    // than from `viewport_h`.  The inline viewport gets permanently expanded by
    // `ensure_dialog_space` the first time any dialog opens and is never shrunk back, so
    // `viewport_h` overstates the visible content height.  Using it to position the summary
    // left a block of blank lines between the list and the summary ("lots of linefeeds").
    let inline_content_rows = if !app.tui.in_alt_screen() && app.keep_display {
        buffer_content_rows(&final_frame)
    } else {
        0
    };
    app.tui.close();
    terminal::disable_raw_mode()?;
    // Clear the TUI content so the summary prints on a clean console.
    {
        use std::io::Write;
        let mut out = io::stdout();
        // Ratatui hides the cursor during draw; restore it unconditionally since
        // process::exit() below skips destructors.
        let _ = execute!(out, cursor::Show);
        if single_only_session {
            // Move to the actual top of the rendered content - the line right after the
            // command invocation - and clear only from there down. An absolute move (not
            // "N rows up" from wherever the cursor happens to be) so this can never eat
            // into the invocation line or whatever was on screen before it, even if
            // ensure_dialog_space inflated viewport_h at some point this run. If the
            // terminal has already scrolled that row off screen, this is best-effort -
            // there's no ANSI escape that un-scrolls a terminal.
            //
            // Ctrl-C (keep_display) leaves the rendered view on screen, same as every
            // other view: jump to the row just below the content (see inline_content_rows)
            // and clear only what's beneath it, so the one-line summary hugs the view.
            let clear_from = if app.keep_display {
                let rows = if inline_content_rows > 0 {
                    inline_content_rows
                } else {
                    app.tui.viewport_h()
                };
                inline_viewport_top + rows
            } else {
                inline_viewport_top
            };
            let _ = execute!(
                out,
                cursor::MoveTo(0, clear_from),
                terminal::Clear(terminal::ClearType::FromCursorDown)
            );
            // The summary (below) is the last thing printed before the shell prompt
            // returns, in place of the view.
        } else if app.tui.in_alt_screen() {
            // Leave alternate screen - restores the main buffer and the cursor to
            // the position saved when EnterAlternateScreen was called.
            let _ = execute!(out, terminal::LeaveAlternateScreen);
            crate::signals::set_alt_screen(false);
            if app.keep_display {
                // Clear the restored main buffer and replay the last frame so the
                // graph is visible on the console, with the summary printed below.
                let _ = execute!(
                    out,
                    terminal::Clear(terminal::ClearType::All),
                    cursor::MoveTo(0, 0)
                );
                out.flush().ok();
                dump_buffer_ansi(&final_frame);
            } else if !app.args.fullscreen {
                // Startup screensaver or runtime inline→fullscreen: cursor is restored to
                // the viewport top (or user's original cursor) - clear from there to end.
                let _ = execute!(out, terminal::Clear(terminal::ClearType::FromCursorDown));
            }
            // Startup --fullscreen: LeaveAlternateScreen already restored the original
            // terminal content; just fall through and print the summary there.
        } else if app.tui.viewport_h() > 0 {
            if app.keep_display {
                // Leave the inline TUI visible; jump to the row just below the rendered
                // content (not the full, possibly dialog-expanded viewport - see
                // inline_content_rows) so the summary hugs the list regardless of where
                // ratatui left the cursor or how tall the viewport grew.
                let rows = if inline_content_rows > 0 {
                    inline_content_rows
                } else {
                    app.tui.viewport_h()
                };
                let _ = execute!(out, cursor::MoveTo(0, inline_viewport_top + rows));
            } else {
                // Inline mode: erase the viewport rows.
                write!(out, "\x1b[{}A\x1b[J", app.tui.viewport_h()).ok();
            }
        }
        out.flush().ok();
    }
    {
        // The single-view-only path cleared the view away and prints in its place;
        // every other path leaves a blank line after whatever is still on screen.
        if !single_only_session {
            println!();
        }
        let exec_cmd_strs: Vec<String> =
            app.targets.iter().map(|t| (*t.exec_cmd).clone()).collect();
        let elapsed_secs =
            crate::session::epoch_ms().saturating_sub(app.session_ctx.started_at_ms) / 1000;
        // Only point to the saved session if the final save actually landed.
        let more_cmd = if session_saved {
            app.session_ctx.summary_command()
        } else {
            None
        };
        let opts = SummaryOpts {
            width: summary_width(),
            more_cmd: more_cmd.as_deref(),
        };
        print_summary(
            &app.states,
            &app.mode_labels,
            &exec_cmd_strs,
            &app.deleted_states,
            &app.deleted_mode_labels,
            &[],
            &app.args,
            elapsed_secs,
            &opts,
        );
    }
    app.stats.log("stats (final)");
    crate::logfile::write("vlat stopped, cya on the flip side");
    process::exit(app.exit_signal.map_or(0, |s| s.exit_code()));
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
            probes: probes::tests::manager(0).0,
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
