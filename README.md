# vlat
- modern replacement for ping that doesn't infinitely scroll your terminal 
- beautiful full screen visualizations for monitoring 
- huge feature set for latency measuring enthusiasts

<br>

![single view animated demo](screens/vlat-screen-single.gif)

![graph view animated demo](screens/vlat-screen-graph.gif)

[More Screenshots](screens/README.md)

## Features

- Inline compact view
  - Modern ping replacement
  - Keep your console history visible onscreen
  - One detailed target, or a list with a line per target
  - Good for quick status checks
- Fullscreen views
  - Graph, ekg and bars for overall situational awareness
  - Cards and scatter plots for at a glance comparisons
  - Radar, worms and bubbles for impressing your friends
- Protocols
  - icmp (traditional ping)
  - udp
  - tcp
  - tls/quic handshakes
  - http/https, with configurable paths
  - dns
  - ntp
  - ssh
  - smtp/smtps
  - exec: supply your own script to measure anything
- Targets
  - Up to 256 at once, mixing protocols freely
  - Hostnames, IPs, URLs, IP ranges (`192.168.1.1-20`) and CIDR blocks (`192.168.1.0/24`)
  - Interval, timeout, label and probe settings per target
  - Read targets and options from a file
  - Presets to try: public DNS, big web sites, a city on each of six continents, and more
- Network
  - IPv4 and IPv6, or both side by side (`--dual-stack`)
  - Periodic DNS re-resolution, which follows and counts address changes
  - Use a specific DNS server, over UDP, TCP, TLS, HTTPS or QUIC
  - Choose the source address
- Statistics
  - Loss, jitter, percentiles, standard deviation, smoothed RTT and more, as columns you choose and sort by
  - Plain-word verdicts: good, slow, degraded, jittery, spiky, lossy, struggling
  - Outage, recovery and duplicate reply detection
  - Over a rolling window (1 hour by default) or the whole run
  - Terminal bell on lost or slow probes
- Remembers previous runs
  - Pick one from a menu to restart it, or name a list of targets and restart it by name
  - Print a past run's summary, as text or JSON
  - Full stats report: losses and outages, latency and jitter percentiles, RTT distribution, bytes sent and received
- Data export
  - Real-time CSV or JSON (NDJSON) logging of every probe
  - JSON run summary: printed at exit for scripts (pipe it to `jq`), or a file kept up to date during the run
  - Debug logging for troubleshooting
- Interface
  - Interactive menus and dialogs for views, columns, sorting, scales and themes, with your choices saved as defaults
  - 12 color themes that adapt to light and dark terminals, including a color blind safe one
  - Freeze the display while probes carry on
  - ASCII-only mode for low-capability terminals
  - Demo mode with simulated targets (`--demo`)
- Runs on Linux, macOS, Windows and FreeBSD

## Installing

### Download

Get the archive for your system from the
[releases page](https://github.com/jrivard/vlat/releases), unpack it and put `vlat`
somewhere on your `PATH`.

| System | Archive |
|--------|---------|
| Linux x86-64 | `x86_64-unknown-linux-gnu` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` |
| macOS, Apple silicon | `aarch64-apple-darwin` |
| macOS, Intel | `x86_64-apple-darwin` |
| Windows x86-64 | `x86_64-pc-windows-msvc` |
| FreeBSD x86-64 | `x86_64-unknown-freebsd` |

On Linux, use the `-musl` archive instead on Alpine, or if the `-gnu` one complains
about the glibc version.

### With Cargo

Requires Rust 1.89+.

```sh
cargo install vlat
```

### From source

```sh
git clone https://github.com/jrivard/vlat.git
cd vlat
cargo build --release    # the binary is target/release/vlat
```

### ICMP permissions

ICMP, the default probe, usually needs extra privileges. Without them vlat exits with an
error.

```sh
# Linux: allow just this binary (recommended; repeat after each update)
sudo setcap cap_net_raw+ep "$(command -v vlat)"

# Or run it as root (on Windows, as Administrator)
sudo vlat example.org

# Or use a probe that needs no privileges
vlat tcp://example.org:443
vlat example.org --mode udp
```

### Shell completions

`vlat --completions <shell>` prints a completion script for bash, fish, zsh, elvish or
PowerShell. For example:

```sh
vlat --completions bash > ~/.local/share/bash-completion/completions/vlat
vlat --completions fish > ~/.config/fish/completions/vlat.fish
```

## Usage

```
vlat
```
Run vlat with no arguments for a welcome menu with preset targets and to view run history (see [Saved runs](#saved-runs)).

```
vlat [OPTIONS] [TARGETS]...
```

Specify one or more targets to probe.  Use hostname/network address or URL style syntax.

### Basic examples

```sh
# Ping a single host (ICMP; needs cap_net_raw or root)
vlat example.org

# Ping multiple hosts
vlat 8.8.8.8 1.1.1.1 9.9.9.9

# HTTP/HTTPS RTT
vlat https://example.org/health

# TCP connection
vlat tcp://example.org:443

# DNS query time
vlat dns://8.8.8.8 --dns-query google.com

# QUIC handshake
vlat quic://example.org

# Several protocols at once
vlat https://example.org ssh://build.example.org smtp://mail.example.org:587 ntp://time.example.org

# The same kind of target without a URL: host:mode:port, or --mode for all of them
vlat example.org:tcp:443 example.net:https
vlat example.org example.net --mode tcp --tcp-port 443

# Custom command (measures execution time)
vlat localhost --mode exec --exec-cmd "curl -sf https://api.example.org/health"
```

### Argument Files

You can read targets and options from a file using the `@` prefix. Lines starting with `#` are ignored.

```sh
# targets.txt
# production hosts
https://web.example.org/health,label=web
tcp://db.internal:5432,interval=500ms,label=db
10.0.0.1,label=gateway

vlat @targets.txt -w 60s
```

### Per-target overrides

Each target can specify its own mode, port, and settings inline, as a URL or as
`host:mode:port`. Settings follow after commas:

```sh
# URL form: mode://host[:port][/path][,key=val,...]
vlat https://example.org:8443/health,timeout=2
vlat tcp://10.0.0.1:2222,label=bastion ssh://build.example.org,interval=5s
vlat "https://[::1]:8443/health"                  # IPv6 hosts need brackets

# Short form: host[:mode[:port]][,key=val,...]
vlat 8.8.8.8,interval=200ms,label=google 1.1.1.1,interval=2s,label=cloudflare
vlat example.org:https:8443,hpath=/health,timeout=2
```

Supported keys: `interval`, `timeout` (seconds, no unit), `resolve` (DNS interval; whole seconds, no unit), `label`, `hpath` (HTTP path), `exec` (command), `ip` (`4` or `6`, address family).

The URL form works for every mode except `icmp` and `exec`, which need the short form. Only
`http` and `https` URLs can have a path. Quote targets with characters that are special to
your shell, such as `?`, `&`, `[` or spaces.

### IPv4 and IPv6

`-4` / `-6` choose the address family for every target. To choose it per target, add `ip=4` or `ip=6`;
this works in both forms:

```sh
vlat https://www.google.com,ip=4 https://www.google.com,ip=6
```

`--dual-stack` does the same for every hostname target, giving one IPv4 row and one IPv6 row each
(IP literals and exec targets are left as they are):

```sh
vlat --dual-stack https://www.google.com example.net
```

Hostnames stay hostnames, so TLS certificate checks and periodic DNS re-resolution keep working.

## Exit summary

When vlat quits it prints a summary of the whole run, whatever the `-w` window.
With one target, in any view, the summary is three lines shaped like the single view:

```
vlat: example.org  93.184.216.34  ran 2h 14m 05s
      avg 12.4  range 10-88  jitter 1.58  loss 9·8,040 (0.11%)  quality good  p95 15.0
      sent 8,040  received 8,031  address changes 2
```

The second line follows the columns you have on: base stats hidden with `x` stay
hidden. Number columns that are on (`p95` by default) are added, and so is the
`quality` word if `lately` (on by default) or `quality` is on. Widgets (`recent`, `bar`, `gauge`, `events`), `status` and the `seen`/`lost` ages are
left out. `quality` here is judged over the whole run (`slow`, `jittery`, `spiky`,
`lossy`, `struggling` or `good`; `degraded` needs a recent baseline, so it never appears). `dup` and address
changes appear only when non-zero.

With several targets, the summary is a table
with one line per target and the same columns: `avg`, `range`, `jitter`, `loss`,
`dup` and `changes` when any target had some, the number columns that are on, then
`sent` and `received`, with a totals row. Times are in milliseconds. When the table
is wider than the terminal, columns are left out rather than wrapped: extras first
(right to left), then `dup`/`changes`, `received`, `sent`, `jitter` and `range`;
`avg` and `loss` always stay. After that, names are shortened and the address is
dropped. A note below the table lists anything left out, along with the command that
shows everything (`vlat --summary`, or `vlat --summary NAME` for named targets;
runs that weren't saved, like `--no-save`, suggest widening the terminal instead).

For scripts, `--summary-json` prints the summary as JSON instead. When stdout isn't a
terminal nothing else is shown, so it can be piped; the run lasts until `--count`,
`--duration` or Ctrl-C. Errors go to stderr.

```sh
vlat https://example.net --count 10 --summary-json | jq .totals.probes.loss_pct
vlat --summary-json=- --count 10 https://example.net    # the same, said explicitly
vlat https://example.net --summary-json status.json     # a file, rewritten during the run
```

Put targets before a bare `--summary-json`: the next word after it is taken as the file.

It has everything [`--full-stats`](#saved-runs) does, over the whole run:

```
name, started_at, ended_at, updated_at, duration_secs, vlat_version
totals      targets, probes, loss_events, outages, bytes
targets[]   label, mode, address, port, command, address_changes, status, quality
  probes            sent, received, lost, loss_pct, duplicates, duplicate_pct
  losses            events, outages, longest_streak, current_streak, last_loss_at, last_outage_at
  bytes             sent, received
  latency_ms        min, avg, max, p01, p10, p50, p90, p95, p99, stddev, cv_pct, mtr, srtt
  jitter_ms         avg, p50, p95, p99, max, relative_pct
  rtt_distribution  [{from_ms, to_ms, count}]
```

Every field is always present, and null when there's nothing to say (no replies, or a run
saved by an older version). `ended_at` is null in a file while the run is going;
`updated_at` is when its stats are from. `status` is how the target was at that moment:
`up`, `losing` (its last probes were lost) or `down` (3 or more in a row). Times are UTC.

## Saved runs

vlat saves each run (settings + summary stats) to a file of its own in
`$XDG_STATE_HOME/vlat/sessions` (usually `~/.local/state/vlat/sessions`), every 60 seconds
and at exit. The last 20 runs of the same targets are kept, for the 20 most recent lists of
targets, the presets and all that have a name.

A name is for a list of targets, in any order, and so for every run of them. Give it with
`--name` or in the menu; later runs of the same targets belong to it without typing it. A
list has one name: giving it another renames it. Using a name for other targets moves it to
those. Names are kept in `targets.json`, next to the runs.

Run `vlat` with no targets for a menu of your targets. Enter opens one: press it again to
start a new run with the latest settings, or pick an earlier run to see how it went, start one with its settings, print its summary (also as JSON)
or full stats, copy its command or delete it. **Name targets** (or **Rename targets**) and
**Delete targets** are for the targets and all their runs. The dot beside a run is for its
worst target: green for good, yellow for trouble, red for heavy loss or no replies, gray for
too little data. Esc goes back. Other keys are shown beside the rows that have one: **Clear
history** (`x`), for example, deletes the runs of all unnamed targets, after asking.

It also has presets to try, which start in the ekg view: public DNS (IPv4, IPv6
and DNS over TLS), web sites, a city on each of six continents, the same sites over IPv4
and IPv6, and a mix of DNS, web, mail and time servers. The continents and IPv4/IPv6
ones use ICMP, which needs root or `cap_net_raw`. Enter starts a preset you haven't run yet;
once it has runs, it opens them, like any other row. A preset can't be renamed in the menu, and **Delete runs** or **Clear history**
deletes its runs, not the preset. You can also restart by name, or print a run's
[exit summary](#exit-summary) without running anything:

```sh
vlat --name home 192.168.1.1 https://example.net   # run + name the targets
vlat --restart home                        # restart the latest run
vlat --restart home --theme nord           # restart, override a setting
vlat --restart home 10.0.0.1               # its settings, other targets
vlat --no-save example.net                 # don't save this run
vlat --summary                             # print the last run's summary
vlat --summary home                        # print the summary of its latest run
vlat --full-stats home                     # print everything recorded about it
vlat --summary-json                        # print the last run's summary as JSON
vlat --summary home --summary-json         # the same for its latest run
```

`--summary` prints the summary the run printed when it quit, then exits. It never
leaves columns out to fit the terminal, so it's where to look when the exit summary
had to. When the table is wider than the terminal it says so and suggests piping it
through `less -S`. Piped or redirected, the output has no colors, so it can go
straight into a file or another command.

`--full-stats` (**Print full stats and exit** in the menu) prints every stat recorded
for a saved run, whatever columns are on: for each target, its probes, losses and
outages, all the latency and jitter numbers, and how the RTTs were distributed. An
outage is 3 or more probes lost in a row. Dates are in UTC. Bytes are what the probes
sent and received through their sockets, TLS handshakes included, but not IP, TCP or UDP
headers: a `tcp` probe only connects, so it counts 0, and an ICMP echo counts 8. Failed
`quic` handshakes aren't counted, nor is what `exec` commands send. Runs saved by older
versions show "not recorded" for what those versions didn't save.

## Defaults file

vlat automatically loads default flags from a config file at startup (CLI flags
always override it). Search order: `$VLAT_CONFIG` if set, otherwise
`$XDG_CONFIG_HOME/vlat/defaults` (usually `~/.config/vlat/defaults`).

```sh
mkdir -p ~/.config/vlat
echo '--theme nord' >> ~/.config/vlat/defaults
echo '--interval 500ms' >> ~/.config/vlat/defaults
```

The file uses the same one-argument-per-line format as `@argfile` (see [Argument Files](#argument-files)).

## Interactive Keys

While `vlat` is running, you can use the following keys:

| Key | Action                                                 |
|-----|--------------------------------------------------------|
| `h` | Toggle help dialog                                     |
| `e` | Show output legend                                     |
| `v` | Change view (picker): list/single → graph → ekg → bars → cards → scatter → radar → worm → bubble |
| `0`-`8` | Jump to view directly: 0=list/single 1=graph 2=ekg 3=bars 4=cards 5=scatter 6=radar 7=worm 8=bubble |
| `c` | Show / hide columns (dialog)                           |
| `k` | Toggle column key header (all views but single)        |
| `s` | Sort order and direction (dialog, with several targets) |
| `a` | Metric or axes to plot (dialog): scatter, worm and radar views |
| `t` | Change color theme (picker)                            |
| `i` | Toggle target headers (graph / worm / radar / ekg / bubble / pong views); while hidden, their column keys and in-graph target letters are hidden too |
| `w` | Stats window (dialog): lifetime, a preset off the dial, or a typed window up to 24h - same as `-w`. Applies on Enter, because a shorter window drops older results for good |
| `y` | Chart scale (dialog): auto, a preset off the wheel, or a typed max - same as `--max-range`. Not in the cards view, which is always auto |
| `x` | Time axis (graph and ekg views, dialog): auto, a preset off the wheel, or a typed span up to the stats window (24h if the window is lifetime) - same as `--span` |
| `↑` `↓` | Graph, ekg and bars views: step the chart scale to the next preset (use `y` to go back to auto). In the single view with one target, change the history rows |
| `←` `→` | Graph and ekg views: step the time axis to the next preset, `←` for longer (use `x` to go back to auto) |
| `r` | Re-resolve DNS for all hostnames now                   |
| `d` | Save current settings as defaults (view, theme, sort, keys, window, scale, span, columns) |
| `l` | Start/stop CSV or JSON logging                         |
| `Space` | Freeze display (probes continue in background)         |
| `q` / `Esc` | Quit and show summary (closes an open dialog first)    |
| `Ctrl-C` | Quit                                                   |

## Probe modes

| Mode | Description | Measures |
|------|-------------|----------|
| `icmp` | ICMP echo request | Network RTT |
| `udp` | UDP datagram | Network RTT via ICMP port unreachable |
| `tcp` | TCP connect | Handshake RTT |
| `http` | HTTP GET | TCP + server response |
| `https` | HTTPS GET | TCP + TLS + server response |
| `tls` | TLS handshake | TCP + TLS setup time |
| `dns` | DNS A-query | DNS query RTT |
| `quic` | QUIC handshake | UDP + QUIC + TLS 1.3 setup |
| `ntp` | NTP request | RTT to time server |
| `ssh` | SSH banner grab | TCP + SSH banner read |
| `smtp` | SMTP greeting | TCP + SMTP banner read |
| `smtps` | SMTPS greeting | TLS + SMTP banner read |
| `exec` | Shell command | Execution duration (exit 0 = Success) |

## Display Options

- `--theme <name>`: Start with a specific theme (`default`, `nord`, `gruvbox`, `dracula`, `solarized`, `okabe`, `highcontrast`, `light`, `phosphor`, `retro`, `greyscale`, `nocolor`). `nocolor` uses the terminal's own colors, with highlights in reverse video. Every theme adapts to the terminal's background (see `--background`); `light` gives a light look even on a dark terminal, and `okabe` is safe for red/green color blindness. With the `NO_COLOR` environment variable set, vlat starts in `nocolor` unless a theme is given here, in the defaults file or by a restarted run. Terminals that don't show signs of 24-bit color get the nearest 256-color palette colors; if yours does have it (e.g. over ssh), set `COLORTERM=truecolor`.
- `--background <auto|light|dark>`: The terminal background that colors are fitted to. Default: `auto`, which asks the terminal for its background color at startup and fits every theme to it, whatever the color. If the terminal doesn't say, vlat goes by `COLORFGBG`, then assumes dark. On Windows only `COLORFGBG` is checked, so set this by hand on a light terminal (or put it in the defaults file).
- `--ascii`: Use ASCII-only characters (no braille/Unicode).
- `--view <mode>`: Start in a specific view (`list`, `single`, `graph`, `worm`, `radar`, `ekg`, `bars`, `cards`, `bubble`, `scatter`, `pong`). Default: `single` (falls back to `list` with more than one target).
- `--max-range <ms|auto>`: Fix Y-axis maximum, 0.5-60000 ms. Default: `auto`, which scales to the data (0.5ms at the smallest); use it to override a saved value for one run. The cards view ignores this and is always auto. Change it while running with `y`, and save it as a default with `d`.
- `--span <duration|auto>`: Time range shown by the graph and ekg views (e.g., `10m`). Default: `auto`, which is 5 minutes in the graph (or the `-w` window if shorter) and one point per probe in ekg. A fixed span applies to both views; in ekg, probes that share a point show the highest latency, and drops are still marked. Change it while running with `x`, and save it as a default with `d`. Shortening the window with `w` also shortens a longer span to match.
- `-w, --window <duration>`: Time span the stats (avg, loss, jitter, percentiles, `jitpct`, sort order) cover. Default `1h`; `0` = the whole run. The `status` and `lately` text columns judge the last 2 minutes, or the last 25 probe intervals if that is longer (intervals over 4.8s), but never more than the window; the loss count and % in `status` cover the window. `lately` reads `lossy` instead of `good` from 5% loss, and `struggling` whatever the replies look like from 25%. `quality` gives the same verdict over the whole window, but never `degraded`. The [exit summary](#exit-summary) always covers the whole run, its `quality` word included.
- `--columns <name,...>`: Columns to display. Stat columns (`mtr`, `std`, `p01`, `p10`, `p50`, `p95`, `p99`, `cv`, `srtt`, `seen`, `lost`, `status`, `lately`, `quality`, `jitpct`, `loss`, `events`, `recent`, `bar`, `gauge`) are off by default except `recent` (sparkline), `bar` (range bar), `events`, `p95` and `lately` (the single view shows `p95` and `status` only if you name them, and never `bar`, `gauge` or `events`). `gauge` is a bar filled from zero to the current RTT on a scale shared by all targets, for comparing them at a glance, with a tick at the highest RTT in the window. On narrow terminals the extras give way whole, right-to-left, before the sparkline does. Identity columns (`mode`, `name`, `port`, `addr`, `resolve`) follow automatic display rules, except `resolve`, which is off by default; naming one forces it on, and `none` hides everything (values after `none` add back, e.g. `--columns none,addr,p99`). `all` shows every column; `default` is the default set and composes (e.g. `--columns default,mtr`). All columns can also be toggled at runtime with the `c` key.

Use `--help` for full option list.
Use `--explain` to explain all statistics and views.

## License

GPL-3.0-only. See [LICENSE](LICENSE) for details.
