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

use crate::ui::Theme;
use clap::{Parser, ValueEnum};
#[cfg(feature = "native")]
use clap_complete::Shell;

pub const AFTER_HELP: &str = "\
EXAMPLES:
  Standard form:
    vlat example.net                       # single target, ICMP (needs root or CAP_NET_RAW)
    vlat 192.168.1.1 10.0.0.1              # two targets side-by-side
    vlat example.net:tcp:443               # per-target mode and port
    vlat example.net:tcp:443 192.168.1.1 example.net:udp  # mixed modes per target
    vlat 192.168.1.1-20                    # octet range - expands to .1 through .20
    vlat 192.168.1.0/24:tcp:443            # CIDR block - expands to every host in the /24
    vlat -4 example.net                    # force IPv4 resolution
    vlat -6 example.net                    # force IPv6 resolution
    vlat --dual-stack example.net          # one IPv4 row and one IPv6 row
    vlat example.net 2001:db8::1           # IPv4 and IPv6 target together
    vlat example.net -m tcp --tcp-port 443 # global TCP mode
    vlat example.net -c 10                 # stop after 10 probes
    vlat example.net -d 5m                 # stop after 5 minutes
    vlat example.net --warn-rtt 100        # bell + flash when RTT exceeds 100ms
    vlat --bind 192.168.1.5 example.net    # bind probes to a specific local address
    vlat example.net --max-range 200       # fix chart scale to 200ms
    vlat example.net:tcp:443,interval=500ms 10.0.0.1,interval=200ms  # per-target intervals
    vlat api.example.org:http --http-path /health                   # global HTTP path
    vlat a.example.org:http,hpath=/a b.example.org:http,hpath=/b   # per-target HTTP paths
    vlat mail.example.org:smtp             # SMTP banner grab (port 25)
    vlat mail.example.org:smtps           # SMTPS banner grab with TLS (port 465)
    vlat localhost:exec --exec-cmd \"curl -sf https://api.example.org/health\"  # exec health check
    vlat host1:exec,exec=./check-a.sh host2:exec,exec=./check-b.sh           # per-target scripts

  URI form:
    vlat https://example.org                                                # URI form, mode+port from scheme
    vlat https://example.org:8443/health                                    # URI path becomes the hpath override
    vlat tcp://10.0.0.1:2222 ssh://build.example.org                        # URI form for other modes
    vlat https://example.org,ip=4 https://example.org,ip=6                  # same URL over IPv4 and IPv6

TARGET SPEC FORMAT:
  host[:mode[:port]][,key=val...]
  mode = icmp | udp | tcp | http | https | dns | tls | ntp | ssh | smtp | smtps | exec | quic

  URI FORM (alternative to host:mode:port):
    mode://host[:port][/path][,key=val...]
    Any mode with a natural URI scheme works: http, https, tcp, udp, dns, tls,
    ntp, ssh, smtp, smtps, quic. (icmp and exec have no URI form - icmp has no
    port/connection concept, and exec runs a local command, not a network target.)
    A path is only accepted for http/https and becomes the hpath override
    (an explicit ,hpath= after the URI still wins). IPv6 hosts must be
    bracketed, as in any URI: https://[::1]:8443/health
    URI form examples: https://example.org  tcp://10.0.0.1:2222  ssh://build.example.org

  IP RANGES (expanded into individual targets before parsing):
    A.B.C.D-E              octet range, e.g. 192.168.1.1-20  ->  .1 .2 ... .20
    A.B.C.D/N              CIDR block, e.g. 192.168.1.0/24   ->  every host in the block
                            (network and broadcast addresses excluded for /30 and shorter)
    Any :mode:port suffix and ,key=val overrides apply to every host the range expands to.
    Not available in URI form (mode://host/...) since / already starts the URI path.
    vlat allows at most 256 total targets after expansion, from any combination of inputs.

  Per-target overrides (comma-separated key=value after the host spec):
    interval=<duration>   probe interval (e.g. 500ms, 2s) - overrides --interval
    timeout=<secs>        probe timeout in seconds (max 60s) - overrides --timeout
    resolve=<secs>        DNS re-resolve interval         - overrides --resolve-interval
    label=<text>          display label - replaces hostname/IP in the UI
    hpath=<path>          HTTP path for http/https probes - overrides --http-path
                          (e.g. /health, /status?check=1)
    exec=<cmd>            shell command for exec probes - overrides --exec-cmd
                          (command must not contain commas; use --exec-cmd for complex commands)
    ip=<4|6>              address family to resolve the hostname to - overrides -4 / -6

  Standard form examples:
    example.net:tcp:443,interval=500ms,timeout=2s
    192.168.1.1,interval=200ms
    host.internal,resolve=30
    example.net,ip=6,label=v6-path
    10.0.0.1,label=gateway
    prod.example.org:tcp:443,label=prod-lb
    api.example.org:http:8080,hpath=/health,label=api-health
    api.example.org:https,hpath=/status?check=1
    mail.example.org:smtp,label=mail
    svc.internal:exec,exec=./check.sh,label=svc-health

  Global flags are the default for any target that does not specify inline.

SAVED RUNS:
  vlat saves each run (settings + summary stats) to a file of its own in
  $XDG_STATE_HOME/vlat/sessions (usually ~/.local/state/vlat/sessions),
  every 60 seconds and at exit. The last 20 runs of the same targets are
  kept, for the 20 most recent lists of targets, the presets and all that
  have a name.

  A name is for a list of targets, in any order, and so for every run of
  them. Give it with --name or in the menu; later runs of the same targets
  belong to it without typing it. A list has one name: giving it another
  renames it. Using a name for other targets moves it to those. Names are
  kept in targets.json, next to the runs.

  Run vlat with no targets for a menu of your targets. Enter opens one: there,
  start a new run with the latest settings (Enter again), name or delete the targets, or pick an
  earlier run to see how it went, start one with its settings, print its
  summary (also as JSON) or full stats, copy its command or delete it.
  It also has presets of well-known hosts to try: public DNS, web sites, a city on each
  of six continents (ICMP), the same sites over IPv4 and IPv6 (ICMP), and a
  mix of DNS, web, mail and time servers. They start in the ekg view.
  Enter starts one you haven't run yet; once it has runs, it opens them like
  any other row. They can't be renamed or deleted in the menu. Or restart by name:

    vlat --name home 192.168.1.1 example.net   # run + name the targets
    vlat --restart home                        # restart the latest run
    vlat --restart home --theme nord           # restart, override a setting
    vlat --restart home 10.0.0.1               # its settings, other targets
    vlat --no-save example.net                 # don't save this run
    vlat --summary                             # the last run's summary
    vlat --summary home                        # summary of its latest run
    vlat --full-stats home                     # everything recorded about it
    vlat --summary-json                        # the last run's summary, as JSON
    vlat --summary home --summary-json         # its latest run's, as JSON

  Restarting uses the run's saved settings and targets; probe stats start
  fresh (history is not carried over). CLI flags override the saved
  settings; the defaults file is skipped when restarting. Only --name
  changes what a name stands for.

DEFAULTS FILE:
  vlat automatically loads default flags from a config file at startup.
  CLI flags always override file settings.

  Search order:
    $VLAT_CONFIG              if set, use this path
    $XDG_CONFIG_HOME/vlat/defaults  (usually ~/.config/vlat/defaults)

  Create the file:
    mkdir -p ~/.config/vlat
    echo '--theme nord' >> ~/.config/vlat/defaults
    echo '--interval 500ms' >> ~/.config/vlat/defaults

  The file uses the same format as the argument files below.

ARGUMENT FILES:
  Any argument may be replaced with @filename to read arguments from a file.
  Each non-blank line in the file is treated as one argument.
  Lines starting with # and text after \" #\" are ignored as comments.

  Example file (targets.txt):
    # production hosts
    web.example.org:tcp:443,label=web
    db.internal,interval=500ms,label=db
    10.0.0.1,label=gateway

  Usage: vlat @targets.txt -w 60s

PROBE TYPES:
  icmp    Raw ICMP echo - requires root or CAP_NET_RAW; exits with an error if unavailable
  udp     UDP probe - success on ICMP Port Unreachable reply; no root needed
  tcp     TCP handshake - measures connect RTT; connection refused counts as a drop
  http    HTTP GET / over plain TCP - any valid HTTP response counts as success (path: --http-path / hpath=)
  https   HTTPS GET / with TLS - certificate validated against system trust store by default (skip with --tls-no-verify; path: --http-path / hpath=)
  dns     DNS A-record query over UDP - use --dns-query to set the name (default: example.net)
  tls     TLS handshake only - measures TCP+TLS setup time (see TLS OPTIONS)
  ntp     NTP request over UDP - measures RTT to a time server (default port: 123)
  ssh     SSH banner grab - TCP connect + read SSH-2.0 banner (default port: 22)
  smtp    SMTP banner grab - TCP connect + read 220 greeting (default port: 25)
  smtps   SMTPS banner grab - TLS connect + read 220 greeting (default port: 465)
  exec    Run a shell command and measure its duration - exit 0 = success, non-zero = drop
          Use --exec-cmd for the global command, or exec=<cmd> per target (no commas in cmd).
          Env vars exposed to the command: VLAT_HOST, VLAT_IP, VLAT_PORT.
  quic    QUIC handshake - UDP-based, measures QUIC+TLS 1.3 setup time (default port: 443)

TLS OPTIONS (apply to https, tls, smtps, and quic probe types):
  --tls-no-verify       skip certificate validation (use only for internal/trusted targets)
  --tls-cert <path>     validate against a specific PEM file instead of the system trust store
  --tls-version <ver>   negotiate a specific TLS version: any (default), 1.2, 1.3 (quic is always 1.3)

LIVE KEYS (while running):
  h         toggle help
  e         explain output legend
  t         change color theme (picker)
  v         change view (picker): list  single  graph  ekg  radar  bars  cards  scatter  worm  bubble
  0,1-8     jump to view: 0=list/single 1=graph 2=ekg 3=bars 4=cards 5=scatter 6=radar 7=worm 8=bubble
  i         toggle target headers  (graph / worm / radar / ekg / bubble views)
  k         toggle column key header
  c         show / hide columns (dialog)
  w         stats window (dialog): lifetime, preset dial, or a typed window; Enter applies
  y         chart scale (dialog): auto, preset wheel, or a typed max  (not cards: always auto)
  x         graph / ekg time axis (dialog): auto, preset dial, or a typed span up to the window
  Up/Down   step chart scale to the next preset  (graph / ekg / bars views)
  Lt/Rt     step time axis to the next preset  (graph / ekg views; Left = longer)
  s         sort order and direction (dialog, multi-target)
  a         metric or axes to plot (dialog, scatter / worm / radar views)
  d         save current settings as defaults
  r         re-resolve DNS for all hostnames now
  l         start/stop CSV / JSON logging
  Space     freeze display (probes continue in background)
  q / Esc   quit and show summary
  Ctrl-C    quit

TIME FORMAT:
  -w, -t, and -i all accept a plain number (seconds) or a value with a unit suffix:
    500ms   milliseconds
    30      seconds (no suffix = seconds)
    1.5s    seconds (decimal)
    5m      minutes
    1h      hours
    1h30m   combined whole units
  --span and --resolve-interval take the same format.
  Examples: -i 500ms   -t 2s   -w 1h

AUTHOR:
  Jason D. Rivard
";

pub fn vlat_styles() -> clap::builder::styling::Styles {
    use clap::builder::styling::{AnsiColor, Effects, Style, Styles};
    // Plain bold rather than white, which is lost on a light terminal.
    Styles::styled()
        .header(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .usage(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .literal(Style::new().bold())
        .placeholder(Style::new().bold())
}

/// Parse a duration string: plain number = seconds, or suffix with ms/s/m/h,
/// or whole h/m/s units combined (what `format_window_hms` writes).
/// Returns milliseconds as u64.  Examples: `1`, `0.5`, `1s`, `500ms`, `2m`, `1h30m`
pub fn parse_duration_ms(s: &str) -> Result<u64, String> {
    parse_single_unit_ms(s).or_else(|e| {
        parse_window_input_secs(s)
            .and_then(|secs| secs.checked_mul(1000))
            .ok_or(e)
    })
}

fn parse_single_unit_ms(s: &str) -> Result<u64, String> {
    let err = || format!("invalid duration '{}' - examples: 500ms, 1s, 5m, 1h", s);
    if let Some(ms) = s.strip_suffix("ms") {
        ms.parse::<f64>()
            .map(|v| v.round() as u64)
            .map_err(|_| err())
    } else if let Some(h) = s.strip_suffix('h') {
        h.parse::<f64>()
            .map(|v| (v * 3_600_000.0).round() as u64)
            .map_err(|_| err())
    } else if let Some(m) = s.strip_suffix('m') {
        m.parse::<f64>()
            .map(|v| (v * 60_000.0).round() as u64)
            .map_err(|_| err())
    } else {
        let secs = s.strip_suffix('s').unwrap_or(s);
        secs.parse::<f64>()
            .map(|v| (v * 1000.0).round() as u64)
            .map_err(|_| err())
    }
}

/// Returns whole seconds (u64) - used for --window.
pub fn parse_interval(s: &str) -> Result<u64, String> {
    parse_duration_ms(s)
}

/// Returns milliseconds (u64), must be non-zero - used for --duration.
fn parse_duration_limit(s: &str) -> Result<u64, String> {
    match parse_duration_ms(s)? {
        0 => Err("must be greater than 0".to_string()),
        ms => Ok(ms),
    }
}

/// Returns whole seconds (u64); 0 is allowed (means lifetime mode) - used for --window.
fn parse_window_secs(s: &str) -> Result<u64, String> {
    let ms = parse_duration_ms(s)?;
    if ms == 0 {
        return Ok(0);
    }
    let secs = (ms / 1000).max(1);
    if secs < crate::constants::WINDOW_MIN_SECS {
        return Err(format!(
            "must be at least {}s, or 0 for lifetime mode",
            crate::constants::WINDOW_MIN_SECS
        ));
    }
    if secs > crate::constants::WINDOW_MAX_SECS {
        return Err(format!(
            "must be at most {}s (24h)",
            crate::constants::WINDOW_MAX_SECS
        ));
    }
    Ok(secs)
}

/// Returns whole seconds (u64), minimum 10s - used for --span and --resolve-interval.
fn parse_nonzero_window_secs(s: &str) -> Result<u64, String> {
    let secs = parse_duration_ms(s).map(|ms| (ms / 1000).max(1))?;
    if secs < crate::constants::WINDOW_MIN_SECS {
        return Err(format!(
            "must be at least {}s",
            crate::constants::WINDOW_MIN_SECS
        ));
    }
    if secs > crate::constants::WINDOW_MAX_SECS {
        return Err(format!(
            "must be at most {}s (24h)",
            crate::constants::WINDOW_MAX_SECS
        ));
    }
    Ok(secs)
}

/// A flag value that can also be "auto" (`None`). The alias keeps clap's derive
/// from giving `Option` its usual meaning, so one parser returns the whole value
/// and a typed "auto" overrides the defaults file or a saved session.
pub type OrAuto<T> = Option<T>;

/// Used for --span.
fn parse_span(s: &str) -> Result<OrAuto<u64>, String> {
    if s == "auto" {
        return Ok(None);
    }
    parse_nonzero_window_secs(s).map(Some)
}

/// Used for --max-range: same limits as the 'y' dialog.
fn parse_max_range(s: &str) -> Result<OrAuto<f64>, String> {
    use crate::ui::dialogs::{parse_scale_input, SCALE_CUSTOM_MAX, SCALE_CUSTOM_MIN};
    if s == "auto" {
        return Ok(None);
    }
    parse_scale_input(s)
        .map(Some)
        .ok_or_else(|| format!("must be auto, or {SCALE_CUSTOM_MIN}-{SCALE_CUSTOM_MAX} (ms)"))
}

/// Format seconds as a compact human-readable string (e.g. "2h3m10s", "5m", "30s").
/// Returns "lifetime" for 0.
pub fn format_window_hms(secs: u64) -> String {
    if secs == 0 {
        return "lifetime".to_string();
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{}h", h));
    }
    if m > 0 {
        out.push_str(&format!("{}m", m));
    }
    if s > 0 || out.is_empty() {
        out.push_str(&format!("{}s", s));
    }
    out
}

/// Parse a window value typed interactively: plain integer = seconds, or compound "2h3m10s".
/// Returns None for unparseable input; 0 means lifetime.
pub fn parse_window_input_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let mut rem = s;
    let mut total = 0u64;
    let mut found = false;
    for (suf, mult) in &[("h", 3600u64), ("m", 60), ("s", 1)] {
        if let Some(pos) = rem.find(suf) {
            if let Ok(n) = rem[..pos].parse::<u64>() {
                total = total.checked_add(n.checked_mul(*mult)?)?;
                rem = &rem[pos + suf.len()..];
                found = true;
            } else {
                return None;
            }
        }
    }
    if found && rem.is_empty() {
        Some(total)
    } else {
        None
    }
}

/// Returns seconds as f64 - used for --timeout.
fn parse_timeout_secs(s: &str) -> Result<f64, String> {
    let v = parse_duration_ms(s).map(|ms| ms as f64 / 1000.0)?;
    if v > crate::constants::MAX_PROBE_TIMEOUT_SECS {
        return Err(format!(
            "timeout cannot exceed {}s",
            crate::constants::MAX_PROBE_TIMEOUT_SECS
        ));
    }
    Ok(v)
}

#[derive(Clone, ValueEnum, Debug, PartialEq)]
pub enum ThemeName {
    /// Full color (default)
    Default,
    /// Arctic-inspired blue-gray palette (Nord)
    Nord,
    /// Warm earth tones (Gruvbox)
    Gruvbox,
    /// Dark purple/pink/cyan (Dracula)
    Dracula,
    /// Ethan Schoonover's Solarized dark
    Solarized,
    /// Okabe-Ito palette - safe for red/green color blindness
    Okabe,
    /// Maximum saturation for high-contrast environments
    Highcontrast,
    /// Full color on a light background, whatever the terminal's
    Light,
    /// Amber phosphor CRT monitor - warm monochrome
    Phosphor,
    /// Retro green phosphor + amber CRT - classic 80s terminal
    Retro,
    /// Monochrome - no hue, brightness only
    Greyscale,
    /// No color: the terminal's own colors, highlights in reverse video
    Nocolor,
    /// Classic NetWare CGA palette (used automatically with --worm)
    #[value(hide = true)]
    Worm,
    /// Pick a random theme at startup
    #[value(hide = true)]
    Random,
}

/// `--background`: what the terminal's own background is.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq)]
pub enum BackgroundArg {
    Auto,
    Light,
    Dark,
}

impl ThemeName {
    /// Build the corresponding `Theme` value.
    pub fn to_theme(&self) -> Theme {
        match self {
            ThemeName::Default => Theme::colorful(),
            ThemeName::Nord => Theme::nord(),
            ThemeName::Gruvbox => Theme::gruvbox(),
            ThemeName::Dracula => Theme::dracula(),
            ThemeName::Solarized => Theme::solarized(),
            ThemeName::Okabe => Theme::okabe(),
            ThemeName::Highcontrast => Theme::highcontrast(),
            ThemeName::Light => Theme::light(),
            ThemeName::Phosphor => Theme::phosphor(),
            ThemeName::Retro => Theme::retro(),
            ThemeName::Greyscale => Theme::greyscale(),
            ThemeName::Nocolor => Theme::nocolor(),
            ThemeName::Worm => Theme::worm(),
            ThemeName::Random => Theme::colorful(), // resolved before this is called
        }
    }

    /// The manually-cyclable theme (`Shift+T` / `t`) at `idx`, wrapping via
    /// modulo. Order matches `crate::ui::HELP_THEMES`. `Worm` and `Random`
    /// are deliberately excluded - both are auto-selected, never cycled to.
    pub fn at_idx(idx: usize) -> ThemeName {
        match idx % crate::ui::HELP_THEMES.len() {
            0 => ThemeName::Default,
            1 => ThemeName::Nord,
            2 => ThemeName::Gruvbox,
            3 => ThemeName::Dracula,
            4 => ThemeName::Solarized,
            5 => ThemeName::Okabe,
            6 => ThemeName::Highcontrast,
            7 => ThemeName::Light,
            8 => ThemeName::Phosphor,
            9 => ThemeName::Retro,
            10 => ThemeName::Greyscale,
            _ => ThemeName::Nocolor,
        }
    }

    /// The next theme after whichever one is named `current_name` (a live
    /// `Theme::name`, e.g. `args.theme.name`) in `Shift+T` cycle order.
    pub fn cycle_next(current_name: &str) -> ThemeName {
        let n = crate::ui::HELP_THEMES.len();
        let idx = crate::ui::HELP_THEMES
            .iter()
            .position(|&t| t == current_name)
            .unwrap_or(0);
        Self::at_idx((idx + 1) % n)
    }
}

/// A display view: what `--view` selects and what the app is showing.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// List - one line per target, no graph
    List,
    /// Single - detailed view for one target (only valid with a single target)
    Single,
    /// Fullscreen graph
    Graph,
    /// Worm screensaver
    Worm,
    /// Radar sweep
    Radar,
    /// EKG monitor
    Ekg,
    /// Vertical bar chart
    Bars,
    /// Grid of per-target panels
    Cards,
    /// Floating latency bubbles
    Bubble,
    /// RTT vs loss scatter plot
    Scatter,
    /// Pong screensaver
    ///
    /// HIDDEN (WIP): kept out of `--help` and the in-app view picker/hotkeys
    /// while it's rough around the edges. Still fully wired up and reachable
    /// via `--view pong` directly - do not delete, just re-enable in
    /// `ui/dialogs.rs` (VIEW_DISPLAY_ORDER / VIEW_PICKER_ORDER) once refined.
    #[value(hide = true)]
    Pong,
}

impl ViewMode {
    /// The view's `--view` name.
    pub const fn cli_name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Single => "single",
            Self::Graph => "graph",
            Self::Worm => "worm",
            Self::Radar => "radar",
            Self::Ekg => "ekg",
            Self::Bars => "bars",
            Self::Cards => "cards",
            Self::Bubble => "bubble",
            Self::Scatter => "scatter",
            Self::Pong => "pong",
        }
    }

    /// Short description shown in the view-change notice.
    pub const fn description(self) -> &'static str {
        match self {
            Self::List => "one line per target, no graph",
            Self::Single => "detailed view for one target",
            Self::Graph => "fullscreen area graph",
            Self::Worm => "worm screensaver",
            Self::Radar => "radar sweep",
            Self::Ekg => "EKG monitor",
            Self::Bars => "vertical bar chart",
            Self::Cards => "grid of per-target panels",
            Self::Pong => "pong",
            Self::Bubble => "floating latency bubbles",
            Self::Scatter => "scatter plot: avg RTT vs loss (a: pick axes)",
        }
    }

    /// The view `--view` starts in.  Single needs exactly one target.
    pub const fn at_startup(self, target_count: usize) -> Self {
        match self {
            Self::Single if target_count != 1 => Self::List,
            v => v,
        }
    }
}

impl std::fmt::Display for ViewMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.cli_name())
    }
}

/// Metric usable on either scatter-view axis (see `--scatter-x` / `--scatter-y`,
/// or the in-app axis picker: 'a' while the scatter view is active). Also
/// reused by the worm and radar views' single-metric pickers (`--worm-metric`,
/// `--radar-metric`), which drive worm speed/length or radar blip distance
/// instead of screen position.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq)]
pub enum ScatterAxis {
    /// Average RTT
    Avg,
    /// Average jitter
    Jitter,
    /// RTT standard deviation
    Stddev,
    /// Median (p50) RTT
    Median,
    /// 95th-percentile RTT
    P95,
    /// 99th-percentile RTT
    P99,
    /// Packet loss percentage
    Loss,
    /// Coefficient of variation (stddev / avg)
    Cv,
    /// Combined latency + loss score (MTR-style)
    Mtr,
}

impl ScatterAxis {
    pub fn to_axis_metric(self) -> crate::ui::AxisMetric {
        use crate::ui::AxisMetric;
        match self {
            ScatterAxis::Avg => AxisMetric::Avg,
            ScatterAxis::Jitter => AxisMetric::Jitter,
            ScatterAxis::Stddev => AxisMetric::StdDev,
            ScatterAxis::Median => AxisMetric::Median,
            ScatterAxis::P95 => AxisMetric::P95,
            ScatterAxis::P99 => AxisMetric::P99,
            ScatterAxis::Loss => AxisMetric::Loss,
            ScatterAxis::Cv => AxisMetric::Cv,
            ScatterAxis::Mtr => AxisMetric::Mtr,
        }
    }
}

#[derive(Clone, ValueEnum, Debug, PartialEq)]
pub enum OutputFormat {
    /// Comma-separated values (one row per probe)
    Csv,
    /// Newline-delimited JSON (one object per probe)
    Json,
}

/// Multi-target fullscreen sort order.
#[derive(Clone, Copy, ValueEnum, Debug, PartialEq, Eq)]
pub enum SortMode {
    /// No automatic sorting
    None,
    /// Sort by type, then label, hostname, or IP address
    Name,
    /// Best combined latency and loss to top; worst to bottom
    Mtr,
    /// Fastest average RTT to top; slowest to bottom
    Avg,
    /// Fewest packet drops to top
    Loss,
    /// Most consistent RTT (lowest stddev) to top
    Std,
    /// Smoothest jitter to top
    Jitter,
    /// Lowest median (p50) RTT to top
    P50,
    /// Lowest 95th-percentile RTT to top
    P95,
    /// Lowest 99th-percentile RTT to top
    P99,
    /// Lowest best-case (p01) RTT to top
    P01,
    /// Lowest 10th-percentile RTT to top
    P10,
    /// Lowest coefficient of variation (stddev/avg) to top
    Cv,
    /// Lowest relative jitter (median jitter / median RTT) to top
    Jitpct,
    /// Lowest smoothed RTT (RFC 6298 SRTT) to top
    Srtt,
    /// Most recently responded (host up) to top
    Seen,
    /// Longest without a drop to top; most recent drop to bottom
    Lost,
}

impl std::fmt::Display for SortMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl SortMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SortMode::None => "none",
            SortMode::Name => "name",
            SortMode::Mtr => "mtr",
            SortMode::Avg => "avg",
            SortMode::Loss => "loss",
            SortMode::Std => "std",
            SortMode::Jitter => "jitter",
            SortMode::P50 => "p50",
            SortMode::P95 => "p95",
            SortMode::P99 => "p99",
            SortMode::P01 => "p01",
            SortMode::P10 => "p10",
            SortMode::Cv => "cv",
            SortMode::Jitpct => "jitpct",
            SortMode::Srtt => "srtt",
            SortMode::Seen => "seen",
            SortMode::Lost => "lost",
        }
    }
}

#[derive(Clone, ValueEnum, Debug, PartialEq)]
pub enum PingMode {
    /// Raw ICMP - requires root or CAP_NET_RAW
    Icmp,
    /// UDP probe - waits for ICMP Port Unreachable reply; no root needed
    Udp,
    /// TCP connect - measures handshake RTT; no root needed
    Tcp,
    /// HTTP GET / - any valid HTTP response counts as success
    Http,
    /// HTTPS GET / - TLS required; certificate validated by default (skip with --tls-no-verify)
    Https,
    /// DNS A-record query over UDP (default query: example.net; use --dns-query to override)
    Dns,
    /// TLS handshake only - measures TCP+TLS RTT; certificates validated by default (see TLS OPTIONS)
    Tls,
    /// NTP request over UDP - measures RTT to a stratum-1/2 time server (default port: 123)
    Ntp,
    /// SSH banner grab - TCP connect + read SSH-2.0 banner (default port: 22)
    Ssh,
    /// SMTP banner grab - TCP connect + read 220 greeting (default port: 25)
    Smtp,
    /// SMTPS banner grab - TLS connect + read 220 greeting (default port: 465)
    Smtps,
    /// Run a shell command; exit 0 = success/Hit, non-zero = Drop
    Exec,
    /// QUIC handshake - measures UDP+QUIC+TLS 1.3 setup time (default port: 443)
    Quic,
}

impl PingMode {
    pub fn default_port(&self, args: &Args) -> u16 {
        match self {
            PingMode::Tcp => args.tcp_port,
            PingMode::Http => 80,
            PingMode::Https | PingMode::Tls => crate::constants::DEFAULT_TLS_PORT,
            PingMode::Dns => crate::constants::DEFAULT_DNS_PORT,
            PingMode::Ntp => crate::constants::DEFAULT_NTP_PORT,
            PingMode::Ssh => crate::constants::DEFAULT_SSH_PORT,
            PingMode::Smtp => crate::constants::DEFAULT_SMTP_PORT,
            PingMode::Smtps => crate::constants::DEFAULT_SMTPS_PORT,
            PingMode::Quic => crate::constants::DEFAULT_QUIC_PORT,
            PingMode::Exec => 0,
            _ => args.udp_port,
        }
    }
}

/// Crate version plus build identity from `git describe` (see build.rs),
/// e.g. "0.1.19 (v0.1.19-3-gdd39337-dirty)".  Shown by `--version` and the
/// in-app help screens.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_DESCRIBE"), ")");

#[derive(Parser)]
#[command(
    name = "vlat",
    version = VERSION,
    about = "Modern terminal latency monitor - run 'vlat --explain' for output legend",
    after_help = AFTER_HELP,
    styles = vlat_styles(),
    // Later flags win, so the command line can override the defaults file.
    args_override_self = true,
)]
pub struct Args {
    // ── Positional ────────────────────────────────────────────────────────────
    /// One or more hostnames or IPs to monitor (omit to pick a saved run or a preset)
    pub targets: Vec<String>,

    // ── Core behavior ─────────────────────────────────────────────────────────
    /// Probe method (default: icmp; exits with an error if ICMP is unavailable)
    #[arg(short, long, value_enum)]
    pub mode: Option<PingMode>,

    /// Time between probes (see TIME FORMAT)
    #[arg(short, long, default_value = "1s", value_parser = parse_interval)]
    pub interval: u64,

    /// Stop after this many probes per target (omit for continuous)
    #[arg(short, long)]
    pub count: Option<u64>,

    /// Stop sending probes after this long, then exit once in-flight probes finish (see TIME FORMAT)
    #[arg(short, long, value_parser = parse_duration_limit)]
    pub duration: Option<u64>,

    /// Probe timeout - max 60s; probes (including exec) are killed on expiry (see TIME FORMAT)
    #[arg(short, long, default_value = "10s", value_parser = parse_timeout_secs)]
    pub timeout: f64,

    /// Time period used to calculate stats like avg, loss, and jitter (0 = lifetime; see TIME FORMAT).
    /// The status and lately columns describe recent behaviour: the last 2m, or 25 probes
    /// if that takes longer (at most the window)
    #[arg(short, long, default_value = "1h", value_parser = parse_window_secs)]
    pub window: u64,

    /// Run with synthetic simulated targets instead of real network probes -
    /// no target hosts needed; see --demo-count to change how many (default 5)
    #[arg(long)]
    pub demo: bool,

    /// Number of synthetic targets for --demo (default 5, max 256; requires --demo)
    #[arg(long, value_name = "N")]
    pub demo_count: Option<usize>,

    // ── Display / output ──────────────────────────────────────────────────────
    /// Display layout to start with (list, single, graph, worm, radar, ekg, bars, cards, bubble, scatter)
    #[arg(
        short = 'v',
        long = "view",
        value_enum,
        default_value = "single",
        overrides_with = "view"
    )]
    pub view: ViewMode,

    /// Color theme
    #[arg(
        long = "theme",
        value_enum,
        default_value = "default",
        overrides_with = "theme_name"
    )]
    pub theme_name: ThemeName,

    /// Terminal background the colors are fitted to. auto asks the terminal, and
    /// assumes dark if it doesn't say
    #[arg(
        long = "background",
        value_enum,
        default_value = "auto",
        overrides_with = "background"
    )]
    pub background: BackgroundArg,

    /// Scatter view: metric for the X axis (also changeable in-app with 'a')
    #[arg(long = "scatter-x", value_enum, default_value = "avg")]
    pub scatter_x: ScatterAxis,

    /// Scatter view: metric for the Y axis (also changeable in-app with 'a')
    #[arg(long = "scatter-y", value_enum, default_value = "loss")]
    pub scatter_y: ScatterAxis,

    /// Worm view: metric that drives worm speed and length (also changeable in-app with 'a')
    #[arg(long = "worm-metric", value_enum, default_value = "jitter")]
    pub worm_metric: ScatterAxis,

    /// Radar view: metric that drives blip distance from center (also changeable in-app with 'a')
    #[arg(long = "radar-metric", value_enum, default_value = "avg")]
    pub radar_metric: ScatterAxis,

    /// Use ASCII-only characters instead of braille/unicode (colour is preserved)
    #[arg(short, long)]
    pub ascii: bool,

    /// Show a header row labelling each stat column (toggle with 'k')
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub keys: bool,

    /// Disable colour output (equivalent to --theme nocolor). Setting the NO_COLOR
    /// environment variable does the same, unless a theme is chosen
    #[arg(long)]
    pub no_color: bool,

    /// Always show full target labels in fullscreen in-graph labels (graph/worm),
    /// even when they overflow. By default, overlapping labels (e.g. "home-alpha" /
    /// "home-beta") are shortened to fit - shared words are stripped first, then, if
    /// still too wide, each label is cut to the shortest prefix that stays unique.
    #[arg(long, hide = true)]
    pub no_condense_labels: bool,

    /// Columns and visual elements to display. Default set: recent sparkline, range bar,
    /// events, p95 and lately (p95 in the single view only if named); other extras are off
    /// by default. Stat values: mtr std p01 p10
    /// p50 p95 p99 cv srtt seen lost recent bar gauge status lately quality jitpct loss events.
    /// Identity values (auto-shown unless overridden): mode name port addr resolve.
    /// Pseudo-values: all (all columns), none (reset to empty), default (default set).
    /// 'none' may be combined: --columns none,mtr shows only mtr; 'all' is exclusive.
    /// Can be repeated or comma-separated: --columns p99,mtr  or  --columns p99 --columns mtr
    #[arg(
        long = "columns",
        value_name = "NAME",
        value_delimiter = ',',
        default_value = "default"
    )]
    pub extra_stats: Vec<ExtraStat>,

    /// Runtime-hidden default stat columns (toggled via 'c' dialog, not a CLI flag).
    #[arg(skip)]
    pub hidden_base_stats: Vec<BaseStat>,

    /// Forced show/hide state for identity columns (mode/name/port/addr/resolve).
    /// None = automatic (today's conditional display rules). Populated from --columns
    /// at startup and toggled at runtime via the 'c' dialog; not a CLI flag itself.
    #[arg(skip)]
    pub column_vis: ColumnVis,

    /// Files read at startup (defaults file, @argument files, restored session,
    /// TLS certificate) - listed in the about dialog. Filled in by main.
    #[arg(skip)]
    pub input_files: Vec<InputFile>,

    /// Sort order in multi-target fullscreen mode (toggleable with 's')
    #[arg(long = "sort", default_value = "none", overrides_with = "sort")]
    pub sort: SortMode,

    /// Reverse the sort direction (worst to top instead of best to top; toggleable with 'r' in sort dialog)
    #[arg(long)]
    pub reverse_sort: bool,

    /// Fix the maximum range for all charts (0.5-60000 ms), or auto to scale to the data. The cards view is always auto. Change it live with 'y'.
    #[arg(long, value_name = "MS|auto", default_value = "auto", value_parser = parse_max_range)]
    pub max_range: OrAuto<f64>,

    /// Time span shown by the graph and ekg views, or auto (graph: 5m, or --window if shorter; ekg: one point per probe). The span always covers the full width. Change it live with 'x' (see TIME FORMAT).
    #[arg(long, value_name = "DURATION|auto", default_value = "auto", value_parser = parse_span)]
    pub span: OrAuto<u64>,

    /// Number of per-return history rows shown above the stats line in single view (default: 0; adjust with Up/Down).
    /// A ? row is a probe still waiting for its reply
    #[arg(long, default_value_t = crate::constants::SINGLE_HISTORY_ROWS)]
    pub history_rows: u16,

    /// How often the graph timeline adds a new sample - independent of probe rate (default: 1s)
    #[arg(long, default_value = "1s", value_parser = parse_interval)]
    pub graph_interval: u64,

    // ── Networking ────────────────────────────────────────────────────────────
    /// Force IPv4 resolution
    #[arg(short = '4', group = "ip_version")]
    pub ipv4: bool,

    /// Force IPv6 resolution
    #[arg(short = '6', group = "ip_version")]
    pub ipv6: bool,

    /// Probe each hostname target over both IPv4 and IPv6, one row per address family
    #[arg(long = "dual-stack", conflicts_with = "ip_version")]
    pub dual_stack: bool,

    /// Source IP address to bind probes to - use when the host has multiple network interfaces
    #[arg(long = "bind", value_name = "ADDR")]
    pub bind_addr: Option<String>,

    /// Re-check DNS for hostname changes every DURATION (default: 5 min; 0 = never; see TIME FORMAT)
    #[arg(long, default_value = "300s", value_parser = parse_nonzero_window_secs)]
    pub resolve_interval: u64,

    /// DNS server for hostname resolution - overrides the system resolver.
    /// Format: [scheme://]host[:port]
    /// Schemes: udp (default), tcp, tls (DoT, port 853), https (DoH, port 443), quic (DoQ, port 853)
    /// Examples: 192.168.1.1  10.0.0.1:5353  tcp://10.0.0.1  tls://10.0.0.53  https://10.0.0.53/dns-query
    #[arg(long, value_name = "SERVER")]
    pub dns_server: Option<String>,

    /// Disable automatic DNS re-resolution
    #[arg(long)]
    pub no_dns_refresh: bool,

    // ── Protocol-specific ─────────────────────────────────────────────────────
    /// Destination port for --mode tcp
    #[arg(long, default_value_t = crate::constants::DEFAULT_TCP_PORT)]
    pub tcp_port: u16,

    /// Destination port for --mode udp
    #[arg(long, default_value_t = crate::constants::DEFAULT_UDP_PORT)]
    pub udp_port: u16,

    /// HTTP path for http/https probes (default: /); per-target hpath= overrides this
    #[arg(long, default_value = "/")]
    pub http_path: String,

    /// Hostname to query when using --mode dns (UDP A-record lookup)
    #[arg(long, default_value = crate::constants::DEFAULT_DNS_QUERY)]
    pub dns_query: String,

    /// Skip TLS certificate validation (https, tls, smtps, quic probes) - use only for internal/trusted targets
    #[arg(long)]
    pub tls_no_verify: bool,

    /// Validate TLS certificate against a specific PEM file instead of the system trust store (https, tls, smtps, quic probes)
    #[arg(long)]
    pub tls_cert: Option<String>,

    /// TLS version to negotiate: any, 1.2, or 1.3 (https, tls, smtps probes; quic is always 1.3)
    #[arg(long, default_value = "any", value_parser = parse_tls_version)]
    pub tls_version: TlsVersionArg,

    /// Shell command to run for --mode exec probes (exit 0 = success; per-target: exec=<cmd>)
    #[arg(long)]
    pub exec_cmd: Option<String>,

    // ── Output / logging ──────────────────────────────────────────────────────
    /// Write probe results to a file (CSV or JSON; format inferred from extension)
    #[arg(long, short = 'o')]
    pub output: Option<String>,

    /// Output format when using --output or the 'l' key
    #[arg(long, value_enum)]
    pub output_format: Option<OutputFormat>,

    /// Append timestamped probe errors and DNS events to a file for troubleshooting
    #[arg(long, value_name = "PATH")]
    pub debug_log: Option<String>,

    /// Write a live snapshot of the run (everything --full-stats has) to this JSON file,
    /// overwritten regularly for the whole run - handy for dashboards/monitoring
    /// that just want "current state" rather than a per-probe event log.
    /// Without PATH (or with -), print it to stdout once, at exit, instead of the
    /// exit summary; if stdout isn't a terminal, nothing else is shown.
    /// With no targets, that's the last run's (or, with --summary NAME, that one's). Put targets
    /// before a bare --summary-json, or the next one is taken as PATH
    #[arg(long, value_name = "PATH", num_args = 0..=1, default_missing_value = "-")]
    pub summary_json: Option<String>,

    /// How often to rewrite --summary-json, in seconds (default 5; requires --summary-json PATH)
    #[arg(long, value_name = "SECS")]
    pub summary_json_interval: Option<u64>,

    // ── Alerts ────────────────────────────────────────────────────────────────
    /// Ring the terminal bell on each packet drop
    #[arg(long)]
    pub alert: bool,

    /// Alert (bell + label flash) when round-trip time exceeds N milliseconds
    #[arg(long)]
    pub warn_rtt: Option<f64>,

    // ── Rarely touched ────────────────────────────────────────────────────────
    /// Deprecated no-op: vlat no longer falls back to UDP or shows an ICMP
    /// warning dialog.  Still accepted so older saved sessions keep loading.
    #[arg(long, hide = true)]
    pub no_icmp_warn: bool,

    /// Allow exec probes to run as root; shows a startup warning
    #[arg(long)]
    pub allow_elevated_exec: bool,

    // ── Internal (not CLI args) ───────────────────────────────────────────────
    /// Resolved theme - populated after arg parsing, not a CLI arg.
    #[arg(skip)]
    pub theme: Theme,

    /// Timestamp of the last runtime theme change - populated at runtime, not a CLI arg.
    #[arg(skip)]
    pub theme_changed: Option<crate::time::Instant>,

    /// Internal: fullscreen graph active (derived from --view or set at runtime)
    #[arg(skip)]
    pub fullscreen: bool,

    /// Internal: worm screensaver active (derived from --view or set at runtime)
    #[arg(skip)]
    pub worm: bool,

    /// Internal: radar sweep active (derived from --view or set at runtime)
    #[arg(skip)]
    pub radar: bool,

    /// Internal: ekg monitor active (derived from --view or set at runtime)
    #[arg(skip)]
    pub ekg: bool,

    /// Internal: bars chart active (derived from --view or set at runtime)
    #[arg(skip)]
    pub bars: bool,

    /// Internal: cards grid active (derived from --view or set at runtime)
    #[arg(skip)]
    pub cards: bool,

    /// Internal: list one-line-per-target view active (derived from --view or set at runtime)
    #[arg(skip)]
    pub list: bool,

    /// Internal: single-target detailed view active (derived from --view or set at runtime;
    /// only valid with exactly one target)
    #[arg(skip)]
    pub single: bool,

    /// Internal: whether the single view shows the probe-status text on its header
    /// line, and p95 among its stats. Both start out on only if `--columns` names
    /// them (p95 being in the default set isn't enough). Kept apart from
    /// `extra_stats` so that the column dialog can flip them while the single view is
    /// active without changing the columns of the other views.
    #[arg(skip)]
    pub single_status: bool,
    #[arg(skip)]
    pub single_p95: bool,

    #[arg(skip)]
    pub pong: bool,

    #[arg(skip)]
    pub bubble: bool,

    #[arg(skip)]
    pub scatter: bool,

    // ── Saved runs ──────────────────────────────────────────────────────────────
    /// Do not save this run
    #[arg(long = "no-save")]
    pub no_save: bool,

    /// Name these targets - runs of named targets are kept, and restartable by name
    #[arg(long = "name", value_name = "NAME")]
    pub targets_name: Option<String>,

    /// Restart the latest run of the targets called NAME (see SAVED RUNS; run vlat with no targets for a menu)
    #[arg(long = "restart", value_name = "NAME")]
    pub restart: Option<String>,

    /// Print a saved run's exit summary and exit: the latest run of the targets called NAME, or of any when NAME is omitted
    #[arg(long = "summary", value_name = "NAME", num_args = 0..=1, default_missing_value = "")]
    pub summary: Option<String>,

    /// Print everything recorded about a saved run and exit: the latest run of the targets called NAME, or of any when NAME is omitted
    #[arg(long = "full-stats", value_name = "NAME", num_args = 0..=1, default_missing_value = "")]
    pub full_stats: Option<String>,

    // ── Meta ──────────────────────────────────────────────────────────────────
    /// Print a shell completion script to stdout and exit (bash, fish, zsh, elvish, powershell)
    #[cfg(feature = "native")]
    #[arg(long = "completions", value_name = "SHELL")]
    pub completions: Option<Shell>,
}

impl Args {
    /// Whether --summary-json prints to stdout, rather than writing a file.
    pub fn summary_json_to_stdout(&self) -> bool {
        self.summary_json.as_deref() == Some("-")
    }

    /// No color in what's printed: --no-color, or the nocolor theme.
    pub fn colorless(&self) -> bool {
        self.no_color || self.theme.plain
    }

    pub fn is_window(&self) -> bool {
        self.window > 0
    }

    pub fn config_log_lines(&self) -> Vec<String> {
        let mode = self
            .mode
            .as_ref()
            .map(|m| format!("{:?}", m).to_lowercase())
            .unwrap_or_else(|| "auto".to_string());
        let count = self
            .count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unlimited".to_string());
        let duration = self
            .duration
            .map(|ms| format!("{}ms", ms))
            .unwrap_or_else(|| "unlimited".to_string());
        let mut stats: Vec<String> = self
            .extra_stats
            .iter()
            .map(|s| format!("{:?}", s).to_lowercase())
            .collect();
        let vis_str = |v: Option<bool>| match v {
            Some(true) => "on",
            Some(false) => "off",
            None => "auto",
        };
        for (name, v) in [
            ("mode", self.column_vis.mode),
            ("name", self.column_vis.name),
            ("port", self.column_vis.port),
            ("addr", self.column_vis.addr),
            ("resolve", self.column_vis.resolve),
        ] {
            if v.is_some() {
                stats.push(format!("{}={}", name, vis_str(v)));
            }
        }
        let tls_ver = match self.tls_version {
            TlsVersionArg::Any => "any",
            TlsVersionArg::V12 => "1.2",
            TlsVersionArg::V13 => "1.3",
        };
        vec![
            format!("config: targets=[{}] mode={} interval={}ms timeout={:.2}s count={} duration={} window={}",
                self.targets.join(", "), mode, self.interval, self.timeout, count, duration,
                format_window_hms(self.window)),
            format!("config: view={} theme={} ascii={} keys={} no-color={} sort={} reverse-sort={} max-range={} span={} graph-interval={}ms columns=[{}]",
                self.view,
                format!("{:?}", self.theme_name).to_lowercase(),
                self.ascii, self.keys, self.no_color,
                self.sort,
                self.reverse_sort,
                crate::ui::dialogs::scale_setting_str(self.max_range),
                self.span.map(format_window_hms).unwrap_or_else(|| "auto".to_string()),
                self.graph_interval,
                stats.join(",")),
            format!("config: ipv4={} ipv6={} dual-stack={} bind={} resolve-interval={}s dns-server={} no-dns-refresh={}",
                self.ipv4, self.ipv6, self.dual_stack,
                self.bind_addr.as_deref().unwrap_or("-"),
                self.resolve_interval,
                self.dns_server.as_deref().unwrap_or("-"),
                self.no_dns_refresh),
            format!("config: tcp-port={} udp-port={} http-path={} dns-query={} tls-no-verify={} tls-cert={} tls-version={} exec-cmd={}",
                self.tcp_port, self.udp_port, self.http_path, self.dns_query,
                self.tls_no_verify,
                self.tls_cert.as_deref().unwrap_or("-"),
                tls_ver,
                self.exec_cmd.as_deref().unwrap_or("-")),
            format!("config: output={} output-format={} summary-json={} summary-json-interval={}s alert={} warn-rtt={} allow-elevated-exec={}",
                self.output.as_deref().unwrap_or("-"),
                self.output_format.as_ref().map(|f| format!("{:?}", f).to_lowercase()).unwrap_or_else(|| "auto".to_string()),
                self.summary_json.as_deref().map_or("-", |p| if p == "-" { "stdout" } else { p }),
                self.summary_json_interval.unwrap_or(crate::constants::SUMMARY_JSON_DEFAULT_SECS),
                self.alert,
                self.warn_rtt.map(|r| format!("{:.0}ms", r)).unwrap_or_else(|| "-".to_string()),
                self.allow_elevated_exec),
        ]
    }

    fn effective_span_secs(&self) -> u64 {
        self.span.unwrap_or_else(|| self.auto_span_secs())
    }

    /// The graph span used when `--span` isn't set: 5m, or the window if shorter.
    pub fn auto_span_secs(&self) -> u64 {
        if self.window > 0 {
            self.window.min(300)
        } else {
            300
        }
    }

    /// Longest span the 'x' picker offers: the stats window, or the `--span`
    /// limit when the window is lifetime (0).
    pub fn max_span_secs(&self) -> u64 {
        if self.window > 0 {
            self.window
        } else {
            crate::constants::WINDOW_MAX_SECS
        }
    }

    /// Samples graph_history must keep to back both the window and the span.
    /// A lifetime window (0) counts as 300s here.
    pub fn graph_history_cap(&self) -> usize {
        let window = if self.window == 0 { 300 } else { self.window };
        let window_entries = ((window * 1000) / self.graph_interval.max(1) + 1) as usize;
        window_entries.max(self.graph_span_cols())
    }

    /// Number of graph samples that represent the full --span duration.
    /// The graph always fills terminal width; this controls the time range shown.
    /// At least 1, even when --graph-interval is longer than the span.
    pub fn graph_span_cols(&self) -> usize {
        ((self.effective_span_secs() * 1000) / self.graph_interval.max(1)).max(1) as usize
    }

    /// Span duration in milliseconds.
    pub fn span_ms(&self) -> u64 {
        self.effective_span_secs() * 1000
    }
}

/// Base stat columns that are shown by default but can be hidden at runtime.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BaseStat {
    Avg,
    Range,
    Jitter,
    Drops,
}

/// Forced visibility for the identity columns on the target row.
/// `None` = automatic: the column follows its built-in conditional display rule
/// (mode badge with mixed modes, port when non-default, …; the resolve counter
/// is simply off). `Some(bool)` = forced on/off via --columns or the 'c' dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnVis {
    pub mode: Option<bool>,
    pub name: Option<bool>,
    pub port: Option<bool>,
    pub addr: Option<bool>,
    pub resolve: Option<bool>,
}

impl ColumnVis {
    /// Whether the DNS re-resolve counter shows: only when asked for, as the
    /// events column already marks address changes.
    pub fn show_resolve(&self) -> bool {
        self.resolve.unwrap_or(false)
    }
}

/// Column values accepted by --columns: identity columns, stat columns, and pseudo-values.
#[derive(Clone, Debug, PartialEq, Eq, Hash, ValueEnum)]
pub enum ExtraStat {
    /// Show all columns (exclusive - cannot be combined with other values)
    All,
    /// Show the default set of columns; may be combined with individual columns
    Default,
    /// Show no columns (resets the set; later values add back on top)
    None,
    /// Probe-type badge before the name (auto: shown when targets have mixed modes)
    Mode,
    /// Target name - custom label or hostname (auto: shown when one exists)
    Name,
    /// Port suffix on the mode badge, e.g. tcp:443 (auto: shown for non-default ports)
    Port,
    /// Resolved IP address column (auto: always shown)
    Addr,
    /// DNS re-resolve counter, e.g. \u{21bb}3 (off by default)
    Resolve,
    /// Mean time to reliability: avg / (1 − loss) - blends latency and loss  (Ω / w)
    Mtr,
    /// Standard deviation of RTT  (± / s)
    Std,
    /// 1st-percentile RTT  (₀ / 0)
    P01,
    /// 10th-percentile RTT  (₁ / 1)
    P10,
    /// Median RTT  (½ / p)
    P50,
    /// 95th-percentile RTT  (₅ / 5)
    P95,
    /// 99th-percentile RTT  (₉ / 9)
    P99,
    /// Coefficient of variation: stddev / avg as a percentage  (% / %)
    Cv,
    /// RFC 6298 smoothed RTT  (τ / t)
    Srtt,
    /// Time since the last successful reply, e.g. "5m"  (↑ / u)
    Seen,
    /// Time since the last drop, e.g. "3h"; "~" if none yet  (↓ / d)
    Lost,
    /// Show the per-probe sparkline on every target row (on by default)
    Recent,
    /// Show the inline range bar on every target row (on by default)
    Bar,
    /// Show a bar filled from zero to the current RTT, on the same scale for every
    /// target so their lengths compare, with a tick at the highest RTT
    Gauge,
    /// Status summary, e.g. "lossy, worsening · 20 lost (6.7%), last failure 2m ago".
    /// Same text as the single-target view's status line; excludes the up/down
    /// badge itself. Judges the last 2m, or 25 probes if longer (at most the window); the
    /// loss count and % cover the window (or the whole run with -w 0).
    Status,
    /// How well it answers when it does, lately: slow, degraded, jittery, spiky, or
    /// "good"; "lossy" instead of "good" from 5% loss, "struggling" instead of
    /// any of them from 25%; "no reply" if nothing in the window answered; "~"
    /// until there's enough to judge. Judges the last 2m, or 25 probes if longer
    /// (at most the window)
    Lately,
    /// The same verdict over the whole stats window, or the whole run with -w 0,
    /// like the number columns. Never "degraded", which needs a recent span to
    /// compare with the target's usual RTT
    Quality,
    /// Relative jitter: median probe-to-probe jitter / median RTT, as a
    /// percentage, over the window or lifetime like the other numbers. The
    /// "jittery" word in lately applies the same test to the last 2m or 25 probes  (Δ / J)
    Jitpct,
    /// Packet loss as a percentage, over the window or lifetime like the other
    /// numbers; finer precision than the status text, e.g. "0.25%"  (ℓ / L)
    Loss,
    /// What happened in the last 5s, as glyphs that fade with age: ✕ drop,
    /// ✕✕ repeated drops (within 30s), ✕✕✕ outage, ✕✕⤴ recovered from one, ⇄ new IP,
    /// ↻ DNS re-resolved;
    /// ↘ ↗ latency+loss trend changed; ? replies overdue, but not timed out yet
    /// (the up/down badge reads ??); otherwise · when steady (including an
    /// outage older than 5s), or ◷ until the first reply  (!)
    Events,
}

impl BaseStat {
    /// Every base stat, in display order.
    pub const ALL: [Self; 4] = [Self::Avg, Self::Range, Self::Jitter, Self::Drops];

    /// The name a session file stores this stat under.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Avg => "avg",
            Self::Range => "range",
            Self::Jitter => "jitter",
            Self::Drops => "drops",
        }
    }

    /// The base stat a session file names `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

impl ExtraStat {
    /// The column's `--columns` name (also what session and defaults files store).
    pub const fn cli_name(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Default => "default",
            Self::None => "none",
            Self::Mode => "mode",
            Self::Name => "name",
            Self::Port => "port",
            Self::Addr => "addr",
            Self::Resolve => "resolve",
            Self::Mtr => "mtr",
            Self::Std => "std",
            Self::P01 => "p01",
            Self::P10 => "p10",
            Self::P50 => "p50",
            Self::P95 => "p95",
            Self::P99 => "p99",
            Self::Cv => "cv",
            Self::Srtt => "srtt",
            Self::Seen => "seen",
            Self::Lost => "lost",
            Self::Recent => "recent",
            Self::Bar => "bar",
            Self::Gauge => "gauge",
            Self::Status => "status",
            Self::Lately => "lately",
            Self::Quality => "quality",
            Self::Jitpct => "jitpct",
            Self::Loss => "loss",
            Self::Events => "events",
        }
    }

    /// The stat column named `name`; None for identity columns, pseudo-values
    /// (all/default/none) and unknown names.
    pub fn stat_from_cli_name(name: &str) -> Option<Self> {
        EXTRA_STAT_ALL
            .iter()
            .find(|s| s.cli_name() == name)
            .cloned()
    }
}

/// Canonical display order of the stat columns used by 'all' and the 'c' dialog.
/// Identity columns (mode/name/port/addr/resolve) are handled via ColumnVis, not this list.
/// `Status` is appended last (rather than grouped with the other time-based stats
/// next to `Seen`/`Lost`) so its bit/index position never shifts the ones already assigned
/// to `Recent`/`Bar` in the toggle dialog and the space_hidden/no_data bitmasks.
pub const EXTRA_STAT_ALL: &[ExtraStat] = &[
    ExtraStat::Mtr,
    ExtraStat::Std,
    ExtraStat::P01,
    ExtraStat::P10,
    ExtraStat::P50,
    ExtraStat::P95,
    ExtraStat::P99,
    ExtraStat::Cv,
    ExtraStat::Srtt,
    ExtraStat::Seen,
    ExtraStat::Lost,
    ExtraStat::Recent,
    ExtraStat::Bar,
    ExtraStat::Status,
    ExtraStat::Quality,
    ExtraStat::Jitpct,
    ExtraStat::Loss,
    ExtraStat::Events,
    ExtraStat::Lately,
    ExtraStat::Gauge,
];

/// Left-to-right display order of the extra columns, independent of how they
/// were enabled (--columns order, 'c' dialog, saved session). Narrow rows drop
/// extras from the right, so earlier columns survive longer. Grouped: loss %
/// (beside the base loss count), verdict, RTT distribution, derived latency,
/// variation, timers, status text. recent/gauge/bar/events have fixed slots of their
/// own and are listed last only for completeness.
///
/// `EXTRA_STAT_ALL` is a different order: it numbers the 'c' dialog rows and the
/// space-hidden / no-data bits, so it must not be reordered to match this.
pub const EXTRA_STAT_DISPLAY_ORDER: &[ExtraStat] = &[
    ExtraStat::Loss,
    ExtraStat::Lately,
    ExtraStat::Quality,
    ExtraStat::P01,
    ExtraStat::P10,
    ExtraStat::P50,
    ExtraStat::P95,
    ExtraStat::P99,
    ExtraStat::Mtr,
    ExtraStat::Srtt,
    ExtraStat::Std,
    ExtraStat::Cv,
    ExtraStat::Jitpct,
    ExtraStat::Seen,
    ExtraStat::Lost,
    ExtraStat::Status,
    ExtraStat::Recent,
    ExtraStat::Gauge,
    ExtraStat::Bar,
    ExtraStat::Events,
];

/// Sorts extra columns into `EXTRA_STAT_DISPLAY_ORDER`.
pub fn sort_extra_stats(stats: &mut [ExtraStat]) {
    stats.sort_by_key(|s| {
        EXTRA_STAT_DISPLAY_ORDER
            .iter()
            .position(|a| a == s)
            .unwrap_or(usize::MAX)
    });
}

/// The default set: sparkline, range bar, recent events, lately and p95.
/// Other extras are opt-in. On narrow rows the extras give way right-to-left.
pub fn default_extra_stats() -> Vec<ExtraStat> {
    let mut v = vec![
        ExtraStat::Recent,
        ExtraStat::Bar,
        ExtraStat::Events,
        ExtraStat::Lately,
        ExtraStat::P95,
    ];
    sort_extra_stats(&mut v);
    v
}

impl Args {
    /// Expand and validate `--columns` (see `resolve_columns`).
    pub fn settle_columns(&mut self) -> Result<(), AllColumnsNotAlone> {
        let given = std::mem::take(&mut self.extra_stats);
        (self.extra_stats, self.column_vis) = resolve_columns(&given)?;
        let named = |stat| {
            (given.contains(&stat) || given.contains(&ExtraStat::All))
                && self.extra_stats.contains(&stat)
        };
        (self.single_status, self.single_p95) = (named(ExtraStat::Status), named(ExtraStat::P95));
        Ok(())
    }

    /// The single view's own switch for `stat`, if it has one.
    pub fn single_switch(&mut self, stat: &ExtraStat) -> Option<&mut bool> {
        match stat {
            ExtraStat::Status => Some(&mut self.single_status),
            ExtraStat::P95 => Some(&mut self.single_p95),
            _ => None,
        }
    }

    /// The extra columns as the single view has them, in display order.
    pub fn single_extra_stats(&self) -> Vec<ExtraStat> {
        let own = [
            (ExtraStat::Status, self.single_status),
            (ExtraStat::P95, self.single_p95),
        ];
        let mut stats = self.extra_stats.clone();
        stats.retain(|s| own.iter().all(|(o, _)| o != s));
        stats.extend(own.into_iter().filter(|(_, on)| *on).map(|(s, _)| s));
        sort_extra_stats(&mut stats);
        stats
    }
}

/// Validates pseudo-values (all/default/none), expands them, deduplicates, and sorts
/// into `EXTRA_STAT_DISPLAY_ORDER` (the order given on the command line is not kept).
/// Returns the stat-column list (never All/Default/None or identity variants) plus the forced
/// visibility of the identity columns. Identity columns stay automatic unless explicitly named
/// (forced on) or swept away by 'none' (forced off until named again).
/// 'none' resets the accumulated set at the point it appears; 'none,mtr' = just mtr.
/// `--columns all` was given with other values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("--columns 'all' cannot be combined with other values")]
pub struct AllColumnsNotAlone;

pub fn resolve_columns(
    raw: &[ExtraStat],
) -> Result<(Vec<ExtraStat>, ColumnVis), AllColumnsNotAlone> {
    let has_all = raw.contains(&ExtraStat::All);
    if has_all && raw.iter().any(|s| *s != ExtraStat::All) {
        return Err(AllColumnsNotAlone);
    }
    if has_all {
        let vis = ColumnVis {
            mode: Some(true),
            name: Some(true),
            port: Some(true),
            addr: Some(true),
            resolve: Some(true),
        };
        let mut all = EXTRA_STAT_ALL.to_vec();
        sort_extra_stats(&mut all);
        return Ok((all, vis));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut vis = ColumnVis::default();
    for stat in raw {
        match stat {
            ExtraStat::None => {
                seen.clear();
                out.clear();
                vis = ColumnVis {
                    mode: Some(false),
                    name: Some(false),
                    port: Some(false),
                    addr: Some(false),
                    resolve: Some(false),
                };
            }
            ExtraStat::Default => {
                for s in default_extra_stats() {
                    if seen.insert(s.clone()) {
                        out.push(s);
                    }
                }
            }
            ExtraStat::Mode => vis.mode = Some(true),
            ExtraStat::Name => vis.name = Some(true),
            ExtraStat::Port => vis.port = Some(true),
            ExtraStat::Addr => vis.addr = Some(true),
            ExtraStat::Resolve => vis.resolve = Some(true),
            ExtraStat::All => unreachable!(),
            s => {
                if seen.insert(s.clone()) {
                    out.push(s.clone());
                }
            }
        }
    }
    sort_extra_stats(&mut out);
    Ok((out, vis))
}

/// One file vlat read (or looked for) at startup, for the about dialog.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct InputFile {
    pub role: &'static str, // e.g. "defaults", "args file", "saved run", "tls cert"
    pub path: String,       // display path (home shown as ~)
    pub note: Option<&'static str>, // e.g. "not found", "skipped: run restarted"
}

#[derive(Clone, Debug, PartialEq)]
pub enum TlsVersionArg {
    Any,
    V12,
    V13,
}

fn parse_tls_version(s: &str) -> Result<TlsVersionArg, String> {
    match s {
        "any" => Ok(TlsVersionArg::Any),
        "1.2" => Ok(TlsVersionArg::V12),
        "1.3" => Ok(TlsVersionArg::V13),
        other => Err(format!(
            "unknown TLS version '{}' - valid: any, 1.2, 1.3",
            other
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_duration_limit, parse_interval};

    #[test]
    fn summary_json_without_a_path_is_stdout() {
        let parse = |argv: &[&str]| {
            let argv = ["vlat"].iter().chain(argv);
            let a = <super::Args as clap::Parser>::parse_from(argv);
            (a.summary_json_to_stdout(), a.summary_json, a.targets.len())
        };
        let stdout = (true, Some("-".to_string()), 1);
        assert_eq!(parse(&["h", "--summary-json"]), stdout);
        assert_eq!(parse(&["--summary-json", "--count=1", "h"]), stdout);
        assert_eq!(parse(&["--summary-json", "-", "h"]), stdout);
        assert_eq!(parse(&["--summary-json=-", "h"]), stdout);
        let file = (false, Some("s.json".to_string()), 1);
        assert_eq!(parse(&["--summary-json", "s.json", "h"]), file);
        assert_eq!(parse(&["h"]), (false, None, 1));
    }

    #[test]
    fn default_window_matches_its_constant() {
        use clap::Parser;
        let a = super::Args::parse_from(["vlat", "127.0.0.1"]);
        assert_eq!(a.window, crate::constants::DEFAULT_WINDOW_SECS);
    }

    #[test]
    fn command_line_overrides_the_defaults_file() {
        use clap::Parser;
        // The defaults file's flags come first, the typed ones after.
        let a = super::Args::try_parse_from([
            "vlat",
            "--span=15m",
            "--max-range=100",
            "--window=30m",
            "--keys=true",
            "--ascii",
            "127.0.0.1",
            "--span",
            "30m",
            "--max-range",
            "200",
            "-w",
            "2h",
            "--keys",
            "false",
            "--ascii",
        ])
        .unwrap();
        assert_eq!(
            (a.span, a.max_range, a.window, a.keys, a.ascii),
            (Some(1800), Some(200.0), 7200, false, true)
        );
    }

    #[test]
    fn auto_overrides_an_earlier_value_and_counts_as_typed() {
        use clap::{parser::ValueSource, CommandFactory, Parser};
        let a = super::Args::try_parse_from([
            "vlat",
            "--span=15m",
            "--max-range=100",
            "127.0.0.1",
            "--span",
            "auto",
            "--max-range",
            "auto",
        ])
        .unwrap();
        assert_eq!((a.span, a.max_range), (None, None));
        // Session restore keeps saved values unless the flag was typed.
        let m = super::Args::command().get_matches_from(["vlat", "--span", "auto", "127.0.0.1"]);
        assert_eq!(m.value_source("span"), Some(ValueSource::CommandLine));
        assert_eq!(m.value_source("max_range"), Some(ValueSource::DefaultValue));
    }

    #[test]
    fn max_range_has_the_same_limits_as_the_y_dialog() {
        for ok in ["0.5", "1", "12.5", "200ms", "60000"] {
            assert!(
                super::parse_max_range(ok).is_ok_and(|v| v.is_some()),
                "{ok}"
            );
        }
        for bad in ["0", "0.4", "-5", "60001", "nan", "inf", "", "fast"] {
            assert!(super::parse_max_range(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn saved_durations_parse_back() {
        for secs in [10, 90, 300, 3600, 5400, 3661, 86_399, 86_400] {
            let text = super::format_window_hms(secs);
            assert_eq!(super::parse_duration_ms(&text), Ok(secs * 1000), "{text}");
        }
        assert!(super::parse_duration_ms("1m1h").is_err());
        assert!(super::parse_duration_ms("9999999999999999999h1m").is_err());
    }

    #[test]
    fn span_defaults_limits_and_history_cap() {
        use clap::Parser;
        let parse =
            |extra: &[&str]| super::Args::parse_from(["vlat", "127.0.0.1"].iter().chain(extra));
        let a = parse(&[]);
        assert_eq!(
            (a.span_ms(), a.max_span_secs(), a.graph_history_cap()),
            (300_000, 3600, 3601)
        );
        let a = parse(&["-w", "2m"]);
        assert_eq!((a.span_ms(), a.max_span_secs()), (120_000, 120));
        // Lifetime window: the span may go up to the --span limit.
        let mut a = parse(&["-w", "0"]);
        assert_eq!(
            (a.span_ms(), a.max_span_secs(), a.graph_history_cap()),
            (300_000, 86_400, 301)
        );
        a.span = Some(7200);
        assert_eq!(a.graph_history_cap(), 7200);
        // A sample interval longer than the span must not give a zero-sample graph.
        assert_eq!(
            parse(&["--span", "10s", "--graph-interval", "60s"]).graph_span_cols(),
            1
        );
    }

    #[test]
    fn duration_limit_parses_time_format() {
        assert_eq!(parse_duration_limit("5m"), Ok(300_000));
        assert_eq!(parse_duration_limit("30"), Ok(30_000));
    }

    #[test]
    fn duration_limit_rejects_zero() {
        assert!(parse_duration_limit("0").is_err());
        assert!(parse_duration_limit("0s").is_err());
    }

    #[test]
    fn plain_number_as_seconds() {
        assert_eq!(parse_interval("1"), Ok(1000));
    }

    #[test]
    fn plain_decimal_as_seconds() {
        assert_eq!(parse_interval("0.5"), Ok(500));
    }

    #[test]
    fn s_suffix() {
        assert_eq!(parse_interval("2s"), Ok(2000));
    }

    #[test]
    fn s_suffix_decimal() {
        assert_eq!(parse_interval("1.5s"), Ok(1500));
    }

    #[test]
    fn ms_suffix() {
        assert_eq!(parse_interval("500ms"), Ok(500));
    }

    #[test]
    fn ms_suffix_rounds() {
        assert_eq!(parse_interval("1.5ms"), Ok(2));
    }

    #[test]
    fn m_suffix() {
        assert_eq!(parse_interval("2m"), Ok(120_000));
    }

    #[test]
    fn m_suffix_decimal() {
        assert_eq!(parse_interval("0.5m"), Ok(30_000));
    }

    #[test]
    fn zero_ms() {
        assert_eq!(parse_interval("0ms"), Ok(0));
    }

    #[test]
    fn large_value() {
        assert_eq!(parse_interval("60s"), Ok(60_000));
    }

    #[test]
    fn invalid_empty() {
        assert!(parse_interval("").is_err());
    }

    #[test]
    fn invalid_alpha() {
        assert!(parse_interval("abc").is_err());
    }

    #[test]
    fn invalid_unknown_suffix() {
        assert!(parse_interval("1x").is_err());
    }

    #[test]
    fn invalid_ms_prefix_is_not_a_number() {
        assert!(parse_interval("xms").is_err());
    }

    use super::{default_extra_stats, resolve_columns, ColumnVis, ExtraStat, EXTRA_STAT_ALL};

    #[test]
    fn the_single_view_shows_p95_and_status_only_if_named() {
        use clap::Parser;
        for (columns, p95, status) in [
            ("default", false, false),
            ("default,mtr", false, false),
            ("default,p95", true, false),
            ("default,status", false, true),
            ("all", true, true),
            ("p95,none,mtr", false, false),
        ] {
            let mut args = super::Args::parse_from(["vlat", "h", "--columns", columns]);
            args.settle_columns().unwrap();
            let stats = args.single_extra_stats();
            assert_eq!(stats.contains(&ExtraStat::P95), p95, "{columns}");
            assert_eq!(stats.contains(&ExtraStat::Status), status, "{columns}");
        }
    }

    #[test]
    fn columns_default_keeps_identity_auto() {
        let (stats, vis) = resolve_columns(&[ExtraStat::Default]).unwrap();
        assert_eq!(stats, default_extra_stats());
        assert_eq!(vis, ColumnVis::default());
    }

    #[test]
    fn columns_identity_value_forces_on() {
        let (stats, vis) =
            resolve_columns(&[ExtraStat::Default, ExtraStat::Resolve, ExtraStat::Port]).unwrap();
        assert_eq!(stats, default_extra_stats());
        assert_eq!(vis.resolve, Some(true));
        assert_eq!(vis.port, Some(true));
        assert_eq!(vis.mode, None);
        assert_eq!(vis.addr, None);
    }

    #[test]
    fn columns_none_forces_identity_off() {
        let (stats, vis) = resolve_columns(&[ExtraStat::None]).unwrap();
        assert!(stats.is_empty());
        assert_eq!(vis.mode, Some(false));
        assert_eq!(vis.name, Some(false));
        assert_eq!(vis.port, Some(false));
        assert_eq!(vis.addr, Some(false));
        assert_eq!(vis.resolve, Some(false));
    }

    #[test]
    fn columns_none_then_add_back() {
        let (stats, vis) =
            resolve_columns(&[ExtraStat::None, ExtraStat::Addr, ExtraStat::Mtr]).unwrap();
        assert_eq!(stats, vec![ExtraStat::Mtr]);
        assert_eq!(vis.addr, Some(true));
        assert_eq!(vis.name, Some(false));
    }

    #[test]
    fn columns_all_is_exclusive_and_forces_identity_on() {
        assert!(resolve_columns(&[ExtraStat::All, ExtraStat::Mtr]).is_err());
        let (stats, vis) = resolve_columns(&[ExtraStat::All]).unwrap();
        let mut all = EXTRA_STAT_ALL.to_vec();
        super::sort_extra_stats(&mut all);
        assert_eq!(stats, all);
        assert_eq!(vis.mode, Some(true));
        assert_eq!(vis.resolve, Some(true));
    }

    #[test]
    fn columns_display_order_ignores_cli_order() {
        let (a, _) =
            resolve_columns(&[ExtraStat::Mtr, ExtraStat::Default, ExtraStat::Loss]).unwrap();
        let (b, _) =
            resolve_columns(&[ExtraStat::Loss, ExtraStat::Default, ExtraStat::Mtr]).unwrap();
        assert_eq!(a, b);
        let extras: Vec<_> = a
            .into_iter()
            .filter(|s| !matches!(s, ExtraStat::Recent | ExtraStat::Bar | ExtraStat::Events))
            .collect();
        assert_eq!(
            extras,
            vec![
                ExtraStat::Loss,
                ExtraStat::Lately,
                ExtraStat::P95,
                ExtraStat::Mtr
            ]
        );
    }

    #[test]
    fn display_order_covers_every_extra_stat_once() {
        assert_eq!(super::EXTRA_STAT_DISPLAY_ORDER.len(), EXTRA_STAT_ALL.len());
        for s in EXTRA_STAT_ALL {
            assert_eq!(
                super::EXTRA_STAT_DISPLAY_ORDER
                    .iter()
                    .filter(|d| *d == s)
                    .count(),
                1,
                "{s:?}"
            );
        }
    }

    #[test]
    fn columns_identity_never_lands_in_stat_list() {
        let (stats, _) =
            resolve_columns(&[ExtraStat::Mode, ExtraStat::Name, ExtraStat::P99]).unwrap();
        assert_eq!(stats, vec![ExtraStat::P99]);
    }
}
