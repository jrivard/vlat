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
use ratatui::{backend::CrosstermBackend, Terminal, TerminalOptions, Viewport};
use std::{
    collections::{HashMap, VecDeque},
    io, process,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, watch},
    time,
};

/// Discard any keystrokes still queued in the console's input buffer (e.g. the
/// Enter that launched vlat) before the raw-mode event loop starts reading -
/// otherwise they surface as the app's first "keypress" immediately on start.
#[cfg(target_os = "windows")]
fn flush_console_input() {
    use windows_sys::Win32::System::Console::{
        FlushConsoleInputBuffer, GetStdHandle, STD_INPUT_HANDLE,
    };
    unsafe {
        let h = GetStdHandle(STD_INPUT_HANDLE);
        let _ = FlushConsoleInputBuffer(h);
    }
}

#[cfg(not(target_os = "windows"))]
fn flush_console_input() {}

use crate::{
    cli::{Args, OutputFormat, PingMode, SortMode, ThemeName, ViewMode},
    constants::{
        AXIS_NOTICE_SECS, DIALOG_ROWS, FAST_TICK_MS, FREEZE_NOTICE_SECS, HELP_DISMISS_SECS,
        SORT_NOTICE_SECS, THEME_NOTICE_SECS, UI_TICK_MS, VIEW_NOTICE_SECS, WARNING_DISMISS_SECS,
    },
    output::{detect_format, open_csv, open_json, write_summary_json_snapshot, OutputFile},
    probe::{
        setup_icmp, spawn_demo_task, spawn_probe_task, IcmpDupTracker, TlsConfig, TlsVerify,
        TlsVersion,
    },
    resolver::{
        build_dns_resolver, expand_dual_stack, expand_target_specs, fire_resolve, ip_prefs,
        parse_and_resolve, parse_target_spec, resolve_ip, DnsResolver,
    },
    state::TargetState,
    types::{InitResolveResult, ProbeResult, ProbeStarted, ResolveResult},
    ui::dialogs::{about_dialog_height, item_section, nav_skip},
    ui::{
        compute_col_widths, compute_scale, draw_fullscreen_multi_ui, draw_fullscreen_ui,
        draw_list_ui, draw_single_ui, explain_max_scroll, help_dialog_ideal_height,
        help_menu_items, min_size, render_ambient_logo, single_history_avail, AxisField,
        AxisMetric, ColWidthsStabilizer, DialogMode, HelpItem, HelpSubMenu, LogoAnim, ViewCtx,
        HELP_SORTS, HELP_THEMES, HELP_VIEWS, VIEW_DISPLAY_ORDER, VIEW_PICKER_ORDER,
    },
};

mod scale;
mod screensaver;
mod targets;

use screensaver::Screensaver;
use targets::TargetConfig;

fn term_size() -> (u16, u16) {
    terminal::size().unwrap_or((80, 24))
}

/// CLI name of the current view, for session saving.
fn view_cli_name(view: FullscreenView) -> &'static str {
    match view {
        FullscreenView::List => "list",
        FullscreenView::Single => "single",
        FullscreenView::Graph => "graph",
        FullscreenView::Worm => "worm",
        FullscreenView::Radar => "radar",
        FullscreenView::Ekg => "ekg",
        FullscreenView::Bars => "bars",
        FullscreenView::Cards => "cards",
        FullscreenView::Bubble => "bubble",
        FullscreenView::Scatter => "scatter",
        FullscreenView::Pong => "pong",
    }
}

fn view_idx(view: FullscreenView) -> usize {
    let help_idx = match view {
        // List and single share the picker's merged slot (help_idx 10 - see
        // VIEW_PICKER_ORDER in ui/dialogs.rs), so both look it up the same way.
        FullscreenView::List => 10,
        FullscreenView::Single => 10,
        FullscreenView::Graph => 1,
        FullscreenView::Worm => 2,
        FullscreenView::Radar => 3,
        FullscreenView::Ekg => 4,
        FullscreenView::Bars => 5,
        FullscreenView::Cards => 6,
        FullscreenView::Bubble => 7,
        FullscreenView::Scatter => 8,
        FullscreenView::Pong => 9,
    };
    VIEW_PICKER_ORDER
        .iter()
        .position(|&i| i == help_idx)
        .unwrap_or(0)
}

fn sort_idx(mode: &SortMode) -> usize {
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

fn sort_mode_at_idx(idx: usize) -> SortMode {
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

#[cfg(unix)]
fn is_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(unix))]
fn is_elevated() -> bool {
    false
}

/// Decide whether this run's exec targets may start, from the target specs
/// alone so it can be called before any probe exists.  `Ok(true)` means they
/// may, but need the startup warning; `Err` is the message to exit with.
fn check_exec_privileges(args: &Args, elevated: bool) -> Result<bool, &'static str> {
    // --demo ignores the target list and never runs commands.  A spec that
    // doesn't parse can't start a probe; target setup reports its error.
    let has_exec = !args.demo
        && args
            .targets
            .iter()
            .any(|spec| parse_target_spec(spec, args).is_ok_and(|p| p.mode == PingMode::Exec));
    if !has_exec || !elevated {
        return Ok(false);
    }
    if args.allow_elevated_exec {
        return Ok(true);
    }
    Err("error: exec probes cannot run as root.
       Shell commands from your config would execute with root privileges.
       Pass --allow-elevated-exec to override (a startup warning will be shown).")
}

#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
enum FullscreenView {
    List,
    Single,
    Graph,
    Worm,
    Radar,
    Ekg,
    Bars,
    Cards,
    Pong,
    Bubble,
    Scatter,
}

impl FullscreenView {
    fn notice_label(&self) -> (&'static str, &'static str) {
        match self {
            FullscreenView::List => ("list", "one line per target, no graph"),
            FullscreenView::Single => ("single", "detailed view for one target"),
            FullscreenView::Graph => ("graph", "fullscreen area graph"),
            FullscreenView::Worm => ("worm", "worm screensaver"),
            FullscreenView::Radar => ("radar", "radar sweep"),
            FullscreenView::Ekg => ("ekg", "EKG monitor"),
            FullscreenView::Bars => ("bars", "vertical bar chart"),
            FullscreenView::Cards => ("cards", "grid of per-target panels"),
            FullscreenView::Pong => ("pong", "pong"),
            FullscreenView::Bubble => ("bubble", "floating latency bubbles"),
            FullscreenView::Scatter => ("scatter", "scatter plot: avg RTT vs loss (a: pick axes)"),
        }
    }
}

fn eff_interval(ov: Option<u64>, global: u64) -> u64 {
    ov.unwrap_or(global)
}
fn eff_timeout(ov: Option<f64>, global: f64) -> f64 {
    ov.unwrap_or(global)
}
fn eff_resolve(no_dns_refresh: bool, ov: Option<u64>, global: u64) -> u64 {
    if no_dns_refresh {
        0
    } else {
        ov.unwrap_or(global)
    }
}

/// Startup error for when a target needs ICMP but raw sockets can't be opened.
/// vlat never silently swaps ICMP for UDP, so tell the user how to get ICMP
/// working or how to pick a different probe mode explicitly.
///
/// `icmp_targets` holds `(spec, host)` pairs; the first host seeds the examples.
fn print_icmp_unavailable_error(reason: &str, icmp_targets: &[(String, String)]) {
    use std::io::IsTerminal;
    // Wrap to the terminal width; when stderr is redirected, don't wrap at all.
    let width = if std::io::stderr().is_terminal() {
        term_size().0 as usize
    } else {
        usize::MAX
    };
    for line in icmp_unavailable_lines(reason, icmp_targets, width) {
        eprintln!("{}", line);
    }
}

/// Build the ICMP-unavailable error text wrapped to `width` columns.  Prose is
/// word-wrapped with a hanging indent; commands are never split (they must stay
/// copy-pasteable), and switch from `cmd   # note` columns to a stacked
/// `# note` / `cmd` layout when the columns would not fit.
#[expect(clippy::too_many_lines)]
fn icmp_unavailable_lines(
    reason: &str,
    icmp_targets: &[(String, String)],
    width: usize,
) -> Vec<String> {
    const MAX_LISTED: usize = 5;
    let mut out = Vec::new();
    let prose = |out: &mut Vec<String>, first: &str, rest: &str, text: &str| {
        let avail = width.saturating_sub(first.chars().count()).max(20);
        for (i, l) in crate::ui::labels::wrap_text(text, avail)
            .into_iter()
            .enumerate()
        {
            out.push(format!("{}{}", if i == 0 { first } else { rest }, l));
        }
    };

    let mut listed = icmp_targets
        .iter()
        .take(MAX_LISTED)
        .map(|(spec, _)| spec.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if icmp_targets.len() > MAX_LISTED {
        listed.push_str(&format!(", ... ({} more)", icmp_targets.len() - MAX_LISTED));
    }
    let host = icmp_targets
        .first()
        .map(|(_, h)| h.as_str())
        .unwrap_or("example.net");
    // IPv6 literals need brackets in URL form.
    let url_host = if host.contains(':') {
        format!("[{}]", host)
    } else {
        host.to_string()
    };

    prose(
        &mut out,
        "error: ",
        "  ",
        &format!("ICMP is unavailable ({})", reason),
    );
    prose(
        &mut out,
        "  ",
        "  ",
        "ICMP is the default probe mode and needs root, CAP_NET_RAW, or (Linux) unprivileged ping.",
    );
    prose(&mut out, "  target(s) using ICMP: ", "    ", &listed);

    let fixes = [
        (
            "sudo setcap cap_net_raw+ep $(which vlat)".to_string(),
            "grant raw-socket capability once (Linux)",
        ),
        (
            "sudo sysctl -w net.ipv4.ping_group_range=\"0 2147483647\"".to_string(),
            "or allow unprivileged ping (Linux)",
        ),
        (
            "sudo vlat ...".to_string(),
            "or run as root / Administrator",
        ),
    ];
    let modes = [
        (format!("vlat --mode udp {}", host), "all targets via UDP"),
        (format!("vlat udp://{}", url_host), "one target via UDP"),
        (
            format!("vlat tcp://{}:443", url_host),
            "one target via TCP connect",
        ),
    ];
    let cmd_w = fixes
        .iter()
        .chain(modes.iter())
        .map(|(c, _)| c.chars().count())
        .max()
        .unwrap_or(0);
    let note_w = fixes
        .iter()
        .chain(modes.iter())
        .map(|(_, n)| n.chars().count())
        .max()
        .unwrap_or(0);
    let columns = 4 + cmd_w + 5 + note_w <= width;
    let commands = |out: &mut Vec<String>, rows: &[(String, &str)]| {
        for (cmd, note) in rows {
            if columns {
                out.push(format!("    {:<w$}   # {}", cmd, note, w = cmd_w));
            } else {
                let avail = width.saturating_sub(6).max(20);
                for l in crate::ui::labels::wrap_text(note, avail) {
                    out.push(format!("    # {}", l));
                }
                out.push(format!("    {}", cmd));
            }
        }
    };

    out.push(String::new());
    out.push("  to enable ICMP:".to_string());
    commands(&mut out, &fixes);
    out.push(String::new());
    prose(
        &mut out,
        "  ",
        "  ",
        "or choose a probe mode that needs no privileges:",
    );
    commands(&mut out, &modes);
    out.push(String::new());
    prose(
        &mut out,
        "  more info: ",
        "    ",
        "vlat --explain (probe modes, ICMP permissions)",
    );
    out
}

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

fn writable_config_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("VLAT_CONFIG") {
        return std::path::PathBuf::from(p);
    }
    crate::paths::xdg_config_dir().join("vlat").join("defaults")
}

struct DefaultsFileData {
    view: Option<String>,
    theme: Option<String>,
    sort: Option<String>,
    keys: Option<String>,
    window: Option<String>,
    scale: Option<f64>,
    span: Option<u64>,
    columns: Option<String>,
}

fn read_defaults_file(path: &std::path::Path) -> DefaultsFileData {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => {
            return DefaultsFileData {
                view: None,
                theme: None,
                sort: None,
                keys: None,
                window: None,
                scale: None,
                span: None,
                columns: None,
            }
        }
    };
    let mut d = DefaultsFileData {
        view: None,
        theme: None,
        sort: None,
        keys: None,
        window: None,
        scale: None,
        span: None,
        columns: None,
    };
    for line in content.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(2, |c: char| c.is_whitespace() || c == '=');
        let key = parts.next().unwrap_or("");
        let val = parts.next().unwrap_or("").to_string();
        match key {
            "--view" => {
                d.view = Some(val);
            }
            "--theme" => {
                d.theme = Some(val);
            }
            "--sort" => {
                d.sort = Some(val);
            }
            "--keys" => {
                d.keys = Some(val);
            }
            "--window" => {
                d.window = Some(val);
            }
            "--max-range" => {
                d.scale = crate::ui::dialogs::parse_scale_input(&val);
            }
            "--span" => {
                d.span = crate::cli::parse_duration_ms(val.trim())
                    .ok()
                    .map(|ms| ms / 1000);
            }
            "--columns" => {
                d.columns = Some(val);
            }
            _ => {}
        }
    }
    d
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn write_defaults_file(
    path: &std::path::Path,
    view: Option<&str>,
    theme: &str,
    sort: &str,
    keys: bool,
    window: u64,
    scale: Option<f64>,
    span: Option<u64>,
    cols: &str,
    save_view: Option<bool>,
    save_theme: Option<bool>,
    save_sort: Option<bool>,
    save_keys: Option<bool>,
    save_window: Option<bool>,
    save_scale: Option<bool>,
    save_span: Option<bool>,
    save_cols: Option<bool>,
) -> Result<(), String> {
    // Auto is the default for --max-range and --span: saving it means taking the key out.
    let save_scale = if save_scale == Some(true) && scale.is_none() {
        Some(false)
    } else {
        save_scale
    };
    let save_span = if save_span == Some(true) && span.is_none() {
        Some(false)
    } else {
        save_span
    };
    let span_line = |v: u64| format!("--span={}", crate::cli::format_window_hms(v));
    let scale_line = |v: f64| {
        format!(
            "--max-range={}",
            if v.fract() == 0.0 {
                format!("{:.0}", v)
            } else {
                v.to_string()
            }
        )
    };
    // Some(true) = write current value, None = leave unchanged, Some(false) = delete key
    let existing = if path.exists() {
        std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read '{}': {}", path.display(), e))?
    } else {
        String::new()
    };

    let mut new_lines: Vec<String> = Vec::new();
    let mut view_written = false;
    let mut theme_written = false;
    let mut sort_written = false;
    let mut keys_written = false;
    let mut window_written = false;
    let mut scale_written = false;
    let mut span_written = false;
    let mut cols_written = false;

    for ln in existing.lines() {
        let trimmed = ln.trim();
        let key = trimmed
            .split(|c: char| c.is_whitespace() || c == '=')
            .next()
            .unwrap_or("");
        macro_rules! handle_key {
            ($action:expr, $written:expr, $new_val:expr) => {
                match $action {
                    Some(true) => {
                        if !$written {
                            new_lines.push($new_val);
                            $written = true;
                        }
                        // drop duplicates
                    }
                    None => {
                        new_lines.push(ln.to_string());
                    }
                    Some(false) => { /* clear: drop the line */ }
                }
            };
        }
        match key {
            "--view" => handle_key!(
                save_view,
                view_written,
                format!("--view={}", view.unwrap_or(""))
            ),
            "--theme" => handle_key!(save_theme, theme_written, format!("--theme={}", theme)),
            "--sort" => handle_key!(save_sort, sort_written, format!("--sort={}", sort)),
            "--keys" => handle_key!(save_keys, keys_written, format!("--keys={}", keys)),
            "--window" => handle_key!(
                save_window,
                window_written,
                format!("--window={}", crate::cli::format_window_hms(window))
            ),
            "--max-range" => {
                handle_key!(save_scale, scale_written, scale_line(scale.unwrap_or(0.0)))
            }
            "--span" => handle_key!(save_span, span_written, span_line(span.unwrap_or(0))),
            "--columns" => handle_key!(save_cols, cols_written, format!("--columns={}", cols)),
            _ => {
                new_lines.push(ln.to_string());
            }
        }
    }

    if save_view == Some(true) {
        if let Some(v) = view {
            if !view_written {
                new_lines.push(format!("--view={}", v));
            }
        }
    }
    if save_theme == Some(true) && !theme_written {
        new_lines.push(format!("--theme={}", theme));
    }
    if save_sort == Some(true) && !sort_written {
        new_lines.push(format!("--sort={}", sort));
    }
    if save_keys == Some(true) && !keys_written {
        new_lines.push(format!("--keys={}", keys));
    }
    if save_window == Some(true) && !window_written {
        new_lines.push(format!(
            "--window={}",
            crate::cli::format_window_hms(window)
        ));
    }
    if save_scale == Some(true) && !scale_written {
        if let Some(v) = scale {
            new_lines.push(scale_line(v));
        }
    }
    if save_span == Some(true) && !span_written {
        if let Some(v) = span {
            new_lines.push(span_line(v));
        }
    }
    if save_cols == Some(true) && !cols_written {
        new_lines.push(format!("--columns={}", cols));
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create '{}': {}", parent.display(), e))?;
        }
    }

    let content = new_lines.join("\n") + "\n";
    std::fs::write(path, &content).map_err(|e| format!("cannot write '{}': {}", path.display(), e))
}

fn extra_stat_cli_name(stat: &crate::cli::ExtraStat) -> &'static str {
    use crate::cli::ExtraStat;
    match stat {
        ExtraStat::Mtr => "mtr",
        ExtraStat::Std => "std",
        ExtraStat::P01 => "p01",
        ExtraStat::P10 => "p10",
        ExtraStat::P50 => "p50",
        ExtraStat::P95 => "p95",
        ExtraStat::P99 => "p99",
        ExtraStat::Cv => "cv",
        ExtraStat::Srtt => "srtt",
        ExtraStat::Seen => "seen",
        ExtraStat::Lost => "lost",
        ExtraStat::Recent => "recent",
        ExtraStat::Bar => "bar",
        ExtraStat::Status => "status",
        ExtraStat::Quality => "quality",
        ExtraStat::Jitpct => "jitpct",
        ExtraStat::Loss => "loss",
        ExtraStat::Events => "events",
        _ => "?",
    }
}

fn make_save_defaults_dialog(
    view_cli: Option<&'static str>,
    theme_name: &'static str,
    sort_cli: &'static str,
    show_col_keys: bool,
    window_secs: u64,
    max_range: Option<f64>,
    span_secs: Option<u64>,
    extra_stats: &[crate::cli::ExtraStat],
) -> crate::ui::dialogs::DialogMode {
    let config_path = writable_config_path();
    let f = read_defaults_file(&config_path);
    let has_view = view_cli.is_some();

    // Build CLI string for current extra_stats
    let cols_cli = if extra_stats.is_empty() {
        "none".to_string()
    } else {
        extra_stats
            .iter()
            .map(extra_stat_cli_name)
            .collect::<Vec<_>>()
            .join(",")
    };

    // Delta from the default set
    let default_cols = crate::cli::default_extra_stats();
    let mut delta_parts: Vec<String> = Vec::new();
    for stat in &default_cols {
        if !extra_stats.contains(stat) {
            delta_parts.push(format!("-{}", extra_stat_cli_name(stat)));
        }
    }
    for stat in extra_stats {
        if !default_cols.contains(stat) {
            delta_parts.push(format!("+{}", extra_stat_cli_name(stat)));
        }
    }
    let cols_delta = if delta_parts.is_empty() {
        "default".to_string()
    } else {
        delta_parts.join(" ")
    };

    crate::ui::dialogs::DialogMode::SaveDefaults {
        view_name: view_cli,
        theme_name,
        sort_name: sort_cli,
        config_path: config_path.display().to_string(),
        save_view: None,
        save_theme: None,
        save_sort: None,
        save_keys: None,
        save_window: None,
        save_scale: None,
        save_span: None,
        save_cols: None,
        cursor: if has_view { 0 } else { 1 },
        keys_current: show_col_keys,
        window_current: window_secs,
        scale_current: max_range,
        span_current: span_secs,
        cols_delta,
        cols_cli,
        file_view: f.view,
        file_theme: f.theme,
        file_sort: f.sort,
        file_keys: f.keys,
        file_window: f.window,
        file_scale: f.scale,
        file_span: f.span,
        file_cols: f.columns,
    }
}

#[expect(clippy::too_many_lines)]
pub async fn run(
    mut args: Args,
    session_ctx: crate::session::SessionCtx,
) -> Result<(), Box<dyn std::error::Error>> {
    // Expand any IP range (`192.168.1.1-20`) or CIDR (`192.168.1.0/24`) target specs
    // into their individual hosts before anything else looks at args.targets.
    args.targets = expand_target_specs(&args.targets).map_err(|e| format!("error: {}", e))?;
    if args.dual_stack {
        args.targets =
            expand_dual_stack(&args.targets, &args).map_err(|e| format!("error: {}", e))?;
    }
    if args.targets.len() > crate::constants::MAX_TARGETS {
        eprintln!(
            "error: {} targets requested, vlat allows at most {}",
            args.targets.len(),
            crate::constants::MAX_TARGETS
        );
        eprintln!("  narrow the range/CIDR block or split targets across multiple runs");
        process::exit(1);
    }

    // Validate and parse the optional bind address up front
    let bind_ip: Option<std::net::IpAddr> = match &args.bind_addr {
        Some(s) => Some(
            s.parse()
                .map_err(|_| format!("invalid bind address: '{}'", s))?,
        ),
        None => None,
    };

    // Build custom DNS resolver if --dns-server was specified; fail fast on bad spec.
    let custom_dns_resolver: Option<DnsResolver> = if let Some(ref server) = args.dns_server {
        Some(
            build_dns_resolver(server)
                .await
                .map_err(|e| format!("--dns-server '{}': {}", server, e))?,
        )
    } else {
        None
    };

    // --demo runs synthetic targets (see crate::demo) instead of real ones -
    // no demo task ever uses a raw socket, so skip the ICMP capability probe.
    let demo_count: Option<usize> = args.demo.then(|| args.demo_count.unwrap_or(5));
    let target_count = demo_count.unwrap_or(args.targets.len());

    // Open raw ICMP sockets only if some target actually probes with ICMP (the
    // default mode).  There is no UDP fallback: if ICMP is needed but
    // unavailable, exit with an error explaining how to fix it.
    let icmp_targets: Vec<(String, String)> = if demo_count.is_some() {
        Vec::new()
    } else {
        args.targets
            .iter()
            .filter_map(|spec| {
                parse_target_spec(spec, &args)
                    .ok()
                    .filter(|p| p.mode == PingMode::Icmp)
                    .map(|p| (spec.clone(), p.host.to_string()))
            })
            .collect()
    };
    let icmp_available = !icmp_targets.is_empty();
    let (icmp_client_v4, icmp_client_v6) = if icmp_available {
        match setup_icmp(bind_ip) {
            Ok(clients) => clients,
            Err(e) => {
                print_icmp_unavailable_error(&e, &icmp_targets);
                process::exit(1);
            }
        }
    } else {
        (None, None)
    };

    // Reject exact duplicate target specs up front.
    {
        let mut seen = std::collections::HashSet::new();
        for spec in &args.targets {
            let key = spec.trim().to_lowercase();
            if !seen.insert(key) {
                eprintln!("error: duplicate target '{}' - use per-target overrides to probe the same host differently", spec);
                eprintln!("  e.g.  {}:tcp:80 {}:tcp:443", spec, spec);
                process::exit(1);
            }
        }
    }

    let is_multi = target_count > 1;
    let stagger_ms = if !is_multi {
        0
    } else {
        (args.interval / target_count as u64).min(100)
    };

    // Per-slot probe config and display state, index-aligned.
    let mut targets: Vec<TargetConfig> = Vec::with_capacity(target_count);
    let mut mode_labels: Vec<String> = Vec::with_capacity(target_count);
    let mut states: Vec<TargetState> = Vec::with_capacity(target_count);

    // Targets removed at runtime - kept for the end-of-session summary.
    let deleted_states: Vec<TargetState> = Vec::new();
    let deleted_mode_labels: Vec<String> = Vec::new();

    let (probe_tx, mut rx) = mpsc::unbounded_channel::<ProbeResult>();
    let (start_tx, mut start_rx) = mpsc::unbounded_channel::<ProbeStarted>();
    let icmp4_arc = icmp_client_v4.map(std::sync::Arc::new);
    let icmp6_arc = icmp_client_v6.map(std::sync::Arc::new);

    // ICMP duplicate detector - raw socket listeners, only active when ICMP is available.
    let dup_tracker: Option<Arc<IcmpDupTracker>> = if icmp_available {
        let t = Arc::new(IcmpDupTracker::new());
        t.spawn_listeners();
        Some(t)
    } else {
        None
    };
    let dns_query_arc = Arc::new(args.dns_query.clone());
    let tls_config_arc = Arc::new({
        use crate::cli::TlsVersionArg;
        let verify = if args.tls_no_verify {
            TlsVerify::Skip
        } else if let Some(ref path) = args.tls_cert {
            TlsVerify::Cert(path.clone())
        } else {
            TlsVerify::System
        };
        let version = match args.tls_version {
            TlsVersionArg::Any => TlsVersion::Any,
            TlsVersionArg::V12 => TlsVersion::V12,
            TlsVersionArg::V13 => TlsVersion::V13,
        };
        TlsConfig { verify, version }
    });

    // Preflight: if any target uses a TLS probe mode and cert validation is enabled,
    // verify the system cert store is loadable before entering the TUI.
    if matches!(tls_config_arc.verify, TlsVerify::System) {
        let has_tls_target = args.targets.iter().any(|spec| {
            parse_target_spec(spec, &args)
                .map(|p| {
                    matches!(
                        p.mode,
                        PingMode::Https | PingMode::Tls | PingMode::Smtps | PingMode::Quic
                    )
                })
                .unwrap_or(false)
        });
        if has_tls_target {
            let result = rustls_native_certs::load_native_certs();
            if result.certs.is_empty() {
                match result.errors.first() {
                    Some(e) => eprintln!("vlat: cannot load system certificate store: {}", e),
                    None => eprintln!("vlat: system certificate store is empty"),
                }
                eprintln!("  To skip TLS certificate validation, use --tls-no-verify");
                process::exit(1);
            }
        }
    }

    // Must run before any probe task is spawned: a task can launch its command
    // on another worker thread before process::exit stops the process.
    let warn_elevated_exec = match check_exec_privileges(&args, is_elevated()) {
        Ok(warn) => warn,
        Err(msg) => {
            eprintln!("{msg}");
            process::exit(1);
        }
    };

    // Stable task_id → state-slot mapping; per-task cancel senders.
    let mut next_task_id: usize = 0;
    let mut task_id_to_state: HashMap<usize, usize> = HashMap::new();
    let mut task_cancels: Vec<(usize, watch::Sender<bool>)> = Vec::new(); // (task_id, cancel_tx)

    // --duration deadline, shared by every probe task and the main loop.
    let probe_deadline = args
        .duration
        .map(|ms| time::Instant::now() + Duration::from_millis(ms));

    // Allocate a task id and cancel channel, spawn the probe task for `slot`,
    // and register both in the bookkeeping maps.
    macro_rules! start_probe {
        ($slot:expr, $start_delay:expr) => {{
            let slot = $slot;
            let cfg = &targets[slot];
            let tid = next_task_id;
            next_task_id += 1;
            let (per_cancel_tx, per_cancel_rx) = watch::channel(false);
            spawn_probe_task(crate::probe::ProbeTask {
                task_id: tid,
                ip_shared: cfg.ip.clone(),
                interval: cfg.interval,
                timeout: cfg.timeout,
                mode: cfg.mode.clone(),
                port: cfg.port,
                icmp4: icmp4_arc.clone(),
                icmp6: icmp6_arc.clone(),
                bind_ip,
                hostname: cfg.hostname.as_ref().map(|h| Arc::new(h.clone())),
                dns_query: dns_query_arc.clone(),
                tls_config: tls_config_arc.clone(),
                http_path: cfg.http_path.clone(),
                exec_cmd: cfg.exec_cmd.clone(),
                tx: probe_tx.clone(),
                start_tx: start_tx.clone(),
                cancel: per_cancel_rx,
                start_delay: $start_delay,
                dup_tracker: dup_tracker.clone(),
                max_probes: args.count,
                stop_at: probe_deadline,
            });
            task_id_to_state.insert(tid, slot);
            task_cancels.push((tid, per_cancel_tx));
        }};
    }

    // Channel for initial async resolve results (multi-target only).
    let (init_resolve_tx, mut init_resolve_rx) = mpsc::unbounded_channel::<InitResolveResult>();
    // How many initial resolves are still outstanding (used as a select! guard).
    let mut init_resolves_remaining: usize = 0;

    let placeholder_ip: std::net::IpAddr = "0.0.0.0".parse().unwrap();

    if let Some(n) = demo_count {
        // Synthetic targets (see crate::demo): no DNS, no sockets, no real
        // IP/hostname. Each slot gets its own spawn_demo_task instead of
        // spawn_probe_task, sending the same ProbeStarted/ProbeResult
        // messages a real probe would over the same channels, so nothing
        // downstream of this block needs to know the data isn't real.
        for (slot, dt) in crate::demo::demo_targets(n).into_iter().enumerate() {
            let mut s = TargetState::new(dt.label.clone());
            s.host = dt.addr.clone();
            s.current_ip = dt.addr.parse().ok();
            mode_labels.push(dt.mode_tag.to_string());
            targets.push(TargetConfig {
                mode: PingMode::Icmp,
                port: 0,
                ip: Arc::new(Mutex::new(s.current_ip.unwrap_or(placeholder_ip))),
                hostname: None,
                interval: args.interval,
                timeout: args.timeout,
                resolve_interval: 0,
                ip_prefs: (false, false),
                http_path: Arc::new(String::new()),
                exec_cmd: Arc::new(String::new()),
            });

            let tid = next_task_id;
            next_task_id += 1;
            let (per_cancel_tx, per_cancel_rx) = watch::channel(false);
            spawn_demo_task(
                tid,
                dt.profile,
                dt.script,
                targets[slot].interval,
                probe_tx.clone(),
                start_tx.clone(),
                per_cancel_rx,
                Duration::from_millis(stagger_ms * slot as u64),
                args.count,
                probe_deadline,
            );
            task_id_to_state.insert(tid, slot);
            task_cancels.push((tid, per_cancel_tx));

            states.push(s);
        }
    } else if !is_multi {
        // Single target: resolve synchronously before TUI starts (error out on failure).
        // Show a spinner on stderr while DNS is in flight so the terminal isn't blank.
        let needs_dns = {
            let p =
                parse_target_spec(&args.targets[0], &args).map_err(|e| format!("error: {}", e))?;
            p.host.parse::<std::net::IpAddr>().is_err() && p.mode != PingMode::Exec
        };
        let spinner_task: Option<tokio::task::JoinHandle<()>> = if needs_dns {
            let host = {
                let p = parse_target_spec(&args.targets[0], &args)
                    .map_err(|e| format!("error: {}", e))?;
                p.host.to_string()
            };
            let ascii = args.ascii;
            Some(tokio::spawn(async move {
                use std::io::Write;
                let unicode_frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
                let ascii_frames = ["|", "/", "-", "\\"];
                let mut i = 0usize;
                loop {
                    let frame = if ascii {
                        ascii_frames[i % ascii_frames.len()]
                    } else {
                        unicode_frames[i % unicode_frames.len()]
                    };
                    eprint!("\r{} Resolving {}...", frame, host);
                    let _ = std::io::stderr().flush();
                    i += 1;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }))
        } else {
            None
        };
        let rt_result =
            parse_and_resolve(&args.targets[0], &args, custom_dns_resolver.as_ref()).await;
        if let Some(task) = spinner_task {
            task.abort();
            eprint!("\r\x1B[2K");
        }
        let rt = rt_result?;
        let eff_mode = rt.mode.clone();
        let eff_port = rt.port;
        let mode_label = mode_label_str(&eff_mode, eff_port, &args);
        let exec_cmd_str = rt
            .exec_cmd
            .or_else(|| args.exec_cmd.clone())
            .unwrap_or_default();
        let mut s = TargetState::new(rt.label.clone());
        s.host = rt.hostname.clone().unwrap_or_else(|| rt.ip.to_string());
        s.current_ip = Some(rt.ip);
        s.custom_label = rt.label_is_custom;
        if eff_mode == PingMode::Exec {
            s.exec_cmd = exec_cmd_str.clone();
        }
        mode_labels.push(mode_label);
        states.push(s);
        targets.push(TargetConfig {
            mode: eff_mode,
            port: eff_port,
            ip: Arc::new(Mutex::new(rt.ip)),
            hostname: rt.hostname.clone(),
            interval: eff_interval(rt.interval, args.interval),
            timeout: eff_timeout(rt.timeout, args.timeout),
            resolve_interval: eff_resolve(
                args.no_dns_refresh,
                rt.resolve_interval,
                args.resolve_interval,
            ),
            ip_prefs: ip_prefs(rt.ip_version, &args),
            http_path: Arc::new(rt.http_path.unwrap_or_else(|| args.http_path.clone())),
            exec_cmd: Arc::new(exec_cmd_str),
        });

        start_probe!(0, Duration::from_millis(0));
    } else {
        // Multi-target: parse specs, create states.  IP-literal targets are ready immediately;
        // hostname targets are grouped so one DNS query is shared across all slots with the
        // same name - both on startup and during periodic re-resolution.
        for (slot, spec) in args.targets.iter().enumerate() {
            let parsed = parse_target_spec(spec, &args).map_err(|e| format!("error: {}", e))?;
            let host = parsed.host;
            let mode = parsed.mode;
            let port = parsed.port;
            let label_override = parsed.overrides.label.clone();
            let http_path_str = parsed
                .overrides
                .http_path
                .clone()
                .unwrap_or_else(|| args.http_path.clone());
            let exec_cmd_str = parsed
                .overrides
                .exec_cmd
                .clone()
                .or_else(|| args.exec_cmd.clone())
                .unwrap_or_default();
            if mode == PingMode::Exec && exec_cmd_str.is_empty() {
                return Err(format!(
                    "exec target '{}' requires a command - use exec=<cmd> inline or --exec-cmd",
                    host
                )
                .into());
            }
            let eff_mode = mode;
            let eff_port = port;
            let mode_label = mode_label_str(&eff_mode, eff_port, &args);
            let input_is_ip = host.parse::<std::net::IpAddr>().is_ok();
            let init_label = label_override.clone().unwrap_or_else(|| host.to_string());
            let mut s = TargetState::new(init_label);
            s.host = host.to_string();
            s.custom_label = label_override.is_some();
            if eff_mode == PingMode::Exec {
                s.exec_cmd = exec_cmd_str.clone();
            }
            mode_labels.push(mode_label);

            let ready_now = input_is_ip || eff_mode == PingMode::Exec;
            let (ip, hostname) = if ready_now {
                // IP literal or exec target - no DNS needed; start probe task immediately.
                let ip: std::net::IpAddr = if input_is_ip {
                    host.parse().unwrap()
                } else {
                    placeholder_ip
                };
                s.current_ip = Some(ip);
                // For exec targets the host string is a label, not a real hostname,
                // but we still pass it so VLAT_HOST is set in the child environment.
                let hostname =
                    (eff_mode == PingMode::Exec && !input_is_ip).then(|| host.to_string());
                (ip, hostname)
            } else {
                // Hostname - defer until DNS resolves (grouped with peers sharing the same name).
                s.resolving = true;
                (placeholder_ip, Some(host.to_string()))
            };
            states.push(s);
            targets.push(TargetConfig {
                mode: eff_mode,
                port: eff_port,
                ip: Arc::new(Mutex::new(ip)),
                hostname,
                interval: eff_interval(parsed.overrides.interval, args.interval),
                timeout: eff_timeout(parsed.overrides.timeout, args.timeout),
                resolve_interval: eff_resolve(
                    args.no_dns_refresh,
                    parsed.overrides.resolve_interval,
                    args.resolve_interval,
                ),
                ip_prefs: ip_prefs(parsed.overrides.ip_version, &args),
                http_path: Arc::new(http_path_str),
                exec_cmd: Arc::new(exec_cmd_str),
            });
            if ready_now {
                start_probe!(slot, Duration::from_millis(stagger_ms * slot as u64));
            }
        }

        // Group hostname slots by hostname and address family, then fire one DNS lookup
        // per group - the family is part of the key so ip=4 and ip=6 copies of the same
        // name each get their own address.
        let mut hostname_groups: HashMap<(String, (bool, bool)), Vec<usize>> = HashMap::new();
        for (slot, cfg) in targets.iter().enumerate() {
            if !cfg.uses_dns() {
                continue;
            }
            if let Some(ref h) = cfg.hostname {
                hostname_groups
                    .entry((h.clone(), cfg.ip_prefs))
                    .or_default()
                    .push(slot);
            }
        }
        for ((host_str, (prefer_v4, prefer_v6)), slots) in hostname_groups {
            let tx2 = init_resolve_tx.clone();
            let dns_resolver = custom_dns_resolver.clone();
            tokio::spawn(async move {
                match resolve_ip(&host_str, prefer_v4, prefer_v6, dns_resolver.as_ref()).await {
                    Err(msg) => {
                        let _ = tx2.send(InitResolveResult::Err { slots, msg });
                    }
                    Ok(ip) => {
                        let label = format!("{} ({})", host_str, ip);
                        let _ = tx2.send(InitResolveResult::Ok {
                            slots,
                            ip,
                            hostname: Some(host_str),
                            label,
                        });
                    }
                }
            });
            init_resolves_remaining += 1;
        }
        drop(init_resolve_tx); // clones held by tasks; drop ours so channel closes when all done
    }
    // Keep probe_tx alive so rx.recv() only returns None on cancel, not on task exit.

    // File output
    let mut output_file: Option<OutputFile> = if let Some(ref path) = args.output {
        let fmt = detect_format(path, args.output_format.as_ref());
        let result = match fmt {
            OutputFormat::Csv => open_csv(path).map(|w| OutputFile::Csv(Box::new(w))),
            OutputFormat::Json => open_json(path).map(OutputFile::Json),
        };
        match result {
            Ok(f) => {
                crate::logfile::write(&format!("output: logging to '{}'", path));
                Some(f)
            }
            Err(e) => {
                crate::logfile::write(&format!("output: cannot open file '{}': {}", path, e));
                eprintln!("Warning: cannot open output file '{}': {}", path, e);
                None
            }
        }
    } else {
        None
    };

    // DNS re-resolution
    let (resolve_tx, mut resolve_rx) = mpsc::unbounded_channel::<ResolveResult>();
    let mut resolve_last: Vec<std::time::Instant> = vec![std::time::Instant::now(); states.len()];
    // Tracks slots whose initial DNS resolution failed; cleared on first success.
    // These slots retry every 5 seconds instead of waiting the full resolve_interval.
    let mut never_resolved: Vec<bool> = vec![false; states.len()];
    // --count is per target: done once every target has N results back (drops
    // included). Targets whose initial DNS lookup failed never probe, so they
    // count as done rather than holding the session open forever.
    macro_rules! count_reached {
        () => {
            args.count.is_some_and(|n| {
                states
                    .iter()
                    .zip(&never_resolved)
                    .all(|(s, &nr)| nr || s.total_sent >= n)
            })
        };
    }
    let mut resolve_check = time::interval(Duration::from_secs(1));
    resolve_check.tick().await; // consume initial immediate tick

    // Startup terminal size check — before entering raw mode so a clean error
    // can be printed to stderr.  Uses initial col_widths derived from states.
    {
        use crate::cli::ViewMode;
        let start_view = if args.worm || args.view == ViewMode::Worm {
            "worm"
        } else if args.radar || args.view == ViewMode::Radar {
            "radar"
        } else if args.ekg || args.view == ViewMode::Ekg {
            "ekg"
        } else if args.bars || args.view == ViewMode::Bars {
            "bars"
        } else if args.cards || args.view == ViewMode::Cards {
            "cards"
        } else if args.fullscreen || args.view == ViewMode::Graph {
            "graph"
        } else if args.pong || args.view == ViewMode::Pong {
            "pong"
        } else {
            "list"
        };
        if let Ok((term_w, term_h)) = terminal::size() {
            let init_cw = compute_col_widths(
                &states,
                args.is_window(),
                &args.extra_stats,
                &args.hidden_base_stats,
                args.ipv6,
                &args.column_vis,
                args.interval,
            );
            let (min_w, min_h) = min_size(
                start_view,
                states.len(),
                args.keys,
                true,
                &init_cw,
                &mode_labels,
                args.column_vis.mode,
            );
            if term_w < min_w || term_h < min_h {
                eprintln!(
                    "vlat: terminal too small for {} view\n  Current: {}w × {}h\n  Needed:  {}w × {}h",
                    start_view, term_w, term_h, min_w, min_h
                );
                std::process::exit(1);
            }
        }
    }

    // Set up Ratatui terminal - starts at minimum height (content only).
    // On first dialog open we physically scroll the terminal up by printing
    // blank lines, then recreate the terminal claiming that new space.
    // This is done at most once per session so there are no blank lines
    // during normal operation.
    let n_targets = target_count as u16;
    let content_rows = n_targets * 4;
    let dialog_rows = DIALOG_ROWS;

    terminal::enable_raw_mode()?;
    flush_console_input();
    let (term_w, term_h) = term_size();
    // The active screensaver view (worm, radar, ...), if any - see `screensaver`.
    let mut saver: Option<Screensaver> = Screensaver::view_from_args(&args)
        .and_then(|v| Screensaver::new(v, &states, &args, (term_w, term_h)));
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

    // All fullscreen modes use the alternate screen so the main buffer (and user's
    // cursor position) is preserved and restored when returning to list.
    if args.fullscreen
        || args.worm
        || args.radar
        || args.ekg
        || args.bars
        || args.cards
        || args.pong
        || args.bubble
        || args.scatter
    {
        execute!(io::stdout(), terminal::EnterAlternateScreen)?;
        crate::signals::set_alt_screen(true);
    }
    // include_hist is only true for single mode - list no longer shows scrolling history rows.
    let list_viewport_h =
        |n_targets: usize, col_keys: bool, hist_rows: u16, include_hist: bool| -> u16 {
            let hist: u16 = if include_hist && n_targets == 1 {
                hist_rows
            } else {
                0
            };
            n_targets as u16 + if col_keys { 2 } else { 0 } + hist
        };
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: if args.fullscreen
                || args.worm
                || args.radar
                || args.ekg
                || args.bars
                || args.cards
                || args.pong
                || args.bubble
                || args.scatter
            {
                Viewport::Fullscreen
            } else if args.list || args.single {
                Viewport::Inline(list_viewport_h(
                    target_count,
                    args.keys,
                    args.history_rows,
                    args.single,
                ))
            } else {
                Viewport::Inline(content_rows)
            },
        },
    )?;
    if args.fullscreen
        || args.worm
        || args.radar
        || args.ekg
        || args.bars
        || args.cards
        || args.pong
        || args.bubble
        || args.scatter
    {
        terminal.clear()?;
    }
    let mut viewport_h = if args.list || args.single {
        list_viewport_h(target_count, args.keys, args.history_rows, args.single)
    } else {
        content_rows
    };

    // Expand the inline viewport to at least `needed` rows.
    // Only recreates the terminal when the current viewport is too small.
    macro_rules! ensure_dialog_space {
        ($needed:expr) => {
            let needed: u16 = ($needed as u16).max(content_rows);
            if needed > viewport_h {
                let current_h = viewport_h;
                viewport_h = needed;
                drop(terminal);
                if current_h > 0 {
                    use std::io::Write;
                    let mut out = io::stdout();
                    write!(out, "\x1b[{}A\x1b[J", current_h)?;
                    out.flush()?;
                }
                let backend = CrosstermBackend::new(io::stdout());
                terminal = Terminal::with_options(
                    backend,
                    TerminalOptions {
                        viewport: Viewport::Inline(needed),
                    },
                )?;
                terminal.clear()?;
            }
        };
    }

    let mut last_term_w: u16 = term_w; // tracked across resizes to compute wrap factor
    let mut frozen = false;
    let mut keep_display = false;
    let mut show_headers = true;
    let mut show_col_keys = args.keys;
    let mut fullscreen_view = match args.view {
        ViewMode::Worm => FullscreenView::Worm,
        ViewMode::Radar => FullscreenView::Radar,
        ViewMode::Ekg => FullscreenView::Ekg,
        ViewMode::Bars => FullscreenView::Bars,
        ViewMode::Cards => FullscreenView::Cards,
        ViewMode::Bubble => FullscreenView::Bubble,
        ViewMode::Scatter => FullscreenView::Scatter,
        ViewMode::Graph => FullscreenView::Graph,
        ViewMode::List => FullscreenView::List,
        ViewMode::Single => {
            if target_count == 1 {
                FullscreenView::Single
            } else {
                FullscreenView::List
            }
        }
        ViewMode::Pong => FullscreenView::Pong,
    };
    // Tracks whether any view other than single has been active this run - including
    // at startup, not just via a runtime switch. Drives the minimal single-view-only
    // exit: no other view visited means no need for the full end-of-session summary,
    // since the view's own last line already says everything worth keeping on screen.
    let mut used_other_view = fullscreen_view != FullscreenView::Single;
    let mut tick_count = 0u64;
    // Runtime fullscreen: Some(slot) = that single target fullscreen; None = normal view.
    let mut fullscreen_target: Option<usize> = None;
    // All-targets fullscreen (set at startup when --fullscreen + multi, or via 'f' key).
    let mut fullscreen_all: bool = args.fullscreen && target_count > 1;
    // True when the terminal is using the alternate screen buffer (entered at startup
    // via --fullscreen, or at runtime via 'f').
    let mut in_alternate_screen = args.fullscreen
        || args.worm
        || args.radar
        || args.ekg
        || args.bars
        || args.cards
        || args.pong
        || args.bubble
        || args.scatter;

    // Sorting state - only active in multi-target fullscreen, cycled by 's'.
    let mut sort_mode: SortMode = args.sort.clone();
    let mut sort_order: Vec<usize> = (0..states.len()).collect();
    let mut sort_arrows: Vec<Option<(Instant, bool)>> = vec![None; states.len()];
    let mut last_sort: Instant = Instant::now();
    let mut sort_mode_changed: Option<Instant> = None;
    // Sort interval: every 5 probe intervals, at most 20x per window (prevents
    // thrashing on noisy nets with short windows), clamped to [2 s, 30 s] - so a
    // long window (1h -> 3 min, 24h -> 72 min) can't make sorting sluggish.
    let sort_interval_ms: u64 = (args.interval * 5)
        .max(args.window * 1_000 / 20)
        .clamp(2_000, 30_000);
    // Reset every view's state and args flag; the enter_* macros below then
    // re-create the single view they activate.
    macro_rules! close_all_views {
        () => {
            // An enter_* macro that invokes this may immediately re-create the
            // screensaver, making the `None` a dead store.
            #[allow(unused_assignments)]
            {
                saver = None;
                Screensaver::sync_flags(None, &mut args);
                args.list = false;
                args.single = false;
            }
        };
    }

    // Swap the inline viewport for a fullscreen one on the alternate screen,
    // so the previous inline view is restored on exit.
    macro_rules! enter_alt_screen {
        () => {
            let top = terminal.get_frame().area().y;
            let _ = execute!(io::stdout(), cursor::MoveTo(0, top));
            drop(terminal);
            execute!(io::stdout(), terminal::EnterAlternateScreen)?;
            in_alternate_screen = true;
            crate::signals::set_alt_screen(true);
            let backend = CrosstermBackend::new(io::stdout());
            terminal = Terminal::with_options(
                backend,
                TerminalOptions {
                    viewport: Viewport::Fullscreen,
                },
            )?;
            terminal.clear()?;
        };
    }

    // Switch the terminal to fullscreen for a specific target slot.
    macro_rules! enter_fullscreen {
        ($slot:expr) => {
            fullscreen_view = FullscreenView::Graph;
            used_other_view = true;
            fullscreen_target = Some($slot);
            close_all_views!();
            enter_alt_screen!();
        };
    }

    // Enter a fullscreen screensaver view (worm/radar/ekg/bars/cards/bubble/scatter/pong):
    // clear all views, then activate a fresh state for it.
    // Switching from one screensaver to another skips the terminal.clear() -
    // screensavers repaint the whole frame, so clearing would only flicker.
    macro_rules! enter_screensaver {
        ($variant:ident) => {
            let new_view = FullscreenView::$variant;
            fullscreen_view = new_view;
            used_other_view = true;
            let from_other_screensaver =
                in_alternate_screen && saver.as_ref().is_some_and(|s| s.view() != new_view);
            fullscreen_target = None;
            fullscreen_all = false;
            args.fullscreen = false;
            close_all_views!();
            if !in_alternate_screen {
                enter_alt_screen!();
            } else if !from_other_screensaver {
                terminal.clear()?;
            }
            saver = Screensaver::new(new_view, &states, &args, term_size());
            Screensaver::sync_flags(saver.as_ref(), &mut args);
        };
    }

    macro_rules! enter_worm {
        () => {
            enter_screensaver!(Worm);
        };
    }
    macro_rules! enter_radar {
        () => {
            enter_screensaver!(Radar);
        };
    }
    macro_rules! enter_ekg {
        () => {
            enter_screensaver!(Ekg);
        };
    }
    macro_rules! enter_bars {
        () => {
            enter_screensaver!(Bars);
        };
    }
    macro_rules! enter_cards {
        () => {
            enter_screensaver!(Cards);
        };
    }
    macro_rules! enter_bubble {
        () => {
            enter_screensaver!(Bubble);
        };
    }
    macro_rules! enter_scatter {
        () => {
            enter_screensaver!(Scatter);
        };
    }
    macro_rules! enter_pong {
        () => {
            enter_screensaver!(Pong);
        };
    }

    // Switch the terminal to all-targets fullscreen.
    // Uses the alternate screen so the previous inline view is restored on exit.
    macro_rules! enter_fullscreen_all {
        () => {
            fullscreen_view = FullscreenView::Graph;
            used_other_view = true;
            fullscreen_all = true;
            close_all_views!();
            enter_alt_screen!();
        };
    }

    // Switch to list inline view (one row per target, no graph).
    macro_rules! enter_list {
        () => {
            fullscreen_view = FullscreenView::List;
            used_other_view = true;
            let was_alt = in_alternate_screen;
            // Capture the inline viewport's top row before dropping the terminal.
            let viewport_top = terminal.get_frame().area().y;
            if was_alt {
                let _ = execute!(io::stdout(), terminal::LeaveAlternateScreen);
                in_alternate_screen = false;
                crate::signals::set_alt_screen(false);
            }
            fullscreen_target = None;
            fullscreen_all = false;
            args.fullscreen = false;
            close_all_views!();
            args.list = true;
            viewport_h = list_viewport_h(target_count, show_col_keys, args.history_rows, false);
            drop(terminal);
            if was_alt {
                // LeaveAlternateScreen restores the cursor to the position saved when
                // EnterAlternateScreen was called (the viewport top) - clear from there down.
                let _ = execute!(
                    io::stdout(),
                    terminal::Clear(terminal::ClearType::FromCursorDown)
                );
            } else {
                // Inline → inline: jump to the viewport top and clear downward.
                let _ = execute!(
                    io::stdout(),
                    cursor::MoveTo(0, viewport_top),
                    terminal::Clear(terminal::ClearType::FromCursorDown)
                );
            }
            let backend = CrosstermBackend::new(io::stdout());
            terminal = Terminal::with_options(
                backend,
                TerminalOptions {
                    viewport: Viewport::Inline(viewport_h),
                },
            )?;
            terminal.clear()?;
        };
    }

    // Switch to single-target detail inline view. Only meaningful with exactly
    // one target; callers are responsible for checking that before invoking this.
    // Unlike list, single reserves rows for the scrolling per-return history.
    macro_rules! enter_single {
        () => {
            fullscreen_view = FullscreenView::Single;
            let was_alt = in_alternate_screen;
            // Capture the inline viewport's top row before dropping the terminal.
            let viewport_top = terminal.get_frame().area().y;
            if was_alt {
                let _ = execute!(io::stdout(), terminal::LeaveAlternateScreen);
                in_alternate_screen = false;
                crate::signals::set_alt_screen(false);
            }
            fullscreen_target = None;
            fullscreen_all = false;
            args.fullscreen = false;
            close_all_views!();
            args.single = true;
            viewport_h = list_viewport_h(target_count, show_col_keys, args.history_rows, true);
            drop(terminal);
            if was_alt {
                // LeaveAlternateScreen restores the cursor to the position saved when
                // EnterAlternateScreen was called (the viewport top) - clear from there down.
                let _ = execute!(
                    io::stdout(),
                    terminal::Clear(terminal::ClearType::FromCursorDown)
                );
            } else {
                // Inline → inline: jump to the viewport top and clear downward.
                let _ = execute!(
                    io::stdout(),
                    cursor::MoveTo(0, viewport_top),
                    terminal::Clear(terminal::ClearType::FromCursorDown)
                );
            }
            let backend = CrosstermBackend::new(io::stdout());
            terminal = Terminal::with_options(
                backend,
                TerminalOptions {
                    viewport: Viewport::Inline(viewport_h),
                },
            )?;
            terminal.clear()?;
        };
    }

    // Switch to a view by display id: 0=list, 1=fullscreen graph, 2=worm,
    // 3=radar, 4=ekg, 5=bars, 6=cards, 7=bubble, 8=scatter, 9=pong, 10=single
    // (the HELP_VIEWS order).
    // The '1'..'9' hotkeys follow picker order instead (see VIEW_DISPLAY_ORDER):
    // digit - 1 is a position in VIEW_DISPLAY_ORDER, which maps to this id. The
    // '0' hotkey and the picker's merged compact slot both pass id 10, which the
    // `_` arm below resolves to single (exactly one target) or list (otherwise).
    macro_rules! enter_view_id {
        ($id:expr) => {
            match $id {
                0 => {
                    enter_list!();
                }
                1 => {
                    if states.len() == 1 {
                        enter_fullscreen!(0);
                    } else {
                        enter_fullscreen_all!();
                    }
                }
                2 => {
                    enter_worm!();
                }
                3 => {
                    enter_radar!();
                }
                4 => {
                    enter_ekg!();
                }
                5 => {
                    enter_bars!();
                }
                6 => {
                    enter_cards!();
                }
                7 => {
                    enter_bubble!();
                }
                8 => {
                    enter_scatter!();
                }
                9 => {
                    enter_pong!();
                }
                _ => {
                    if states.len() == 1 {
                        enter_single!();
                    } else {
                        enter_list!();
                    }
                }
            }
        };
    }

    let mut dialog = if warn_elevated_exec {
        DialogMode::Warning {
            dismiss_at: std::time::Instant::now() + Duration::from_secs(WARNING_DISMISS_SECS),
            message: "WARNING: exec probes running as root \u{2014} shell commands inherit elevated privileges".to_string(),
        }
    } else {
        DialogMode::None
    };
    // If we're showing a startup dialog, ensure the viewport is tall enough now.
    if !matches!(dialog, DialogMode::None) {
        ensure_dialog_space!(3);
    }
    let mut fullscreen_logo = LogoAnim::new_cycling(3, 10 * 60, 30 * 60);
    let mut ui_ticker = time::interval(Duration::from_millis(UI_TICK_MS));
    ui_ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut fast_ticker = time::interval(Duration::from_millis(FAST_TICK_MS));
    fast_ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    // graph_history must hold enough samples to back the full --span display.
    // --window governs rolling stats; --span governs graph display; memory is
    // bounded by whichever is larger (--span is capped at 24h by the parser).
    let mut graph_max_entries = args.graph_history_cap();
    let mut graph_ticker = time::interval(Duration::from_millis(args.graph_interval));
    let mut stats_ticker = time::interval(Duration::from_secs(60));
    stats_ticker.tick().await;
    let mut session_ticker =
        time::interval(Duration::from_secs(crate::constants::SESSION_SAVE_SECS));
    session_ticker.tick().await;
    let mut summary_json_ticker = time::interval(Duration::from_secs(
        args.summary_json_interval
            .unwrap_or(crate::constants::SUMMARY_JSON_DEFAULT_SECS),
    ));
    summary_json_ticker.tick().await;
    let mut session_probes_sent: u64 = 0;
    let mut session_packets_received: u64 = 0;
    let mut session_bytes_sent: u64 = 0;
    let mut session_bytes_received: u64 = 0;
    let mut session_re_resolves: u64 = 0;
    let mut session_ui_updates: u64 = 0;
    let mut states_snapshot = states.clone();
    let mut saver_snapshot = saver.clone();

    macro_rules! fire_due_resolves {
        ($force:expr) => {{
            let now = std::time::Instant::now();
            // Group slots by hostname and address family so each unique pair gets one DNS query.
            let mut hostname_groups: HashMap<(String, (bool, bool)), Vec<usize>> = HashMap::new();
            for (i, cfg) in targets.iter().enumerate() {
                if !cfg.uses_dns() || cfg.resolve_interval == 0 {
                    continue;
                }
                let Some(ref host) = cfg.hostname else {
                    continue;
                };
                hostname_groups
                    .entry((host.clone(), cfg.ip_prefs))
                    .or_default()
                    .push(i);
            }
            for ((host, (prefer_v4, prefer_v6)), indices) in hostname_groups {
                // Fire if forced or any slot in the group is past its resolve interval.
                let any_due = $force
                    || indices.iter().any(|&i| {
                        if states[i].resolving {
                            return false;
                        }
                        let eff_interval = if never_resolved[i] {
                            5
                        } else {
                            targets[i].resolve_interval
                        };
                        now.duration_since(resolve_last[i]).as_secs() >= eff_interval
                    });
                if !any_due {
                    continue;
                }
                for &i in &indices {
                    resolve_last[i] = now;
                    states[i].resolving = true;
                    states[i].resolve_error = None;
                }
                fire_resolve(
                    indices,
                    host,
                    prefer_v4,
                    prefer_v6,
                    resolve_tx.clone(),
                    custom_dns_resolver.clone(),
                );
            }
        }};
    }

    // Session snapshot: settings (including runtime view/sort/keys toggles)
    // plus per-target summary stats.  Fired every SESSION_SAVE_SECS and at exit.
    macro_rules! save_session {
        () => {{
            let rt = crate::session::RuntimeSettings {
                view: view_cli_name(fullscreen_view),
                sort: sort_mode.as_str(),
                keys: show_col_keys,
            };
            session_ctx.save(&args, &rt, &states, &mode_labels)
        }};
    }

    // --summary-json: live "current state" snapshot, overwritten in place.
    // Fired once at startup, every summary_json_ticker interval, and at exit.
    macro_rules! save_summary_json {
        () => {{
            if let Some(ref path) = args.summary_json {
                if let Err(e) = write_summary_json_snapshot(
                    path,
                    &states,
                    &mode_labels,
                    &deleted_states,
                    &deleted_mode_labels,
                ) {
                    crate::logfile::write(&format!(
                        "summary-json: write to {} failed: {}",
                        path, e
                    ));
                }
            }
        }};
    }
    save_summary_json!();

    let mut key_stream = EventStream::new();
    // The shared chart scale and its one-at-a-time animation schedule.
    let mut scale = scale::ScaleController::new();
    let mut col_widths_stabilizer = ColWidthsStabilizer::new();

    // ── centralized frame scheduling ─────────────────────────────────────────
    // Select branches never call terminal.draw() themselves; they mutate state
    // and set `needs_frame`.  One frame is then drawn at the bottom of the loop
    // iteration by draw_frame!, so every repaint - whatever triggered it - goes
    // through a single renderer with one scale and one column layout.
    let mut needs_frame = false;

    // True while anything needs the 200 ms cadence: a screensaver view, an open
    // dialog, the ambient logo, a running animation, an unresolved/waiting
    // target spinner, or a frozen display.  The fast ticker owns frame pacing
    // whenever this holds; the 1 Hz ticker only requests frames when it doesn't.
    macro_rules! fast_mode_active {
        () => {
            saver.is_some()
                || !matches!(dialog, DialogMode::None)
                || fullscreen_logo.is_active()
                || states.iter().any(|s| s.graph_anim_start.is_some())
                || states.iter().any(|s| s.bar_anim_start.is_some())
                || states.iter().any(|s| s.current_ip.is_none() || s.waiting)
                // An evt glyph's change blink: a few crisp frames, not the 1 Hz tick's luck.
                || { let now = crate::time::Instant::now(); states.iter().any(|s| crate::ui::events_cell::flashing(s, now)) }
                || frozen
        }
    }

    // Open the 'y' chart-scale picker (views that follow the shared scale only).
    macro_rules! open_scale_picker {
        () => {{
            let auto_now = crate::ui::auto_scale(scale::global_p95(&states));
            if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                ensure_dialog_space!(crate::ui::dialogs::SCALE_PICKER_H);
            }
            dialog = DialogMode::ScalePicker(crate::ui::dialogs::ScalePicker::new(
                args.max_range,
                auto_now,
            ));
        }};
    }

    // Open the 'x' time-axis picker (views with a time axis only).
    macro_rules! open_span_picker {
        () => {{
            if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                ensure_dialog_space!(crate::ui::dialogs::SPAN_PICKER_H);
            }
            dialog = DialogMode::SpanPicker(crate::ui::dialogs::SpanPicker::new(
                args.span,
                crate::ui::dialogs::AutoSpan::new(
                    view_cli_name(fullscreen_view),
                    &args,
                    term_size().0,
                ),
                args.max_span_secs(),
                args.window == 0,
            ));
        }};
    }

    // Open the 'w' stats-window picker.
    macro_rules! open_window_picker {
        () => {{
            if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                ensure_dialog_space!(crate::ui::dialogs::WINDOW_PICKER_H);
            }
            dialog = DialogMode::WindowPicker(crate::ui::dialogs::WindowPicker::new(
                args.window,
                args.span,
            ));
        }};
    }

    // The fixed chart scale as the current view sees it (None = auto).
    macro_rules! view_max_range {
        () => {
            args.max_range.filter(|_| {
                !crate::ui::dialogs::view_auto_scale_only(view_cli_name(fullscreen_view))
            })
        };
    }

    // Single source of truth for the chart scale: the scale draw_frame! last
    // settled on (the target of any in-flight animation, which is locked for
    // the animation's whole duration), so consecutive frames and all views
    // agree.  Before the first frame it falls back to the data-derived scale.
    macro_rules! current_scale {
        ($states:expr) => {{
            scale.current_or(|| compute_scale(view_max_range!(), scale::global_p95(&$states)))
        }};
    }

    // Set true only for the final exit frame so draw_frame! stashes the displayed buffer
    // into captured_buf (used at teardown to replay the view and measure its height).
    // Declared before the macro so the macro body can resolve them.
    let mut capture_frame = false;
    let mut captured_buf: Option<ratatui::buffer::Buffer> = None;

    // The one renderer.  Picks live or frozen state, computes scale + column
    // widths once, arms the scale animation when the scale changed, and
    // dispatches to whichever view is active.
    macro_rules! draw_frame {
        () => {{
            // Cards ignore a fixed scale: switch at once when entering or leaving
            // them, even while frozen, rather than animating between views.
            let auto_only =
                crate::ui::dialogs::view_auto_scale_only(view_cli_name(fullscreen_view));
            if scale.set_auto_only(auto_only, args.max_range.is_some()) {
                let p95 = scale::global_p95(if frozen { &states_snapshot } else { &states });
                scale.jump_to(compute_scale(view_max_range!(), p95));
                scale::clear_anims(&mut states);
                scale::clear_anims(&mut states_snapshot);
            }
            // Otherwise the scale stays put while frozen (the controller only
            // advances on live frames).  See `scale` for the animation schedule.
            let shared_scale = if frozen {
                current_scale!(&states_snapshot)
            } else {
                let global_p95 = scale::global_p95(&states);
                if global_p95 != f64::MIN {
                    scale.data_arrived(&mut states, view_max_range!().is_none());
                }
                scale.update(
                    &mut states,
                    compute_scale(view_max_range!(), global_p95),
                    Instant::now(),
                )
            };
            let disp: &[TargetState] = if frozen {
                &states_snapshot[..]
            } else {
                &states[..]
            };
            let col_widths = col_widths_stabilizer.apply(compute_col_widths(
                disp,
                args.is_window(),
                &args.extra_stats,
                &args.hidden_base_stats,
                args.ipv6,
                &args.column_vis,
                args.interval,
            ));
            let log_fmt = output_file.as_ref().map(|f| f.format_name()).unwrap_or("");
            session_ui_updates += 1;
            let ctx = ViewCtx {
                args: &args,
                mode_labels: &mode_labels,
                col_widths: &col_widths,
                shared_scale,
                log_fmt,
                tick: tick_count,
                dialog: &dialog,
                sort_order: &sort_order,
                sort_arrows: &sort_arrows,
                sort_mode: &sort_mode,
                sort_mode_changed,
                frozen,
                show_headers,
                show_col_keys,
            };
            // NB: this is an *expression* - each arm yields the CompletedFrame from
            // terminal.draw() so the final exit frame can be snapshotted (see capture_frame
            // below).  While frozen, screensavers draw from the freeze-time snapshot.
            let __completed = if let Some(sv) =
                screensaver::for_display(&mut saver, &mut saver_snapshot, frozen)
            {
                terminal.draw(|f| {
                    if sv.draw(f, disp, &ctx) {
                        render_ambient_logo(f, disp.len(), show_headers, &fullscreen_logo, &args);
                    }
                })?
            } else {
                terminal.draw(|f| {
                    if fullscreen_all || (args.fullscreen && disp.len() > 1) {
                        draw_fullscreen_multi_ui(f, disp, &ctx, Some(&fullscreen_logo));
                    } else {
                        let fs_slot = if args.fullscreen && disp.len() == 1 {
                            Some(0)
                        } else {
                            fullscreen_target
                        };
                        if let Some(slot) = fs_slot.filter(|&s| s < disp.len()) {
                            draw_fullscreen_ui(f, &disp[slot], &mode_labels[slot], &ctx);
                        } else if args.single {
                            draw_single_ui(f, disp, &ctx);
                        } else {
                            draw_list_ui(f, disp, &ctx);
                        }
                    }
                })?
            };
            // Stash a copy of the frame that was just drawn, but ONLY for the final exit
            // frame (capture_frame).  It must come from the CompletedFrame returned by
            // draw() above: ratatui double-buffers and resets `current_buffer_mut()` on
            // swap, so reading the buffer back afterwards yields a *blank* frame.  That
            // long-standing bug is exactly why Ctrl-C "preserve view" produced an empty
            // screen in every fullscreen/screensaver view.
            if capture_frame {
                captured_buf = Some(__completed.buffer.clone());
            } else {
                let _ = &__completed; // borrow ends here; nothing to keep in the hot path
            }
        }};
    }

    // --duration: once the deadline passes no new probes are sent; exit as soon as
    // every probe already in flight has reported (bounded by --timeout).
    let deadline_sleep = time::sleep_until(probe_deadline.unwrap_or_else(time::Instant::now));
    tokio::pin!(deadline_sleep);
    let mut deadline_passed = false;
    macro_rules! in_flight_drained {
        () => {
            states.iter().all(|s| s.pending_map.is_empty())
        };
    }
    macro_rules! on_probe_started {
        ($started:expr) => {{
            let started = $started;
            if let Some(&slot) = task_id_to_state.get(&started.task_id) {
                states[slot].record_sent(started.seq);
                session_probes_sent += 1;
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
            _ = &mut deadline_sleep, if probe_deadline.is_some() && !deadline_passed => {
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
                    if in_alternate_screen || saver.is_some() {
                        let _ = terminal.clear();
                    } else {
                        // In inline mode, when the terminal gets narrower the old rendered
                        // lines wrap in the terminal emulator, leaving orphaned duplicate
                        // lines above ratatui's next draw position.  Compute how many
                        // visual rows the old content could have wrapped into
                        // (ceil(old_width / new_width) × viewport rows), move the cursor
                        // back that far, and erase to end of screen before recreating the
                        // terminal so ratatui draws fresh from a clean position.
                        let (_, cur_row) = cursor::position().unwrap_or((0, viewport_h));
                        let w_old = last_term_w.max(1) as u32;
                        let w_new = new_w.max(1) as u32;
                        let wrap_factor = w_old.div_ceil(w_new).max(1);
                        let rows_back = ((viewport_h as u32 * wrap_factor).min(cur_row as u32)) as u16;
                        if rows_back > 0 {
                            use std::io::Write;
                            let mut out = io::stdout();
                            write!(out, "\x1b[{}A\x1b[J", rows_back)?;
                            out.flush()?;
                        }
                        drop(terminal);
                        let backend = CrosstermBackend::new(io::stdout());
                        terminal = Terminal::with_options(backend, TerminalOptions {
                            viewport: Viewport::Inline(viewport_h),
                        })?;
                    }
                    last_term_w = new_w;
                    // Repaint immediately - the resize arm continues past the
                    // scheduler at the loop bottom, so invoke the renderer here.
                    draw_frame!();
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
                if matches!(dialog, DialogMode::FreezeNotice { .. } | DialogMode::SortNotice { .. } | DialogMode::ThemeNotice { .. } | DialogMode::AxisNotice { .. } | DialogMode::ViewNotice { .. }) {
                    dialog = DialogMode::None;
                }
                // Shift-T cycles the theme from anywhere, dialogs included - same
                // "handled here, before dialog routing" pattern as Ctrl-C above, so
                // it works identically from every dialog. The only exclusion is text
                // entry (the filename), where 'T' must stay a literal character. Remapping to Null (rather than an early
                // continue) lets the normal draw/scheduler tail below still run.
                let code = if code == KeyCode::Char('T')
                    && !matches!(dialog, DialogMode::FilenameInput { .. })
                {
                    let n = HELP_THEMES.len();
                    let ti = HELP_THEMES.iter().position(|&n2| n2 == args.theme.name).unwrap_or(0);
                    let idx = (ti + 1) % n;
                    args.theme_name = ThemeName::at_idx(idx);
                    args.theme = args.theme_name.to_theme();
                    args.theme_changed = Some(Instant::now());
                    // Only pop the notice toast when nothing else is on screen -
                    // cycling from inside another dialog shouldn't interrupt it.
                    if matches!(dialog, DialogMode::None) {
                        dialog = DialogMode::ThemeNotice {
                            dismiss_at: Instant::now() + Duration::from_secs(THEME_NOTICE_SECS),
                            theme_name: HELP_THEMES[idx],
                        };
                    }
                    KeyCode::Null
                } else {
                    code
                };
                match &mut dialog {
                        DialogMode::Warning { .. } | DialogMode::About { .. } => {
                            // Any key dismisses the warning / about screen
                            dialog = DialogMode::None;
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
                                    dialog = DialogMode::None;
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
                                                output_file = Some(f);
                                            }
                                            Err(e) => {
                                                crate::logfile::write(&format!("output: cannot open file '{}': {}", path, e));
                                            }
                                        }
                                    }
                                    dialog = DialogMode::None;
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
                                args.window = v.unwrap_or(0);
                                // The graph span can't outlast the new window.
                                args.span = args.span.map(|s| s.min(args.max_span_secs()));
                                graph_max_entries = args.graph_history_cap();
                                for s in states.iter_mut() {
                                    s.resize_window(args.window, graph_max_entries);
                                }
                                scale.jump_next();
                            }
                            if out.close { dialog = DialogMode::None; }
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
                                            HelpSubMenu::Logging { cursor: c } => { let n = if output_file.is_some() { 3 } else { 2 }; *c = if *c == 0 { n - 1 } else { *c - 1 }; }
                                        }
                                    }
                                    KeyCode::Down | KeyCode::Char('j') => {
                                        match sub {
                                            HelpSubMenu::View    { cursor: c } => { let n = VIEW_PICKER_ORDER.len();  *c = (*c + 1) % n; }
                                            HelpSubMenu::Sort    { cursor: c } => { let n = HELP_SORTS.len();  *c = (*c + 1) % n; }
                                            HelpSubMenu::Theme   { cursor: c } => { let n = HELP_THEMES.len(); *c = (*c + 1) % n; }
                                            HelpSubMenu::Logging { cursor: c } => { let n = if output_file.is_some() { 3 } else { 2 }; *c = (*c + 1) % n; }
                                        }
                                    }
                                    KeyCode::Enter => {
                                        match sub {
                                            HelpSubMenu::View { cursor: sc } => {
                                                enter_view_id!(VIEW_PICKER_ORDER.get(*sc).copied().unwrap_or(0));
                                                let (vn, vd) = fullscreen_view.notice_label();
                                                dialog = DialogMode::ViewNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(VIEW_NOTICE_SECS),
                                                    view_name: vn, view_desc: vd,
                                                };
                                            }
                                            HelpSubMenu::Sort { cursor: sc } => {
                                                sort_mode = sort_mode_at_idx(*sc);
                                                sort_mode_changed = Some(Instant::now());
                                                if sort_mode == SortMode::None {
                                                    sort_order  = (0..states.len()).collect();
                                                    sort_arrows = vec![None; states.len()];
                                                } else {
                                                    last_sort = Instant::now() - Duration::from_millis(sort_interval_ms);
                                                }
                                                dialog = DialogMode::SortNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(SORT_NOTICE_SECS),
                                                    sort_mode: sort_mode.clone(),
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
                                                args.theme_name = new_tn;
                                                args.theme = args.theme_name.to_theme();
                                                args.theme_changed = Some(Instant::now());
                                                dialog = DialogMode::ThemeNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(THEME_NOTICE_SECS),
                                                    theme_name: HELP_THEMES[(*sc).min(HELP_THEMES.len() - 1)],
                                                };
                                            }
                                            HelpSubMenu::Logging { cursor: sc } => {
                                                if *sc == 2 || output_file.is_some() {
                                                    crate::logfile::write(&format!("output: {} logging stopped", output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                    output_file = None;
                                                    *sub_menu = None;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                } else {
                                                    let fmt = if *sc == 1 { OutputFormat::Json } else { OutputFormat::Csv };
                                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                                        ensure_dialog_space!(dialog_rows);
                                                    }
                                                    dialog = DialogMode::FilenameInput { format: fmt, input: String::new() };
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            } else {
                                // ── Main menu input ──────────────────────────────────────────────
                                let sort_available = states.len() > 1;
                                let has_headers = matches!(fullscreen_view, FullscreenView::Graph | FullscreenView::Worm | FullscreenView::Radar | FullscreenView::Ekg | FullscreenView::Bars | FullscreenView::Pong);
                                let show_axis_menu = matches!(fullscreen_view, FullscreenView::Scatter | FullscreenView::Worm | FullscreenView::Radar);
                                let show_scale = crate::ui::dialogs::view_uses_scale(view_cli_name(fullscreen_view));
                                let show_span  = crate::ui::dialogs::view_uses_span(view_cli_name(fullscreen_view));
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
                                    KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => { dialog = DialogMode::None; }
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
                                                HelpItem::ToggleHelp | HelpItem::CloseHelp => { dialog = DialogMode::None; }
                                                HelpItem::Separator { .. } => {}
                                                HelpItem::ToggleColKeys => {
                                                    show_col_keys = !show_col_keys;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::ToggleExtraStats => {
                                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                                        ensure_dialog_space!(crate::ui::dialogs::STAT_TOGGLE_DIALOG_H + if args.single { 2 } else { 0 });
                                                    }
                                                    dialog = DialogMode::StatColumnToggle {
                                                        cursor: 0,
                                                        identity: identity_column_states(&args, &states, &mode_labels, &targets),
                                                    };
                                                }
                                                HelpItem::Explain => {
                                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                                        let term_h = term_size().1;
                                                        ensure_dialog_space!(term_h);
                                                    }
                                                    dialog = DialogMode::Explain { scroll: 0 };
                                                }
                                                HelpItem::ViewMenu => {
                                                    *sub_menu = Some(HelpSubMenu::View { cursor: view_idx(fullscreen_view) });
                                                }
                                                HelpItem::AxisMenu => {
                                                    if let Some(metric) = saver.as_ref().and_then(Screensaver::metric) {
                                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == metric).unwrap_or(0);
                                                        if !in_alternate_screen { ensure_dialog_space!((AxisMetric::ALL.len() as u16) + 6); }
                                                        dialog = DialogMode::MetricPicker { cursor };
                                                    } else {
                                                        let axis_cursor = match &saver {
                                                            Some(Screensaver::Scatter(sc)) => AxisMetric::ALL.iter().position(|&m| m == sc.x_axis),
                                                            _ => None,
                                                        }.unwrap_or(0);
                                                        if !in_alternate_screen { ensure_dialog_space!((AxisMetric::ALL.len() as u16) + 9); }
                                                        dialog = DialogMode::AxisPicker { cursor: axis_cursor, field: AxisField::X };
                                                    }
                                                }
                                                HelpItem::ToggleHeaders => {
                                                    show_headers = !show_headers;
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::SetScale => { open_scale_picker!(); }
                                                HelpItem::SetSpan => { open_span_picker!(); }
                                                HelpItem::SetWindow => { open_window_picker!(); }
                                                HelpItem::SortMenu if sort_available => {
                                                    *sub_menu = Some(HelpSubMenu::Sort { cursor: sort_idx(&sort_mode) });
                                                }
                                                HelpItem::SortMenu => {
                                                    // N/A: single target, no-op
                                                }
                                                HelpItem::ThemeMenu => {
                                                    let theme_idx = HELP_THEMES.iter().position(|&n| n == args.theme.name).unwrap_or(0);
                                                    *sub_menu = Some(HelpSubMenu::Theme { cursor: theme_idx });
                                                }
                                                HelpItem::FreezeToggle => {
                                                    frozen = !frozen;
                                                    if frozen {
                                                        states_snapshot = states.clone();
                                                        saver_snapshot  = saver.clone();
                                                    }
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::SaveDefaults => {
                                                    let view_cli = match fullscreen_view {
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
                                                    let sort_cli: &'static str = sort_mode.as_str();
                                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                                        ensure_dialog_space!(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H);
                                                    }
                                                    dialog = make_save_defaults_dialog(view_cli, args.theme.name, sort_cli, show_col_keys, args.window, args.max_range, args.span, &args.extra_stats);
                                                }
                                                HelpItem::ReResolve => {
                                                    if !args.no_dns_refresh { fire_due_resolves!(true); }
                                                    *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                }
                                                HelpItem::LoggingMenu => {
                                                    if output_file.is_some() {
                                                        crate::logfile::write(&format!("output: {} logging stopped", output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                        output_file = None;
                                                        *dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                                    } else {
                                                        *sub_menu = Some(HelpSubMenu::Logging { cursor: 0 });
                                                    }
                                                }
                                                HelpItem::Quit => break,
                                            }
                                        }
                                    }
                                    KeyCode::Char('e') => { dialog = DialogMode::Explain { scroll: 0 }; }
                                    KeyCode::Char('d') => {
                                        let view_cli = match fullscreen_view {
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
                                        let sort_cli: &'static str = sort_mode.as_str();
                                        if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                            ensure_dialog_space!(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H);
                                        }
                                        dialog = make_save_defaults_dialog(view_cli, args.theme.name, sort_cli, show_col_keys, args.window, args.max_range, args.span, &args.extra_stats);
                                    }
                                    _ => {
                                        // Execute the action but keep help open; reset the timer.
                                        *dismiss_at = std::time::Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
                                        match code {
                                            KeyCode::Char('v') if !states.is_empty() => {
                                                // Open view sub-menu within help (feature 1)
                                                let vi = view_idx(fullscreen_view);
                                                *sub_menu = Some(HelpSubMenu::View { cursor: vi });
                                            }
                                            KeyCode::Char(' ') => {
                                                frozen = !frozen;
                                                if frozen {
                                                    states_snapshot = states.clone();
                                                    saver_snapshot  = saver.clone();
                                                }
                                                dialog = DialogMode::FreezeNotice {
                                                    dismiss_at: Instant::now() + Duration::from_secs(FREEZE_NOTICE_SECS),
                                                    now_frozen: frozen,
                                                };
                                            }
                                            KeyCode::Char('t') => {
                                                // Open theme sub-menu within help (feature 1)
                                                let ti = HELP_THEMES.iter().position(|&n| n == args.theme.name).unwrap_or(0);
                                                *sub_menu = Some(HelpSubMenu::Theme { cursor: ti });
                                            }
                                            KeyCode::Char('s') if sort_available => {
                                                // Open sort sub-menu within help (feature 1)
                                                *sub_menu = Some(HelpSubMenu::Sort { cursor: sort_idx(&sort_mode) });
                                            }
                                            KeyCode::Char('i') if in_alternate_screen || saver.is_some() => {
                                                show_headers = !show_headers;
                                            }
                                            KeyCode::Char('k') => { show_col_keys = !show_col_keys; }
                                            KeyCode::Char('w') => { open_window_picker!(); }
                                            KeyCode::Char('r') if !args.no_dns_refresh => { fire_due_resolves!(true); }
                                            KeyCode::Char('l') => {
                                                if output_file.is_some() {
                                                    crate::logfile::write(&format!("output: {} logging stopped", output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                                    output_file = None;
                                                } else {
                                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                                        ensure_dialog_space!(dialog_rows);
                                                    }
                                                    dialog = DialogMode::FilenameInput { format: OutputFormat::Csv, input: String::new() };
                                                }
                                            }
                                            KeyCode::Char('0') if !states.is_empty() => { enter_view_id!(10); }
                                            KeyCode::Char(ch @ '1'..='9') if !states.is_empty() => {
                                                let display_c = (ch as u8 - b'1') as usize;
                                                enter_view_id!(VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0));
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        DialogMode::Explain { scroll } => {
                            let max = explain_max_scroll(args.ascii, viewport_h);
                            match code {
                                KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('q') => {
                                    dialog = DialogMode::None;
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
                                            dialog = match result {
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
                                    dialog = DialogMode::None;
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
                                    dialog = DialogMode::None;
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
                                            0 => args.column_vis.mode    = Some(now_on),
                                            1 => args.column_vis.name    = Some(now_on),
                                            2 => {
                                                args.column_vis.port = Some(now_on);
                                                // Port lives inside the mode-badge labels - rebuild them.
                                                for (i, cfg) in targets.iter().enumerate() {
                                                    mode_labels[i] = mode_label_str(&cfg.mode, cfg.port, &args);
                                                }
                                            }
                                            3 => args.column_vis.addr    = Some(now_on),
                                            _ => args.column_vis.resolve = Some(now_on),
                                        }
                                    } else if idx < IDENTITY_COUNT + BASE_STATS.len() {
                                        let stat = BASE_STATS[idx - IDENTITY_COUNT].clone();
                                        if args.hidden_base_stats.contains(&stat) {
                                            args.hidden_base_stats.retain(|s| s != &stat);
                                        } else {
                                            args.hidden_base_stats.push(stat);
                                        }
                                    } else {
                                        let extra_idx = idx - IDENTITY_COUNT - BASE_STATS.len();
                                        let stat = crate::cli::EXTRA_STAT_ALL[extra_idx].clone();
                                        // Mirrors the draw dispatch: draw_single_ui runs only when
                                        // no fullscreen view is covering it.
                                        let single_view_active = args.single && !args.fullscreen
                                            && !fullscreen_all && fullscreen_target.is_none();
                                        if stat == crate::cli::ExtraStat::Status && single_view_active {
                                            // The single view keeps its own status flag (on by default)
                                            // so this doesn't add a status column to the list view.
                                            args.single_status = !args.single_status;
                                        } else if args.extra_stats.contains(&stat) {
                                            args.extra_stats.retain(|s| s != &stat);
                                        } else {
                                            args.extra_stats.push(stat);
                                            crate::cli::sort_extra_stats(&mut args.extra_stats);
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
                                    enter_view_id!(id);
                                    // The picker stays open over the list/single view; make room for it.
                                    if id == 10 || id == 9 { ensure_dialog_space!((HELP_VIEWS.len() as u16) + 9); }
                                }
                            }
                            match code {
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('v') => {
                                    dialog = DialogMode::None;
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
                                    enter_view_id!(id);
                                    if id == 10 || id == 9 { ensure_dialog_space!((HELP_VIEWS.len() as u16) + 9); }
                                    dialog = DialogMode::None;
                                }
                                KeyCode::Char(ch @ '1'..='9') => {
                                    // Digit shortcuts use the global hotkey mapping (VIEW_DISPLAY_ORDER),
                                    // which matches the picker's on-screen order after the '0' slot.
                                    let display_c = (ch as usize) - ('1' as usize);
                                    let id = VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0);
                                    *cursor = VIEW_PICKER_ORDER.iter().position(|&i| i == id).unwrap_or(0);
                                    enter_view_id!(id);
                                    if id == 10 || id == 9 { ensure_dialog_space!((HELP_VIEWS.len() as u16) + 9); }
                                    dialog = DialogMode::None;
                                }
                                _ => {}
                            }
                        }
                        DialogMode::SortPicker { cursor } => {
                            let n = HELP_SORTS.len();
                            macro_rules! apply_sort_at {
                                ($idx:expr) => {
                                    sort_mode = sort_mode_at_idx($idx);
                                    sort_mode_changed = Some(Instant::now());
                                    if sort_mode == SortMode::None {
                                        sort_order  = (0..states.len()).collect();
                                        sort_arrows = vec![None; states.len()];
                                    } else {
                                        last_sort = Instant::now() - Duration::from_millis(sort_interval_ms);
                                    }
                                }
                            }
                            match code {
                                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('s') => {
                                    dialog = DialogMode::None;
                                }
                                KeyCode::Char('r') => {
                                    args.reverse_sort = !args.reverse_sort;
                                    if sort_mode != SortMode::None {
                                        last_sort = Instant::now() - Duration::from_millis(sort_interval_ms);
                                    }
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
                                    dialog = DialogMode::None;
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    let n = HELP_THEMES.len();
                                    *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                    args.theme_name = ThemeName::at_idx(*cursor);
                                    args.theme = args.theme_name.to_theme();
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    let n = HELP_THEMES.len();
                                    *cursor = (*cursor + 1) % n;
                                    args.theme_name = ThemeName::at_idx(*cursor);
                                    args.theme = args.theme_name.to_theme();
                                }
                                _ => {}
                            }
                        }
                        DialogMode::AxisPicker { cursor, field } => {
                            let n = AxisMetric::ALL.len();
                            if let Some(sc) = saver.as_mut().and_then(Screensaver::scatter_mut) {
                                match code {
                                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('a') => {
                                        dialog = DialogMode::None;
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
                                dialog = DialogMode::None;
                            }
                        }
                        DialogMode::ScalePicker(picker) => {
                            let out = picker.handle_key(code);
                            if let Some(v) = out.set {
                                if args.max_range != v {
                                    args.max_range = v;
                                    scale.user_changed();
                                }
                            }
                            if out.close { dialog = DialogMode::None; }
                        }
                        DialogMode::SpanPicker(picker) => {
                            let out = picker.handle_key(code);
                            if let Some(v) = out.set {
                                args.span = v;
                                // Only ever grows here, so previewing a shorter
                                // span never throws away samples.
                                graph_max_entries = graph_max_entries.max(args.graph_history_cap());
                            }
                            if out.close { dialog = DialogMode::None; }
                        }
                        DialogMode::MetricPicker { cursor } => {
                            let n = AxisMetric::ALL.len();
                            if saver.as_ref().is_some_and(|s| s.metric().is_some()) {
                                match code {
                                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('a') => {
                                        dialog = DialogMode::None;
                                    }
                                    KeyCode::Up | KeyCode::Char('k') => {
                                        *cursor = if *cursor == 0 { n - 1 } else { *cursor - 1 };
                                        let m = AxisMetric::ALL[*cursor];
                                        if let Some(s) = saver.as_mut() { s.set_metric(m); }
                                    }
                                    KeyCode::Down | KeyCode::Char('j') => {
                                        *cursor = (*cursor + 1) % n;
                                        let m = AxisMetric::ALL[*cursor];
                                        if let Some(s) = saver.as_mut() { s.set_metric(m); }
                                    }
                                    _ => {}
                                }
                            } else {
                                dialog = DialogMode::None;
                            }
                        }
                        DialogMode::None => {
                            // q/Esc from fullscreen: quit without leaving fullscreen first
                            if (fullscreen_target.is_some() || fullscreen_all)
                                && matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
                                    break;
                                }
                            match code {
                                // NB: Ctrl-C / Ctrl-Q are handled globally above (quit + keep
                                // display); only plain q/Esc need handling here.
                                KeyCode::Char('q') | KeyCode::Esc => break,
                                KeyCode::Char(' ') => {
                                    frozen = !frozen;
                                    if !in_alternate_screen { ensure_dialog_space!(3); }
                                    if frozen {
                                        states_snapshot = states.clone();
                                        saver_snapshot  = saver.clone();
                                    }
                                    dialog = DialogMode::FreezeNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(FREEZE_NOTICE_SECS),
                                        now_frozen: frozen,
                                    };
                                }
                                KeyCode::Char('v') if !states.is_empty() => {
                                    let cursor = view_idx(fullscreen_view);
                                    if !in_alternate_screen { ensure_dialog_space!((HELP_VIEWS.len() as u16) + 9); }
                                    dialog = DialogMode::ViewPicker { cursor };
                                }
                                KeyCode::Char('V') if !states.is_empty() => {
                                    let n = VIEW_PICKER_ORDER.len();
                                    let next = (view_idx(fullscreen_view) + 1) % n;
                                    let id = VIEW_PICKER_ORDER.get(next).copied().unwrap_or(0);
                                    enter_view_id!(id);
                                    let (vn, vd) = fullscreen_view.notice_label();
                                    dialog = DialogMode::ViewNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(VIEW_NOTICE_SECS),
                                        view_name: vn, view_desc: vd,
                                    };
                                }
                                KeyCode::Char('h') | KeyCode::Enter => {
                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                        let sn = match &sort_mode { SortMode::None => "n/a", _ => "name" };
                                        let vn = fullscreen_view.notice_label().0;
                                        let ideal_h = help_dialog_ideal_height(vn, sn);
                                        let term_h  = term_size().1;
                                        ensure_dialog_space!(ideal_h.min(term_h));
                                    }
                                    dialog = DialogMode::Help { page: 0, scroll: 0, dismiss_at: std::time::Instant::now() + Duration::from_secs(HELP_DISMISS_SECS), logo: LogoAnim::new(), cursor: 0, sub_menu: None, collapsed: [false; 3] };
                                }
                                KeyCode::Char('e') => {
                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                        let term_h = term_size().1;
                                        ensure_dialog_space!(term_h);
                                    }
                                    dialog = DialogMode::Explain { scroll: 0 };
                                }
                                // Undocumented: about screen (logo, build version, effective command line).
                                KeyCode::Char('A') => {
                                    let rt = crate::session::RuntimeSettings {
                                        view: view_cli_name(fullscreen_view),
                                        sort: sort_mode.as_str(),
                                        keys: show_col_keys,
                                    };
                                    let command = crate::session::effective_command(&args, &rt);
                                    if !in_alternate_screen {
                                        let (term_w, term_h) = term_size();
                                        let need = about_dialog_height(&command, &args.input_files, term_w, args.ascii, &args.theme) + LogoAnim::HEIGHT + 1;
                                        ensure_dialog_space!(need.min(term_h));
                                    }
                                    dialog = DialogMode::About { logo: LogoAnim::new(), command };
                                }

                                KeyCode::Char('s') if states.len() > 1 => {
                                    let cursor = sort_idx(&sort_mode);
                                    if !in_alternate_screen { ensure_dialog_space!((HELP_SORTS.len() as u16) + 5); }
                                    dialog = DialogMode::SortPicker { cursor };
                                }
                                KeyCode::Char('S') if states.len() > 1 => {
                                    let n = HELP_SORTS.len();
                                    let idx = (sort_idx(&sort_mode) + 1) % n;
                                    sort_mode = sort_mode_at_idx(idx);
                                    sort_mode_changed = Some(Instant::now());
                                    if sort_mode == SortMode::None {
                                        sort_order  = (0..states.len()).collect();
                                        sort_arrows = vec![None; states.len()];
                                    } else {
                                        last_sort = Instant::now() - Duration::from_millis(sort_interval_ms);
                                    }
                                    dialog = DialogMode::SortNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(SORT_NOTICE_SECS),
                                        sort_mode: sort_mode.clone(),
                                    };
                                }
                                KeyCode::Char('t') => {
                                    let cursor = HELP_THEMES.iter().position(|&n| n == args.theme.name).unwrap_or(0);
                                    if !in_alternate_screen { ensure_dialog_space!((HELP_THEMES.len() as u16) + 5); }
                                    dialog = DialogMode::ThemePicker { cursor };
                                }
                                // Shift-T is handled globally above (before dialog routing).
                                KeyCode::Char('y') if crate::ui::dialogs::view_uses_scale(view_cli_name(fullscreen_view)) => {
                                    open_scale_picker!();
                                }
                                KeyCode::Char('x') if crate::ui::dialogs::view_uses_span(view_cli_name(fullscreen_view)) => {
                                    open_span_picker!();
                                }
                                KeyCode::Char('a') if saver.as_ref().is_some_and(|s| s.metric().is_some() || matches!(s, Screensaver::Scatter(_))) => {
                                    if let Some(metric) = saver.as_ref().and_then(Screensaver::metric) {
                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == metric).unwrap_or(0);
                                        if !in_alternate_screen { ensure_dialog_space!((AxisMetric::ALL.len() as u16) + 6); }
                                        dialog = DialogMode::MetricPicker { cursor };
                                    } else if let Some(Screensaver::Scatter(sc)) = saver.as_ref() {
                                        let cursor = AxisMetric::ALL.iter().position(|&m| m == sc.x_axis).unwrap_or(0);
                                        if !in_alternate_screen { ensure_dialog_space!((AxisMetric::ALL.len() as u16) + 9); }
                                        dialog = DialogMode::AxisPicker { cursor, field: AxisField::X };
                                    }
                                }
                                KeyCode::Char('i') if in_alternate_screen || saver.is_some() => {
                                    show_headers = !show_headers;
                                }
                                KeyCode::Char('c') => {
                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                        ensure_dialog_space!(crate::ui::dialogs::STAT_TOGGLE_DIALOG_H + if args.single { 2 } else { 0 });
                                    }
                                    dialog = DialogMode::StatColumnToggle {
                                        cursor: 0,
                                        identity: identity_column_states(&args, &states, &mode_labels, &targets),
                                    };
                                }
                                KeyCode::Up | KeyCode::Down if crate::ui::dialogs::view_steps_scale(view_cli_name(fullscreen_view)) => {
                                    let drawn = current_scale!(&states);
                                    let (changed, notice) = crate::ui::dialogs::step_scale(&mut args, drawn, code == KeyCode::Up);
                                    if changed { scale.user_changed(); }
                                    dialog = DialogMode::AxisNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(AXIS_NOTICE_SECS),
                                        notice,
                                    };
                                }
                                KeyCode::Left | KeyCode::Right if crate::ui::dialogs::view_uses_span(view_cli_name(fullscreen_view)) => {
                                    // Older samples are on the left, so Left reaches further back.
                                    let notice = crate::ui::dialogs::step_span(
                                        &mut args, view_cli_name(fullscreen_view), term_size().0, code == KeyCode::Left,
                                    );
                                    // Only ever grows here, like the 'x' dialog.
                                    graph_max_entries = graph_max_entries.max(args.graph_history_cap());
                                    dialog = DialogMode::AxisNotice {
                                        dismiss_at: Instant::now() + Duration::from_secs(AXIS_NOTICE_SECS),
                                        notice,
                                    };
                                }
                                KeyCode::Up | KeyCode::Down if fullscreen_view == FullscreenView::Single && target_count == 1 => {
                                    let disp: &[TargetState] = if frozen { &states_snapshot[..] } else { &states[..] };
                                    let disp_col_widths = compute_col_widths(disp, args.is_window(), &args.extra_stats, &args.hidden_base_stats, args.ipv6, &args.column_vis, args.interval);
                                    let (term_w, term_h) = term_size();
                                    let full_area = ratatui::layout::Rect { x: 0, y: 0, width: term_w, height: term_h };
                                    let max_rows = (single_history_avail(full_area, disp, &args, &disp_col_widths) as u16).max(1);
                                    args.history_rows = if code == KeyCode::Up {
                                        (args.history_rows + 1).min(max_rows)
                                    } else {
                                        args.history_rows.saturating_sub(1)
                                    };
                                    // The inline viewport must be resized to make room for
                                    // (or reclaim) the scrolling history rows.
                                    if args.single && !in_alternate_screen {
                                        let needed = list_viewport_h(target_count, show_col_keys, args.history_rows, true);
                                        if needed != viewport_h {
                                            let viewport_top = terminal.get_frame().area().y;
                                            viewport_h = needed;
                                            drop(terminal);
                                            let _ = execute!(io::stdout(),
                                                cursor::MoveTo(0, viewport_top),
                                                terminal::Clear(terminal::ClearType::FromCursorDown));
                                            let backend = CrosstermBackend::new(io::stdout());
                                            terminal = Terminal::with_options(backend, TerminalOptions {
                                                viewport: Viewport::Inline(viewport_h),
                                            })?;
                                            terminal.clear()?;
                                        }
                                    }
                                }
                                KeyCode::Char('k') => {
                                    show_col_keys = !show_col_keys;
                                    // In list/single mode the inline viewport must be resized to make room
                                    // for (or reclaim) the 2-row col-key header.
                                    if (args.list || args.single) && !in_alternate_screen {
                                        let needed = target_count as u16 + if show_col_keys { 2 } else { 0 };
                                        if needed != viewport_h {
                                            let viewport_top = terminal.get_frame().area().y;
                                            viewport_h = needed;
                                            drop(terminal);
                                            let _ = execute!(io::stdout(),
                                                cursor::MoveTo(0, viewport_top),
                                                terminal::Clear(terminal::ClearType::FromCursorDown));
                                            let backend = CrosstermBackend::new(io::stdout());
                                            terminal = Terminal::with_options(backend, TerminalOptions {
                                                viewport: Viewport::Inline(viewport_h),
                                            })?;
                                            terminal.clear()?;
                                        }
                                    }
                                }
                                KeyCode::Char('w') => { open_window_picker!(); }
                                KeyCode::Char('r') if !args.no_dns_refresh => {
                                    fire_due_resolves!(true);
                                }
                                KeyCode::Char('d') => {
                                    let view_cli = match fullscreen_view {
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
                                    let sort_cli: &'static str = sort_mode.as_str();
                                    if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                        ensure_dialog_space!(crate::ui::dialogs::SAVE_DEFAULTS_DIALOG_H);
                                    }
                                    dialog = make_save_defaults_dialog(view_cli, args.theme.name, sort_cli, show_col_keys, args.window, args.max_range, args.span, &args.extra_stats);
                                }
                                KeyCode::Char('l') => {
                                    if output_file.is_some() {
                                        crate::logfile::write(&format!("output: {} logging stopped", output_file.as_ref().map(|f| f.format_name()).unwrap_or("")));
                                        output_file = None;
                                    } else {
                                        if !in_alternate_screen && !args.fullscreen && !args.worm && !args.radar {
                                            ensure_dialog_space!(dialog_rows);
                                        }
                                        dialog = DialogMode::FilenameInput {
                                            format: OutputFormat::Csv,
                                            input: String::new(),
                                        };
                                    }
                                }
                                KeyCode::Char('0') if !states.is_empty() => { enter_view_id!(10); }
                                KeyCode::Char(ch @ '1'..='9') if !states.is_empty() => {
                                    let display_c = (ch as u8 - b'1') as usize;
                                    enter_view_id!(VIEW_DISPLAY_ORDER.get(display_c).copied().unwrap_or(0));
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
                let slot = match task_id_to_state.get(&msg.task_id) {
                    Some(&s) => s,
                    None     => continue,
                };

                let was_drop    = msg.outcome.is_err();
                if !was_drop { session_packets_received += 1; }
                session_bytes_sent     += msg.bytes_sent;
                session_bytes_received += msg.bytes_received;
                states[slot].warn_rtt = args.warn_rtt; // for the `slow` status grade
                states[slot].record_result(msg.seq, msg.outcome, args.window, msg.dup);
                if was_drop && args.alert { print!("\x07"); }

                if let Some(ref mut f) = output_file {
                    f.write_row(
                        &states[slot],
                        targets[slot].hostname.as_deref(),
                        targets[slot].port,
                        &targets[slot].mode,
                        msg.seq,
                        msg.dup,
                        msg.outcome,
                    );
                }

                if let (false, Ok(rtt_ms), Some(thresh)) = (was_drop, msg.outcome, args.warn_rtt) {
                    if rtt_ms >= thresh {
                        print!("\x07");
                        states[slot].threshold_flash = 6;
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
                                states[*slot].resolving = false;
                                states[*slot].resolve_error = Some(msg.clone());
                                never_resolved[*slot] = true;
                            }
                            if count_reached!() { break; }
                        }
                        InitResolveResult::Ok { slots, ip, hostname, label } => {
                            // Apply the shared DNS result to every slot that requested it.
                            for &slot in &slots {
                                states[slot].resolving = false;
                                if !states[slot].custom_label {
                                    states[slot].label = label.clone();
                                }
                                states[slot].current_ip = Some(ip);
                                *targets[slot].ip.lock().unwrap() = ip;
                                targets[slot].hostname = hostname.clone();

                                // Spawn probe task for this now-resolved slot.
                                start_probe!(slot, Duration::from_millis(stagger_ms * slot as u64));
                            }
                        }
                    }
                }
            }

            // DNS re-resolution tick (per-target check every second)
            _ = resolve_check.tick() => {
                fire_due_resolves!(false);
            }

            // DNS re-resolution result
            res = resolve_rx.recv() => {
                if let Some(r) = res {
                    session_re_resolves += 1;
                    for &i in &r.indices {
                        states[i].resolving = false;
                        if let Some(new_ip) = r.new_ip {
                            let old_ip = states[i].current_ip;
                            if old_ip != Some(new_ip) {
                                states[i].prev_ip        = old_ip;
                                *targets[i].ip.lock().unwrap() = new_ip;
                                states[i].current_ip     = Some(new_ip);
                                if !states[i].custom_label {
                                    states[i].label = r.new_label.clone();
                                }
                                states[i].last_scale     = 0.0;
                                states[i].trail          = VecDeque::new();
                                states[i].bar_ema        = 0.0;
                                states[i].resolve_notice = 8;
                                if let Some(old_ip) = old_ip {
                                    states[i].ip_changes += 1;
                                    states[i].ip_changed_at = Some(crate::time::Instant::now());
                                    if let Some(ref host) = targets[i].hostname {
                                        crate::logfile::write(&format!(
                                            "dns: '{}' changed from {} to {}", host, old_ip, new_ip
                                        ));
                                    }
                                } else {
                                    // First successful resolution after an initial failure -
                                    never_resolved[i] = false;
                                    // no probe task was ever spawned for this slot, so start one now.
                                    start_probe!(i, Duration::from_millis(0));
                                }
                            }
                        } else {
                            // Re-resolution failed - restore the error so the UI shows it.
                            if let Some(ref host) = targets[i].hostname {
                                states[i].resolve_error = Some(format!("cannot resolve '{}'", host));
                                crate::logfile::write(&format!("dns: re-resolve failed for '{}'", host));
                            }
                        }
                    }
                }
            }

            // Graph history tick - independent of probe rate
            _ = graph_ticker.tick(), if !frozen => {
                for s in states.iter_mut().filter(|s| !s.waiting) {
                    s.flush_to_graph(graph_max_entries);
                }
            }

            // Periodic stats log (every 60 seconds)
            _ = stats_ticker.tick() => {
                crate::logfile::write(&format!(
                    "stats: probes_sent={} packets_received={} bytes_sent={} bytes_received={} re_resolves={} ui_updates={}",
                    session_probes_sent, session_packets_received, session_bytes_sent, session_bytes_received, session_re_resolves, session_ui_updates,
                ));
            }

            // Periodic session snapshot (also fires on exit, below the loop)
            _ = session_ticker.tick(), if session_ctx.enabled => {
                let _ = save_session!();
            }

            // Periodic --summary-json snapshot (also fires at startup and exit)
            _ = summary_json_ticker.tick(), if args.summary_json.is_some() => {
                save_summary_json!();
            }

            // UI tick
            _ = ui_ticker.tick() => {
                tick_count += 1;
                // Advance fullscreen logo Waiting phase (1 Hz is enough resolution)
                fullscreen_logo.tick();
                // Auto-dismiss toast dialogs regardless of frozen state
                if let DialogMode::FreezeNotice { dismiss_at, .. } | DialogMode::SortNotice { dismiss_at, .. } | DialogMode::ThemeNotice { dismiss_at, .. } | DialogMode::AxisNotice { dismiss_at, .. } | DialogMode::ViewNotice { dismiss_at, .. } = &mut dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        dialog = DialogMode::None;
                    }
                }

                if frozen { continue; }
                // Auto-dismiss timed warning
                if let DialogMode::Warning { dismiss_at, .. } = &dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        dialog = DialogMode::None;
                    }
                }
                // Auto-dismiss help after countdown
                if let DialogMode::Help { dismiss_at, logo, .. } = &mut dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        logo.start_draw_out();
                    }
                }
                sync_and_tick_scale_anim(&mut states);

                // Age samples out of the stats window even when no results are
                // arriving (a target that's down only produces a drop per timeout).
                {
                    let now = Instant::now();
                    for s in states.iter_mut() {
                        s.expire_window_and_regrade(now, args.window);
                    }
                }

                // Periodic sort pass (only in multi-target fullscreen).
                if sort_mode != SortMode::None && states.len() > 1
                    && last_sort.elapsed().as_millis() as u64 >= sort_interval_ms
                {
                    let now = Instant::now();
                    let rev = args.reverse_sort;
                    macro_rules! bubble_swap_f64 {
                        ($i:expr, $ka:expr, $kb:expr) => {
                            let should_swap = if rev { $ka < $kb } else { $ka > $kb };
                            if should_swap {
                                let b_slot = sort_order[$i + 1];
                                let a_slot = sort_order[$i];
                                sort_order.swap($i, $i + 1);
                                sort_arrows[b_slot] = Some((now, true));
                                sort_arrows[a_slot] = Some((now, false));
                            }
                        }
                    }
                    match sort_mode {
                        SortMode::Name => {
                            // Full stable sort by: mode type, then display name (label > hostname > IP).
                            let name_key = |slot: usize| -> (u8, String, u128) {
                                let type_ord = match targets[slot].mode {
                                    PingMode::Icmp  => 0u8,
                                    PingMode::Udp   => 1,
                                    PingMode::Tcp   => 2,
                                    PingMode::Tls   => 3,
                                    PingMode::Ssh   => 4,
                                    PingMode::Http  => 5,
                                    PingMode::Https => 6,
                                    PingMode::Dns   => 7,
                                    PingMode::Ntp   => 8,
                                    PingMode::Smtp  => 9,
                                    PingMode::Smtps => 10,
                                    PingMode::Exec  => 11,
                                    PingMode::Quic  => 12,
                                };
                                let display = if states[slot].custom_label {
                                    states[slot].label.to_lowercase()
                                } else if let Some(ref h) = targets[slot].hostname {
                                    h.to_lowercase()
                                } else {
                                    String::new()
                                };
                                let ip_num = match states[slot].current_ip {
                                    Some(std::net::IpAddr::V4(a)) => u32::from(a) as u128,
                                    Some(std::net::IpAddr::V6(a)) => u128::from(a),
                                    None => u128::MAX,
                                };
                                (type_ord, display, ip_num)
                            };
                            if rev {
                                sort_order.sort_by_key(|&a| std::cmp::Reverse(name_key(a)));
                            } else {
                                sort_order.sort_by_key(|&a| name_key(a));
                            }
                        }
                        SortMode::Seen => {
                            // Bubble-sort pass: most recently responded (host up) to top;
                            // never-up targets sink to the bottom.
                            let n = sort_order.len();
                            let win_sort_key = |slot: usize| -> f64 {
                                states[slot].last_up
                                    .map(|t| now.saturating_duration_since(t).as_secs_f64())
                                    .unwrap_or(f64::MAX)
                            };
                            for i in 0..n.saturating_sub(1) {
                                let a = sort_order[i];
                                let b = sort_order[i + 1];
                                if states[a].waiting || states[b].waiting { continue; }
                                let ka = win_sort_key(a);
                                let kb = win_sort_key(b);
                                bubble_swap_f64!(i, ka, kb);
                            }
                        }
                        SortMode::Lost => {
                            // Bubble-sort pass: never dropped first, then longest since the
                            // last drop; most recent drop (or currently down) to bottom.
                            let n = sort_order.len();
                            let win_sort_key = |slot: usize| -> f64 {
                                states[slot].last_drop_at
                                    .map(|t| -now.saturating_duration_since(t).as_secs_f64())
                                    .unwrap_or(f64::NEG_INFINITY)
                            };
                            for i in 0..n.saturating_sub(1) {
                                let a = sort_order[i];
                                let b = sort_order[i + 1];
                                if states[a].waiting || states[b].waiting { continue; }
                                let ka = win_sort_key(a);
                                let kb = win_sort_key(b);
                                bubble_swap_f64!(i, ka, kb);
                            }
                        }
                        SortMode::Mtr | SortMode::Avg | SortMode::Loss | SortMode::Std | SortMode::Jitter
                        | SortMode::P50 | SortMode::P95 | SortMode::P99 | SortMode::P01 | SortMode::P10
                        | SortMode::Cv | SortMode::Jitpct | SortMode::Srtt => {
                            // Bubble-sort pass, one position per interval, lowest to top.
                            // Keys come from the same window-or-lifetime stats the columns
                            // show. Nothing to rank yet, or (for RTT stats) every probe
                            // lost, sinks to the bottom; loss itself ranks as-is.
                            // Targets with < 3 results or still waiting stay put.
                            let window = args.is_window();
                            let n = sort_order.len();
                            let sort_key = |slot: usize| -> f64 {
                                let s = &states[slot];
                                let all_lost = if window { s.win_loss_pct() } else { s.life_loss_pct() } >= 100.0;
                                if all_lost && !matches!(sort_mode, SortMode::Loss) { return f64::MAX; }
                                s.sort_stat(&sort_mode, window).unwrap_or(f64::MAX)
                            };
                            for i in 0..n.saturating_sub(1) {
                                let a = sort_order[i];
                                let b = sort_order[i + 1];
                                if states[a].total_sent < 3 || states[b].total_sent < 3 { continue; }
                                if states[a].waiting || states[b].waiting { continue; }
                                let ka = sort_key(a);
                                let kb = sort_key(b);
                                bubble_swap_f64!(i, ka, kb);
                            }
                        }
                        SortMode::None => unreachable!(),
                    }
                    last_sort = now;
                }

                // Update EMA and trail
                let shared_scale = current_scale!(&states);
                for state in states.iter_mut() {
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
                if !fast_mode_active!() { needs_frame = true; }
            }

            // Fast tick (~200 ms) - drives screensaver animation stepping, dialog
            // countdowns, and the fast frame cadence while fast_mode_active! holds.
            _ = fast_ticker.tick(), if fast_mode_active!() => {
                // Auto-dismiss toast dialogs regardless of frozen state
                if let DialogMode::FreezeNotice { dismiss_at, .. } | DialogMode::SortNotice { dismiss_at, .. } | DialogMode::ThemeNotice { dismiss_at, .. } | DialogMode::AxisNotice { dismiss_at, .. } | DialogMode::ViewNotice { dismiss_at, .. } = &mut dialog {
                    if std::time::Instant::now() >= *dismiss_at {
                        dialog = DialogMode::None;
                    }
                }
                // Tick logo animation and close help when draw-out completes
                if let DialogMode::Help { logo, .. } = &mut dialog {
                    logo.tick();
                    if logo.is_done() {
                        dialog = DialogMode::None;
                    }
                }
                if let DialogMode::About { logo, .. } = &mut dialog {
                    logo.tick();
                }
                // Tick the fullscreen ambient logo
                fullscreen_logo.tick();
                // Expire the graph dissolve animation in every view, so the flag
                // can't stay armed (and pin the fast cadence) in screensaver modes.
                // The frame this tick requests (below) is what starts a scale
                // change that was queued behind the animation that just ended.
                if !frozen { scale::expire_graph_anims(&mut states, Instant::now()); }

                // Advance whichever screensaver is active; rendering happens in
                // draw_frame! below using the same animation-locked scale.
                if !frozen {
                    let shared_scale = current_scale!(&states);
                    if let Some(sv) = saver.as_mut() {
                        sv.step(&screensaver::StepCtx {
                            states:        &states,
                            args:          &args,
                            term:          term_size(),
                            show_headers,
                            show_col_keys,
                            shared_scale,
                            sort_mode:     &sort_mode,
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
            draw_frame!();
        }
    }

    // From here on a signal (e.g. a second Ctrl-C from `timeout`) exits immediately.
    crate::signals::release();

    // Final session snapshot so the run is restartable up to the moment it ended.
    let session_saved = save_session!();
    // Final --summary-json snapshot with the run's last-known stats.
    save_summary_json!();

    for (_, tx) in &task_cancels {
        let _ = tx.send(true);
    }
    drop(probe_tx); // now let rx drain

    // SIGHUP: the terminal is usually gone - restore what we can, print nothing.
    if let Some(sig @ crate::signals::Signal::Hup) = exit_signal {
        drop(terminal);
        crate::signals::restore_terminal();
        crate::logfile::write("vlat stopped (terminal hung up)");
        process::exit(sig.exit_code());
    }
    // Close any open dialog and do one final draw so the screen is clean, and so the
    // frame we are about to snapshot/preserve matches whatever the user was just looking at.
    dialog = DialogMode::None;
    // IMPORTANT (regression guard): use the exact same renderer as the live loop
    // (`draw_frame!`) for this final frame.  This MUST dispatch to every view -
    // list, graph (single + multi), worm, radar, ekg, bars, pong - and honour the
    // `frozen` snapshot.  A previous version re-implemented the dispatch here by hand
    // and only handled list/graph, so Ctrl-C from any screensaver view snapshotted a
    // *list* frame instead of the view on screen ("Ctrl-C preserve view doesn't work
    // in fullscreen views").  Routing through draw_frame! means new views are covered
    // automatically and can never regress this path again.
    //
    // draw_frame! also updates bookkeeping that nothing reads after this final
    // frame - allow the dead stores.
    #[allow(unused_assignments)]
    {
        capture_frame = true;
        draw_frame!();
    }
    // The frame that was just drawn, snapshotted from inside draw_frame! via the
    // CompletedFrame (NOT terminal.current_buffer_mut(), which ratatui has already reset).
    let saved_buf = captured_buf;
    // A session that spent its whole life in the single-target view, never switching
    // to any other view, replaces the view with its summary rather than printing it
    // below. Single is always inline (never the alternate screen), so it has its own
    // exit branch below (which still honours keep_display) rather than threading
    // through the others. (Which summary prints - the three-line single-target one
    // or the table - is print_summary's call, by target count, in every view.)
    let single_only_session = fullscreen_view == FullscreenView::Single && !used_other_view;
    // The buffer's own area carries the viewport's absolute y-offset, which the
    // single-view-only exit path needs too (to anchor its one-line summary right
    // after the command invocation, not just when keep_display is set).
    let inline_viewport_top = if !in_alternate_screen && (keep_display || single_only_session) {
        saved_buf.as_ref().map(|b| b.area.y).unwrap_or(0)
    } else {
        0
    };
    // How many rows the rendered frame actually fills, measured from the buffer rather
    // than from `viewport_h`.  The inline viewport gets permanently expanded by
    // `ensure_dialog_space!` the first time any dialog opens and is never shrunk back, so
    // `viewport_h` overstates the visible content height.  Using it to position the summary
    // left a block of blank lines between the list and the summary ("lots of linefeeds").
    let inline_content_rows = if !in_alternate_screen && keep_display {
        saved_buf.as_ref().map(buffer_content_rows).unwrap_or(0)
    } else {
        0
    };
    drop(terminal);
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
            // ensure_dialog_space! inflated viewport_h at some point this run. If the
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
                    viewport_h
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
        } else if in_alternate_screen {
            // Leave alternate screen - restores the main buffer and the cursor to
            // the position saved when EnterAlternateScreen was called.
            let _ = execute!(out, terminal::LeaveAlternateScreen);
            crate::signals::set_alt_screen(false);
            if keep_display {
                if let Some(buf) = saved_buf {
                    // Clear the restored main buffer and replay the last frame so the
                    // graph is visible on the console, with the summary printed below.
                    let _ = execute!(
                        out,
                        terminal::Clear(terminal::ClearType::All),
                        cursor::MoveTo(0, 0)
                    );
                    out.flush().ok();
                    dump_buffer_ansi(&buf);
                }
            } else if !args.fullscreen {
                // Startup screensaver or runtime inline→fullscreen: cursor is restored to
                // the viewport top (or user's original cursor) - clear from there to end.
                let _ = execute!(out, terminal::Clear(terminal::ClearType::FromCursorDown));
            }
            // Startup --fullscreen: LeaveAlternateScreen already restored the original
            // terminal content; just fall through and print the summary there.
        } else if viewport_h > 0 {
            if keep_display {
                // Leave the inline TUI visible; jump to the row just below the rendered
                // content (not the full, possibly dialog-expanded viewport - see
                // inline_content_rows) so the summary hugs the list regardless of where
                // ratatui left the cursor or how tall the viewport grew.
                let rows = if inline_content_rows > 0 {
                    inline_content_rows
                } else {
                    viewport_h
                };
                let _ = execute!(out, cursor::MoveTo(0, inline_viewport_top + rows));
            } else {
                // Inline mode: erase the viewport rows.
                write!(out, "\x1b[{}A\x1b[J", viewport_h).ok();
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
        let exec_cmd_strs: Vec<String> = targets.iter().map(|t| (*t.exec_cmd).clone()).collect();
        let elapsed_secs =
            crate::session::epoch_ms().saturating_sub(session_ctx.started_at_ms) / 1000;
        // Only point to the saved session if the final save actually landed.
        let more_cmd = if session_saved {
            session_ctx.summary_command()
        } else {
            None
        };
        let opts = SummaryOpts {
            width: summary_width(),
            more_cmd: more_cmd.as_deref(),
        };
        print_summary(
            &states,
            &mode_labels,
            &exec_cmd_strs,
            &deleted_states,
            &deleted_mode_labels,
            &[],
            &args,
            elapsed_secs,
            &opts,
        );
    }
    crate::logfile::write(&format!(
        "stats (final): probes_sent={} packets_received={} bytes_sent={} bytes_received={} re_resolves={} ui_updates={}",
        session_probes_sent, session_packets_received, session_bytes_sent, session_bytes_received, session_re_resolves, session_ui_updates,
    ));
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

/// Return the number of rows from the top of `buf` up to and including the last row
/// that contains a non-blank cell.  On exit this lets us place the summary directly
/// below the visible content instead of below an over-tall viewport (the inline list
/// viewport is permanently expanded by ensure_dialog_space! the first time a dialog
/// opens and never shrinks back).  Returns 0 for a completely blank buffer.
fn buffer_content_rows(buf: &ratatui::buffer::Buffer) -> u16 {
    let area = buf.area;
    let mut rows = 0u16;
    for y in area.top()..area.bottom() {
        let has_content = (area.left()..area.right()).any(|x| {
            buf.cell((x, y)).is_some_and(|c| {
                let s = c.symbol();
                !s.is_empty() && s != " "
            })
        });
        if has_content {
            rows = y - area.top() + 1;
        }
    }
    rows
}

/// Replay a ratatui buffer to stdout using raw ANSI escape codes.
/// Used by the Ctrl-C / Ctrl-Q "quit keeping display" path to print the last TUI frame
/// to the main screen buffer after leaving the alternate screen.
fn dump_buffer_ansi(buf: &ratatui::buffer::Buffer) {
    // Trim trailing blank rows so the summary prints immediately below the visible
    // content rather than after a band of empty lines (and so a short frame doesn't
    // needlessly scroll the whole terminal on exit).
    let bottom = buf.area.top() + buffer_content_rows(buf);
    dump_buffer_ansi_rows(buf, buf.area.top(), bottom, buf.area.left());
}

/// Replay rows `[top, bottom)`, columns from `left` onward, of a ratatui buffer to
/// stdout using raw ANSI escape codes, preserving each cell's exact fg/bg/style.
/// Shared by `dump_buffer_ansi` (the whole frame, from its leftmost column) and the
/// single-view-only exit path (just its last row, skipping the border glyph column
/// so a colorful "vlat:" wordmark can take its place instead).
fn dump_buffer_ansi_rows(buf: &ratatui::buffer::Buffer, top: u16, bottom: u16, left: u16) {
    use std::io::Write;
    let mut out = io::stdout();

    let area = buf.area;
    let mut line = String::with_capacity(area.width as usize * 20);

    for y in top..bottom {
        line.clear();
        for x in left..area.right() {
            let Some(cell) = buf.cell((x, y)) else {
                continue;
            };
            if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                continue;
            }
            line.push_str("\x1b[0m");
            push_sgr(&mut line, cell.fg, cell.bg, cell.modifier);
            line.push_str(cell.symbol());
        }
        line.push_str("\x1b[0m\r\n");
        out.write_all(line.as_bytes()).ok();
    }
    out.flush().ok();
}

/// Append the SGR escapes for a ratatui fg/bg/modifier set to `line`.
fn push_sgr(
    line: &mut String,
    fg: ratatui::style::Color,
    bg: ratatui::style::Color,
    modifier: ratatui::style::Modifier,
) {
    use ratatui::style::{Color, Modifier};
    use std::fmt::Write as FmtWrite;
    match fg {
        Color::Reset => {}
        Color::Black => line.push_str("\x1b[30m"),
        Color::Red => line.push_str("\x1b[31m"),
        Color::Green => line.push_str("\x1b[32m"),
        Color::Yellow => line.push_str("\x1b[33m"),
        Color::Blue => line.push_str("\x1b[34m"),
        Color::Magenta => line.push_str("\x1b[35m"),
        Color::Cyan => line.push_str("\x1b[36m"),
        Color::Gray => line.push_str("\x1b[37m"),
        Color::DarkGray => line.push_str("\x1b[90m"),
        Color::LightRed => line.push_str("\x1b[91m"),
        Color::LightGreen => line.push_str("\x1b[92m"),
        Color::LightYellow => line.push_str("\x1b[93m"),
        Color::LightBlue => line.push_str("\x1b[94m"),
        Color::LightMagenta => line.push_str("\x1b[95m"),
        Color::LightCyan => line.push_str("\x1b[96m"),
        Color::White => line.push_str("\x1b[97m"),
        Color::Rgb(r, g, b) => {
            let _ = write!(line, "\x1b[38;2;{r};{g};{b}m");
        }
        Color::Indexed(n) => {
            let _ = write!(line, "\x1b[38;5;{n}m");
        }
    }
    match bg {
        Color::Reset => {}
        Color::Black => line.push_str("\x1b[40m"),
        Color::Red => line.push_str("\x1b[41m"),
        Color::Green => line.push_str("\x1b[42m"),
        Color::Yellow => line.push_str("\x1b[43m"),
        Color::Blue => line.push_str("\x1b[44m"),
        Color::Magenta => line.push_str("\x1b[45m"),
        Color::Cyan => line.push_str("\x1b[46m"),
        Color::Gray => line.push_str("\x1b[47m"),
        Color::DarkGray => line.push_str("\x1b[100m"),
        Color::LightRed => line.push_str("\x1b[101m"),
        Color::LightGreen => line.push_str("\x1b[102m"),
        Color::LightYellow => line.push_str("\x1b[103m"),
        Color::LightBlue => line.push_str("\x1b[104m"),
        Color::LightMagenta => line.push_str("\x1b[105m"),
        Color::LightCyan => line.push_str("\x1b[106m"),
        Color::White => line.push_str("\x1b[107m"),
        Color::Rgb(r, g, b) => {
            let _ = write!(line, "\x1b[48;2;{r};{g};{b}m");
        }
        Color::Indexed(n) => {
            let _ = write!(line, "\x1b[48;5;{n}m");
        }
    }
    let m = modifier;
    if m.contains(Modifier::BOLD) {
        line.push_str("\x1b[1m");
    }
    if m.contains(Modifier::DIM) {
        line.push_str("\x1b[2m");
    }
    if m.contains(Modifier::ITALIC) {
        line.push_str("\x1b[3m");
    }
    if m.contains(Modifier::UNDERLINED) {
        line.push_str("\x1b[4m");
    }
    if m.contains(Modifier::SLOW_BLINK) {
        line.push_str("\x1b[5m");
    }
    if m.contains(Modifier::RAPID_BLINK) {
        line.push_str("\x1b[6m");
    }
    if m.contains(Modifier::REVERSED) {
        line.push_str("\x1b[7m");
    }
    if m.contains(Modifier::HIDDEN) {
        line.push_str("\x1b[8m");
    }
    if m.contains(Modifier::CROSSED_OUT) {
        line.push_str("\x1b[9m");
    }
}

/// A styled line as ANSI text (plain text when `nc`), for printing after the TUI is gone.
fn line_to_ansi(line: &ratatui::text::Line, nc: bool) -> String {
    let mut out = String::new();
    for span in &line.spans {
        let st = line.style.patch(span.style);
        if nc || st == ratatui::style::Style::default() {
            out.push_str(&span.content);
            continue;
        }
        push_sgr(
            &mut out,
            st.fg.unwrap_or(ratatui::style::Color::Reset),
            st.bg.unwrap_or(ratatui::style::Color::Reset),
            st.add_modifier,
        );
        out.push_str(&span.content);
        out.push_str("\x1b[0m");
    }
    out
}

fn fmt_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Print the end-of-session summary for a saved session file - the picker's
/// "summary & exit" action.  Rebuilds minimal TargetStates from the saved
/// aggregates so the output matches what quitting the live run printed.
pub fn print_saved_summary(sess: &crate::session::SessionFile, args: &Args) {
    if sess.target_data.is_empty() {
        println!("vlat: session has no recorded probe data");
        return;
    }
    let mut states = Vec::with_capacity(sess.target_data.len());
    let mut mode_labels = Vec::with_capacity(sess.target_data.len());
    let mut exec_cmds = Vec::with_capacity(sess.target_data.len());
    for d in &sess.target_data {
        let mut s = TargetState::new(d.label.clone());
        s.custom_label = d.custom_label;
        s.exec_cmd = d.exec_cmd.clone();
        s.total_sent = d.total_sent;
        s.drops = d.drops;
        s.dups = d.dups;
        s.latency_sum = d.latency_sum;
        s.latency_sq_sum = d.latency_sq_sum;
        s.jitter_sum = d.jitter_sum;
        s.jitter_count = d.jitter_count;
        s.lifetime_min = d.lifetime_min;
        s.lifetime_max = d.lifetime_max;
        s.max_drop_streak = d.max_drop_streak;
        s.ip_changes = d.ip_changes;
        s.srtt = d.srtt;
        s.life_rtt_hist = d.rtt_hist.clone();
        s.life_jitter_hist = d.jitter_hist.clone();
        s.current_ip = d.addr.as_deref().and_then(|a| a.parse().ok());
        // Saved labels can carry an " (ip)" suffix (the table strips it the same way).
        if !d.custom_label {
            if let Some(i) = d.label.rfind(" (") {
                s.host = d.label[..i].to_string();
            }
        }
        mode_labels.push(if d.mode_label.is_empty() {
            "?".to_string()
        } else {
            d.mode_label.clone()
        });
        exec_cmds.push(d.exec_cmd.clone());
        states.push(s);
    }
    let nc = args.no_color;
    let dim = |s: &str| -> String {
        if nc {
            s.to_string()
        } else {
            format!("\x1b[2m{}\x1b[0m", s)
        }
    };
    let name = sess.name.as_deref().unwrap_or("(unnamed)");
    println!(
        "{}",
        dim(&format!("  session {} - saved {}", name, sess.saved_at))
    );
    let elapsed_secs = sess.saved_at_ms().saturating_sub(sess.started_at_ms()) / 1000;
    // A saved session's summary (`vlat --summary`, the picker's "summary &
    // exit") is where the live exit summary sends people for what it had to
    // leave out, so it never leaves anything out: every column, full width.
    let widest = print_summary(
        &states,
        &mode_labels,
        &exec_cmds,
        &[],
        &[],
        &[],
        args,
        elapsed_secs,
        &SummaryOpts {
            width: None,
            more_cmd: None,
        },
    );
    // Wider than the terminal: its rows soft-wrap, so point to a pager that
    // keeps them whole. Only in a terminal - piped output has no width.
    if let Some(term_w) = summary_width() {
        if widest > term_w {
            let cmd = match &sess.name {
                Some(n) => format!(
                    "vlat --summary {} | less -S",
                    crate::session::shell_quote(n)
                ),
                None => "vlat --summary | less -S".to_string(),
            };
            let bold = |s: &str| -> String {
                if nc {
                    s.to_string()
                } else {
                    format!("\x1b[1m{}\x1b[0m", s)
                }
            };
            // The command gets a line of its own so it never breaks mid-way.
            println!(
                "  {}",
                dim("wider than the terminal; to keep rows unwrapped, run:")
            );
            println!("    {}", bold(&cmd));
        }
    }
}

/// A single wrapped-table column. Most items are a single sub-column (e.g.
/// "avg"); a few are an atomic multi-column unit that must never be split
/// across a wrap boundary (e.g. "min"+"max", which read as one "range").
struct Item {
    labels: Vec<String>,
    widths: Vec<usize>,
    /// cells[sub][row] - already right-padded to widths[sub] and colored.
    cells: Vec<Vec<String>>,
    /// totals[sub] - already right-padded to widths[sub] and colored, or
    /// None where a total isn't meaningful for this column.
    totals: Vec<Option<String>>,
    /// Drop priority when the table is too wide (higher drops first; `None` never).
    prio: Option<u32>,
}

impl Item {
    fn width(&self) -> usize {
        self.widths.iter().sum::<usize>() + 2 * self.widths.len().saturating_sub(1)
    }
}

/// Renders one physical line for a group of items: every sub-column of every
/// item in the group, joined by two-space gaps. `cell` supplies the already
/// padded/colored text for a given (item index, sub-column index).
fn render_group(items: &[Item], group: &[usize], cell: &dyn Fn(usize, usize) -> String) -> String {
    let mut line = String::new();
    for &gi in group {
        if !line.is_empty() {
            line.push_str("  ");
        }
        for si in 0..items[gi].widths.len() {
            if si > 0 {
                line.push_str("  ");
            }
            line.push_str(&cell(gi, si));
        }
    }
    line
}

/// Human-readable elapsed time, e.g. "3s", "12m 04s", "1h 03m 12s", "2d 01h 00m 09s".
fn fmt_duration(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{}d {:02}h {:02}m {:02}s", days, hours, mins, secs)
    } else if hours > 0 {
        format!("{}h {:02}m {:02}s", hours, mins, secs)
    } else if mins > 0 {
        format!("{}m {:02}s", mins, secs)
    } else {
        format!("{}s", secs)
    }
}

/// How `print_summary` fits its output, and what it can point to for more.
struct SummaryOpts<'a> {
    /// Width to fit to; `None` prints every column at full width.
    width: Option<usize>,
    /// A command that shows the whole summary, suggested when columns had to be
    /// left out to fit (`None`: just suggest widening the terminal).
    more_cmd: Option<&'a str>,
}

/// Prints the end-of-session summary: one target as three lines shaped like
/// the single view, otherwise a table of the identity + delivery columns plus
/// the number columns the user enabled (widgets like `bar`/`recent` and the
/// live status make no sense in a console dump). A table too wide for
/// `opts.width` leaves columns out and says which. Returns the width of the
/// widest row printed.
#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn print_summary(
    states: &[TargetState],
    mode_labels: &[String],
    exec_cmds: &[String],
    deleted: &[TargetState],
    deleted_mode_labels: &[String],
    deleted_exec_cmds: &[String],
    args: &Args,
    elapsed_secs: u64,
    opts: &SummaryOpts,
) -> usize {
    // One target (and none deleted along the way), in any view: three lines
    // shaped like the single view instead of a one-row table. These leave
    // nothing out - they only flow onto more lines - so they fit the terminal
    // even when `opts.width` asks for full width.
    if states.len() == 1 && deleted.is_empty() {
        let term_w = opts.width.or_else(summary_width).unwrap_or(usize::MAX);
        let mode = mode_labels.first().map(String::as_str).unwrap_or("");
        let mut widest = 0;
        for line in crate::ui::exit_summary::single_exit_lines(
            &states[0],
            mode,
            args,
            &fmt_duration(elapsed_secs),
            term_w,
        ) {
            widest = widest.max(line.width());
            println!("{}", line_to_ansi(&line, args.no_color));
        }
        return widest;
    }
    use ratatui::style::Color;
    let nc = args.no_color;
    let theme = &args.theme;

    // ANSI helpers - all return plain strings when no_color is set.
    let dim = |s: &str| -> String {
        if nc {
            s.to_string()
        } else {
            format!("\x1b[2m{}\x1b[0m", s)
        }
    };
    let bold = |s: &str| -> String {
        if nc {
            s.to_string()
        } else {
            format!("\x1b[1m{}\x1b[0m", s)
        }
    };
    let rgb = |r: u8, g: u8, b: u8, s: &str| -> String {
        if nc {
            s.to_string()
        } else {
            format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, s)
        }
    };
    // Apply a ratatui Color as an ANSI foreground escape.
    let color_ansi = |c: Color, s: &str| -> String {
        if nc {
            return s.to_string();
        }
        match c {
            Color::Rgb(r, g, b) => format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, s),
            Color::Red => format!("\x1b[31m{}\x1b[0m", s),
            Color::Yellow => format!("\x1b[33m{}\x1b[0m", s),
            Color::Green => format!("\x1b[32m{}\x1b[0m", s),
            Color::Cyan => format!("\x1b[36m{}\x1b[0m", s),
            Color::White => format!("\x1b[97m{}\x1b[0m", s),
            _ => format!("\x1b[37m{}\x1b[0m", s),
        }
    };
    // Same, but bold - matches the live stats view's name-column style
    // (`Style::default().fg(color).add_modifier(Modifier::BOLD)`).
    let bold_color_ansi = |c: Color, s: &str| -> String {
        if nc {
            return s.to_string();
        }
        match c {
            Color::Rgb(r, g, b) => format!("\x1b[1;38;2;{};{};{}m{}\x1b[0m", r, g, b, s),
            Color::Red => format!("\x1b[1;31m{}\x1b[0m", s),
            Color::Yellow => format!("\x1b[1;33m{}\x1b[0m", s),
            Color::Green => format!("\x1b[1;32m{}\x1b[0m", s),
            Color::Cyan => format!("\x1b[1;36m{}\x1b[0m", s),
            Color::White => format!("\x1b[1;97m{}\x1b[0m", s),
            _ => format!("\x1b[1;37m{}\x1b[0m", s),
        }
    };

    // Color an avg-latency value using the theme gradient.
    let latency_color = |ms: f64, text: &str| -> String {
        if nc || text == "—" {
            return text.to_string();
        }
        color_ansi(theme.latency_threshold_color(ms), text)
    };

    // Color a protocol mode string using theme mode colors - matches the live
    // stats view's mode badge (`Style::default().fg(mode_color).add_modifier(Modifier::DIM)`).
    let fmt_type = |proto: &str, width: usize| -> String {
        let padded = format!("{:<width$}", proto, width = width);
        if nc {
            return padded;
        }
        let (r, g, b) = match proto {
            "icmp" => theme.mode_icmp,
            "udp" => theme.mode_udp,
            "tcp" => theme.mode_tcp,
            "http" => theme.mode_http,
            "https" => theme.mode_https,
            "dns" => theme.mode_dns,
            "tls" => theme.mode_tls,
            _ => theme.mode_other,
        };
        format!("\x1b[2;38;2;{};{};{}m{}\x1b[0m", r, g, b, padded)
    };

    // Build a combined list: (state_ref, mode_label, was_deleted, exec_cmd)
    let empty_exec = String::new();
    let all: Vec<(&TargetState, &str, bool, &str)> = states
        .iter()
        .zip(mode_labels.iter())
        .zip(exec_cmds.iter())
        .map(|((s, m), ec)| (s, m.as_str(), false, ec.as_str()))
        .chain(
            deleted
                .iter()
                .zip(deleted_mode_labels.iter())
                .zip(
                    deleted_exec_cmds
                        .iter()
                        .chain(std::iter::repeat(&empty_exec)),
                )
                .map(|((s, m), ec)| (s, m.as_str(), true, ec.as_str())),
        )
        .collect();

    // Per-target identity color for the name column - matches the live stats
    // view: a cycling palette color per target when multiple targets are
    // shown, or the single-target hostname color otherwise.
    let all_len = all.len();
    let ident_color = |idx: usize| -> Color {
        if all_len > 1 {
            let (r, g, b) = theme.target_color(idx);
            Color::Rgb(r, g, b)
        } else {
            theme.hostname
        }
    };

    if all.is_empty() {
        return 0;
    }

    let any_deleted = !deleted.is_empty();
    let term_w = opts.width.unwrap_or(usize::MAX);
    let rule_char = if args.ascii { "-" } else { "\u{2500}" };
    let ell = if args.ascii { "..." } else { "\u{2026}" };
    let ell_w = ell.chars().count();

    // ── Stat columns ────────────────────────────────────────────────────────
    // The live views' columns, over the whole run: avg, range, jitter and loss
    // (base stats hidden with `x` stay hidden), dup and address changes when
    // any target had some, the number columns that are on (p95 by default),
    // then sent and received. No units on the values (times are all ms); each
    // column is as wide as its widest value; one line per target, never wrapped.
    use crate::cli::{BaseStat, ExtraStat};
    use crate::ui::{fmt_cv, fmt_jitpct, fmt_rtt, fmt_rtt_nodec};
    let hidden = |b: BaseStat| args.hidden_base_stats.contains(&b);
    let dash = "\u{2014}";
    let answered = |s: &TargetState| s.life_replies() > 0;
    let any_dups = all.iter().any(|(s, _, _, _)| s.dups > 0);
    let any_changes = all.iter().any(|(s, _, _, _)| s.ip_changes > 0);
    let show_totals = all.len() > 1;
    let count_pct = |n: u64, of: u64| -> String {
        if n == 0 {
            "0".to_string()
        } else {
            format!(
                "{} ({:.1}%)",
                fmt_thousands(n),
                n as f64 / of.max(1) as f64 * 100.0
            )
        }
    };

    // Drop priority when the table is too wide: higher goes first, `None`
    // never goes. Extra columns go right to left, then dup/changes, then
    // received, sent, jitter and range; avg and loss always stay.
    const P_RANGE: u32 = 10;
    const P_JITTER: u32 = 20;
    const P_SENT: u32 = 30;
    const P_RECV: u32 = 40;
    const P_DUP: u32 = 50;
    const P_CHANGES: u32 = 60;
    const P_EXTRA: u32 = 100;

    let mut items: Vec<Item> = Vec::new();
    // One column from plain per-row values (right-aligned to the widest of
    // value, label and total), each cell colored by `paint(row, padded)`.
    let mut push = |label: &str,
                    prio: Option<u32>,
                    vals: Vec<String>,
                    total: Option<String>,
                    paint: &dyn Fn(usize, &str) -> String,
                    paint_total: &dyn Fn(&str) -> String| {
        let w = vals
            .iter()
            .chain(total.iter())
            .map(|v| v.chars().count())
            .max()
            .unwrap_or(0)
            .max(label.chars().count());
        let cells = vals
            .iter()
            .enumerate()
            .map(|(i, v)| paint(i, &format!("{:>w$}", v)))
            .collect();
        let total = total.map(|t| paint_total(&format!("{:>w$}", t)));
        items.push(Item {
            labels: vec![label.to_string()],
            widths: vec![w],
            cells: vec![cells],
            totals: vec![total],
            prio,
        });
    };
    let plain = |_: usize, v: &str| v.to_string();
    let plain_total = |v: &str| v.to_string();
    let is_dash = |v: &str| v.trim() == dash || v.trim() == "~";
    let dim_dash = |_: usize, v: &str| if is_dash(v) { dim(v) } else { v.to_string() };

    if !hidden(BaseStat::Avg) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if answered(s) {
                    fmt_rtt(s.avg_latency())
                } else {
                    dash.into()
                }
            })
            .collect();
        push(
            "avg",
            None,
            vals,
            None,
            &|i, v| {
                if is_dash(v) {
                    dim(v)
                } else {
                    latency_color(all[i].0.avg_latency(), v)
                }
            },
            &plain_total,
        );
    }
    if !hidden(BaseStat::Range) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if answered(s) {
                    format!(
                        "{}-{}",
                        fmt_rtt_nodec(s.life_min()),
                        fmt_rtt_nodec(s.life_max())
                    )
                } else {
                    dash.into()
                }
            })
            .collect();
        push("range", Some(P_RANGE), vals, None, &dim_dash, &plain_total);
    }
    if !hidden(BaseStat::Jitter) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                let j = s.avg_jitter();
                if answered(s) && j > 0.0 {
                    fmt_rtt(j)
                } else {
                    dash.into()
                }
            })
            .collect();
        push(
            "jitter",
            Some(P_JITTER),
            vals,
            None,
            &dim_dash,
            &plain_total,
        );
    }
    let total_sent: u64 = all.iter().map(|(s, _, _, _)| s.total_sent).sum();
    let total_drops: u64 = all.iter().map(|(s, _, _, _)| s.drops as u64).sum();
    let total_dups: u64 = all.iter().map(|(s, _, _, _)| s.dups as u64).sum();
    let drop_paint = |v: &str, n: u64| {
        if n > 0 {
            let (r, g, b) = theme.drop_marker;
            rgb(r, g, b, v)
        } else {
            dim(v)
        }
    };
    if !hidden(BaseStat::Drops) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| count_pct(s.drops as u64, s.total_sent))
            .collect();
        push(
            "loss",
            None,
            vals,
            show_totals.then(|| count_pct(total_drops, total_sent)),
            &|i, v| drop_paint(v, all[i].0.drops as u64),
            &|v| drop_paint(v, total_drops),
        );
    }
    if any_dups {
        let dup_paint = |v: &str, n: u64| {
            if n > 0 {
                color_ansi(theme.rtt_warn, v)
            } else {
                dim(v)
            }
        };
        let vals = all
            .iter()
            .map(|(s, _, _, _)| count_pct(s.dups as u64, s.total_sent))
            .collect();
        push(
            "dup",
            Some(P_DUP),
            vals,
            show_totals.then(|| count_pct(total_dups, total_sent)),
            &|i, v| dup_paint(v, all[i].0.dups as u64),
            &|v| dup_paint(v, total_dups),
        );
    }
    if any_changes {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if s.ip_changes > 0 {
                    s.ip_changes.to_string()
                } else {
                    "-".into()
                }
            })
            .collect();
        push(
            "changes",
            Some(P_CHANGES),
            vals,
            None,
            &|i, v| {
                if all[i].0.ip_changes > 0 {
                    color_ansi(theme.ip_change, v)
                } else {
                    dim(v)
                }
            },
            &plain_total,
        );
    }
    let mut extra_rank = 0u32;
    for stat in &args.extra_stats {
        let (label, val): (&str, &dyn Fn(&TargetState) -> String) = match stat {
            ExtraStat::Mtr => ("mtr", &|s: &TargetState| {
                s.life_mtr().map_or_else(
                    || {
                        if s.total_sent > 0 && !answered(s) {
                            "\u{221e}".to_string()
                        } else {
                            dash.to_string()
                        }
                    },
                    fmt_rtt,
                )
            }),
            ExtraStat::Std => ("std", &|s: &TargetState| {
                if answered(s) {
                    fmt_rtt(s.life_stddev())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::P01 => ("p01", &|s: &TargetState| {
                if s.has_life_rtts() {
                    fmt_rtt(s.life_p01())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::P10 => ("p10", &|s: &TargetState| {
                if s.has_life_rtts() {
                    fmt_rtt(s.life_p10())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::P50 => ("p50", &|s: &TargetState| {
                if s.has_life_rtts() {
                    fmt_rtt(s.life_median())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::P95 => ("p95", &|s: &TargetState| {
                if s.has_life_rtts() {
                    fmt_rtt(s.life_p95())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::P99 => ("p99", &|s: &TargetState| {
                if s.has_life_rtts() {
                    fmt_rtt(s.life_p99())
                } else {
                    dash.into()
                }
            }),
            ExtraStat::Cv => ("cv", &|s: &TargetState| {
                let cv = s.life_cv();
                if cv > 0.0 {
                    fmt_cv(cv)
                } else {
                    dash.into()
                }
            }),
            ExtraStat::Jitpct => ("jitpct", &|s: &TargetState| fmt_jitpct(s.life_jitter_pct())),
            ExtraStat::Srtt => ("srtt", &|s: &TargetState| {
                if s.srtt > 0.0 {
                    fmt_rtt(s.srtt)
                } else {
                    dash.into()
                }
            }),
            // Widgets, live-only text and ages: nothing to tabulate after the run.
            _ => continue,
        };
        let vals = all.iter().map(|(s, _, _, _)| val(s)).collect();
        push(
            label,
            Some(P_EXTRA + extra_rank),
            vals,
            None,
            &dim_dash,
            &plain_total,
        );
        extra_rank += 1;
    }
    {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| fmt_thousands(s.total_sent))
            .collect();
        push(
            "sent",
            Some(P_SENT),
            vals,
            show_totals.then(|| fmt_thousands(total_sent)),
            &plain,
            &plain_total,
        );
    }
    {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| fmt_thousands(s.total_sent.saturating_sub(s.drops as u64)))
            .collect();
        let none_back = |s: &TargetState| s.total_sent > 0 && s.drops as u64 == s.total_sent;
        push(
            "received",
            Some(P_RECV),
            vals,
            show_totals.then(|| fmt_thousands(total_sent.saturating_sub(total_drops))),
            &|i, v| {
                if none_back(all[i].0) {
                    let (r, g, b) = theme.drop_marker;
                    rgb(r, g, b, v)
                } else {
                    v.to_string()
                }
            },
            &plain_total,
        );
    }

    // ── Identity columns ─────────────────────────────────────────────────────
    let protos: Vec<String> = all
        .iter()
        .map(|(_, m, _, _)| m.split(':').next().unwrap_or(m).to_string())
        .collect();
    let show_mode = crate::ui::mode_badge_visible(args.column_vis.mode, &protos);
    let type_w = if show_mode {
        protos
            .iter()
            .map(|p| p.len())
            .max()
            .unwrap_or(0)
            .max("mode".len())
    } else {
        0
    };
    let display_label = |s: &TargetState| -> String {
        if !s.custom_label {
            if let Some(i) = s.label.rfind(" (") {
                return s.label[..i].to_string();
            }
        }
        s.label.clone()
    };
    let full_label_w = all
        .iter()
        .map(|(s, _, _, _)| display_label(s).chars().count())
        .max()
        .unwrap_or(0)
        .max("name".len());
    let show_port = all.iter().any(|(_, m, _, _)| m.contains(':'));
    let port_w = if show_port {
        all.iter()
            .map(|(_, m, _, _)| m.find(':').map_or(0, |i| m[i + 1..].len()))
            .max()
            .unwrap_or(0)
            .max("port".len())
    } else {
        0
    };
    let addr_txt = |s: &TargetState| s.current_ip.map(|ip| ip.to_string()).unwrap_or_default();
    let addr_w = all
        .iter()
        .filter(|(_, m, _, _)| *m != "exec")
        .map(|(s, _, _, _)| addr_txt(s).len())
        .max()
        .unwrap_or(0)
        .max("addr".len());
    let del_tag = "  [deleted]";
    let del_w = if any_deleted { del_tag.len() } else { 0 };
    let ident_w = |label_w: usize, addr_on: bool| -> usize {
        2 + if show_mode { type_w + 2 } else { 0 }
            + label_w
            + if addr_on {
                2 + addr_w + if show_port { 2 + port_w } else { 0 }
            } else {
                0
            }
    };

    // ── Fit to the terminal ──────────────────────────────────────────────────
    let widths: Vec<usize> = items.iter().map(|it| it.width()).collect();
    let prios: Vec<Option<u32>> = items.iter().map(|it| it.prio).collect();
    let fit = fit_summary_columns(term_w, &widths, &prios, del_w, full_label_w, &ident_w);
    let SummaryFit {
        keep,
        label_w: label_width,
        addr_on,
    } = fit;
    let group: Vec<usize> = (0..items.len()).filter(|&i| keep[i]).collect();
    let stats_w = summary_stats_width(&widths, &keep);
    let line_w =
        ident_w(label_width, addr_on) + if group.is_empty() { 0 } else { 2 + stats_w } + del_w;

    let fmt_label = |s: &TargetState| -> (String, usize) {
        let l = display_label(s);
        let n = l.chars().count();
        if n > label_width {
            let cut: String = l.chars().take(label_width.saturating_sub(ell_w)).collect();
            (format!("{}{}", cut, ell), label_width)
        } else {
            (l, n)
        }
    };

    // ── Header ───────────────────────────────────────────────────────────
    let mut header = String::from("  ");
    if show_mode {
        header.push_str(&format!("{:<tw$}  ", "mode", tw = type_w));
    }
    header.push_str(&format!("{:<lw$}", "name", lw = label_width));
    if addr_on {
        header.push_str(&format!("  {:>aw$}", "addr", aw = addr_w));
        if show_port {
            header.push_str(&format!("  {:>pw$}", "port", pw = port_w));
        }
    }
    if !group.is_empty() {
        header.push_str("  ");
        header.push_str(&render_group(&items, &group, &|gi, si| {
            format!("{:>w$}", items[gi].labels[si], w = items[gi].widths[si])
        }));
    }
    if any_deleted {
        header.push_str("  status");
    }
    println!("{}", dim(&header));
    let rule = format!("  {}", dim(&rule_char.repeat(line_w.saturating_sub(2))));
    println!("{}", rule);

    // ── Data rows ─────────────────────────────────────────────────────────
    for (row_idx, (s, mode, was_deleted, exec_cmd)) in all.iter().enumerate() {
        let (mode_proto, mode_port) = mode.split_once(':').unwrap_or((mode, ""));
        let mut line = String::from("  ");
        if show_mode {
            line.push_str(&fmt_type(mode_proto, type_w));
            line.push_str("  ");
        }
        let (label_str, label_vis) = fmt_label(s);
        line.push_str(&bold_color_ansi(ident_color(row_idx), &label_str));
        line.push_str(&" ".repeat(label_width.saturating_sub(label_vis)));
        if addr_on {
            if mode_proto == "exec" {
                // exec rows show the command across the address and port columns.
                let merge_w = addr_w + if show_port { 2 + port_w } else { 0 };
                let chars: Vec<char> = exec_cmd.chars().collect();
                let shown = if chars.len() <= merge_w {
                    format!("{:<merge_w$}", exec_cmd)
                } else {
                    format!(
                        "{}{}",
                        chars[..merge_w.saturating_sub(ell_w)]
                            .iter()
                            .collect::<String>(),
                        ell
                    )
                };
                line.push_str(&format!("  {}", dim(&shown)));
            } else {
                line.push_str(&format!(
                    "  {}",
                    dim(&format!("{:>aw$}", addr_txt(s), aw = addr_w))
                ));
                if show_port {
                    line.push_str(&format!("  {:>pw$}", mode_port, pw = port_w));
                }
            }
        }
        if !group.is_empty() {
            line.push_str("  ");
            line.push_str(&render_group(&items, &group, &|gi, si| {
                items[gi].cells[si][row_idx].clone()
            }));
        }
        if *was_deleted {
            line.push_str(&dim(del_tag));
        }
        println!("{}", line);
    }

    // ── Totals: sums the delivery columns so a multi-target run has an
    // at-a-glance health check without adding up rows by eye.
    if show_totals {
        println!("{}", rule);
        let mut trow = String::from("  ");
        if show_mode {
            trow.push_str(&" ".repeat(type_w + 2));
        }
        trow.push_str(&bold("totals"));
        trow.push_str(&" ".repeat(label_width.saturating_sub("totals".len())));
        if addr_on {
            trow.push_str(&" ".repeat(2 + addr_w + if show_port { 2 + port_w } else { 0 }));
        }
        if !group.is_empty() {
            trow.push_str("  ");
            trow.push_str(&render_group(&items, &group, &|gi, si| {
                items[gi].totals[si]
                    .clone()
                    .unwrap_or_else(|| " ".repeat(items[gi].widths[si]))
            }));
        }
        println!("{}", trow.trim_end());
    }

    // ── What didn't fit, so nothing vanishes silently ───────────────────────
    let mut left_out: Vec<&str> = (0..items.len())
        .filter(|&i| !keep[i])
        .map(|i| items[i].labels[0].as_str())
        .collect();
    if !addr_on {
        left_out.push("addr");
    }
    println!();
    if !left_out.is_empty() {
        // The command stays on one line (non-breaking spaces while wrapping)
        // and stands out from the dim note around it.
        let cmd_token = opts.more_cmd.map(|c| c.replace(' ', "\u{a0}"));
        let note = match &cmd_token {
            Some(t) => format!(
                "left out to fit: {}. To see everything, run {}",
                left_out.join(", "),
                t
            ),
            None => format!(
                "left out to fit: {} (widen the terminal to see them)",
                left_out.join(", ")
            ),
        };
        for (i, l) in wrap_words(&note, term_w.saturating_sub(4))
            .iter()
            .enumerate()
        {
            let styled = match (&cmd_token, opts.more_cmd) {
                (Some(t), Some(cmd)) if l.contains(t.as_str()) => {
                    let (before, after) = l.split_once(t.as_str()).unwrap_or((l, ""));
                    format!("{}{}{}", dim(before), bold(cmd), dim(after))
                }
                _ => dim(l),
            };
            println!("{}{}", if i == 0 { "  " } else { "    " }, styled);
        }
    }
    println!(
        "  {}",
        dim(&format!(
            "total time running: {}",
            fmt_duration(elapsed_secs)
        ))
    );
    line_w
}

/// Split `text` into lines of at most `width` columns at spaces (a word
/// longer than `width` gets a line of its own).
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= width.max(1) => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Width the exit summary fits to: the terminal's, or `None` (no fitting,
/// full width) when stdout isn't a terminal - piped or redirected output, e.g.
/// `vlat --summary > file`, gets every column.
fn summary_width() -> Option<usize> {
    use std::io::IsTerminal;
    if !io::stdout().is_terminal() {
        return None;
    }
    terminal::size().ok().map(|(w, _)| w as usize)
}

/// How the multi-target summary table fits the terminal (see `fit_summary_columns`).
#[derive(Debug, PartialEq)]
struct SummaryFit {
    /// Per stat column: still shown.
    keep: Vec<bool>,
    /// Name column width (shortened with an ellipsis if below the longest name).
    label_w: usize,
    /// Address (and port) columns still shown.
    addr_on: bool,
}

/// Width of the kept stat columns, two-space gaps between them.
fn summary_stats_width(widths: &[usize], keep: &[bool]) -> usize {
    let kept: Vec<usize> = widths
        .iter()
        .zip(keep)
        .filter(|(_, &k)| k)
        .map(|(&w, _)| w)
        .collect();
    kept.iter().sum::<usize>() + 2 * kept.len().saturating_sub(1)
}

/// Fit the summary table to `term_w` without ever wrapping a row: drop stat
/// columns by priority (highest `prios` first; `None` never drops), then
/// shorten names to 8 columns, then drop the address, then shorten names to 4.
/// `ident_w(label_w, addr_on)` is the identity columns' width; `extra_w` the
/// trailing `[deleted]` tag's. Past all that, the row just runs long.
fn fit_summary_columns(
    term_w: usize,
    widths: &[usize],
    prios: &[Option<u32>],
    extra_w: usize,
    full_label_w: usize,
    ident_w: &dyn Fn(usize, bool) -> usize,
) -> SummaryFit {
    let mut fit = SummaryFit {
        keep: vec![true; widths.len()],
        label_w: full_label_w,
        addr_on: true,
    };
    let width = |f: &SummaryFit| {
        let stats = if f.keep.iter().any(|&k| k) {
            2 + summary_stats_width(widths, &f.keep)
        } else {
            0
        };
        ident_w(f.label_w, f.addr_on) + stats + extra_w
    };
    if term_w == usize::MAX {
        return fit;
    }
    while width(&fit) > term_w {
        let next = (0..widths.len())
            .filter(|&i| fit.keep[i])
            .filter_map(|i| prios[i].map(|p| (p, i)))
            .max();
        match next {
            Some((_, i)) => fit.keep[i] = false,
            None => break,
        }
    }
    let shorten = |f: &mut SummaryFit, floor: usize| {
        let over = width(f).saturating_sub(term_w);
        f.label_w = f.label_w.saturating_sub(over).max(floor.min(full_label_w));
    };
    if width(&fit) > term_w {
        shorten(&mut fit, 8);
    }
    if width(&fit) > term_w {
        fit.addr_on = false;
        fit.label_w = full_label_w;
        shorten(&mut fit, 8);
    }
    if width(&fit) > term_w {
        shorten(&mut fit, 4);
    }
    fit
}

#[cfg(test)]
mod summary_fit_tests {
    use super::*;

    // Identity: 2 + label + (2 + 12 addr when shown).
    fn ident(label_w: usize, addr_on: bool) -> usize {
        2 + label_w + if addr_on { 14 } else { 0 }
    }
    // avg(never), range(10), loss(never), p95(100), p99(101), sent(30), received(40)
    const W: [usize; 7] = [5, 7, 9, 5, 5, 4, 8];
    const P: [Option<u32>; 7] = [
        None,
        Some(10),
        None,
        Some(100),
        Some(101),
        Some(30),
        Some(40),
    ];

    fn fit(term_w: usize) -> SummaryFit {
        fit_summary_columns(term_w, &W, &P, 0, 12, &ident)
    }
    fn full_w() -> usize {
        ident(12, true) + 2 + summary_stats_width(&W, &[true; 7])
    }

    #[test]
    fn everything_fits_wide_enough() {
        let f = fit(full_w());
        assert_eq!(
            f,
            SummaryFit {
                keep: vec![true; 7],
                label_w: 12,
                addr_on: true
            }
        );
        // Not a terminal: no fitting at all.
        assert_eq!(
            fit_summary_columns(usize::MAX, &W, &P, 0, 12, &ident).keep,
            vec![true; 7]
        );
    }

    #[test]
    fn drops_extras_right_to_left_then_received_sent_range() {
        assert_eq!(
            fit(full_w() - 1).keep,
            vec![true, true, true, true, false, true, true],
            "p99 first"
        );
        assert_eq!(
            fit(full_w() - 8).keep,
            vec![true, true, true, false, false, true, true],
            "then p95"
        );
        assert_eq!(
            fit(full_w() - 15).keep,
            vec![true, true, true, false, false, true, false],
            "then received"
        );
        assert_eq!(
            fit(full_w() - 25).keep,
            vec![true, true, true, false, false, false, false],
            "then sent"
        );
        let f = fit(full_w() - 31);
        assert_eq!(
            f.keep,
            vec![true, false, true, false, false, false, false],
            "then range; avg and loss stay"
        );
        assert_eq!(
            (f.label_w, f.addr_on),
            (12, true),
            "identity untouched while stats could still go"
        );
    }

    #[test]
    fn then_names_then_address_then_names_again() {
        let avg_loss = 2 + 5 + 2 + 9;
        // Names shrink first (to 8)...
        let f = fit(ident(10, true) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (10, true));
        // ...then the address goes (names back to full if that's enough)...
        let f = fit(ident(12, false) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (12, false));
        // ...then names shrink down to 4.
        let f = fit(ident(5, false) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (5, false));
        assert_eq!(fit(10).label_w, 4, "never below 4");
    }

    #[test]
    fn deleted_tag_counts_toward_the_width() {
        let f = fit_summary_columns(full_w(), &W, &P, 11, 12, &ident);
        assert!(!f.keep[4], "the [deleted] tag needs room too: {f:?}");
    }

    #[test]
    fn note_wraps_at_spaces() {
        assert_eq!(
            wrap_words("left out to fit: p95, sent", 12),
            vec!["left out to", "fit: p95,", "sent"]
        );
        assert_eq!(wrap_words("short", 40), vec!["short"]);
        assert_eq!(
            wrap_words("averyveryverylongword x", 5),
            vec!["averyveryverylongword", "x"]
        );
    }
}

#[cfg(test)]
mod exit_summary_ansi_tests {
    use super::*;
    use ratatui::style::{Color, Modifier, Style};
    use ratatui::text::{Line, Span};

    fn line() -> Line<'static> {
        Line::from(vec![
            Span::raw("sent "),
            Span::styled(
                "9",
                Style::default()
                    .fg(Color::Rgb(255, 0, 0))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ms", Style::default().add_modifier(Modifier::DIM)),
        ])
    }

    #[test]
    fn no_color_is_plain_text() {
        assert_eq!(line_to_ansi(&line(), true), "sent 9 ms");
    }

    #[test]
    fn colors_and_modifiers_become_sgr_and_reset() {
        let s = line_to_ansi(&line(), false);
        assert!(
            s.starts_with("sent "),
            "unstyled spans carry no escapes: {s:?}"
        );
        assert!(s.contains("\x1b[38;2;255;0;0m\x1b[1m9\x1b[0m"), "{s:?}");
        assert!(s.contains("\x1b[2m ms\x1b[0m"), "{s:?}");
    }
}

#[cfg(test)]
mod exec_privilege_tests {
    use super::*;

    fn check(argv: &[&str], elevated: bool) -> Result<bool, &'static str> {
        let argv = std::iter::once(&"vlat").chain(argv);
        check_exec_privileges(&<Args as clap::Parser>::parse_from(argv), elevated)
    }

    #[test]
    fn root_is_refused_for_any_exec_target() {
        for argv in [
            &["box:exec,exec=true"][..],
            &["box:exec", "--exec-cmd", "true"],
            &["1.1.1.1", "box:exec,exec=true"],
            &["box", "--mode", "exec", "--exec-cmd", "true"],
            // A bad spec must not hide an exec target next to it.
            &["1.1.1.1,ip=bad", "box:exec,exec=true"],
        ] {
            let msg = check(argv, true).expect_err("must be refused");
            assert!(msg.contains("--allow-elevated-exec"), "{argv:?}: {msg}");
            assert!(!msg.contains("CAP_NET_RAW"), "only root is checked: {msg}");
        }
    }

    #[test]
    fn override_allows_root_with_a_warning() {
        let argv = ["box:exec,exec=true", "--allow-elevated-exec"];
        assert_eq!(check(&argv, true), Ok(true));
        assert_eq!(check(&argv, false), Ok(false), "no warning unless root");
    }

    #[test]
    fn unprivileged_non_exec_and_demo_runs_are_unaffected() {
        assert_eq!(check(&["box:exec,exec=true"], false), Ok(false));
        assert_eq!(check(&["1.1.1.1", "example.org:tcp:443"], true), Ok(false));
        assert_eq!(check(&["--demo"], true), Ok(false));
    }
}

#[cfg(test)]
mod icmp_error_tests {
    use super::*;

    fn icmp_err(width: usize) -> Vec<String> {
        let targets = vec![
            ("1.1.1.1".to_string(), "1.1.1.1".to_string()),
            (
                "www.example.com,label=web".to_string(),
                "www.example.com".to_string(),
            ),
        ];
        icmp_unavailable_lines(
            "cannot open ICMP socket: Operation not permitted (os error 1)",
            &targets,
            width,
        )
    }

    #[test]
    fn wide_uses_aligned_columns_and_url_examples() {
        let lines = icmp_err(200);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("    vlat udp://1.1.1.1 ")
                    && l.contains("# one target via UDP")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("    vlat tcp://1.1.1.1:443 ")),
            "{lines:#?}"
        );
        let cols: Vec<usize> = lines.iter().filter_map(|l| l.find("   # ")).collect();
        assert!(
            cols.len() == 6 && cols.windows(2).all(|w| w[0] == w[1]),
            "notes not aligned: {lines:#?}"
        );
    }

    #[test]
    fn narrow_wraps_prose_and_stacks_commands() {
        for width in [40usize, 60, 100] {
            let lines = icmp_err(width);
            for l in &lines {
                // Commands are never split; everything else must fit.
                let is_cmd = l.starts_with("    vlat ") || l.starts_with("    sudo ");
                assert!(
                    is_cmd || l.chars().count() <= width,
                    "width {width}: {l:?} too long"
                );
            }
            // Stacked layout: note line directly above its command.
            let i = lines
                .iter()
                .position(|l| l == "    vlat udp://1.1.1.1")
                .expect("udp example");
            assert_eq!(lines[i - 1], "    # one target via UDP");
        }
    }

    #[test]
    fn brackets_ipv6_in_url_examples() {
        let lines = icmp_unavailable_lines(
            "x",
            &[("2001:db8::1".to_string(), "2001:db8::1".to_string())],
            200,
        );
        assert!(
            lines.iter().any(|l| l.contains("udp://[2001:db8::1] ")),
            "{lines:#?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("tcp://[2001:db8::1]:443")),
            "{lines:#?}"
        );
    }

    #[test]
    fn url_examples_parse_as_udp_and_tcp() {
        let args = <Args as clap::Parser>::parse_from(["vlat", "x"]);
        assert_eq!(
            parse_target_spec("udp://1.1.1.1", &args).unwrap().mode,
            PingMode::Udp
        );
        let p = parse_target_spec("tcp://[2001:db8::1]:443", &args).unwrap();
        assert_eq!((p.mode, p.port), (PingMode::Tcp, 443));
    }
}

#[cfg(test)]
mod defaults_file_scale_tests {
    use super::*;

    fn write(
        dir: &std::path::Path,
        existing: &str,
        scale: Option<f64>,
        save_scale: Option<bool>,
    ) -> String {
        let path = dir.join("defaults");
        std::fs::write(&path, existing).unwrap();
        write_defaults_file(
            &path,
            Some("graph"),
            "nord",
            "none",
            true,
            3600,
            scale,
            None,
            "none",
            None,
            None,
            None,
            None,
            None,
            save_scale,
            None,
            None,
        )
        .unwrap();
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn span_row_saves_replaces_and_clears_span() {
        let dir = std::env::temp_dir().join(format!("vlat-defaults-span-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("defaults");
        let write = |existing: &str, span: Option<u64>, save_span: Option<bool>| {
            std::fs::write(&path, existing).unwrap();
            write_defaults_file(
                &path,
                Some("graph"),
                "nord",
                "none",
                true,
                3600,
                None,
                span,
                "none",
                None,
                None,
                None,
                None,
                None,
                None,
                save_span,
                None,
            )
            .unwrap();
            std::fs::read_to_string(&path).unwrap()
        };
        assert_eq!(
            write("--theme=nord\n", Some(900), Some(true)),
            "--theme=nord\n--span=15m\n"
        );
        assert_eq!(
            write("--span 10m\n--sort=avg\n", Some(5400), Some(true)),
            "--span=1h30m\n--sort=avg\n"
        );
        assert_eq!(read_defaults_file(&path).span, Some(5400));
        // Saving auto, or clearing, takes the key out; skip leaves it.
        assert_eq!(
            write("--span=10m\n--sort=avg\n", None, Some(true)),
            "--sort=avg\n"
        );
        assert_eq!(
            write("--span=10m\n--sort=avg\n", Some(900), Some(false)),
            "--sort=avg\n"
        );
        assert_eq!(write("--span=10m\n", Some(900), None), "--span=10m\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scale_row_saves_replaces_and_clears_max_range() {
        let dir = std::env::temp_dir().join(format!("vlat-defaults-scale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Save adds it; other keys untouched.
        assert_eq!(
            write(&dir, "--theme=nord\n", Some(200.0), Some(true)),
            "--theme=nord\n--max-range=200\n"
        );
        // Save replaces an existing value in place; fractional values keep their decimals.
        assert_eq!(
            write(&dir, "--max-range 50\n--sort=avg\n", Some(12.5), Some(true)),
            "--max-range=12.5\n--sort=avg\n"
        );
        // Saving auto has no value to write, so it takes the key out.
        assert_eq!(
            write(&dir, "--max-range=50\n--sort=avg\n", None, Some(true)),
            "--sort=avg\n"
        );
        // Skip leaves it; clear removes it.
        assert_eq!(
            write(&dir, "--max-range=50\n", Some(200.0), None),
            "--max-range=50\n"
        );
        assert_eq!(
            write(
                &dir,
                "--max-range=50\n--sort=avg\n",
                Some(200.0),
                Some(false)
            ),
            "--sort=avg\n"
        );
        // Read back for the dialog's "saved default" column.
        let path = dir.join("defaults");
        std::fs::write(&path, "--max-range=300\n").unwrap();
        assert_eq!(read_defaults_file(&path).scale, Some(300.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
