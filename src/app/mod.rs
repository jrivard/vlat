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

use crossterm::{
    cursor,
    event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal,
};
use futures::StreamExt;
use std::{
    collections::VecDeque,
    io, process,
    time::{Duration, Instant},
};
use tokio::time;

use crate::{
    cli::{Args, OutputFormat, PingMode, SortMode, ThemeName, ViewMode},
    constants::{
        AXIS_NOTICE_SECS, DIALOG_ROWS, FAST_TICK_MS, FREEZE_NOTICE_SECS, HELP_DISMISS_SECS,
        SORT_NOTICE_SECS, THEME_NOTICE_SECS, UI_TICK_MS, VIEW_NOTICE_SECS, WARNING_DISMISS_SECS,
    },
    output::{open_csv, open_json, write_summary_json_snapshot, OutputFile},
    session::{RuntimeSettings, SessionCtx},
    state::TargetState,
    types::InitResolveResult,
    ui::dialogs::{about_dialog_height, item_section, nav_skip},
    ui::{
        compute_col_widths, explain_max_scroll, help_dialog_ideal_height, help_menu_items,
        single_history_avail, AxisField, AxisMetric, ColWidthsStabilizer, DialogMode, HelpItem,
        HelpSubMenu, LogoAnim, HELP_SORTS, HELP_THEMES, HELP_VIEWS, VIEW_DISPLAY_ORDER,
        VIEW_PICKER_ORDER,
    },
};

mod defaults;
mod exec_check;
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

use defaults::{make_save_defaults_dialog, write_defaults_file};
use probes::{DnsRefresher, ProbeManager};
use scale::ScaleController;
use screensaver::Screensaver;
use sorting::{sort_idx, sort_mode_at_idx, SortController};
use startup::{Slots, Startup};
use summary::{buffer_content_rows, dump_buffer_ansi, print_summary, summary_width, SummaryOpts};
use targets::TargetConfig;
use tui::{inline_height, term_size, Tui};
use views::{view_cli_name, view_idx, FullscreenView};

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

/// Everything the main loop works on.  Its event sources (channels, timers
/// and the key stream) are kept separate, so that waiting on them doesn't
/// borrow this.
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
            states,
            saver,
            args,
        }
    }

    /// Save the session: settings (including runtime view/sort/keys toggles)
    /// plus per-target summary stats.  Called every SESSION_SAVE_SECS and at
    /// exit.  Returns whether it was saved.
    fn save_session(&self) -> bool {
        let rt = RuntimeSettings {
            view: view_cli_name(self.fullscreen_view),
            sort: self.sorting.mode().as_str(),
            keys: self.show_col_keys,
        };
        self.session_ctx
            .save(&self.args, &rt, &self.states, &self.mode_labels)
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
    let (startup, events) = startup::prepare(&mut args).await?;
    let startup::ProbeEvents {
        results: mut rx,
        started: mut start_rx,
        init_resolved: mut init_resolve_rx,
        init_resolves: mut init_resolves_remaining,
        resolved: mut resolve_rx,
    } = events;

    let mut resolve_check = time::interval(Duration::from_secs(1));
    resolve_check.tick().await; // consume initial immediate tick

    let mut app = App::start(args, session_ctx, startup)?;

    // --count is per target: done once every target has N results back (drops
    // included). Targets whose initial DNS lookup failed never probe, so they
    // count as done rather than holding the session open forever.
    macro_rules! count_reached {
        () => {
            app.args.count.is_some_and(|n| {
                app.states
                    .iter()
                    .zip(app.dns.never_resolved())
                    .all(|(s, &nr)| nr || s.total_sent >= n)
            })
        };
    }

    let mut keep_display = false;
    let mut ui_ticker = time::interval(Duration::from_millis(UI_TICK_MS));
    ui_ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut fast_ticker = time::interval(Duration::from_millis(FAST_TICK_MS));
    fast_ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut graph_ticker = time::interval(Duration::from_millis(app.args.graph_interval));
    let mut stats_ticker = time::interval(Duration::from_secs(60));
    stats_ticker.tick().await;
    let mut session_ticker =
        time::interval(Duration::from_secs(crate::constants::SESSION_SAVE_SECS));
    session_ticker.tick().await;
    let mut summary_json_ticker = time::interval(Duration::from_secs(
        app.args
            .summary_json_interval
            .unwrap_or(crate::constants::SUMMARY_JSON_DEFAULT_SECS),
    ));
    summary_json_ticker.tick().await;
    app.save_summary_json();

    let mut key_stream = EventStream::new();

    // ── centralized frame scheduling ─────────────────────────────────────────
    // Select branches never call terminal.draw() themselves; they mutate state
    // and set `needs_frame`.  One frame is then drawn at the bottom of the loop
    // iteration by App::render, so every repaint - whatever triggered it - goes
    // through a single renderer with one scale and one column layout.
    let mut needs_frame = false;

    // Open the 'y' chart-scale picker (views that follow the shared scale only).
    macro_rules! open_scale_picker {
        () => {{
            let auto_now = crate::ui::auto_scale(scale::global_p95(&app.states));
            app.tui
                .ensure_dialog_space(crate::ui::dialogs::SCALE_PICKER_H)?;
            app.dialog = DialogMode::ScalePicker(crate::ui::dialogs::ScalePicker::new(
                app.args.max_range,
                auto_now,
            ));
        }};
    }

    // Open the 'x' time-axis picker (views with a time axis only).
    macro_rules! open_span_picker {
        () => {{
            app.tui
                .ensure_dialog_space(crate::ui::dialogs::SPAN_PICKER_H)?;
            app.dialog = DialogMode::SpanPicker(crate::ui::dialogs::SpanPicker::new(
                app.args.span,
                crate::ui::dialogs::AutoSpan::new(
                    view_cli_name(app.fullscreen_view),
                    &app.args,
                    term_size().0,
                ),
                app.args.max_span_secs(),
                app.args.window == 0,
            ));
        }};
    }

    // Open the 'w' stats-window picker.
    macro_rules! open_window_picker {
        () => {{
            app.tui
                .ensure_dialog_space(crate::ui::dialogs::WINDOW_PICKER_H)?;
            app.dialog = DialogMode::WindowPicker(crate::ui::dialogs::WindowPicker::new(
                app.args.window,
                app.args.span,
            ));
        }};
    }

    // --duration: once the deadline passes no new probes are sent; exit as soon as
    // every probe already in flight has reported (bounded by --timeout).
    let deadline_sleep = time::sleep_until(app.probes.stop_at().unwrap_or_else(time::Instant::now));
    tokio::pin!(deadline_sleep);
    let mut deadline_passed = false;
    macro_rules! in_flight_drained {
        () => {
            app.states.iter().all(|s| s.pending_map.is_empty())
        };
    }
    macro_rules! on_probe_started {
        ($started:expr) => {{
            let started = $started;
            if let Some(slot) = app.probes.slot_for(started.task_id) {
                app.states[slot].record_sent(started.seq);
                app.stats.probes_sent += 1;
            }
        }};
    }

    // SIGINT/SIGTERM/SIGHUP quit through the normal exit path below (see signals.rs).
    let mut signal_rx = crate::signals::claim();
    let mut exit_signal: Option<crate::signals::Signal> = None;

    loop {
        tokio::select! {
            // External signal: quit like the matching key - SIGINT keeps the view on
            // screen like Ctrl-C, SIGTERM/SIGHUP clear it like 'q'.
            Some(sig) = signal_rx.recv() => {
                crate::logfile::write(&format!("{} received, shutting down", sig.name()));
                keep_display = sig == crate::signals::Signal::Int;
                exit_signal  = Some(sig);
                break;
            }

            // --duration deadline reached
            _ = &mut deadline_sleep, if app.probes.stop_at().is_some() && !deadline_passed => {
                deadline_passed = true;
                // Record probes sent just before the deadline so they count as in flight.
                while let Ok(started) = start_rx.try_recv() { on_probe_started!(started); }
                if in_flight_drained!() { break; }
            }

            // Keyboard / resize
            key_event = key_stream.next() => {
                let Some(Ok(event)) = key_event else { continue };
                // On terminal resize, clear old content and redraw immediately.
                if let Event::Resize(new_w, _) = event {
                    app.tui.handle_resize(new_w)?;
                    // Repaint immediately - the resize arm continues past the
                    // scheduler at the loop bottom, so invoke the renderer here.
                    app.render()?;
                    continue;
                }
                let Event::Key(k) = event else { continue };
                if k.kind == KeyEventKind::Release { continue; }
                let (code, mods) = (k.code, k.modifiers);
                // Ctrl-C / Ctrl-Q always quit, keeping the current view on screen with the
                // summary printed below it.  This is handled HERE - before any dialog or
                // view-specific routing - so it works identically from every view and from
                // inside every dialog/picker.  Keeping it in one place is deliberate: the
                // old per-arm handling meant a newly added dialog or fullscreen view would
                // silently swallow Ctrl-C, which is how this behaviour kept regressing.
                if mods.contains(KeyModifiers::CONTROL)
                    && matches!(code, KeyCode::Char('c') | KeyCode::Char('q'))
                {
                    keep_display = true;
                    break;
                }
                // FreezeNotice and SortNotice are auto-dismissing toasts; any key clears them
                // so the keypress is handled normally by the None arm below.
                if matches!(app.dialog, DialogMode::FreezeNotice { .. } | DialogMode::SortNotice { .. } | DialogMode::ThemeNotice { .. } | DialogMode::AxisNotice { .. } | DialogMode::ViewNotice { .. }) {
                    app.dialog = DialogMode::None;
                }
                // Shift-T cycles the theme from anywhere, dialogs included - same
                // "handled here, before dialog routing" pattern as Ctrl-C above, so
                // it works identically from every dialog. The only exclusion is text
                // entry (the filename), where 'T' must stay a literal character. Remapping to Null (rather than an early
                // continue) lets the normal draw/scheduler tail below still run.
                let code = if code == KeyCode::Char('T')
                    && !matches!(app.dialog, DialogMode::FilenameInput { .. })
                {
                    let n = HELP_THEMES.len();
                    let ti = HELP_THEMES.iter().position(|&n2| n2 == app.args.theme.name).unwrap_or(0);
                    let idx = (ti + 1) % n;
                    app.args.theme_name = ThemeName::at_idx(idx);
                    app.args.theme = app.args.theme_name.to_theme();
                    app.args.theme_changed = Some(Instant::now());
                    // Only pop the notice toast when nothing else is on screen -
                    // cycling from inside another dialog shouldn't interrupt it.
                    if matches!(app.dialog, DialogMode::None) {
                        app.dialog = DialogMode::ThemeNotice {
                            dismiss_at: Instant::now() + Duration::from_secs(THEME_NOTICE_SECS),
                            theme_name: HELP_THEMES[idx],
                        };
                    }
                    KeyCode::Null
                } else {
                    code
                };
                match &mut app.dialog {
                        DialogMode::Warning { .. } | DialogMode::About { .. } => {
                            // Any key dismisses the warning / about screen
                            app.dialog = DialogMode::None;
                        }
                        DialogMode::FilenameInput { format, input } => {
                            match code {
                                KeyCode::Tab => {
                                    *format = match format {
                                        OutputFormat::Csv  => OutputFormat::Json,
                                        OutputFormat::Json => OutputFormat::Csv,
                                    };
                                }
                                KeyCode::Esc | KeyCode::Char('q') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Enter => {
                                    let s = input.trim().to_string();
                                    if !s.is_empty() {
                                        let mut path = s.clone();
                                        if !path.contains('.') {
                                            path.push_str(if matches!(format, OutputFormat::Json) { ".json" } else { ".csv" });
                                        }
                                        let result = match format {
                                            OutputFormat::Csv  => open_csv(&path).map(|w| OutputFile::Csv(Box::new(w))),
                                            OutputFormat::Json => open_json(&path).map(OutputFile::Json),
                                        };
                                        match result {
                                            Ok(f)  => {
                                                crate::logfile::write(&format!("output: logging started to '{}'", path));
                                                app.output_file = Some(f);
                                            }
                                            Err(e) => {
                                                crate::logfile::write(&format!("output: cannot open file '{}': {}", path, e));
                                            }
                                        }
                                    }
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Backspace => { input.pop(); }
                                KeyCode::Char(ch) if !mods.contains(KeyModifiers::CONTROL) => {
                                    input.push(ch);
                                }
                                _ => {}
                            }
                        }
                        DialogMode::WindowPicker(picker) => {
                            let out = picker.handle_key(code);
                            // Only set on Enter: resizing throws samples away.
                            if let Some(v) = out.set {
                                app.args.window = v.unwrap_or(0);
                                // The graph span can't outlast the new window.
                                app.args.span = app.args.span.map(|s| s.min(app.args.max_span_secs()));
                                app.graph_max_entries = app.args.graph_history_cap();
                                for s in app.states.iter_mut() {
                                    s.resize_window(app.args.window, app.graph_max_entries);
                                }
                                app.scale.jump_next();
                            }
                            if out.close { app.dialog = DialogMode::None; }
                        }
                        DialogMode::Help { dismiss_at, logo: _, cursor, sub_menu, collapsed, .. } => {
                            if let Some(ref mut sub) = sub_menu {
                                // ── Sub-menu navigation ──────────────────────────────────────────
                                match code {
                                    KeyCode::Esc | KeyCode::Char('q') => { *sub_menu = None; }
                                    KeyCode::Up | KeyCode::Char('k') => {
                                        match sub {
                                            // Bounded by VIEW_PICKER_ORDER (not HELP_VIEWS) since Enter
                                            // resolves this cursor through VIEW_PICKER_ORDER below, and
                                            // that list is shorter than HELP_VIEWS while pong is hidden.
                                            HelpSubMenu::View    { cursor: c } => { let n = VIEW_PICKER_ORDER.len();  *c = if *c == 0 { n - 1 } else { *c - 1 }; }
                                            HelpSubMenu::Sort    { cursor: c } => { let n = HELP_SORTS.len();  *c = if *c == 0 { n - 1 } else { *c - 1 }; }
                                            HelpSubMenu::Theme   { cursor: c } => { let n = HELP_THEMES.len(); *c = if *c == 0 { n - 1 } else { *c - 1 }; }
                                            HelpSubMenu::Logging { cursor: c } => { let n = if app.output_file.is_some() { 3 } else { 2 }; *c = if *c == 0 { n - 1 } else { *c - 1 }; }
                                        }
                                    }
                                    KeyCode::Down | KeyCode::Char('j') => {
                                        match sub {
                                            HelpSubMenu::View    { cursor: c } => { let n = VIEW_PICKER_ORDER.len();  *c = (*c + 1) % n; }
                                            HelpSubMenu::Sort    { cursor: c } => { let n = HELP_SORTS.len();  *c = (*c + 1) % n; }
                                            HelpSubMenu::Theme   { cursor: c } => { let n = HELP_THEMES.len(); *c = (*c + 1) % n; }
                                            HelpSubMenu::Logging { cursor: c } => { let n = if app.output_file.is_some() { 3 } else { 2 }; *c = (*c + 1) % n; }
                                        }
                                    }
                                    KeyCode::Enter => {
                                        match sub {
                                            HelpSubMenu::View { cursor: sc } => {
                                                let id = VIEW_PICKER_ORDER.get(*sc).copied().unwrap_or(0);
                                                app.enter_view_id(id)?;
                                                let (vn, vd) = app.fullscreen_view.notice_label();
                                                app.dialog = DialogMode::ViewNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(VIEW_NOTICE_SECS),
                                                    view_name: vn, view_desc: vd,
                                                };
                                            }
                                            HelpSubMenu::Sort { cursor: sc } => {
                                                app.sorting.set_mode(sort_mode_at_idx(*sc), Instant::now());
                                                app.dialog = DialogMode::SortNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(SORT_NOTICE_SECS),
                                                    sort_mode: app.sorting.mode().clone(),
                                                };
                                            }
                                            HelpSubMenu::Theme { cursor: sc } => {
                                                let new_tn = match *sc {
                                                    0 => ThemeName::Default,
                                                    1 => ThemeName::Nord,
                                                    2 => ThemeName::Gruvbox,
                                                    3 => ThemeName::Dracula,
                                                    4 => ThemeName::Solarized,
                                                    5 => ThemeName::Okabe,
                                                    6 => ThemeName::Highcontrast,
                                                    7 => ThemeName::Phosphor,
                                                    8 => ThemeName::Retro,
                                                    _ => ThemeName::Nocolor,
                                                };
                                                app.args.theme_name = new_tn;
                                                app.args.theme = app.args.theme_name.to_theme();
                                                app.args.theme_changed = Some(Instant::now());
                                                app.dialog = DialogMode::ThemeNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(THEME_NOTICE_SECS),
                                                    theme_name: HELP_THEMES[(*sc).min(HELP_THEMES.len() - 1)],
                                                };
                                            }
                                            HelpSubMenu::Logging { cursor: sc } => {
                                                if *sc == 2 || app.output_file.is_some() {
                                                    crate::logfile::write(&format!("output: {} logging stopped", app.output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                    app.output_file = None;
                                                    *sub_menu = None;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                } else {
                                                    let fmt = if *sc == 1 { OutputFormat::Json } else { OutputFormat::Csv };
                                                    app.tui.ensure_dialog_space(DIALOG_ROWS)?;
                                                    app.dialog = DialogMode::FilenameInput { format: fmt, input: String::new() };
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            } else {
                                // ── Main menu input ──────────────────────────────────────────────
                                let sort_available = app.states.len() > 1;
                                let has_headers = matches!(app.fullscreen_view, FullscreenView::Graph | FullscreenView::Worm | FullscreenView::Radar | FullscreenView::Ekg | FullscreenView::Bars | FullscreenView::Pong);
                                let show_axis_menu = matches!(app.fullscreen_view, FullscreenView::Scatter | FullscreenView::Worm | FullscreenView::Radar);
                                let show_scale = crate::ui::dialogs::view_uses_scale(view_cli_name(app.fullscreen_view));
                                let show_span  = crate::ui::dialogs::view_uses_span(view_cli_name(app.fullscreen_view));
                                let items       = help_menu_items(sort_available, has_headers, show_axis_menu, show_scale, show_span);
                                let item_count  = items.len();

                                // Hotkeys for items that only open a dialog: select the row and
                                // reuse its Enter action so key and menu always behave the same.
                                let hotkey_item = match code {
                                    KeyCode::Char('y') => Some(HelpItem::SetScale),
                                    KeyCode::Char('x') => Some(HelpItem::SetSpan),
                                    KeyCode::Char('c') => Some(HelpItem::ToggleExtraStats),
                                    KeyCode::Char('a') => Some(HelpItem::AxisMenu),
                                    _ => None,
                                };
                                let code = match hotkey_item.and_then(|h| items.iter().position(|it| *it == h)) {
                                    Some(pos) => { *cursor = pos; KeyCode::Enter }
                                    None => code,
                                };

                                match code {
                                    KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => { app.dialog = DialogMode::None; }
                                    KeyCode::Up => {
                                        let n = item_count.max(1);
                                        let mut c = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                        while nav_skip(&items, c, collapsed) { c = if c == 0 { n - 1 } else { c - 1 }; }
                                        *cursor = c;
                                    }
                                    KeyCode::Down => {
                                        let n = item_count.max(1);
                                        let mut c = (*cursor + 1) % n;
                                        while nav_skip(&items, c, collapsed) { c = (c + 1) % n; }
                                        *cursor = c;
                                    }
                                    KeyCode::Left | KeyCode::Right => {
                                        if let Some(sec) = item_section(&items, *cursor) {
                                            let s = sec as usize;
                                            collapsed[s] = !collapsed[s];
                                            if collapsed[s] {
                                                // Move cursor to the section separator
                                                if let Some(sep_idx) = items.iter().position(|it|
                                                    matches!(it, HelpItem::Separator { sec: Some(n), .. } if *n == sec)
                                                ) {
                                                    *cursor = sep_idx;
                                                }
                                            } else {
                                                // Expanded: move past the separator to the first item
                                                let sep_pos = *cursor;
                                                if let Some(new_pos) = items.iter().enumerate().skip(sep_pos + 1)
                                                    .find(|(j, it)| !matches!(it, HelpItem::Separator { .. }) && !nav_skip(&items, *j, collapsed))
                                                    .map(|(j, _)| j)
                                                {
                                                    *cursor = new_pos;
                                                }
                                            }
                                        }
                                    }
                                    KeyCode::Enter => {
                                        if let Some(&item) = items.get(*cursor) {
                                            match item {
                                                HelpItem::ToggleHelp | HelpItem::CloseHelp => { app.dialog = DialogMode::None; }
                                                HelpItem::Separator { .. } => {}
                                                HelpItem::ToggleColKeys => {
                                                    app.show_col_keys = !app.show_col_keys;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::ToggleExtraStats => {
                                                    app.tui.ensure_dialog_space(crate::ui::dialogs::STAT_TOGGLE_DIALOG_H + if app.args.single { 2 } else { 0 })?;
                                                    app.dialog = DialogMode::StatColumnToggle {
                                                        cursor: 0,
                                                        identity: identity_column_states(&app.args, &app.states, &app.mode_labels, &app.targets),
                                                    };
                                                }
                                                HelpItem::Explain => {
                                                    app.tui.ensure_dialog_space(term_size().1)?;
                                                    app.dialog = DialogMode::Explain { scroll: 0 };
                                                }
                                                HelpItem::ViewMenu => {
                                                    *sub_menu = Some(HelpSubMenu::View { cursor: view_idx(app.fullscreen_view) });
                                                }
                                                HelpItem::AxisMenu => {
                                                    if let Some(metric) = app.saver.as_ref().and_then(Screensaver::metric) {
                                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == metric).unwrap_or(0);
                                                        app.tui.ensure_dialog_space((AxisMetric::ALL.len() as u16) + 6)?;
                                                        app.dialog = DialogMode::MetricPicker { cursor };
                                                    } else {
                                                        let axis_cursor = match &app.saver {
                                                            Some(Screensaver::Scatter(sc)) => AxisMetric::ALL.iter().position(|&m| m == sc.x_axis),
                                                            _ => None,
                                                        }.unwrap_or(0);
                                                        app.tui.ensure_dialog_space((AxisMetric::ALL.len() as u16) + 9)?;
                                                        app.dialog = DialogMode::AxisPicker { cursor: axis_cursor, field: AxisField::X };
                                                    }
                                                }
                                                HelpItem::ToggleHeaders => {
                                                    app.show_headers = !app.show_headers;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::SetScale => { open_scale_picker!(); }
                                                HelpItem::SetSpan => { open_span_picker!(); }
                                                HelpItem::SetWindow => { open_window_picker!(); }
                                                HelpItem::SortMenu if sort_available => {
                                                    *sub_menu = Some(HelpSubMenu::Sort { cursor: sort_idx(app.sorting.mode()) });
                                                }
                                                HelpItem::SortMenu => {
                                                    // N/A: single target, no-op
                                                }
                                                HelpItem::ThemeMenu => {
                                                    let theme_idx = HELP_THEMES.iter().position(|&n| n == app.args.theme.name).unwrap_or(0);
                                                    *sub_menu = Some(HelpSubMenu::Theme { cursor: theme_idx });
                                                }
                                                HelpItem::FreezeToggle => {
                                                    app.frozen = !app.frozen;
                                                    if app.frozen {
                                                        app.states_snapshot = app.states.clone();
                                                        app.saver_snapshot  = app.saver.clone();
                                                    }
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::SaveDefaults => {
                                                    let view_cli = match app.fullscreen_view {
                                                        FullscreenView::List    => Some("list"),
                                                        FullscreenView::Single  => Some("single"),
                                                        FullscreenView::Graph   => Some("graph"),
                                                        FullscreenView::Worm    => Some("worm"),
                                                        FullscreenView::Radar   => Some("radar"),
                                                        FullscreenView::Ekg     => Some("ekg"),
                                                        FullscreenView::Bars    => Some("bars"),
                                                        FullscreenView::Cards   => Some("cards"),
                                                        FullscreenView::Bubble  => Some("bubble"),
                                                        FullscreenView::Scatter => Some("scatter"),
                                                        FullscreenView::Pong    => Some("pong"),
                                                    };
                                                    let sort_cli: &'static str = app.sorting.mode().as_str();
                                                    app.tui.ensure_dialog_space(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H)?;
                                                    app.dialog = make_save_defaults_dialog(view_cli, app.args.theme.name, sort_cli, app.show_col_keys, app.args.window, app.args.max_range, app.args.span, &app.args.extra_stats);
                                                }
                                                HelpItem::ReResolve => {
                                                    if !app.args.no_dns_refresh { app.dns.refresh(true, &app.targets, &mut app.states); }
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::LoggingMenu => {
                                                    if app.output_file.is_some() {
                                                        crate::logfile::write(&format!("output: {} logging stopped", app.output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                        app.output_file = None;
                                                        *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                    } else {
                                                        *sub_menu = Some(HelpSubMenu::Logging { cursor: 0 });
                                                    }
                                                }
                                                HelpItem::Quit => break,
                                            }
                                        }
                                    }
                                    KeyCode::Char('e') => { app.dialog = DialogMode::Explain { scroll: 0 }; }
                                    KeyCode::Char('d') => {
                                        let view_cli = match app.fullscreen_view {
                                            FullscreenView::List    => Some("list"),
                                            FullscreenView::Single  => Some("single"),
                                            FullscreenView::Graph   => Some("graph"),
                                            FullscreenView::Worm    => Some("worm"),
                                            FullscreenView::Radar   => Some("radar"),
                                            FullscreenView::Ekg     => Some("ekg"),
                                            FullscreenView::Bars    => Some("bars"),
                                            FullscreenView::Cards   => Some("cards"),
                                            FullscreenView::Bubble  => Some("bubble"),
                                            FullscreenView::Scatter => Some("scatter"),
                                            FullscreenView::Pong    => Some("pong"),
                                        };
                                        let sort_cli: &'static str = app.sorting.mode().as_str();
                                        app.tui.ensure_dialog_space(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H)?;
                                        app.dialog = make_save_defaults_dialog(view_cli, app.args.theme.name, sort_cli, app.show_col_keys, app.args.window, app.args.max_range, app.args.span, &app.args.extra_stats);
                                    }
                                    _ => {
                                        // Execute the action but keep help open; reset the timer.
                                        *dismiss_at = std::time::Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                        match code {
                                            KeyCode::Char('v') if !app.states.is_empty() => {
                                                // Open view sub-menu within help (feature 1)
                                                let vi = view_idx(app.fullscreen_view);
                                                *sub_menu = Some(HelpSubMenu::View { cursor: vi });
                                            }
                                            KeyCode::Char(' ') => {
                                                app.frozen = !app.frozen;
                                                if app.frozen {
                                                    app.states_snapshot = app.states.clone();
                                                    app.saver_snapshot  = app.saver.clone();
                                                }
                                                app.dialog = DialogMode::FreezeNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(FREEZE_NOTICE_SECS),
                                                    now_frozen: app.frozen,
                                                };
                                            }
                                            KeyCode::Char('t') => {
                                                // Open theme sub-menu within help (feature 1)
                                                let ti = HELP_THEMES.iter().position(|&n| n == app.args.theme.name).unwrap_or(0);
                                                *sub_menu = Some(HelpSubMenu::Theme { cursor: ti });
                                            }
                                            KeyCode::Char('s') if sort_available => {
                                                // Open sort sub-menu within help (feature 1)
                                                *sub_menu = Some(HelpSubMenu::Sort { cursor: sort_idx(app.sorting.mode()) });
                                            }
                                            KeyCode::Char('i') if app.tui.in_alt_screen() || app.saver.is_some() => {
                                                app.show_headers = !app.show_headers;
                                            }
                                            KeyCode::Char('k') => { app.show_col_keys = !app.show_col_keys; }
                                            KeyCode::Char('w') => { open_window_picker!(); }
                                            KeyCode::Char('r') if !app.args.no_dns_refresh => { app.dns.refresh(true, &app.targets, &mut app.states); }
                                            KeyCode::Char('l') => {
                                                if app.output_file.is_some() {
                                                    crate::logfile::write(&format!("output: {} logging stopped", app.output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                    app.output_file = None;
                                                } else {
                                                    app.tui.ensure_dialog_space(DIALOG_ROWS)?;
                                                    app.dialog = DialogMode::FilenameInput { format: OutputFormat::Csv, input: String::new() };
                                                }
                                            }
                                            KeyCode::Char('0') if !app.states.is_empty() => { app.enter_view_id(10)?; }
                                            KeyCode::Char(ch @ '1'..='9') if !app.states.is_empty() => {
                                                let display_c = (ch as u8 - b'1') as usize;
                                                app.enter_view_id(VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0))?;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        DialogMode::Explain { scroll } => {
                            let max = explain_max_scroll(app.args.ascii, app.tui.viewport_h());
                            match code {
                                KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('q') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Up   | KeyCode::Char('k') => { *scroll = scroll.saturating_sub(1); }
                                KeyCode::Down | KeyCode::Char('j') => { *scroll = scroll.saturating_add(1).min(max); }
                                KeyCode::PageUp   => { *scroll = scroll.saturating_sub(10); }
                                KeyCode::PageDown => { *scroll = scroll.saturating_add(10).min(max); }
                                KeyCode::Home => { *scroll = 0; }
                                KeyCode::End  => { *scroll = max; }
                                _ => {}
                            }
                        }
                        DialogMode::SaveDefaults { view_name, theme_name, sort_name, config_path,
                                                   save_view, save_theme, save_sort,
                                                   save_keys, save_window, save_scale, save_span, save_cols,
                                                   keys_current, window_current, scale_current, span_current, cols_cli,
                                                   cursor, .. } => {
                            let vn = *view_name;
                            let tn = *theme_name;
                            let sn = *sort_name;
                            let has_view = vn.is_some();
                            match code {
                                KeyCode::Up | KeyCode::Char('k') => {
                                    let min_c = if has_view { 0 } else { 1 };
                                    let new_c = if *cursor <= min_c { 8 } else { *cursor - 1 };
                                    *cursor = if new_c == 0 && !has_view { 8 } else { new_c };
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    let new_c = (*cursor + 1) % 9;
                                    *cursor = if new_c == 0 && !has_view { 1 } else { new_c };
                                }
                                KeyCode::Char(' ') | KeyCode::Enter => {
                                    fn cycle(s: Option<bool>) -> Option<bool> {
                                        match s { None => Some(true), Some(true) => Some(false), Some(false) => None }
                                    }
                                    match *cursor {
                                        0 if has_view => { *save_view   = cycle(*save_view); }
                                        1             => { *save_theme  = cycle(*save_theme); }
                                        2             => { *save_sort   = cycle(*save_sort); }
                                        3             => { *save_keys   = cycle(*save_keys); }
                                        4             => { *save_window = cycle(*save_window); }
                                        5             => { *save_scale  = cycle(*save_scale); }
                                        6             => { *save_span   = cycle(*save_span); }
                                        7             => { *save_cols   = cycle(*save_cols); }
                                        8 => {
                                            let sv = *save_view;
                                            let st = *save_theme;
                                            let ss = *save_sort;
                                            let sk = *save_keys;
                                            let sw = *save_window;
                                            let sr = *save_scale;
                                            let rc = *scale_current;
                                            let sx = *save_span;
                                            let xc = *span_current;
                                            let sc = *save_cols;
                                            let kc = *keys_current;
                                            let wc = *window_current;
                                            let cc = cols_cli.clone();
                                            let cp = config_path.clone();
                                            let result = write_defaults_file(
                                                &std::path::PathBuf::from(&cp),
                                                vn, tn, sn, kc, wc, rc, xc, &cc,
                                                sv, st, ss, sk, sw, sr, sx, sc,
                                            );
                                            app.dialog = match result {
                                                Ok(()) => DialogMode::Warning {
                                                    dismiss_at: std::time::Instant::now() + Duration::from_secs(WARNING_DISMISS_SECS),
                                                    message: format!("defaults saved \u{2014} {}", cp),
                                                },
                                                Err(e) => DialogMode::Warning {
                                                    dismiss_at: std::time::Instant::now() + Duration::from_secs(WARNING_DISMISS_SECS),
                                                    message: format!("error saving defaults: {}", e),
                                                },
                                            };
                                        }
                                        _ => {}
                                    }
                                }
                                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('d') => {
                                    app.dialog = DialogMode::None;
                                }
                                _ => {}
                            }
                        }
                        DialogMode::StatColumnToggle { cursor, identity } => {
                            use crate::ui::dialogs::STAT_TOGGLE_COUNT;
                            use crate::cli::BaseStat;
                            const IDENTITY_COUNT: usize = 5; // mode, name, port, addr, resolve
                            const BASE_STATS: &[BaseStat] = &[
                                BaseStat::Avg, BaseStat::Range, BaseStat::Jitter, BaseStat::Drops,
                            ];
                            match code {
                                KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    *cursor = if *cursor == 0 { STAT_TOGGLE_COUNT - 1 } else { *cursor - 1 };
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    *cursor = (*cursor + 1) % STAT_TOGGLE_COUNT;
                                }
                                KeyCode::Char(' ') | KeyCode::Enter => {
                                    let idx = crate::ui::dialogs::stat_toggle_id(*cursor);
                                    if idx < IDENTITY_COUNT {
                                        // Identity columns: toggling pins an explicit on/off
                                        // (the automatic rule no longer applies this session).
                                        let now_on = !identity[idx];
                                        identity[idx] = now_on;
                                        match idx {
                                            0 => app.args.column_vis.mode    = Some(now_on),
                                            1 => app.args.column_vis.name    = Some(now_on),
                                            2 => {
                                                app.args.column_vis.port = Some(now_on);
                                                // Port lives inside the mode-badge labels - rebuild them.
                                                for (i, cfg) in app.targets.iter().enumerate() {
                                                    app.mode_labels[i] = mode_label_str(&cfg.mode, cfg.port, &app.args);
                                                }
                                            }
                                            3 => app.args.column_vis.addr    = Some(now_on),
                                            _ => app.args.column_vis.resolve = Some(now_on),
                                        }
                                    } else if idx < IDENTITY_COUNT + BASE_STATS.len() {
                                        let stat = BASE_STATS[idx - IDENTITY_COUNT].clone();
                                        if app.args.hidden_base_stats.contains(&stat) {
                                            app.args.hidden_base_stats.retain(|s| s != &stat);
                                        } else {
                                            app.args.hidden_base_stats.push(stat);
                                        }
                                    } else {
                                        let extra_idx = idx - IDENTITY_COUNT - BASE_STATS.len();
                                        let stat = crate::cli::EXTRA_STAT_ALL[extra_idx].clone();
                                        // Mirrors the draw dispatch: draw_single_ui runs only when
                                        // no fullscreen view is covering it.
                                        let single_view_active = app.args.single && !app.args.fullscreen
                                            && !app.fullscreen_all && app.fullscreen_target.is_none();
                                        if stat == crate::cli::ExtraStat::Status && single_view_active {
                                            // The single view keeps its own status flag (on by default)
                                            // so this doesn't add a status column to the list view.
                                            app.args.single_status = !app.args.single_status;
                                        } else if app.args.extra_stats.contains(&stat) {
                                            app.args.extra_stats.retain(|s| s != &stat);
                                        } else {
                                            app.args.extra_stats.push(stat);
                                            crate::cli::sort_extra_stats(&mut app.args.extra_stats);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        DialogMode::ViewPicker { cursor } => {
                            let n = VIEW_PICKER_ORDER.len();
                            macro_rules! enter_view_at {
                                ($picker_cursor:expr) => {
                                    let id = VIEW_PICKER_ORDER.get($picker_cursor).copied().unwrap_or(0);
                                    app.enter_view_id(id)?;
                                    // The picker stays open over the list/single view; make room for it.
                                    if id == 10 || id == 9 { app.tui.ensure_dialog_space((HELP_VIEWS.len() as u16) + 9)?; }
                                }
                            }
                            match code {
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('v') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                    let c = *cursor;
                                    enter_view_at!(c);
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    *cursor = (*cursor + 1) % n;
                                    let c = *cursor;
                                    enter_view_at!(c);
                                }
                                KeyCode::Char('0') => {
                                    let id = 10;
                                    *cursor = VIEW_PICKER_ORDER.iter().position(|&i| i == id).unwrap_or(0);
                                    app.enter_view_id(id)?;
                                    if id == 10 || id == 9 { app.tui.ensure_dialog_space((HELP_VIEWS.len() as u16) + 9)?; }
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Char(ch @ '1'..='9') => {
                                    // Digit shortcuts use the global hotkey mapping (VIEW_DISPLAY_ORDER),
                                    // which matches the picker's on-screen order after the '0' slot.
                                    let display_c = (ch as usize) - ('1' as usize);
                                    let id = VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0);
                                    *cursor = VIEW_PICKER_ORDER.iter().position(|&i| i == id).unwrap_or(0);
                                    app.enter_view_id(id)?;
                                    if id == 10 || id == 9 { app.tui.ensure_dialog_space((HELP_VIEWS.len() as u16) + 9)?; }
                                    app.dialog = DialogMode::None;
                                }
                                _ => {}
                            }
                        }
                        DialogMode::SortPicker { cursor } => {
                            let n = HELP_SORTS.len();
                            macro_rules! apply_sort_at {
                                ($idx:expr) => {
                                    app.sorting.set_mode(sort_mode_at_idx($idx), Instant::now());
                                }
                            }
                            match code {
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('s') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Char('r') => {
                                    app.args.reverse_sort = !app.args.reverse_sort;
                                    app.sorting.run_next_tick(Instant::now());
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                    let c = *cursor;
                                    apply_sort_at!(c);
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    *cursor = (*cursor + 1) % n;
                                    let c = *cursor;
                                    apply_sort_at!(c);
                                }
                                _ => {}
                            }
                        }
                        DialogMode::ThemePicker { cursor } => {
                            match code {
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('t') => {
                                    app.dialog = DialogMode::None;
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    let n = HELP_THEMES.len();
                                    *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                    app.args.theme_name = ThemeName::at_idx(*cursor);
                                    app.args.theme = app.args.theme_name.to_theme();
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    let n = HELP_THEMES.len();
                                    *cursor = (*cursor + 1) % n;
                                    app.args.theme_name = ThemeName::at_idx(*cursor);
                                    app.args.theme = app.args.theme_name.to_theme();
                                }
                                _ => {}
                            }
                        }
                        DialogMode::AxisPicker { cursor, field } => {
                            let n = AxisMetric::ALL.len();
                            if let Some(sc) = app.saver.as_mut().and_then(Screensaver::scatter_mut) {
                                match code {
                                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('a') => {
                                        app.dialog = DialogMode::None;
                                    }
                                    KeyCode::Up | KeyCode::Char('k') => {
                                        *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                        let m = AxisMetric::ALL[*cursor];
                                        match field { AxisField::X => sc.set_x_axis(m), AxisField::Y => sc.set_y_axis(m) }
                                    }
                                    KeyCode::Down | KeyCode::Char('j') => {
                                        *cursor = (*cursor + 1) % n;
                                        let m = AxisMetric::ALL[*cursor];
                                        match field { AxisField::X => sc.set_x_axis(m), AxisField::Y => sc.set_y_axis(m) }
                                    }
                                    KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                                        *field = match field { AxisField::X => AxisField::Y, AxisField::Y => AxisField::X };
                                        let current = match field { AxisField::X => sc.x_axis, AxisField::Y => sc.y_axis };
                                        *cursor = AxisMetric::ALL.iter().position(|&m| m == current).unwrap_or(0);
                                    }
                                    KeyCode::Char('l') => { sc.toggle_log_x(); }
                                    _ => {}
                                }
                            } else {
                                app.dialog = DialogMode::None;
                            }
                        }
                        DialogMode::ScalePicker(picker) => {
                            let out = picker.handle_key(code);
                            if let Some(v) = out.set {
                                if app.args.max_range != v {
                                    app.args.max_range = v;
                                    app.scale.user_changed();
                                }
                            }
                            if out.close { app.dialog = DialogMode::None; }
                        }
                        DialogMode::SpanPicker(picker) => {
                            let out = picker.handle_key(code);
                            if let Some(v) = out.set {
                                app.args.span = v;
                                // Only ever grows here, so previewing a shorter
                                // span never throws away samples.
                                app.graph_max_entries = app.graph_max_entries.max(app.args.graph_history_cap());
                            }
                            if out.close { app.dialog = DialogMode::None; }
                        }
                        DialogMode::MetricPicker { cursor } => {
                            let n = AxisMetric::ALL.len();
                            if app.saver.as_ref().is_some_and(|s| s.metric().is_some()) {
                                match code {
                                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('a') => {
                                        app.dialog = DialogMode::None;
                                    }
                                    KeyCode::Up | KeyCode::Char('k') => {
                                        *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                        let m = AxisMetric::ALL[*cursor];
                                        if let Some(s) = app.saver.as_mut() { s.set_metric(m); }
                                    }
                                    KeyCode::Down | KeyCode::Char('j') => {
                                        *cursor = (*cursor + 1) % n;
                                        let m = AxisMetric::ALL[*cursor];
                                        if let Some(s) = app.saver.as_mut() { s.set_metric(m); }
                                    }
                                    _ => {}
                                }
                            } else {
                                app.dialog = DialogMode::None;
                            }
                        }
                        DialogMode::None => {
                            // q/Esc from fullscreen: quit without leaving fullscreen first
                            if (app.fullscreen_target.is_some() || app.fullscreen_all)
                                && matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
                                    break;
                                }
                            match code {
                                // NB: Ctrl-C / Ctrl-Q are handled globally above (quit + keep
                                // display); only plain q/Esc need handling here.
                                KeyCode::Char('q') | KeyCode::Esc => break,
                                KeyCode::Char(' ') => {
                                    app.frozen = !app.frozen;
                                    app.tui.ensure_dialog_space(3)?;
                                    if app.frozen {
                                        app.states_snapshot = app.states.clone();
                                        app.saver_snapshot  = app.saver.clone();
                                    }
                                    app.dialog = DialogMode::FreezeNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(FREEZE_NOTICE_SECS),
                                        now_frozen: app.frozen,
                                    };
                                }
                                KeyCode::Char('v') if !app.states.is_empty() => {
                                    let cursor = view_idx(app.fullscreen_view);
                                    app.tui.ensure_dialog_space((HELP_VIEWS.len() as u16) + 9)?;
                                    app.dialog = DialogMode::ViewPicker { cursor };
                                }
                                KeyCode::Char('V') if !app.states.is_empty() => {
                                    let n = VIEW_PICKER_ORDER.len();
                                    let next = (view_idx(app.fullscreen_view) + 1) % n;
                                    let id = VIEW_PICKER_ORDER.get(next).copied().unwrap_or(0);
                                    app.enter_view_id(id)?;
                                    let (vn, vd) = app.fullscreen_view.notice_label();
                                    app.dialog = DialogMode::ViewNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(VIEW_NOTICE_SECS),
                                        view_name: vn, view_desc: vd,
                                    };
                                }
                                KeyCode::Char('h') | KeyCode::Enter => {
                                    if !app.tui.in_alt_screen() {
                                        let sn = match app.sorting.mode() { SortMode::None => "n/a", _ => "name" };
                                        let vn = app.fullscreen_view.notice_label().0;
                                        let ideal_h = help_dialog_ideal_height(vn, sn);
                                        let term_h  = term_size().1;
                                        app.tui.ensure_dialog_space(ideal_h.min(term_h))?;
                                    }
                                    app.dialog = DialogMode::Help { page: 0, scroll: 0, dismiss_at: std::time::Instant::now() + Duration::from_secs(HELP_DISMISS_SECS), logo: LogoAnim::new(), cursor: 0, sub_menu: None, collapsed: [false; 3] };
                                }
                                KeyCode::Char('e') => {
                                    app.tui.ensure_dialog_space(term_size().1)?;
                                    app.dialog = DialogMode::Explain { scroll: 0 };
                                }
                                // Undocumented: about screen (logo, build version, effective command line).
                                KeyCode::Char('A') => {
                                    let rt = crate::session::RuntimeSettings {
                                        view: view_cli_name(app.fullscreen_view),
                                        sort: app.sorting.mode().as_str(),
                                        keys: app.show_col_keys,
                                    };
                                    let command = crate::session::effective_command(&app.args, &rt);
                                    if !app.tui.in_alt_screen() {
                                        let (term_w, term_h) = term_size();
                                        let need = about_dialog_height(&command, &app.args.input_files, term_w, app.args.ascii, &app.args.theme) + LogoAnim::HEIGHT + 1;
                                        app.tui.ensure_dialog_space(need.min(term_h))?;
                                    }
                                    app.dialog = DialogMode::About { logo: LogoAnim::new(), command };
                                }

                                KeyCode::Char('s') if app.states.len() > 1 => {
                                    let cursor = sort_idx(app.sorting.mode());
                                    app.tui.ensure_dialog_space((HELP_SORTS.len() as u16) + 5)?;
                                    app.dialog = DialogMode::SortPicker { cursor };
                                }
                                KeyCode::Char('S') if app.states.len() > 1 => {
                                    let n = HELP_SORTS.len();
                                    let idx = (sort_idx(app.sorting.mode()) + 1) % n;
                                    app.sorting.set_mode(sort_mode_at_idx(idx), Instant::now());
                                    app.dialog = DialogMode::SortNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(SORT_NOTICE_SECS),
                                        sort_mode: app.sorting.mode().clone(),
                                    };
                                }
                                KeyCode::Char('t') => {
                                    let cursor = HELP_THEMES.iter().position(|&n| n == app.args.theme.name).unwrap_or(0);
                                    app.tui.ensure_dialog_space((HELP_THEMES.len() as u16) + 5)?;
                                    app.dialog = DialogMode::ThemePicker { cursor };
                                }
                                // Shift-T is handled globally above (before dialog routing).
                                KeyCode::Char('y') if crate::ui::dialogs::view_uses_scale(view_cli_name(app.fullscreen_view)) => {
                                    open_scale_picker!();
                                }
                                KeyCode::Char('x') if crate::ui::dialogs::view_uses_span(view_cli_name(app.fullscreen_view)) => {
                                    open_span_picker!();
                                }
                                KeyCode::Char('a') if app.saver.as_ref().is_some_and(|s| s.metric().is_some() || matches!(s, Screensaver::Scatter(_))) => {
                                    if let Some(metric) = app.saver.as_ref().and_then(Screensaver::metric) {
                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == metric).unwrap_or(0);
                                        app.tui.ensure_dialog_space((AxisMetric::ALL.len() as u16) + 6)?;
                                        app.dialog = DialogMode::MetricPicker { cursor };
                                    } else if let Some(Screensaver::Scatter(sc)) = app.saver.as_ref() {
                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == sc.x_axis).unwrap_or(0);
                                        app.tui.ensure_dialog_space((AxisMetric::ALL.len() as u16) + 9)?;
                                        app.dialog = DialogMode::AxisPicker { cursor, field: AxisField::X };
                                    }
                                }
                                KeyCode::Char('i') if app.tui.in_alt_screen() || app.saver.is_some() => {
                                    app.show_headers = !app.show_headers;
                                }
                                KeyCode::Char('c') => {
                                    app.tui.ensure_dialog_space(crate::ui::dialogs::STAT_TOGGLE_DIALOG_H + if app.args.single { 2 } else { 0 })?;
                                    app.dialog = DialogMode::StatColumnToggle {
                                        cursor: 0,
                                        identity: identity_column_states(&app.args, &app.states, &app.mode_labels, &app.targets),
                                    };
                                }
                                KeyCode::Up | KeyCode::Down if crate::ui::dialogs::view_steps_scale(view_cli_name(app.fullscreen_view)) => {
                                    let drawn = app.current_scale(&app.states);
                                    let (changed, notice) = crate::ui::dialogs::step_scale(&mut app.args, drawn, code == KeyCode::Up);
                                    if changed { app.scale.user_changed(); }
                                    app.dialog = DialogMode::AxisNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(AXIS_NOTICE_SECS),
                                        notice,
                                    };
                                }
                                KeyCode::Left | KeyCode::Right if crate::ui::dialogs::view_uses_span(view_cli_name(app.fullscreen_view)) => {
                                    // Older samples are on the left, so Left reaches further back.
                                    let notice = crate::ui::dialogs::step_span(
                                        &mut app.args, view_cli_name(app.fullscreen_view), term_size().0, code == KeyCode::Left,
                                    );
                                    // Only ever grows here, like the 'x' dialog.
                                    app.graph_max_entries = app.graph_max_entries.max(app.args.graph_history_cap());
                                    app.dialog = DialogMode::AxisNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(AXIS_NOTICE_SECS),
                                        notice,
                                    };
                                }
                                KeyCode::Up | KeyCode::Down if app.fullscreen_view == FullscreenView::Single && app.target_count == 1 => {
                                    let disp: &[TargetState] = if app.frozen { &app.states_snapshot[..] } else { &app.states[..] };
                                    let disp_col_widths = compute_col_widths(disp, app.args.is_window(), &app.args.extra_stats, &app.args.hidden_base_stats, app.args.ipv6, &app.args.column_vis, app.args.interval);
                                    let (term_w, term_h) = term_size();
                                    let full_area = ratatui::layout::Rect { x: 0, y: 0, width: term_w, height: term_h };
                                    let max_rows = (single_history_avail(full_area, disp, &app.args, &disp_col_widths) as u16).max(1);
                                    app.args.history_rows = if code == KeyCode::Up {
                                        (app.args.history_rows + 1).min(max_rows)
                                    } else {
                                        app.args.history_rows.saturating_sub(1)
                                    };
                                    // The inline viewport must be resized to make room for
                                    // (or reclaim) the scrolling history rows.
                                    if app.args.single {
                                        app.tui.resize_inline(inline_height(app.target_count, app.show_col_keys, app.args.history_rows))?;
                                    }
                                }
                                KeyCode::Char('k') => {
                                    app.show_col_keys = !app.show_col_keys;
                                    // In list/single mode the inline viewport must be resized to make room
                                    // for (or reclaim) the 2-row col-key header.
                                    if app.args.list || app.args.single {
                                        app.tui.resize_inline(inline_height(app.target_count, app.show_col_keys, 0))?;
                                    }
                                }
                                KeyCode::Char('w') => { open_window_picker!(); }
                                KeyCode::Char('r') if !app.args.no_dns_refresh => {
                                    app.dns.refresh(true, &app.targets, &mut app.states);
                                }
                                KeyCode::Char('d') => {
                                    let view_cli = match app.fullscreen_view {
                                        FullscreenView::List    => Some("list"),
                                        FullscreenView::Single  => Some("single"),
                                        FullscreenView::Graph   => Some("graph"),
                                        FullscreenView::Worm    => Some("worm"),
                                        FullscreenView::Radar   => Some("radar"),
                                        FullscreenView::Ekg     => Some("ekg"),
                                        FullscreenView::Bars    => Some("bars"),
                                        FullscreenView::Cards   => Some("cards"),
                                        FullscreenView::Bubble  => Some("bubble"),
                                        FullscreenView::Scatter => Some("scatter"),
                                        FullscreenView::Pong    => Some("pong"),
                                    };
                                    let sort_cli: &'static str = app.sorting.mode().as_str();
                                    app.tui.ensure_dialog_space(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H)?;
                                    app.dialog = make_save_defaults_dialog(view_cli, app.args.theme.name, sort_cli, app.show_col_keys, app.args.window, app.args.max_range, app.args.span, &app.args.extra_stats);
                                }
                                KeyCode::Char('l') => {
                                    if app.output_file.is_some() {
                                        crate::logfile::write(&format!("output: {} logging stopped", app.output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                        app.output_file = None;
                                    } else {
                                        app.tui.ensure_dialog_space(DIALOG_ROWS)?;
                                        app.dialog = DialogMode::FilenameInput {
                                            format: OutputFormat::Csv,
                                            input: String::new(),
                                        };
                                    }
                                }
                                KeyCode::Char('0') if !app.states.is_empty() => { app.enter_view_id(10)?; }
                                KeyCode::Char(ch @ '1'..='9') if !app.states.is_empty() => {
                                    let display_c = (ch as u8 - b'1') as usize;
                                    app.enter_view_id(VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0))?;
                                }
                                _ => {}
                            }
                        }
                        // FreezeNotice / SortNotice / etc. are pre-cleared above; these arms are
                        // unreachable but required for exhaustiveness.
                        DialogMode::FreezeNotice { .. } => {}
                        DialogMode::SortNotice { .. } => {}
                        DialogMode::ThemeNotice { .. } => {}
                        DialogMode::AxisNotice { .. } => {}
                        DialogMode::ViewNotice { .. } => {}
                    }
                    // Every handled keypress repaints via the centralized scheduler -
                    // this covers dialog navigation, view switches, and toggles alike.
                    needs_frame = true;
            }

            // Probe sent - advance the timeline immediately
            started = start_rx.recv() => {
                let Some(started) = started else { break };
                on_probe_started!(started);
            }

            // Probe result
            msg = rx.recv() => {
                let Some(msg) = msg else { break };

                // Ignore results from tasks whose target has been deleted
                let Some(slot) = app.probes.slot_for(msg.task_id) else { continue };

                let was_drop    = msg.outcome.is_err();
                if !was_drop { app.stats.packets_received += 1; }
                app.stats.bytes_sent     += msg.bytes_sent;
                app.stats.bytes_received += msg.bytes_received;
                app.states[slot].warn_rtt = app.args.warn_rtt; // for the `slow` status grade
                app.states[slot].record_result(msg.seq, msg.outcome, app.args.window, msg.dup);
                if was_drop && app.args.alert { print!("\x07"); }

                if let Some(ref mut f) = app.output_file {
                    f.write_row(
                        &app.states[slot],
                        app.targets[slot].hostname.as_deref(),
                        app.targets[slot].port,
                        &app.targets[slot].mode,
                        msg.seq,
                        msg.dup,
                        msg.outcome,
                    );
                }

                if let (false, Ok(rtt_ms), Some(thresh)) = (was_drop, msg.outcome, app.args.warn_rtt) {
                    if rtt_ms >= thresh {
                        print!("\x07");
                        app.states[slot].threshold_flash = 6;
                    }
                }

                if count_reached!() { break; }
                if deadline_passed && in_flight_drained!() { break; }
            }

            // Initial async resolve result (multi-target startup)
            init_res = init_resolve_rx.recv(), if init_resolves_remaining > 0 => {
                init_resolves_remaining = init_resolves_remaining.saturating_sub(1);
                if let Some(init_res) = init_res {
                    match init_res {
                        InitResolveResult::Err { slots, msg } => {
                            crate::logfile::write(&format!("dns: {}", msg));
                            for slot in &slots {
                                app.states[*slot].resolving = false;
                                app.states[*slot].resolve_error = Some(msg.clone());
                                app.dns.set_never_resolved(*slot, true);
                            }
                            if count_reached!() { break; }
                        }
                        InitResolveResult::Ok { slots, ip, hostname, label } => {
                            // Apply the shared DNS result to every slot that requested it.
                            for &slot in &slots {
                                app.states[slot].resolving = false;
                                if !app.states[slot].custom_label {
                                    app.states[slot].label = label.clone();
                                }
                                app.states[slot].current_ip = Some(ip);
                                *app.targets[slot].ip.lock().unwrap() = ip;
                                app.targets[slot].hostname = hostname.clone();

                                // Spawn probe task for this now-resolved slot.
                                app.probes.start_staggered(slot, &app.targets[slot]);
                            }
                        }
                    }
                }
            }

            // DNS re-resolution tick (per-target check every second)
            _ = resolve_check.tick() => {
                app.dns.refresh(false, &app.targets, &mut app.states);
            }

            // DNS re-resolution result
            res = resolve_rx.recv() => {
                if let Some(r) = res {
                    app.stats.re_resolves += 1;
                    for &i in &r.indices {
                        app.states[i].resolving = false;
                        if let Some(new_ip) = r.new_ip {
                            let old_ip = app.states[i].current_ip;
                            if old_ip != Some(new_ip) {
                                app.states[i].prev_ip        = old_ip;
                                *app.targets[i].ip.lock().unwrap() = new_ip;
                                app.states[i].current_ip     = Some(new_ip);
                                if !app.states[i].custom_label {
                                    app.states[i].label = r.new_label.clone();
                                }
                                app.states[i].last_scale     = 0.0;
                                app.states[i].trail          = VecDeque::new();
                                app.states[i].bar_ema        = 0.0;
                                app.states[i].resolve_notice = 8;
                                if let Some(old_ip) = old_ip {
                                    app.states[i].ip_changes += 1;
                                    app.states[i].ip_changed_at = Some(crate::time::Instant::now());
                                    if let Some(ref host) = app.targets[i].hostname {
                                        crate::logfile::write(&format!(
                                            "dns: '{}' changed from {} to {}", host, old_ip, new_ip
                                        ));
                                    }
                                } else {
                                    // First successful resolution after an initial failure -
                                    app.dns.set_never_resolved(i, false);
                                    // no probe task was ever spawned for this slot, so start one now.
                                    app.probes.start(i, &app.targets[i], Duration::ZERO);
                                }
                            }
                        } else {
                            // Re-resolution failed - restore the error so the UI shows it.
                            if let Some(ref host) = app.targets[i].hostname {
                                app.states[i].resolve_error = Some(format!("cannot resolve '{}'", host));
                                crate::logfile::write(&format!("dns: re-resolve failed for '{}'", host));
                            }
                        }
                    }
                }
            }

            // Graph history tick - independent of probe rate
            _ = graph_ticker.tick(), if !app.frozen => {
                for s in app.states.iter_mut().filter(|s| !s.waiting) {
                    s.flush_to_graph(app.graph_max_entries);
                }
            }

            // Periodic stats log (every 60 seconds)
            _ = stats_ticker.tick() => {
                app.stats.log("stats");
            }

            // Periodic session snapshot (also fires on exit, below the loop)
            _ = session_ticker.tick(), if app.session_ctx.enabled => {
                let _ = app.save_session();
            }

            // Periodic --summary-json snapshot (also fires at startup and exit)
            _ = summary_json_ticker.tick(), if app.args.summary_json.is_some() => {
                app.save_summary_json();
            }

            // UI tick
            _ = ui_ticker.tick() => {
                app.tick_count += 1;
                // Advance fullscreen logo Waiting phase (1 Hz is enough resolution)
                app.fullscreen_logo.tick();
                // Auto-dismiss toast dialogs regardless of frozen state
                if let DialogMode::FreezeNotice { dismiss_at, .. } | DialogMode::SortNotice { dismiss_at, .. } | DialogMode::ThemeNotice { dismiss_at, .. } | DialogMode::AxisNotice { dismiss_at, .. } | DialogMode::ViewNotice { dismiss_at, .. } = &mut app.dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        app.dialog = DialogMode::None;
                    }
                }

                if app.frozen { continue; }
                // Auto-dismiss timed warning
                if let DialogMode::Warning { dismiss_at, .. } = &app.dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        app.dialog = DialogMode::None;
                    }
                }
                // Auto-dismiss help after countdown
                if let DialogMode::Help { dismiss_at, logo, .. } = &mut app.dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        logo.start_draw_out();
                    }
                }
                sync_and_tick_scale_anim(&mut app.states);

                // Age samples out of the stats window even when no results are
                // arriving (a target that's down only produces a drop per timeout).
                {
                    let now = Instant::now();
                    for s in app.states.iter_mut() {
                        s.expire_window_and_regrade(now, app.args.window);
                    }
                }

                // Periodic sort pass (multi-target only; runs when due).
                app.sorting.tick(&app.states, &app.targets, app.args.reverse_sort, app.args.is_window(), Instant::now());

                // Update EMA and trail
                let shared_scale = app.current_scale(&app.states);
                for state in app.states.iter_mut() {
                    if !state.waiting && !state.last_was_drop && state.last_rtt > 0.0 && shared_scale > 0.0 {
                        const EMA_ALPHA: f64 = 0.3;
                        state.bar_ema = if state.bar_ema <= 0.0 {
                            state.last_rtt
                        } else {
                            EMA_ALPHA * state.last_rtt + (1.0 - EMA_ALPHA) * state.bar_ema
                        };
                        let frac = (state.bar_ema / shared_scale).clamp(0.0, 1.0) as f32;
                        state.trail.push_front(frac);
                        if state.trail.len() > 12 { state.trail.pop_back(); }
                    }
                }

                // Request a 1 Hz frame only when the fast cadence isn't running;
                // while it is, the fast ticker owns frame pacing and an extra
                // draw here would collide with its next frame.
                if !app.fast_mode_active() { needs_frame = true; }
            }

            // Fast tick (~200 ms) - drives screensaver animation stepping, dialog
            // countdowns, and the fast frame cadence while fast_mode_active holds.
            _ = fast_ticker.tick(), if app.fast_mode_active() => {
                // Auto-dismiss toast dialogs regardless of frozen state
                if let DialogMode::FreezeNotice { dismiss_at, .. } | DialogMode::SortNotice { dismiss_at, .. } | DialogMode::ThemeNotice { dismiss_at, .. } | DialogMode::AxisNotice { dismiss_at, .. } | DialogMode::ViewNotice { dismiss_at, .. } = &mut app.dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        app.dialog = DialogMode::None;
                    }
                }
                // Tick logo animation and close help when draw-out completes
                if let DialogMode::Help { logo, .. } = &mut app.dialog {
                    logo.tick();
                    if logo.is_done() {
                        app.dialog = DialogMode::None;
                    }
                }
                if let DialogMode::About { logo, .. } = &mut app.dialog {
                    logo.tick();
                }
                // Tick the fullscreen ambient logo
                app.fullscreen_logo.tick();
                // Expire the graph dissolve animation in every view, so the flag
                // can't stay armed (and pin the fast cadence) in screensaver modes.
                // The frame this tick requests (below) is what starts a scale
                // change that was queued behind the animation that just ended.
                if !app.frozen { scale::expire_graph_anims(&mut app.states, Instant::now()); }

                // Advance whichever screensaver is active; rendering happens in
                // App::render below using the same animation-locked scale.
                if !app.frozen {
                    let shared_scale = app.current_scale(&app.states);
                    if let Some(sv) = app.saver.as_mut() {
                        sv.step(&screensaver::StepCtx {
                            states:        &app.states,
                            args:          &app.args,
                            term:          term_size(),
                            show_headers: app.show_headers,
                            show_col_keys: app.show_col_keys,
                            shared_scale,
                            sort_mode:     app.sorting.mode(),
                        });
                    }
                }

                needs_frame = true;
            }
        }

        // Centralized frame scheduler: at most one draw per loop iteration,
        // requested by whichever branch changed visible state.
        if needs_frame {
            needs_frame = false;
            app.render()?;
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
    if let Some(sig @ crate::signals::Signal::Hup) = exit_signal {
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
    let inline_viewport_top = if !app.tui.in_alt_screen() && (keep_display || single_only_session) {
        final_frame.area.y
    } else {
        0
    };
    // How many rows the rendered frame actually fills, measured from the buffer rather
    // than from `viewport_h`.  The inline viewport gets permanently expanded by
    // `ensure_dialog_space` the first time any dialog opens and is never shrunk back, so
    // `viewport_h` overstates the visible content height.  Using it to position the summary
    // left a block of blank lines between the list and the summary ("lots of linefeeds").
    let inline_content_rows = if !app.tui.in_alt_screen() && keep_display {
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
            let clear_from = if keep_display {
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
            if keep_display {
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
            if keep_display {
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
    process::exit(exit_signal.map_or(0, |s| s.exit_code()));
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
