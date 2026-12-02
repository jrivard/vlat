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

//! Startup: check the arguments and the system, then set up the targets and
//! start probing them.  This all happens before the terminal enters raw mode,
//! so errors can simply be printed.

use std::collections::HashSet;
use std::error::Error;
use std::net::{IpAddr, Ipv4Addr};
use std::process;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::terminal;
use surge_ping::Client;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time;

use super::exec_check::{check_exec_privileges, is_elevated};
use super::probes::{group_by_host, DnsRefresher, FirstProbe, ProbeManager, ProbeShared};
use super::targets::TargetConfig;
use super::{mode_label_str, term_size};
use crate::cli::{Args, OutputFormat, PingMode, TlsVersionArg, ViewMode};
use crate::output::{detect_format, open_csv, open_json, OutputFile};
use crate::probe::{setup_icmp, IcmpDupTracker, TlsConfig, TlsVerify, TlsVersion};
use crate::resolver::{
    build_dns_resolver, expand_dual_stack, expand_target_specs, ip_prefs, parse_and_resolve,
    parse_target_spec, resolve_ip, DnsResolver,
};
use crate::state::TargetState;
use crate::types::{InitResolveResult, ProbeResult, ProbeStarted, ResolveResult, ResolvedTarget};
use crate::ui::{compute_col_widths, min_size};

/// Address of a target that doesn't have one (yet).
const PLACEHOLDER_IP: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

/// Everything the main loop needs from startup.
pub struct Startup {
    pub target_count: usize,
    pub slots: Slots,
    pub probes: ProbeManager,
    /// The probes to start once nothing else can stop vlat starting up, so
    /// that none runs (e.g. an exec command) when it then exits with an
    /// error.  Hostnames that are looked up in the background start when
    /// their lookup finishes instead.
    pub first_probes: Vec<FirstProbe>,
    pub dns: DnsRefresher,
    pub output_file: Option<OutputFile>,
    pub warn_elevated_exec: bool,
}

/// What the background tasks report back on.
pub struct ProbeEvents {
    pub results: mpsc::UnboundedReceiver<ProbeResult>,
    pub started: mpsc::UnboundedReceiver<ProbeStarted>,
    pub init_resolved: mpsc::UnboundedReceiver<InitResolveResult>,
    /// How many initial lookups are still to report on `init_resolved`.
    pub init_resolves: usize,
    pub resolved: mpsc::UnboundedReceiver<ResolveResult>,
}

/// Per-slot probe config and display state, index-aligned.
#[derive(Default)]
pub struct Slots {
    pub targets: Vec<TargetConfig>,
    pub mode_labels: Vec<String>,
    pub states: Vec<TargetState>,
}

impl Slots {
    fn push(&mut self, slot: Slot) {
        self.targets.push(slot.target);
        self.mode_labels.push(slot.mode_label);
        self.states.push(slot.state);
    }
}

/// One target, ready to add to `Slots`.
struct Slot {
    target: TargetConfig,
    mode_label: String,
    state: TargetState,
}

/// Run the startup checks, then set up the targets and choose which probes
/// to start.  Starts none.  Exits the process when a check fails with its
/// own error message.
///
/// The order is deliberate.  In particular, the exec privilege check comes
/// before anything can start a probe (see `exec_check`).
pub async fn prepare(args: &mut Args) -> Result<(Startup, ProbeEvents), Box<dyn Error>> {
    expand_targets(args)?;
    let bind_ip = parse_bind_addr(args)?;
    let resolver = custom_resolver(args).await?;

    // --demo runs synthetic targets (see crate::demo) instead of real ones -
    // no demo task ever uses a raw socket, so skip the ICMP capability probe.
    let demo_count: Option<usize> = args.demo.then(|| args.demo_count.unwrap_or(5));
    let target_count = demo_count.unwrap_or(args.targets.len());

    let icmp_targets = if demo_count.is_some() {
        Vec::new()
    } else {
        icmp_targets(args)
    };
    let (icmp4, icmp6) = open_icmp(bind_ip, &icmp_targets);
    reject_duplicate_targets(args);
    // ICMP duplicate detector - raw socket listeners, only when ICMP is in use.
    let dup_tracker = (!icmp_targets.is_empty()).then(|| {
        let tracker = Arc::new(IcmpDupTracker::new());
        tracker.spawn_listeners();
        tracker
    });
    let tls_config = tls_config(args);
    check_cert_store(args, &tls_config);

    let clearance = check_exec_privileges(args, is_elevated()).unwrap_or_else(|msg| {
        eprintln!("{msg}");
        process::exit(1);
    });
    let (probes, results, started) = ProbeManager::new(
        &clearance,
        ProbeShared {
            icmp4: icmp4.map(Arc::new),
            icmp6: icmp6.map(Arc::new),
            bind_ip,
            dns_query: Arc::new(args.dns_query.clone()),
            tls_config: Arc::new(tls_config),
            dup_tracker,
            max_probes: args.count,
            stop_at: args
                .duration
                .map(|ms| time::Instant::now() + Duration::from_millis(ms)),
            stagger_ms: stagger_ms(args.interval, target_count),
        },
    );

    let (init_resolved_tx, init_resolved) = mpsc::unbounded_channel();
    let mut init_resolves = 0;
    let (slots, first_probes) = if let Some(n) = demo_count {
        setup_demo(n, args)
    } else if target_count <= 1 {
        setup_single(args, resolver.as_ref()).await?
    } else {
        let (slots, first_probes) = setup_multi(args)?;
        init_resolves = start_initial_resolves(&slots.targets, resolver.as_ref(), init_resolved_tx);
        (slots, first_probes)
    };

    let output_file = args
        .output
        .as_deref()
        .and_then(|path| open_output(path, args));
    let (mut dns, resolved) = DnsRefresher::new(slots.states.len(), resolver, Instant::now());
    // Only the initial lookups started above leave a slot resolving.
    for (slot, state) in slots.states.iter().enumerate() {
        dns.set_first_lookup_pending(slot, state.resolving);
    }
    let startup = Startup {
        target_count,
        slots,
        probes,
        first_probes,
        dns,
        output_file,
        warn_elevated_exec: clearance.needs_warning(),
    };
    let events = ProbeEvents {
        results,
        started,
        init_resolved,
        init_resolves,
        resolved,
    };
    Ok((startup, events))
}

// ── Checks and shared resources ──────────────────────────────────────────────

/// Expand any IP range (`192.168.1.1-20`) or CIDR (`192.168.1.0/24`) target
/// specs into their individual hosts, before anything else looks at them.
fn expand_targets(args: &mut Args) -> Result<(), String> {
    args.targets = expand_target_specs(&args.targets).map_err(|e| format!("error: {}", e))?;
    if args.dual_stack {
        args.targets =
            expand_dual_stack(&args.targets, args).map_err(|e| format!("error: {}", e))?;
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
    Ok(())
}

fn parse_bind_addr(args: &Args) -> Result<Option<IpAddr>, String> {
    args.bind_addr
        .as_ref()
        .map(|s| {
            s.parse()
                .map_err(|_| format!("invalid bind address: '{}'", s))
        })
        .transpose()
}

/// The `--dns-server` resolver, if given; fails fast on a bad spec.
async fn custom_resolver(args: &Args) -> Result<Option<DnsResolver>, String> {
    let Some(server) = &args.dns_server else {
        return Ok(None);
    };
    build_dns_resolver(server)
        .await
        .map(Some)
        .map_err(|e| format!("--dns-server '{}': {}", server, e))
}

/// `(spec, host)` of each target that probes with ICMP (the default mode).
fn icmp_targets(args: &Args) -> Vec<(String, String)> {
    args.targets
        .iter()
        .filter_map(|spec| {
            parse_target_spec(spec, args)
                .ok()
                .filter(|p| p.mode == PingMode::Icmp)
                .map(|p| (spec.clone(), p.host.to_string()))
        })
        .collect()
}

/// Open raw ICMP sockets (v4, v6), only if a target needs them.  There is no
/// UDP fallback: if ICMP is needed but unavailable, exit with an error
/// explaining how to fix it.
fn open_icmp(
    bind_ip: Option<IpAddr>,
    icmp_targets: &[(String, String)],
) -> (Option<Client>, Option<Client>) {
    if icmp_targets.is_empty() {
        return (None, None);
    }
    setup_icmp(bind_ip).unwrap_or_else(|e| {
        print_icmp_unavailable_error(&e, icmp_targets);
        process::exit(1);
    })
}

/// Reject exact duplicate target specs.
fn reject_duplicate_targets(args: &Args) {
    let mut seen = HashSet::new();
    for spec in &args.targets {
        if !seen.insert(spec.trim().to_lowercase()) {
            eprintln!("error: duplicate target '{}' - use per-target overrides to probe the same host differently", spec);
            eprintln!("  e.g.  {}:tcp:80 {}:tcp:443", spec, spec);
            process::exit(1);
        }
    }
}

fn tls_config(args: &Args) -> TlsConfig {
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
}

/// If any target uses a TLS probe mode with system cert validation, make sure
/// the system cert store can be loaded.
fn check_cert_store(args: &Args, tls_config: &TlsConfig) {
    if matches!(tls_config.verify, TlsVerify::System) {
        let has_tls_target = args.targets.iter().any(|spec| {
            parse_target_spec(spec, args)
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
}

/// Spread the targets' first probes out over the interval, up to 100 ms apart.
fn stagger_ms(interval: u64, target_count: usize) -> u64 {
    if target_count > 1 {
        (interval / target_count as u64).min(100)
    } else {
        0
    }
}

/// Open the `--output` file.  Failing to is only a warning.
fn open_output(path: &str, args: &Args) -> Option<OutputFile> {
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
}

/// Exit with an error if the terminal is too small for the starting view.
pub fn check_terminal_size(args: &Args, states: &[TargetState], mode_labels: &[String]) {
    let start_view = start_view(args, states.len());
    if let Ok((term_w, term_h)) = terminal::size() {
        let init_cw = compute_col_widths(
            states,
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
            mode_labels,
            args.column_vis.mode,
        );
        if term_w < min_w || term_h < min_h {
            eprintln!(
                "vlat: terminal too small for {} view\n  Current: {}w × {}h\n  Needed:  {}w × {}h",
                start_view, term_w, term_h, min_w, min_h
            );
            process::exit(1);
        }
    }
}

/// The `min_size` name of the view vlat starts in.
fn start_view(args: &Args, n_targets: usize) -> &'static str {
    if args.worm || args.view == ViewMode::Worm {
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
    } else if args.bubble || args.view == ViewMode::Bubble {
        "bubble"
    } else if args.scatter || args.view == ViewMode::Scatter {
        "scatter"
    } else if args.view == ViewMode::Single && n_targets == 1 {
        "single"
    } else {
        "list"
    }
}

// ── Target setup ─────────────────────────────────────────────────────────────

/// Set up `n` synthetic targets (see crate::demo): no DNS, no sockets, no real
/// IP or hostname.
fn setup_demo(n: usize, args: &Args) -> (Slots, Vec<FirstProbe>) {
    let mut slots = Slots::default();
    let mut first_probes = Vec::new();
    for (i, demo) in crate::demo::demo_targets(n).into_iter().enumerate() {
        let mut state = TargetState::new(demo.label.clone());
        state.host = demo.addr.clone();
        state.current_ip = demo.addr.parse().ok();
        slots.push(Slot {
            target: TargetConfig {
                mode: PingMode::Icmp,
                port: 0,
                ip: Arc::new(Mutex::new(state.current_ip.unwrap_or(PLACEHOLDER_IP))),
                hostname: None,
                interval: args.interval,
                timeout: args.timeout,
                resolve_interval: 0,
                ip_prefs: (false, false),
                http_path: Arc::new(String::new()),
                exec_cmd: Arc::new(String::new()),
            },
            mode_label: demo.mode_tag.to_string(),
            state,
        });
        first_probes.push(FirstProbe::Demo {
            slot: i,
            demo,
            interval: args.interval,
        });
    }
    (slots, first_probes)
}

/// Set up the only target.  Its hostname is resolved before the TUI starts, so
/// a failed lookup is an error, with a spinner so the terminal isn't blank.
async fn setup_single(
    args: &Args,
    resolver: Option<&DnsResolver>,
) -> Result<(Slots, Vec<FirstProbe>), Box<dyn Error>> {
    let spec = &args.targets[0];
    let parsed = parse_target_spec(spec, args).map_err(|e| format!("error: {}", e))?;
    let needs_dns = parsed.host.parse::<IpAddr>().is_err() && parsed.mode != PingMode::Exec;
    let spinner = needs_dns.then(|| spawn_resolve_spinner(parsed.host.to_string(), args.ascii));
    let resolved = parse_and_resolve(spec, args, resolver).await;
    if let Some(task) = spinner {
        task.abort();
        eprint!("\r\x1B[2K");
    }

    let mut slots = Slots::default();
    slots.push(resolved_slot(resolved?, args));
    Ok((slots, vec![FirstProbe::Now(0)]))
}

/// Set up several targets.  Those that don't need DNS start probing at once;
/// the rest wait for `start_initial_resolves`.
fn setup_multi(args: &Args) -> Result<(Slots, Vec<FirstProbe>), String> {
    let mut slots = Slots::default();
    let mut first_probes = Vec::new();
    for (i, spec) in args.targets.iter().enumerate() {
        let slot = unresolved_slot(spec, args)?;
        if !slot.state.resolving {
            first_probes.push(FirstProbe::Staggered(i));
        }
        slots.push(slot);
    }
    Ok((slots, first_probes))
}

/// Look up every hostname in the background, sharing one lookup between slots
/// with the same name and address family.  Returns how many were started.
fn start_initial_resolves(
    targets: &[TargetConfig],
    resolver: Option<&DnsResolver>,
    tx: mpsc::UnboundedSender<InitResolveResult>,
) -> usize {
    let groups = group_by_host(targets, |_| true);
    let count = groups.len();
    for group in groups {
        let tx = tx.clone();
        let resolver = resolver.cloned();
        tokio::spawn(async move {
            let (prefer_v4, prefer_v6) = group.ip_prefs;
            let result = resolve_ip(&group.host, prefer_v4, prefer_v6, resolver.as_ref()).await;
            let _ = tx.send(match result {
                Err(msg) => InitResolveResult::Err {
                    slots: group.slots,
                    msg,
                },
                Ok(ip) => InitResolveResult::Ok {
                    slots: group.slots,
                    ip,
                    label: format!("{} ({})", group.host, ip),
                    hostname: Some(group.host),
                },
            });
        });
    }
    count
}

/// The slot for an already resolved target.
fn resolved_slot(rt: ResolvedTarget, args: &Args) -> Slot {
    let exec_cmd = rt
        .exec_cmd
        .or_else(|| args.exec_cmd.clone())
        .unwrap_or_default();
    let mut state = TargetState::new(rt.label);
    state.host = rt.hostname.clone().unwrap_or_else(|| rt.ip.to_string());
    state.current_ip = Some(rt.ip);
    state.custom_label = rt.label_is_custom;
    if rt.mode == PingMode::Exec {
        state.exec_cmd = exec_cmd.clone();
    }
    Slot {
        mode_label: mode_label_str(&rt.mode, rt.port, args),
        target: TargetConfig {
            mode: rt.mode,
            port: rt.port,
            ip: Arc::new(Mutex::new(rt.ip)),
            hostname: rt.hostname,
            interval: eff_interval(rt.interval, args.interval),
            timeout: eff_timeout(rt.timeout, args.timeout),
            resolve_interval: eff_resolve(
                args.no_dns_refresh,
                rt.resolve_interval,
                args.resolve_interval,
            ),
            ip_prefs: ip_prefs(rt.ip_version, args),
            http_path: Arc::new(rt.http_path.unwrap_or_else(|| args.http_path.clone())),
            exec_cmd: Arc::new(exec_cmd),
        },
        state,
    }
}

/// The slot for `spec`, without doing any DNS: a hostname target is left
/// `resolving`, with a placeholder address.
fn unresolved_slot(spec: &str, args: &Args) -> Result<Slot, String> {
    let parsed = parse_target_spec(spec, args).map_err(|e| format!("error: {}", e))?;
    let (host, mode, overrides) = (parsed.host, parsed.mode, parsed.overrides);
    let is_exec = mode == PingMode::Exec;
    let exec_cmd = overrides
        .exec_cmd
        .or_else(|| args.exec_cmd.clone())
        .unwrap_or_default();
    if is_exec && exec_cmd.is_empty() {
        return Err(format!(
            "exec target '{}' requires a command - use exec=<cmd> inline or --exec-cmd",
            host
        ));
    }

    let literal_ip = host.parse::<IpAddr>().ok();
    let ip = literal_ip.unwrap_or(PLACEHOLDER_IP);
    let mut state = TargetState::new(host.to_string());
    if let Some(label) = overrides.label {
        state.label = label;
        state.custom_label = true;
    }
    if is_exec {
        state.exec_cmd = exec_cmd.clone();
    }
    if literal_ip.is_some() || is_exec {
        state.current_ip = Some(ip);
    } else {
        state.resolving = true;
    }
    Ok(Slot {
        mode_label: mode_label_str(&mode, parsed.port, args),
        target: TargetConfig {
            mode,
            port: parsed.port,
            ip: Arc::new(Mutex::new(ip)),
            // For exec targets the host string is a label, not a real hostname,
            // but it's still passed on as VLAT_HOST in the child environment.
            hostname: literal_ip.is_none().then(|| host.to_string()),
            interval: eff_interval(overrides.interval, args.interval),
            timeout: eff_timeout(overrides.timeout, args.timeout),
            resolve_interval: eff_resolve(
                args.no_dns_refresh,
                overrides.resolve_interval,
                args.resolve_interval,
            ),
            ip_prefs: ip_prefs(overrides.ip_version, args),
            http_path: Arc::new(
                overrides
                    .http_path
                    .unwrap_or_else(|| args.http_path.clone()),
            ),
            exec_cmd: Arc::new(exec_cmd),
        },
        state,
    })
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

/// Animate "Resolving <host>..." on stderr until aborted.
fn spawn_resolve_spinner(host: String, ascii: bool) -> JoinHandle<()> {
    tokio::spawn(async move {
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
    })
}

// ── ICMP-unavailable error ───────────────────────────────────────────────────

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
fn icmp_unavailable_lines(
    reason: &str,
    icmp_targets: &[(String, String)],
    width: usize,
) -> Vec<String> {
    const MAX_LISTED: usize = 5;
    let mut out = Vec::new();
    let prose = |out: &mut Vec<String>, first: &str, rest: &str, text: &str| {
        push_prose(out, width, first, rest, text)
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

    let (fixes, modes) = icmp_fix_commands(host, &url_host);
    let commands = |out: &mut Vec<String>, rows: &[(String, &str)]| {
        let all = fixes.iter().chain(modes.iter());
        push_commands(out, rows, all, width)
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

/// `text` word-wrapped to `width`, behind `first` on its first line and
/// `rest` on the others.
fn push_prose(out: &mut Vec<String>, width: usize, first: &str, rest: &str, text: &str) {
    let avail = width.saturating_sub(first.chars().count()).max(20);
    for (i, l) in crate::ui::labels::wrap_text(text, avail)
        .into_iter()
        .enumerate()
    {
        out.push(format!("{}{}", if i == 0 { first } else { rest }, l));
    }
}

/// The commands that enable ICMP, and the ones that probe `host` without it.
#[allow(clippy::type_complexity)]
fn icmp_fix_commands(
    host: &str,
    url_host: &str,
) -> ([(String, &'static str); 3], [(String, &'static str); 3]) {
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
    (fixes, modes)
}

/// `rows` as `cmd   # note` columns sized to fit every command in `all`, or,
/// when those columns don't fit `width`, as a wrapped `# note` above each
/// command. Commands are never split: they must stay copy-pasteable.
fn push_commands<'a>(
    out: &mut Vec<String>,
    rows: &[(String, &str)],
    all: impl Iterator<Item = &'a (String, &'a str)> + Clone,
    width: usize,
) {
    let cmd_w = all
        .clone()
        .map(|(c, _)| c.chars().count())
        .max()
        .unwrap_or(0);
    let note_w = all.map(|(_, n)| n.chars().count()).max().unwrap_or(0);
    let columns = 4 + cmd_w + 5 + note_w <= width;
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
}

#[cfg(test)]
mod target_setup_tests {
    use super::*;

    fn args(argv: &[&str]) -> Args {
        <Args as clap::Parser>::parse_from(std::iter::once(&"vlat").chain(argv))
    }

    fn slot(spec: &str, flags: &[&str]) -> Slot {
        unresolved_slot(spec, &args(&[&[spec], flags].concat())).unwrap()
    }

    fn ip(slot: &Slot) -> IpAddr {
        *slot.target.ip.lock().unwrap()
    }

    #[test]
    fn ip_literals_are_ready_and_have_no_hostname() {
        for addr in ["192.0.2.1", "2001:db8::1"] {
            let s = slot(addr, &["--mode", "tcp"]);
            let addr: IpAddr = addr.parse().unwrap();
            assert!(!s.state.resolving);
            assert_eq!((ip(&s), s.state.current_ip), (addr, Some(addr)));
            assert_eq!((s.target.mode, s.target.hostname), (PingMode::Tcp, None));
        }
    }

    #[test]
    fn the_size_check_uses_the_starting_view() {
        use clap::ValueEnum;
        for view in ViewMode::value_variants() {
            let name = view.to_possible_value().unwrap().get_name().to_string();
            let args = args(&["--view", &name, "192.0.2.1"]);
            assert_eq!(start_view(&args, 1), name, "--view {name}");
        }
        let several = args(&["--view", "single", "192.0.2.1", "192.0.2.2"]);
        assert_eq!(start_view(&several, 2), "list", "single needs one target");
    }

    #[test]
    fn several_targets_choose_probes_only_for_those_that_are_ready() {
        let first = |specs: &[&str]| {
            let (_, first) = setup_multi(&args(specs)).unwrap();
            first
                .into_iter()
                .map(|p| match p {
                    FirstProbe::Staggered(slot) => slot,
                    _ => panic!("expected a staggered start"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            first(&["192.0.2.1", "host.example", "box:exec,exec=true"]),
            [0, 2]
        );
    }

    #[test]
    fn bracketed_ipv6_literals_are_ready_and_have_no_hostname() {
        let addr: IpAddr = "2001:db8::1".parse().unwrap();
        for spec in [
            "[2001:db8::1]",
            "[2001:db8::1]:tcp:443",
            "tcp://[2001:db8::1]:443",
        ] {
            let s = slot(spec, &[]);
            assert!(!s.state.resolving && !s.target.uses_dns(), "{spec}");
            assert_eq!((ip(&s), s.state.current_ip), (addr, Some(addr)), "{spec}");
            assert_eq!(s.target.hostname, None, "{spec}");
        }
    }

    #[test]
    fn hostnames_wait_for_dns_at_a_placeholder_address() {
        let s = slot("host.example:tcp:443", &[]);
        assert!(s.state.resolving);
        assert_eq!((ip(&s), s.state.current_ip), (PLACEHOLDER_IP, None));
        assert_eq!(s.target.hostname.as_deref(), Some("host.example"));
        assert_eq!(
            (&*s.state.host, &*s.state.label),
            ("host.example", "host.example")
        );
        assert!(!s.state.custom_label && s.target.uses_dns());
    }

    #[test]
    fn exec_targets_are_ready_and_keep_their_label_as_hostname() {
        let s = slot("box:exec,exec=inline", &["--exec-cmd", "global"]);
        assert!(!s.state.resolving && !s.target.uses_dns());
        assert_eq!(s.state.current_ip, Some(PLACEHOLDER_IP));
        assert_eq!(s.target.hostname.as_deref(), Some("box"));
        assert_eq!(
            (&**s.target.exec_cmd, &*s.state.exec_cmd),
            ("inline", "inline")
        );

        let s = slot("192.0.2.1:exec", &["--exec-cmd", "global"]);
        assert_eq!(ip(&s).to_string(), "192.0.2.1");
        assert_eq!((&**s.target.exec_cmd, s.target.hostname), ("global", None));
    }

    #[test]
    fn exec_targets_need_a_command() {
        let err = unresolved_slot("box:exec", &args(&["box:exec"]))
            .err()
            .unwrap();
        assert!(
            err.starts_with("exec target 'box' requires a command"),
            "{err}"
        );
    }

    #[test]
    fn bad_specs_are_reported() {
        let spec = "192.0.2.1,ip=bad";
        let err = unresolved_slot(spec, &args(&[spec])).err().unwrap();
        assert!(err.starts_with("error: invalid ip='bad'"), "{err}");
    }

    #[test]
    fn inline_overrides_beat_global_flags() {
        let flags = [
            "--interval",
            "2s",
            "--timeout",
            "3",
            "--resolve-interval",
            "90",
        ];
        let s = slot("host.example:tcp:80", &flags);
        let t = &s.target;
        assert_eq!((t.interval, t.timeout, t.resolve_interval), (2000, 3.0, 90));

        let spec = "host.example:tcp:80,interval=500ms,timeout=1.5,resolve=7,label=web,ip=6";
        let s = slot(spec, &flags);
        let t = &s.target;
        assert_eq!((t.interval, t.timeout, t.resolve_interval), (500, 1.5, 7));
        assert_eq!(t.ip_prefs, (false, true));
        assert_eq!((&*s.state.label, s.state.custom_label), ("web", true));
        assert_eq!(
            s.state.host, "host.example",
            "a label doesn't change the host"
        );

        let s = slot(spec, &["--no-dns-refresh"]);
        assert_eq!(
            s.target.resolve_interval, 0,
            "beats even an inline interval"
        );
    }

    /// Single- and multi-target runs build their slots separately; a target
    /// that needs no DNS must come out the same either way.
    #[tokio::test]
    async fn single_and_multi_setup_agree() {
        for spec in [
            "192.0.2.1:tcp:81",
            "192.0.2.1:http,hpath=/x,label=web,interval=500ms,timeout=2,resolve=9",
            "box:exec,exec=true",
            "box:exec,exec=true,label=mine",
        ] {
            let args = args(&[spec]);
            let single = resolved_slot(parse_and_resolve(spec, &args, None).await.unwrap(), &args);
            let multi = unresolved_slot(spec, &args).unwrap();
            assert_eq!(
                format!("{:?}", single.target),
                format!("{:?}", multi.target),
                "{spec}"
            );
            assert_eq!(single.mode_label, multi.mode_label);
            let view = |s: &TargetState| {
                (
                    s.label.clone(),
                    s.custom_label,
                    s.host.clone(),
                    s.current_ip,
                    s.exec_cmd.clone(),
                    s.resolving,
                )
            };
            assert_eq!(view(&single.state), view(&multi.state), "{spec}");
        }
    }

    #[test]
    fn stagger_fits_the_interval_up_to_100ms() {
        assert_eq!(stagger_ms(1000, 0), 0);
        assert_eq!(stagger_ms(1000, 1), 0);
        assert_eq!(stagger_ms(1000, 4), 100);
        assert_eq!(stagger_ms(1000, 50), 20);
    }

    #[test]
    fn only_icmp_targets_need_icmp() {
        let a = args(&["192.0.2.1,label=x", "h.example:tcp:80", "192.0.2.2,ip=bad"]);
        assert_eq!(
            icmp_targets(&a),
            [("192.0.2.1,label=x".to_string(), "192.0.2.1".to_string())]
        );
    }

    #[test]
    fn bind_addr_is_optional_but_must_be_an_ip() {
        let bind = |s: Option<&str>| {
            let mut a = args(&["192.0.2.1"]);
            a.bind_addr = s.map(str::to_string);
            parse_bind_addr(&a)
        };
        assert_eq!(bind(None), Ok(None));
        assert_eq!(bind(Some("::1")), Ok(Some("::1".parse().unwrap())));
        assert_eq!(
            bind(Some("eth0")),
            Err("invalid bind address: 'eth0'".to_string())
        );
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
