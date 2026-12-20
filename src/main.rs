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

use vlat::{app, cli, constants, logfile, session, signals, welcome};

use anyhow::{bail, Context};
use cli::Args;
use std::ops::ControlFlow;
use std::process::{self, ExitCode};

/// Carry on with the `T`, or stop here with an exit code (anything to say
/// has been printed).
type Step<T> = anyhow::Result<ControlFlow<ExitCode, T>>;

/// Wrap section-header lines in the after_help text with bold+cyan ANSI codes.
/// A header is any non-indented line whose first character is uppercase and ends with ':'.
fn color_after_help(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            let is_header = !line.starts_with(' ')
                && line.ends_with(':')
                && line.chars().next().is_some_and(|c| c.is_uppercase());
            if is_header {
                format!("\x1b[1;36m{}\x1b[0m", line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether the user asks every program for no color (https://no-color.org): the
/// variable is set, and not empty.
fn no_color_env() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
}

/// Whether the run starts without color: on `--no-color`, or on NO_COLOR unless
/// a theme was given (on the command line, in the defaults file or by a
/// restarted session).
fn starts_colorless(args: &Args, matches: &clap::ArgMatches) -> bool {
    let theme_given =
        matches.value_source("theme_name") == Some(clap::parser::ValueSource::CommandLine);
    args.no_color || (no_color_env() && !theme_given)
}

/// Styles for `--explain`: ANSI colours when stdout is a terminal and
/// NO_COLOR is unset, plain text otherwise.
#[derive(Clone, Copy)]
struct ExplainStyle {
    color: bool,
}

impl ExplainStyle {
    fn wrap(self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{}m{}\x1b[0m", code, s)
        } else {
            s.to_string()
        }
    }

    fn hdr(self, s: &str) -> String {
        self.wrap("1;36", s)
    }

    fn bld(self, s: &str) -> String {
        self.wrap("1", s)
    }

    fn dim(self, s: &str) -> String {
        self.wrap("2", s)
    }

    fn grn(self, s: &str) -> String {
        self.wrap("32", s)
    }

    fn yel(self, s: &str) -> String {
        self.wrap("33", s)
    }

    fn red(self, s: &str) -> String {
        self.wrap("31", s)
    }

    fn mag(self, s: &str) -> String {
        self.wrap("35", s)
    }
}

fn print_explain() {
    use std::io::IsTerminal;
    let color = std::io::stdout().is_terminal() && !no_color_env();
    let st = ExplainStyle { color };

    println!();
    println!("{}", st.hdr("OUTPUT LEGEND"));

    explain_numerical_stats(st);
    explain_events_column(st);
    explain_columns(st);
    explain_trend(st);
    explain_range_bar(st);
    explain_gauge(st);
    explain_timeline(st);
    explain_views(st);
    explain_window(st);
    explain_sorting(st);
    explain_exit_summary(st);
    explain_probes(st);
}

/// --explain: The stats line, its symbols and the extra stat columns.
fn explain_numerical_stats(st: ExplainStyle) {
    // Numerical stats (first)
    println!();
    println!("{}", st.hdr("Numerical stats:"));
    println!(
        "  {}  {} 27.5ms  {} 21ms-34ms  {} 2.1ms  {}",
        st.grn("23.3ms"),
        st.bld("≈"),
        st.bld("⇕"),
        st.bld("δ"),
        st.grn("⇣ 0·60"),
    );
    println!();
    println!("  {}  window average RTT", st.bld("≈"));
    println!(
        "  {}  range - best ↔ worst RTT seen in the window",
        st.bld("⇕")
    );
    println!(
        "  {}  average jitter - mean abs. difference between consecutive RTTs",
        st.bld("δ")
    );
    println!(
        "  {}  drops / probes sent  ({} = none  {} = drops present)",
        st.bld("⇣"),
        st.grn("green"),
        st.red("red")
    );
    println!(
        "  {}  duplicate count and %  (shown only when non-zero)",
        st.bld("⊕")
    );
    println!();
    println!(
        "  Optional extra stat columns - enable with {}  (on by default: lately, p95, events):",
        st.bld("--columns")
    );
    println!(
        "    {}  loss    packet loss %  (~ = nothing sent yet)",
        st.bld("ℓ")
    );
    println!(
        "    {}  lately  slow / degraded / jittery / spiky / good / lossy / struggling / no reply  (probing = too soon to tell)  (*)",
        st.bld("◆")
    );
    println!(
        "    {}  quality the same verdict over the whole window; never degraded",
        st.bld("◇")
    );
    println!("    {}  p01     1st-percentile RTT", st.bld("₀"));
    println!("    {}  p10     10th-percentile RTT", st.bld("₁"));
    println!("    {}  p50     median RTT", st.bld("½"));
    println!("    {}  p95     95th-percentile RTT", st.bld("₅"));
    println!("    {}  p99     99th-percentile RTT", st.bld("₉"));
    println!(
        "    {}  mtr     mean time to reliability: avg ÷ (1 − loss)",
        st.bld("Ω")
    );
    println!("    {}  srtt    RFC 6298 smoothed RTT", st.bld("τ"));
    println!("    {}  std     standard deviation of RTT", st.bld("±"));
    println!(
        "    {}  cv      coefficient of variation (stddev/avg %)",
        st.bld("%")
    );
    println!(
        "    {}  jitpct  relative jitter: median jitter / median RTT %  (~ = too soon)",
        st.bld("Δ")
    );
    println!(
        "    {}  seen    time since the last successful reply",
        st.bld("↑")
    );
    println!(
        "    {}  lost    time since the last drop  (~ = none yet)",
        st.bld("↓")
    );
    println!(
        "    {}  status  verdict, loss record and coverage, e.g. lossy, worsening  (*)",
        st.bld("ℹ")
    );
    println!(
        "    {}  events  what just happened, as glyphs (explained below)",
        st.bld("⌁")
    );
    println!("    (*) {}", vlat::ui::dialogs::TEXT_COLUMNS_WINDOW_NOTE);
}

/// --explain: The events column's glyphs.
fn explain_events_column(st: ExplainStyle) {
    println!();
    println!("  {}", vlat::ui::dialogs::events_column_title(false));
    for (glyph, text) in vlat::ui::dialogs::events_column_notes(false) {
        println!("    {}  {}", st.bld(&format!("{glyph:<5}")), text);
    }
}

/// --explain: cv vs jitpct, and the identity columns.
fn explain_columns(st: ExplainStyle) {
    println!();
    println!("  cv vs jitpct - both are variation relative to RTT, but not the same kind:");
    for (term, text) in vlat::ui::dialogs::cv_vs_jitpct_notes(false) {
        println!("    {}  {}", st.bld(&format!("{term:<7}")), text);
    }
    println!();
    println!(
        "  Identity columns - automatic by default, force with {} / hide via {}:",
        st.bld("--columns"),
        st.bld("none")
    );
    println!(
        "    {}     probe-type badge  (auto: shown when targets have mixed modes)",
        st.bld("mode")
    );
    println!(
        "    {}     custom label or hostname  (auto: shown when one exists)",
        st.bld("name")
    );
    println!(
        "    {}     port suffix on the mode badge, e.g. tcp:443  (auto: non-default ports)",
        st.bld("port")
    );
    println!(
        "    {}     resolved IP address  (auto: always shown)",
        st.bld("addr")
    );
    println!(
        "    {}  DNS re-resolve counter ↻N  (off by default)",
        st.bld("resolve")
    );
    println!(
        "  {}  all columns   {} no columns   {} default set (composable, e.g. {})",
        st.bld("--columns all"),
        st.bld("--columns none"),
        st.bld("--columns default"),
        st.bld("--columns default,mtr")
    );
    println!();
    println!(
        "  Current RTT: {}   normal   {}",
        st.grn("fast"),
        st.red("elevated")
    );
}

/// --explain: Trend indicators.
fn explain_trend(st: ExplainStyle) {
    // Trend indicators
    println!();
    println!("{}", st.hdr("Trend indicators:"));
    println!();
    println!("  MTR direction (shown left of target name):");
    println!();
    println!("    {}  improving steeply", st.bld("↑"));
    println!("    {}  improving gently", st.bld("↗"));
    println!("    {}  stable", st.dim("→"));
    println!("    {}  degrading gently", st.bld("↘"));
    println!("    {}  degrading steeply", st.bld("↓"));
    println!("    {}  all recent probes dropped", st.bld("✕"));
    println!();
    println!("  Per-response history (shown right of stats, newest on left):");
    println!();
    println!(
        "    {}  fast     (RTT < 25% of recent baseline)",
        st.bld("○")
    );
    println!("    {}  normal   (within normal range)", st.bld("○"));
    println!(
        "    {}  elevated (RTT > 175% of recent baseline)",
        st.bld("O")
    );
    println!("    {}  dropped", st.bld("X"));
    println!("    {}  pending / in-flight", st.dim("."));
    println!();
    println!("  Baseline = recent p95 RTT.  fast and normal both use ○ - normal is dimmer.");
    println!("  All three speed levels use shades of the theme green - no red circles.");
}

/// --explain: The range bar.
fn explain_range_bar(st: ExplainStyle) {
    // Range bar
    println!();
    println!("{}", st.hdr("Range bar:"));
    println!(
        "  {}{}{}{}{}",
        st.dim("range  0ms [────"),
        st.grn("╷"),
        st.dim("──────"),
        st.yel("●"),
        st.dim("────•··────────────────────]  100ms"),
    );
    println!();
    println!(
        "  {}  window minimum - best RTT in the rolling window",
        st.grn("╷")
    );
    println!(
        "  {}  current RTT position  ({} rising  {} falling)",
        st.yel("●"),
        st.yel("↗"),
        st.yel("↘")
    );
    println!(
        "  {}   fading trail - up to 4 previous positions",
        st.dim("•··")
    );
    println!("  X    most recent probe was a drop");
}

/// --explain: The gauge column.
fn explain_gauge(st: ExplainStyle) {
    println!();
    println!("{}", st.hdr("Gauge (gauge column, off by default):"));
    println!("  {}    {}", st.grn("█████████▍"), st.dim("|"));
    println!("  Length = current RTT, on one scale for all targets, so rows compare.");
    println!("  Color = against the target's own usual RTT, as in the rtt column.");
    println!(
        "  {}  highest RTT in the window, when past the end of the bar",
        st.dim("|")
    );
}

/// --explain: The timeline.
fn explain_timeline(st: ExplainStyle) {
    // Timeline
    println!();
    println!("{}", st.hdr("Timeline:"));
    println!(
        "  {}{}{}{}{}{}{}  {}",
        st.dim("timeline  now "),
        st.grn("⣀⣀⣀⣤⣤"),
        st.yel("⣶⣶⣷⣷"),
        st.red("⣿⣿⣿"),
        st.mag("⣷"),
        st.yel("⣶⣤"),
        st.grn("⣀⣀⣀⣀"),
        st.dim("30s"),
    );
    println!();
    println!("  Past on the left; newest samples on the right (now).");
    println!("  Each braille cell encodes 2 samples across 4 height levels.");
    println!(
        "  {}  {}  {}  {} = drop or no data",
        st.grn("green (low)"),
        st.yel("yellow (mid)"),
        st.red("red (high)"),
        st.mag("magenta")
    );
    println!("  Use --ascii for block characters instead of braille.");
}

/// --explain: View switching.
fn explain_views(st: ExplainStyle) {
    // View switching
    println!();
    println!("{}", st.hdr("View switching  (v / 0-8):"));
    println!(
        "  v opens a picker:  list/single  graph  ekg  bars  cards  scatter  radar  worm  bubble"
    );
    println!("  0=list/single  1=graph  2=ekg  3=bars  4=cards  5=scatter  6=radar  7=worm  8=bubble  (jump directly)");
    println!("  0 shows single with exactly one target, list otherwise");
    println!();
    println!("  {}   one line per target, no graph", st.bld("list   "));
    println!(
        "  {}   detailed view for one target - only available with a single target",
        st.bld("single ")
    );
    println!("  {}   fullscreen area chart - Y-axis, gridlines, {} / {} reference lines  ({} sets the chart scale, {} the time axis)", st.bld("graph  "), st.dim("avg"), st.dim("p95"), st.bld("y"), st.bld("x"));
    println!("           arrow keys adjust them directly: Up/Down scale (also in ekg, bars), Left/Right time axis (also in ekg)");
    println!(
        "  {}   EKG monitor - scrolling latency trace",
        st.bld("ekg    ")
    );
    println!(
        "  {}   radar sweep - targets plotted by RTT",
        st.bld("radar  ")
    );
    println!("  {}   vertical bar chart", st.bld("bars   "));
    println!("         bar height = current RTT  {}  avg RTT (window or lifetime)  {}  p95 RTT (wide columns)", st.bld("─"), st.bld("╌"));
    println!(
        "         ghost trail = 1–4 previous probe RTTs, fading left by age   {}  = drop",
        st.bld("✗")
    );
    println!("         Y-axis: scale labels at 25 / 50 / 75 / 100 %%");
    println!("         footer per column: target label, current RTT, avg");
    println!(
        "  {}   grid of per-target panels - RTT, recent sparkline, range bar, and stats",
        st.bld("cards  ")
    );
    println!("         panels are capped in size; ~3 per row on a typical console, extra targets clipped");
    println!(
        "  {}   scatter plot - average RTT vs packet loss ({} to pick axes)",
        st.bld("scatter"),
        st.bld("a")
    );
    println!("  {}   retro worm screensaver", st.bld("worm   "));
    println!(
        "  {}   floating latency bubbles - bubble size tracks average RTT",
        st.bld("bubble ")
    );
    // pong (--view pong) is intentionally left out of this list and the in-app
    // picker/hotkeys - it's still WIP. See ui/pong.rs for details; do not delete.
}

/// --explain: The rolling window.
fn explain_window(st: ExplainStyle) {
    // Rolling window
    println!();
    println!("{}", st.hdr("Rolling window  (-w):"));
    println!();
    println!(
        "  Stats are computed over a sliding time window (10s–24h; default 1h) or lifetime (-w 0)."
    );
    println!(
        "  Only probes sent within the window are counted; older results expire automatically."
    );
    println!(
        "  Set the window with -w:  vlat -w 60s   vlat -w 10m   vlat -w 1h   vlat -w 0 (lifetime)"
    );
    println!();
    println!("  Window-based:");
    for (name, what) in [
        ("avg      ", "mean RTT over the window"),
        ("min      ", "best RTT seen in the window"),
        ("max      ", "worst RTT seen in the window"),
        ("p95      ", "95th-percentile RTT in the window"),
        (
            "jtr      ",
            "average jitter (mean abs. diff. between consecutive RTTs)",
        ),
        (
            "mtr      ",
            "mean time to reliability - avg ÷ (1 − loss rate)",
        ),
        ("drp      ", "drops and loss % in the window"),
        (
            "RTT color",
            "fast or elevated is relative to the recent baseline",
        ),
    ] {
        println!("    {}  {}", st.bld(name), what);
    }
    println!(
        "  Every numeric column (cv, jitpct, p50, ...) and every sort key follows the setting."
    );
    println!("  Lifetime percentiles (p01–p99, jitpct) use a compact histogram: within 1%, exact min/max.");
    println!(
        "  Text columns: {}.",
        vlat::ui::dialogs::TEXT_COLUMNS_WINDOW_NOTE
    );
    println!();
    println!("  Not window-based (lifetime totals):");
    for (name, what) in [
        ("sent / received", "probe counts for the full run"),
        (
            "exit summary   ",
            "everything printed on exit, quality word included",
        ),
    ] {
        println!("    {}  {}", st.bld(name), what);
    }
    println!();
    println!(
        "  Press {} to set the window at runtime (0 = lifetime; resets the graph).",
        st.bld("w")
    );
    println!(
        "  Use {} or {} to set the graph and ekg time axis, and {} to set the starting window.",
        st.bld("x"),
        st.bld("--span"),
        st.bld("-w")
    );
}

/// --explain: Sorting.
fn explain_sorting(st: ExplainStyle) {
    // Sorting
    println!();
    println!("{}", st.hdr("Sorting  (multi-target):"));
    println!();
    println!("  When watching multiple targets, rows can be sorted automatically.");
    println!(
        "  Press {} to cycle through modes, or set a default with {}.",
        st.bld("s"),
        st.bld("--sort")
    );
    println!();
    for (mode, desc) in [
        (
            "auto",
            "starts in mtr order - best performers rise, worst sink (default)",
        ),
        (
            "mtr ",
            "best performers rise to the top; worst sink - re-evaluated periodically",
        ),
        ("avg ", "lowest average RTT to top; ignores packet loss"),
        (
            "name",
            "alphabetical by label, hostname, or IP - grouped by probe type",
        ),
        (
            "none",
            "specified order matching the command-line argument list",
        ),
    ] {
        println!("    {}  {}", st.bld(mode), desc);
    }
    println!();
    println!(
        "  A target that moves gets an arrow ({} or {}) and a highlight for a few seconds.",
        st.bld("↑"),
        st.bld("↓")
    );
    println!(
        "  mtr sort key: {} - penalises both high latency and packet loss.",
        st.bld("avg ÷ (1 − loss rate)")
    );
    println!("  Targets with fewer than 3 samples or still waiting for a reply are not reordered.");
}

/// --explain: The exit summary.
fn explain_exit_summary(st: ExplainStyle) {
    println!();
    println!("{}", st.hdr("Exit summary:"));
    println!("  (every value covers the whole run, whatever the -w window)");
    println!();
    println!("  One target: three lines shaped like the single view, in every view:");
    println!("    vlat: example.org  93.184.216.34  ran 2h 14m 05s");
    println!("          avg 12.4  range 10-88  jitter 1.58  loss 9·8,040 (0.11%)  quality good  p95 15.0");
    println!("          sent 8,040  received 8,031  address changes 2");
    println!("    line 2: the base stats not hidden with x, then the quality word (if lately or quality is on) and number columns that are on");
    println!("    quality: judged over the whole run (slow / jittery / spiky / lossy / struggling / good; never degraded, which needs a recent baseline)");
    println!("    dup and address changes appear only when non-zero");
    println!("  Several targets: a table, columns:");
    for (name, desc) in [
        ("avg     ", "average RTT"),
        ("range   ", "best-worst RTT"),
        ("jitter  ", "average jitter"),
        ("loss    ", "drop count and loss %"),
        (
            "dup     ",
            "duplicate count and % (only when some target had duplicates)",
        ),
        (
            "changes ",
            "number of times the target's IP address changed (only when some did)",
        ),
        (
            "p95 ... ",
            "the number columns that are on (p95 by default; mtr, std, p99 ... when enabled)",
        ),
        ("sent    ", "total probes transmitted"),
        ("received", "probes that got a response"),
    ] {
        println!("    {}  {}", st.bld(name), desc);
    }
    println!(
        "  One line per target, times in milliseconds. Too wide for the terminal: columns drop"
    );
    println!("  right to left (extras, then dup / changes, received, sent, jitter, range; never avg or loss),");
    println!("  then names shorten, then the address goes; a note below the table lists what was left out");
    println!("  and how to see it: vlat --summary prints a saved run's summary with every column.");
    println!("  vlat --full-stats prints everything recorded about a saved run, whatever columns are on.");
}

/// --explain: Probe modes and ICMP permissions.
fn explain_probes(st: ExplainStyle) {
    // Probe modes
    println!();
    println!("{}", st.hdr("Probe modes:"));
    println!("  (RTT is measured from probe start to first valid response for all types)");
    println!();
    for (name, desc) in [
        ("icmp ", "Raw ICMP echo - most accurate; requires root or CAP_NET_RAW."),
        ("udp  ", "Sends a UDP datagram; success on ICMP Port Unreachable reply."),
        ("tcp  ", "TCP connect; measures handshake RTT; refused counts as success."),
        ("http ", "HTTP GET /; any valid HTTP response counts as success."),
        ("https", "HTTPS GET / with TLS; cert validated against system trust store by default (skip with --tls-no-verify)."),
        ("dns  ", "DNS A-record query over UDP (default name: example.net)."),
        ("tls  ", "TCP connect + TLS handshake only; measures time to secure channel."),
        ("ntp  ", "NTP request over UDP; measures RTT to a time server (default port: 123)."),
        ("ssh  ", "TCP connect + read SSH-2.0 banner; measures time to first banner byte (default port: 22)."),
        ("smtp ", "TCP connect + read SMTP 220 greeting; measures time to first banner byte (default port: 25)."),
        ("smtps", "TLS connect + read SMTP 220 greeting (default port: 465)."),
        ("exec ", "Run a shell command via sh -c; exit 0 = Hit, non-zero = Drop. RTT = wall-clock duration."),
        ("quic ", "QUIC handshake - UDP-based, measures QUIC+TLS 1.3 setup time (default port: 443); cert validated as for https."),
    ] {
        println!("  {}  {}", st.bld(name), desc);
    }
    println!();
    println!("  exec probes set VLAT_HOST, VLAT_IP, VLAT_PORT in the child environment.");
    println!("  All probes are killed after the timeout (max 60s); exec procs receive SIGKILL.");

    // ICMP permissions
    println!();
    println!("{}", st.hdr("ICMP permissions:"));
    println!("  ICMP is the default mode; if it is unavailable vlat exits with an error.");
    println!(
        "  Use --mode udp (or host:udp / host:tcp:443 per target) to probe without privileges."
    );
    println!("  To enable ICMP:");
    println!("    sudo vlat ...");
    println!("    sudo setcap cap_net_raw+ep $(which vlat)");
    println!();
}

/// Heuristically detect whether the terminal supports UTF-8 / Unicode.
/// Returns true if Unicode is likely safe, false if we should fall back to ASCII.
fn detect_unicode_terminal() -> bool {
    // Windows: check if we're running in Windows Terminal or a UTF-8 capable console.
    // On Windows, GetConsoleOutputCP() == 65001 means UTF-8.
    #[cfg(target_os = "windows")]
    {
        // Windows Terminal always sets WT_SESSION; trust it for Unicode.
        if std::env::var("WT_SESSION").is_ok() {
            return true;
        }
        // Fallback: code page 65001 = UTF-8.
        // SAFETY: GetConsoleOutputCP is always safe to call.
        let cp = unsafe { windows_sys::Win32::System::Console::GetConsoleOutputCP() };
        cp == 65001
    }

    // Unix: check locale env vars for UTF-8 marker.
    #[cfg(not(target_os = "windows"))]
    {
        for var in &["LC_ALL", "LC_CTYPE", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let v = val.to_uppercase();
                if v.contains("UTF-8") || v.contains("UTF8") {
                    return true;
                }
            }
        }
        // Also check TERM - some minimal environments set UTF-8 via this
        if let Ok(term) = std::env::var("TERM") {
            if term.contains("utf") || term.contains("UTF") {
                return true;
            }
        }
        // If no locale at all is set, modern Linux/Mac default to UTF-8
        // so treat absence of an explicit non-UTF locale as UTF-8 capable.
        let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .any(|v| std::env::var(v).is_ok());
        !has_locale
    }
}

/// Return the path to the user's defaults file, or None if none exists.
/// Checks $VLAT_CONFIG first, then $XDG_CONFIG_HOME/vlat/defaults,
/// then ~/.config/vlat/defaults.
fn default_config_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("VLAT_CONFIG") {
        return Some(std::path::PathBuf::from(p));
    }
    let p = vlat::paths::xdg_config_dir().join("vlat").join("defaults");
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

/// The files this run read at startup, for the about dialog. The defaults file
/// is always listed - where it was looked for when missing, and marked skipped
/// when a restored session replaced it - so its location is easy to find.
fn input_files(
    cfg: Option<&str>,
    session: Option<&std::path::Path>,
    tls_cert: Option<&str>,
) -> Vec<cli::InputFile> {
    use cli::InputFile;
    let mut out = Vec::new();
    out.push(match cfg {
        Some(p) if session.is_some() => InputFile {
            role: "defaults",
            path: display_path(p),
            note: Some("skipped: run restarted"),
        },
        Some(p) => InputFile {
            role: "defaults",
            path: display_path(p),
            note: None,
        },
        None => InputFile {
            role: "defaults",
            path: display_path(
                &vlat::paths::xdg_config_dir()
                    .join("vlat")
                    .join("defaults")
                    .display()
                    .to_string(),
            ),
            note: Some("not found"),
        },
    });
    for arg in std::env::args().skip(1) {
        if let Some(p) = arg.strip_prefix('@') {
            out.push(InputFile {
                role: "args file",
                path: display_path(p),
                note: None,
            });
        }
    }
    if let Some(p) = session {
        out.push(InputFile {
            role: "saved run",
            path: display_path(&p.display().to_string()),
            note: None,
        });
    }
    if let Some(p) = tls_cert {
        out.push(InputFile {
            role: "tls cert",
            path: display_path(p),
            note: None,
        });
    }
    out
}

/// `path` with the home directory shown as `~`.
fn display_path(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home)
            if !home.is_empty()
                && path.starts_with(&home)
                && path[home.len()..].starts_with(['/', '\\']) =>
        {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_string(),
    }
}

/// Expand `@filename` entries in an argv iterator into the lines of that file.
/// Lines beginning with `#` and blank lines are ignored.
/// Inline comments (` #...` after a space) are stripped.
/// Fails if any referenced file cannot be read.
///
/// Alongside the args, returns where each one came from - `None` when typed on
/// the command line, else a description like "config file '/x/defaults', line 3"
/// (`config` is the defaults file's path) - so a bad value can be traced back.
fn expand_arg_files(
    raw: impl Iterator<Item = String>,
    config: Option<&str>,
) -> anyhow::Result<(Vec<String>, Vec<Option<String>>)> {
    let mut out = Vec::new();
    let mut origins = Vec::new();
    for arg in raw {
        if let Some(path) = arg.strip_prefix('@') {
            let content = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read argument file '{path}'"))?;
            let kind = if config == Some(path) {
                "config file"
            } else {
                "argument file"
            };
            for (n, line) in content.lines().enumerate() {
                // Strip inline comments and trim whitespace
                let line = match line.find(" #") {
                    Some(i) => &line[..i],
                    None => line,
                };
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                out.push(line.to_string());
                origins.push(Some(format!("{kind} '{path}', line {}", n + 1)));
            }
        } else {
            out.push(arg);
            origins.push(None);
        }
    }
    Ok((out, origins))
}

/// Exit on a clap error like `e.exit()`, but when the offending value or flag
/// came from a file (defaults file, `@file`, saved session) rather than the
/// command line, say which file - otherwise e.g. a column renamed since the
/// file was saved reads as if the user had just typed it.
fn clap_exit(e: clap::Error, argv: &[String], origins: &[Option<String>]) -> ! {
    use clap::error::{ContextKind, ContextValue};
    if e.use_stderr() {
        // InvalidValue first: for a bad value, InvalidArg is the flag's usage ("--columns <NAME>").
        let bad = [ContextKind::InvalidValue, ContextKind::InvalidArg]
            .into_iter()
            .find_map(|k| match e.get(k) {
                Some(ContextValue::String(s)) => Some(s.clone()),
                _ => None,
            });
        if let Some(bad) = bad {
            // clap fails on the first bad occurrence, so the first match in argv
            // order is the culprit; a value split out of "--flag=a,b" counts too.
            let hit = argv
                .iter()
                .zip(origins)
                .find(|(a, _)| *a == &bad || a.split(['=', ',']).any(|t| t == bad));
            if let Some((_, Some(origin))) = hit {
                let _ = e.print();
                eprintln!("note: '{bad}' comes from {origin}");
                process::exit(e.exit_code());
            }
        }
    }
    e.exit()
}

#[cfg(target_os = "windows")]
fn enable_vt_processing() {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    unsafe {
        for handle_id in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = GetStdHandle(handle_id);
            let mut mode = 0u32;
            if GetConsoleMode(h, &mut mode) != 0 {
                let _ = SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}

/// From here on, end quietly if whatever reads our output stops, as in
/// `vlat --explain | head`, rather than panic in println!. Only for output that
/// vlat exits after: a run has sockets and child processes of its own.
fn end_on_closed_pipe() {
    #[cfg(unix)]
    // Safety: restores the default action, which runs no code of ours.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    enable_vt_processing();
    signals::install();
    // crossterm drops every color when NO_COLOR is set, even ones the user then
    // asked for with `--theme` or the theme picker. The theme decides instead
    // (see `starts_colorless`).
    crossterm::style::force_color_output(true);
    vlat::ui::output_colors::set_color_depth(vlat::ui::output_colors::ColorDepth::detect(|name| {
        std::env::var(name).ok()
    }));

    if std::env::args().any(|a| a == "-xk2") {
        println!("amb is my hero");
        return ExitCode::SUCCESS;
    }
    if std::env::args().any(|a| a == "--explain") {
        end_on_closed_pipe();
        print_explain();
        return ExitCode::SUCCESS;
    }
    let (args, session_ctx) = match prepare_run() {
        Ok(ControlFlow::Continue(run)) => run,
        Ok(ControlFlow::Break(code)) => return code,
        Err(e) => {
            eprintln!("vlat: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    let Err(e) = app::run(args, session_ctx).await;
    if e.has_program_prefix() {
        eprintln!("vlat: {e}");
    } else {
        eprintln!("{e}");
    }
    // Exit at once rather than wait on tasks the run left behind.
    process::exit(1)
}

/// Settles the background that colors are fitted to.  Before the welcome dialog,
/// which is the first to draw and to read keys.
fn set_background(args: &Args) {
    use vlat::ui::output_colors::{set_background, Background};
    set_background(match args.background {
        cli::BackgroundArg::Auto => vlat::term_background::detect(),
        cli::BackgroundArg::Light => Background::Light(None),
        cli::BackgroundArg::Dark => Background::Dark(None),
    });
}

/// Reads the command line, settles the session to restart (if any) and opens
/// the debug log: everything before the run itself.
fn prepare_run() -> Step<(Args, session::SessionCtx)> {
    let ControlFlow::Continue((mut args, mut matches, cfg_path, color)) = parse_cli_args(&[])?
    else {
        return Ok(ControlFlow::Break(ExitCode::SUCCESS));
    };
    check_flag_combinations(&mut args, &matches)?;
    set_background(&args);
    let mut is_preset = false;
    let mut summary_name = None;
    let mut summary_cmd = None;
    let mut summary_only = false;
    let mut full_stats = false;
    let mut restart_choice = None;
    // Run as if these had been typed, ahead of the user's own arguments.
    let mut typed: Option<Vec<String>> = None;
    match choose_run(&args, &matches, color)? {
        ControlFlow::Continue(RunChoice::AsGiven) => {}
        ControlFlow::Continue(RunChoice::Restart(path, sess)) => {
            restart_choice = Some((path, sess));
        }
        ControlFlow::Continue(RunChoice::Summary(path, sess, name, cmd)) => {
            summary_name = name;
            restart_choice = Some((path, sess));
            summary_only = true;
            summary_cmd = cmd;
        }
        ControlFlow::Continue(RunChoice::FullStats(path, sess, name)) => {
            summary_name = name;
            restart_choice = Some((path, sess));
            full_stats = true;
        }
        ControlFlow::Continue(RunChoice::Targets(targets)) => {
            // Targets on the command line replace these, as for a restart.
            typed = args.targets.is_empty().then_some(targets);
        }
        ControlFlow::Continue(RunChoice::Preset(preset)) => {
            typed = Some(preset.argv());
            is_preset = true;
        }
        ControlFlow::Break(code) => return Ok(ControlFlow::Break(code)),
    }
    if let Some(typed) = typed {
        let ControlFlow::Continue((a, m, ..)) = parse_cli_args(&typed)? else {
            return Ok(ControlFlow::Break(ExitCode::SUCCESS));
        };
        args = a;
        check_flag_combinations(&mut args, &m)?;
        matches = m;
    }

    // Restarting: rebuild argv as [saved settings] + [user CLI args] and reparse.
    let mut restart_loaded: Option<(std::path::PathBuf, session::SessionFile)> = None;
    let mut user_set_columns = false;
    if let Some((path, sess)) = restart_choice {
        let (a, m, cols, loaded) = reparse_for_restart(path, sess);
        args = a;
        matches = m;
        user_set_columns = cols;
        restart_loaded = Some(loaded);
    }
    args.input_files = input_files(
        cfg_path.as_deref(),
        restart_loaded.as_ref().map(|(p, _)| p.as_path()),
        args.tls_cert.as_deref(),
    );
    let colorless = starts_colorless(&args, &matches);
    finish_args(&mut args, colorless)?;
    // Saved runtime column state ('c' dialog) isn't CLI-expressible - apply it
    // after resolve_columns, unless the user passed --columns explicitly.
    let restarted_from = restart_loaded.as_ref().map(|(path, _)| path.clone());
    // Restarting by name leaves the name as it is: only --name changes it.
    let name = args.targets_name.clone();
    let session_ctx = match restart_loaded {
        Some((_, sess)) => {
            session::apply_saved_columns(&mut args, &sess, user_set_columns);
            if summary_only || full_stats {
                end_on_closed_pipe();
                // Plain text when piped or redirected (or NO_COLOR is set), so
                // `vlat --summary > file` doesn't fill the file with escapes.
                use std::io::IsTerminal;
                if !std::io::stdout().is_terminal() || no_color_env() {
                    args.no_color = true;
                }
                if full_stats {
                    app::print_full_stats(&sess, summary_name.as_deref(), &args);
                } else {
                    app::print_saved_summary(
                        &sess,
                        summary_name.as_deref(),
                        summary_cmd.as_deref(),
                        &args,
                    );
                }
                return Ok(ControlFlow::Break(ExitCode::SUCCESS));
            }
            session::SessionCtx::new(!args.no_save, name)
        }
        None if is_preset => session::SessionCtx::preset(!args.no_save, name),
        None => session::SessionCtx::new(!args.no_save, name),
    };
    if let Some(ref path) = args.debug_log {
        logfile::init(path).with_context(|| format!("cannot open log file '{path}'"))?;
    }
    for line in args.config_log_lines() {
        logfile::write(&line);
    }
    if let Some(path) = restarted_from {
        logfile::write(&format!("session: restarting from '{}'", path.display()));
    }
    Ok(ControlFlow::Continue((args, session_ctx)))
}

/// Parses the command line, with the defaults file's arguments and then
/// `typed` ahead of it (so CLI flags win), after handling `--completions`. Returns the arguments,
/// clap's matches, the defaults file's path and whether stdout takes colour;
/// or stops once `--completions` has printed its script.
fn parse_cli_args(typed: &[String]) -> Step<(Args, clap::ArgMatches, Option<String>, bool)> {
    // Build effective argv: program name + defaults file args + CLI args.
    // This lets CLI flags override anything in the defaults file.
    let mut raw_args: Vec<String> = std::env::args().collect();
    raw_args.splice(1..1, typed.iter().cloned());
    let cfg_path = default_config_path().map(|p| p.display().to_string());
    if let Some(ref cfg) = cfg_path {
        raw_args.insert(1, format!("@{cfg}"));
    }
    let (argv, argv_origins) = expand_arg_files(raw_args.into_iter(), cfg_path.as_deref())?;

    use clap::{CommandFactory, FromArgMatches};
    use std::io::IsTerminal;

    // Handle --completions before full arg parsing so clap doesn't error on missing targets.
    if let Some(pos) = argv.iter().position(|a| a == "--completions") {
        if let Some(shell_str) = argv.get(pos + 1) {
            use clap_complete::generate;
            if let Ok(shell) = shell_str.parse::<clap_complete::Shell>() {
                let mut cmd = Args::command();
                end_on_closed_pipe();
                generate(shell, &mut cmd, "vlat", &mut std::io::stdout());
                return Ok(ControlFlow::Break(ExitCode::SUCCESS));
            }
        }
    }

    // Colorize after_help section headers when the terminal supports color.
    let color = std::io::stdout().is_terminal()
        && !no_color_env()
        && std::env::var("TERM").map_or(true, |t| t != "dumb");
    let mut cmd = Args::command();
    if color {
        cmd = cmd.after_help(color_after_help(cli::AFTER_HELP));
    }
    let matches = match cmd.try_get_matches_from(&argv) {
        Ok(m) => m,
        Err(e) => clap_exit(e, &argv, &argv_origins),
    };
    let args = Args::from_arg_matches(&matches)
        .unwrap_or_else(|e: clap::Error| clap_exit(e, &argv, &argv_origins));
    Ok(ControlFlow::Continue((args, matches, cfg_path, color)))
}

/// Checks the flags that only make sense in some combinations, and settles
/// what `--demo` implies.
fn check_flag_combinations(args: &mut Args, matches: &clap::ArgMatches) -> anyhow::Result<()> {
    // ── demo mode ─────────────────────────────────────────────────────────────
    // --demo runs synthetic targets instead of real ones (see vlat::demo), so
    // it has no real target list to restart later - keep it out of the welcome
    // dialog / restart machinery entirely rather than saving an unrestartable session.
    // Exception: if the user explicitly names it with --name,
    // they've asked for it to be kept, so let it save under that name.
    if args.demo {
        if !args.targets.is_empty() {
            bail!("--demo cannot be combined with explicit targets");
        }
        if args.restart.is_some() {
            bail!("--demo cannot be combined with --restart");
        }
        if args.summary.is_some() {
            bail!("--demo cannot be combined with --summary");
        }
        if args.full_stats.is_some() {
            bail!("--demo cannot be combined with --full-stats");
        }
        if let Some(n) = args.demo_count {
            if n == 0 || n > constants::MAX_TARGETS {
                bail!(
                    "--demo-count must be between 1 and {}",
                    constants::MAX_TARGETS
                );
            }
        }
        if args.targets_name.is_none() {
            args.no_save = true;
        }
        // A short stats window so the demo's episodes (trends, ok now, ...)
        // show within minutes - unless the user picked one.
        if matches.value_source("window") != Some(clap::parser::ValueSource::CommandLine) {
            args.window = vlat::demo::DEMO_WINDOW_SECS;
        }
    } else if args.demo_count.is_some() {
        bail!("--demo-count requires --demo");
    }

    if args.summary_json_interval.is_some() && args.summary_json.is_none() {
        bail!("--summary-json-interval requires --summary-json");
    }
    if args.summary_json_interval.is_some() && args.summary_json_to_stdout() {
        bail!("--summary-json-interval needs a file: --summary-json PATH (stdout gets one snapshot, at exit)");
    }
    Ok(())
}

/// What to run.
enum RunChoice {
    /// The arguments as they are.
    AsGiven,
    /// A saved run.
    Restart(std::path::PathBuf, session::SessionFile),
    /// Only print the run's summary; with the name of its targets and the
    /// command that prints it, if any.
    Summary(
        std::path::PathBuf,
        session::SessionFile,
        Option<String>,
        Option<String>,
    ),
    /// Only print everything recorded about the run; with the name of its
    /// targets, if any.
    FullStats(std::path::PathBuf, session::SessionFile, Option<String>),
    /// The targets of a name that has no saved run.
    Targets(Vec<String>),
    Preset(&'static welcome::Preset),
}

/// What to run, from `--summary`, `--full-stats`, `--restart` or - with no targets at all -
/// the welcome dialog.  Stops when there's nothing to run.
fn choose_run(args: &Args, matches: &clap::ArgMatches, color: bool) -> Step<RunChoice> {
    // --restart <name> loads the latest run of those targets.  --summary [name]
    // prints its exit summary (the latest run's of all without a name), the
    // same as the welcome dialog's "summary", and --full-stats [name] everything
    // recorded about it.  No targets at all (CLI or
    // defaults file) opens the welcome dialog, or prints the "no targets" help
    // when there's no terminal to show it on.
    let choice = if args.demo {
        // Its own targets: nothing to restart or pick.
        RunChoice::AsGiven
    } else if let Some(ref name) = args.summary {
        if args.full_stats.is_some() {
            bail!("--summary cannot be combined with --full-stats");
        }
        let (path, sess, list) = saved_run(args, "--summary", name)?;
        if args.summary_json_to_stdout() {
            return print_saved_json(&sess);
        }
        let cmd = if name.is_empty() {
            "vlat --summary".to_string()
        } else {
            let name = list.as_deref().unwrap_or(name);
            format!("vlat --summary {}", session::shell_quote(name))
        };
        RunChoice::Summary(path, sess, list, Some(cmd))
    } else if let Some(ref name) = args.full_stats {
        let (path, sess, list) = saved_run(args, "--full-stats", name)?;
        RunChoice::FullStats(path, sess, list)
    } else if let Some(ref name) = args.restart {
        match session::find_by_name(name)? {
            Some((_, Some((path, sess)))) => RunChoice::Restart(path, sess),
            Some((list, None)) => RunChoice::Targets(list.targets),
            None => return Err(unknown_name(name)),
        }
    } else if args.summary_json_to_stdout()
        && args.targets.is_empty()
        && args.count.is_none()
        && args.duration.is_none()
    {
        // Nothing to run, so it's the last run's.  Not with --count or
        // --duration, though: there, the targets were forgotten.
        let (_, sess, _) = saved_run(args, "--summary-json", "")?;
        return print_saved_json(&sess);
    } else if args.targets.is_empty() {
        use std::io::IsTerminal;
        if !std::io::stdout().is_terminal() {
            if let Some(path) = args.summary_json.as_deref().filter(|p| *p != "-") {
                bail!(
                    "no targets: '{path}' was taken as the file for --summary-json\n  \
                     for stdout, put targets before it or use --summary-json=-"
                );
            }
            print_no_targets_help(color);
            return Ok(ControlFlow::Break(ExitCode::FAILURE));
        }
        // Best-effort initial theme for the dialog itself: honors --theme and
        // --no-color / NO_COLOR the same way the real run eventually will (that full
        // resolution happens later, in `finish_args`). Random isn't re-rolled
        // here since the real run rolls its own pick independently.
        let theme_name = if starts_colorless(args, matches) {
            cli::ThemeName::Nocolor
        } else if args.theme_name == cli::ThemeName::Random {
            cli::ThemeName::Default
        } else {
            args.theme_name.clone()
        };
        let ascii = args.ascii || !detect_unicode_terminal();
        let picked = welcome::run_welcome(theme_name, ascii).context("welcome dialog failed")?;
        match picked {
            None => return Ok(ControlFlow::Break(ExitCode::SUCCESS)),
            Some(welcome::WelcomeChoice::Restart(path, sess)) => RunChoice::Restart(path, sess),
            Some(welcome::WelcomeChoice::Summary(path, sess, name, cmd)) => {
                RunChoice::Summary(path, sess, name, cmd)
            }
            Some(welcome::WelcomeChoice::FullStats(path, sess, name)) => {
                RunChoice::FullStats(path, sess, name)
            }
            Some(welcome::WelcomeChoice::SummaryJson(sess)) => {
                return print_saved_json(&sess);
            }
            Some(welcome::WelcomeChoice::Targets(targets)) => RunChoice::Targets(targets),
            Some(welcome::WelcomeChoice::Preset(preset)) => RunChoice::Preset(preset),
        }
    } else {
        RunChoice::AsGiven
    };
    Ok(ControlFlow::Continue(choice))
}

/// Prints a saved run's summary as JSON, and stops there.
fn print_saved_json(sess: &session::SessionFile) -> Step<RunChoice> {
    app::print_saved_json(sess)?;
    Ok(ControlFlow::Break(ExitCode::SUCCESS))
}

/// The run `flag` is to print, with the name of its targets: the latest of
/// `name`'s, or of all if that's empty.
fn saved_run(
    args: &Args,
    flag: &str,
    name: &str,
) -> anyhow::Result<(std::path::PathBuf, session::SessionFile, Option<String>)> {
    if args.restart.is_some() {
        bail!("{flag} cannot be combined with --restart");
    }
    if !args.targets.is_empty() {
        bail!(
            "{flag} takes a name, not targets (got: {})",
            args.targets.join(" ")
        );
    }
    if name.is_empty() {
        let Some((path, sess)) = session::list_sessions().into_iter().next() else {
            bail!("no saved runs yet - they're saved while vlat runs and at exit");
        };
        let name = sess.targets_name();
        return Ok((path, sess, name));
    }
    match session::find_by_name(name)? {
        Some((list, Some((path, sess)))) => Ok((path, sess, Some(list.name))),
        Some((list, None)) => bail!("no saved runs of '{}'", list.name),
        None => Err(unknown_name(name)),
    }
}

/// No targets are called `name`; the error lists the names there are.
fn unknown_name(name: &str) -> anyhow::Error {
    let lists = session::load_target_lists(&session::sessions_dir()).unwrap_or_default();
    let names: Vec<String> = lists.into_iter().map(|l| l.name).collect();
    let hint = if names.is_empty() {
        "(there are no names yet - give one with --name)".to_string()
    } else {
        format!("names: {}", names.join(", "))
    };
    anyhow::anyhow!("no targets named '{name}'\n  {hint}")
}

/// Reparses the arguments for restarting saved session `sess`: its saved
/// settings, then the user's own CLI args. Flags the user passed explicitly
/// are dropped from the saved set, so the CLI wins; the defaults file is
/// skipped entirely (the session already captures the full setting state).
/// Also says whether the user passed `--columns`.
fn reparse_for_restart(
    path: std::path::PathBuf,
    sess: session::SessionFile,
) -> (
    Args,
    clap::ArgMatches,
    bool,
    (std::path::PathBuf, session::SessionFile),
) {
    use clap::{CommandFactory, FromArgMatches};
    // Which args did the user set explicitly? Parsed WITHOUT the defaults
    // file so that saved session settings override defaults-file settings.
    let (user_argv, user_origins) = expand_arg_files(std::env::args(), None).unwrap_or_else(|_| {
        let a: Vec<String> = std::env::args().collect();
        let o = vec![None; a.len()];
        (a, o)
    });
    let probe_cmd = Args::command();
    let user_set: std::collections::HashSet<String> =
        match probe_cmd.clone().try_get_matches_from(&user_argv) {
            Ok(m) => probe_cmd
                .get_arguments()
                .filter(|a| {
                    m.value_source(a.get_id().as_str())
                        == Some(clap::parser::ValueSource::CommandLine)
                })
                .map(|a| a.get_id().to_string())
                .collect(),
            Err(_) => Default::default(),
        };
    let user_set_columns = user_set.contains("extra_stats");

    let saved = session::restart_argv(&sess, &probe_cmd, &user_set);
    let mut final_origins: Vec<Option<String>> = vec![None];
    final_origins.extend(std::iter::repeat_n(
        Some(format!("saved run '{}'", path.display())),
        saved.len(),
    ));
    final_origins.extend(user_origins.into_iter().skip(1));
    let mut final_argv: Vec<String> = vec![user_argv[0].clone()];
    final_argv.extend(saved);
    final_argv.extend(user_argv.into_iter().skip(1));

    let m2 = Args::command()
        .try_get_matches_from(&final_argv)
        .unwrap_or_else(|e| clap_exit(e, &final_argv, &final_origins));
    let args = Args::from_arg_matches(&m2)
        .unwrap_or_else(|e: clap::Error| clap_exit(e, &final_argv, &final_origins));
    (args, m2, user_set_columns, (path, sess))
}

/// Settles what the parsed flags imply: ASCII on a terminal without UTF-8,
/// the theme (`colorless`, worm's palette, a random pick), the internal view
/// flags and the resolved columns.
fn finish_args(args: &mut Args, colorless: bool) -> anyhow::Result<()> {
    // Auto-detect: force ASCII mode if terminal doesn't appear to support UTF-8
    if !args.ascii && !detect_unicode_terminal() {
        args.ascii = true;
    }
    use cli::{ThemeName, ViewMode};
    if colorless {
        args.theme_name = ThemeName::Nocolor;
    }
    // Translate --view into internal bool flags used throughout the runtime
    match args.view {
        ViewMode::Graph => {
            args.fullscreen = true;
        }
        ViewMode::Worm => {
            args.worm = true;
        }
        ViewMode::Radar => {
            args.radar = true;
        }
        ViewMode::Ekg => {
            args.ekg = true;
        }
        ViewMode::Bars => {
            args.bars = true;
        }
        ViewMode::Cards => {
            args.cards = true;
        }
        ViewMode::Bubble => {
            args.bubble = true;
        }
        ViewMode::Scatter => {
            args.scatter = true;
        }
        ViewMode::List => {
            args.list = true;
        }
        ViewMode::Single => {
            args.single = true;
        }
        ViewMode::Pong => {
            args.pong = true;
        }
    }
    // worm defaults to the worm CGA palette unless the user picked something explicitly
    if args.worm && args.theme_name == ThemeName::Default {
        args.theme_name = ThemeName::Worm;
    }
    if args.theme_name == ThemeName::Random {
        let all = [
            ThemeName::Default,
            ThemeName::Nord,
            ThemeName::Gruvbox,
            ThemeName::Dracula,
            ThemeName::Solarized,
            ThemeName::Okabe,
            ThemeName::Highcontrast,
            ThemeName::Phosphor,
            ThemeName::Greyscale,
        ];
        let idx = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(0)
            % all.len();
        args.theme_name = all[idx].clone();
    }
    args.theme = args.theme_name.to_theme();
    args.settle_columns()?;
    Ok(())
}

fn print_no_targets_help(color: bool) {
    let bold = |s: &str| {
        if color {
            format!("\x1b[1m{}\x1b[0m", s)
        } else {
            s.to_string()
        }
    };
    let cyan = |s: &str| {
        if color {
            format!("\x1b[1;36m{}\x1b[0m", s)
        } else {
            s.to_string()
        }
    };
    eprintln!("{}: no targets specified\n", bold("vlat"));
    eprintln!("Specify one or more hostnames or IP addresses to monitor:\n");
    eprintln!("  {} example.net", cyan("vlat"));
    eprintln!("  {} 192.168.1.1 example.com", cyan("vlat"));
    eprintln!("  {} example.com:tcp:443", cyan("vlat"));
    eprintln!(
        "\nIn a terminal, running '{}' with no targets shows a menu of saved",
        cyan("vlat")
    );
    eprintln!("runs to restart and well-known hosts to try.");
    eprintln!(
        "\nRun '{}' for the full target format and options.",
        bold("vlat --help")
    );
}

#[cfg(test)]
mod input_files_tests {
    use super::*;

    #[test]
    fn defaults_file_is_always_listed() {
        let none = input_files(None, None, None);
        assert_eq!(none.len(), 1);
        assert_eq!(
            (none[0].role, none[0].note),
            ("defaults", Some("not found"))
        );
        // Path::ends_with compares components, so it matches either separator (Windows joins with '\\').
        assert!(
            std::path::Path::new(&none[0].path).ends_with("vlat/defaults"),
            "{}",
            none[0].path
        );

        let found = input_files(Some("/etc/vlat/defaults"), None, None);
        assert_eq!(
            (found[0].path.as_str(), found[0].note),
            ("/etc/vlat/defaults", None)
        );
    }

    #[test]
    fn restored_session_skips_defaults_and_lists_session_and_cert() {
        let s = std::path::Path::new("/tmp/vlat-sess.json");
        let f = input_files(Some("/etc/vlat/defaults"), Some(s), Some("/etc/ssl/ca.pem"));
        let got: Vec<_> = f
            .iter()
            .map(|f| (f.role, f.path.as_str(), f.note))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "defaults",
                    "/etc/vlat/defaults",
                    Some("skipped: run restarted")
                ),
                ("saved run", "/tmp/vlat-sess.json", None),
                ("tls cert", "/etc/ssl/ca.pem", None),
            ]
        );
    }

    #[test]
    fn home_is_shown_as_tilde() {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        if home.is_empty() {
            return;
        }
        assert_eq!(
            display_path(&format!("{home}/.config/vlat/defaults")),
            "~/.config/vlat/defaults"
        );
        assert_eq!(
            display_path(&format!("{home}x/file")),
            format!("{home}x/file"),
            "prefix must end at a separator"
        );
        assert_eq!(display_path("/etc/vlat/defaults"), "/etc/vlat/defaults");
    }
}
