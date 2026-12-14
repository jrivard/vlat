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

//! Session save / restart.
//!
//! Every run periodically snapshots its settings and per-target summary stats
//! to a JSON file under the XDG state directory.  Unnamed sessions rotate (the
//! 10 most recent are kept); named sessions persist until deleted.  Saving
//! also deletes any other unnamed session with an identical configuration, so
//! re-running the same targets/settings updates one auto-save in place rather
//! than piling up near-duplicates.
//!
//! Settings are stored as CLI token groups (e.g. `["--interval","1000ms"]`) so
//! restart can splice them into argv ahead of the user's own arguments and
//! re-use the normal parsing pipeline - which is also what makes "CLI flags
//! override the session" fall out naturally: groups whose flag the user passed
//! explicitly are dropped before splicing.
//!
//! Raw probe history is deliberately not persisted: restarting starts probing
//! fresh with the saved settings and targets.  The per-target summary
//! aggregates exist only so the welcome dialog's "summary" action can print the
//! same end-of-session summary a quitting run would.

use crate::hist::LogHistogram;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cli::{Args, BaseStat, ColumnVis, ExtraStat, SortMode, TlsVersionArg, ViewMode};
use crate::constants::SESSION_MAX_UNNAMED;
use crate::output::{epoch_ms_to_iso, iso_timestamp, iso_to_epoch_ms};
use crate::state::TargetState;

pub const SESSION_VERSION: u32 = 2;

// ── file format ──────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionFile {
    pub version: u32,
    pub name: Option<String>,
    /// Not listed in the welcome dialog: an unnamed run of a preset, which the
    /// dialog offers anyway.  Saved for `vlat --summary`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// ISO 8601 UTC, e.g. "2026-07-03T18:12:54.123Z".
    pub started_at: String,
    /// ISO 8601 UTC, e.g. "2026-07-03T18:12:54.123Z".
    pub saved_at: String,
    /// Original target specs, exactly as given on the command line.
    pub targets: Vec<String>,
    /// Settings as CLI token groups, e.g. [["--interval","1000ms"],["-4"]].
    pub args: Vec<Vec<String>>,
    /// Runtime column state - not expressible as CLI tokens, applied post-parse.
    pub extra_stats: Vec<String>,
    /// The extra columns as the single view has them; older files lack it.
    #[serde(default)]
    pub single_stats: Option<Vec<String>>,
    pub hidden_base_stats: Vec<String>,
    pub column_vis: SavedColumnVis,
    pub target_data: Vec<TargetData>,
}

impl SessionFile {
    /// Whether the single view shows the status text and p95.
    fn single_switches(&self) -> (bool, bool) {
        let has = |stats: &[String], stat: ExtraStat| stats.iter().any(|s| s == stat.cli_name());
        match &self.single_stats {
            Some(stats) => (has(stats, ExtraStat::Status), has(stats, ExtraStat::P95)),
            None => (has(&self.extra_stats, ExtraStat::Status), false),
        }
    }

    /// Parsed `saved_at`, in unix-epoch ms. Falls back to `epoch_ms()` (now) if unparseable.
    pub fn saved_at_ms(&self) -> u64 {
        iso_to_epoch_ms(&self.saved_at).unwrap_or_else(epoch_ms)
    }

    /// Parsed `started_at`, in unix-epoch ms. Falls back to `epoch_ms()` (now) if unparseable.
    pub fn started_at_ms(&self) -> u64 {
        iso_to_epoch_ms(&self.started_at).unwrap_or_else(epoch_ms)
    }
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct SavedColumnVis {
    pub mode: Option<bool>,
    pub name: Option<bool>,
    pub port: Option<bool>,
    pub addr: Option<bool>,
    pub resolve: Option<bool>,
}

/// Per-target lifetime summary aggregates - just enough to print the
/// end-of-session summary table.  Raw sample history is not persisted.
#[derive(Serialize, Deserialize, Clone)]
pub struct TargetData {
    pub label: String,
    #[serde(default)]
    pub custom_label: bool,
    /// Mode label as shown in the UI, e.g. "tcp" or "tcp:8443".
    #[serde(default)]
    pub mode_label: String,
    /// Exec command for exec targets (empty otherwise).
    #[serde(default)]
    pub exec_cmd: String,
    /// Last resolved IP address, if any.
    #[serde(default)]
    pub addr: Option<String>,
    pub total_sent: u64,
    pub drops: u32,
    pub dups: u32,
    pub latency_sum: f64,
    pub latency_sq_sum: f64,
    pub jitter_sum: f64,
    pub jitter_count: u64,
    pub lifetime_min: f64,
    pub lifetime_max: f64,
    pub max_drop_streak: u32,
    pub ip_changes: u32,
    pub srtt: f64,
    /// Lifetime RTT / jitter histograms (percentiles, median, jitpct).
    /// Absent in sessions saved before they existed: those restore empty.
    #[serde(default, skip_serializing_if = "LogHistogram::is_empty")]
    pub rtt_hist: LogHistogram,
    #[serde(default, skip_serializing_if = "LogHistogram::is_empty")]
    pub jitter_hist: LogHistogram,
}

// ── runtime context ──────────────────────────────────────────────────────────

/// Everything app::run needs to save the session.
pub struct SessionCtx {
    pub enabled: bool,
    pub name: Option<String>,
    /// See `SessionFile::hidden`.
    pub hidden: bool,
    pub path: PathBuf,
    pub started_at_ms: u64,
}

/// Runtime display state that lives outside `Args` in the app loop.
pub struct RuntimeSettings {
    pub view: ViewMode,
    pub sort: SortMode,
    pub keys: bool,
}

impl SessionCtx {
    /// Fresh (non-restart) context. `name` comes from --session-name.
    pub fn new(enabled: bool, name: Option<String>) -> Self {
        let started_at_ms = epoch_ms();
        let path = match &name {
            Some(n) => named_session_path(n),
            None => sessions_dir().join(format!("auto-{}.json", filename_stamp(started_at_ms))),
        };
        SessionCtx {
            enabled,
            name,
            hidden: false,
            path,
            started_at_ms,
        }
    }

    /// Context for running a preset.  Unless it's named, it's hidden, and kept
    /// in one file of its own, so it takes no slot in the rotation.
    pub fn preset(enabled: bool, name: Option<String>) -> Self {
        let mut ctx = Self::new(enabled, name);
        if ctx.name.is_none() {
            ctx.hidden = true;
            ctx.path = sessions_dir().join("preset.json");
        }
        ctx
    }

    /// Context re-running a saved session. A restarted session keeps writing to
    /// its own file (same name, same slot in the rotation) unless the user
    /// renames it with --session-name.  Probing starts fresh, so `started_at`
    /// is now, not the saved session's start time.
    pub fn restarted(
        enabled: bool,
        cli_name: Option<String>,
        path: PathBuf,
        saved_name: Option<String>,
    ) -> Self {
        let name = cli_name.or_else(|| saved_name.clone());
        let path = match (&name, &saved_name) {
            (Some(n), saved) if saved.as_ref() != Some(n) => named_session_path(n),
            _ => path,
        };
        SessionCtx {
            enabled,
            name,
            hidden: false,
            path,
            started_at_ms: epoch_ms(),
        }
    }

    /// The command that prints this run's summary from its saved session -
    /// `vlat --summary`, with the name for a named session - or `None` when
    /// this run isn't being saved (`--no-session`, an unnamed `--demo`).
    pub fn summary_command(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        Some(match &self.name {
            Some(n) => format!("vlat --summary {}", shell_quote(n)),
            None => "vlat --summary".to_string(),
        })
    }

    /// Snapshot the current run to disk (atomic write) and rotate old
    /// unnamed sessions.  Failures are logged, never fatal.  Returns whether
    /// the snapshot was written (`false` when disabled or the write failed).
    pub fn save(
        &self,
        args: &Args,
        rt: &RuntimeSettings,
        states: &[TargetState],
        mode_labels: &[String],
    ) -> bool {
        if !self.enabled {
            return false;
        }
        let file = SessionFile {
            version: SESSION_VERSION,
            name: self.name.clone(),
            hidden: self.hidden,
            started_at: epoch_ms_to_iso(self.started_at_ms),
            saved_at: iso_timestamp(),
            targets: args.targets.clone(),
            args: settings_tokens(args, rt),
            extra_stats: args
                .extra_stats
                .iter()
                .map(|s| s.cli_name().to_string())
                .collect(),
            single_stats: Some(
                args.single_extra_stats()
                    .iter()
                    .map(|s| s.cli_name().to_string())
                    .collect(),
            ),
            hidden_base_stats: args
                .hidden_base_stats
                .iter()
                .map(|s| s.name().to_string())
                .collect(),
            column_vis: SavedColumnVis {
                mode: args.column_vis.mode,
                name: args.column_vis.name,
                port: args.column_vis.port,
                addr: args.column_vis.addr,
                resolve: args.column_vis.resolve,
            },
            target_data: states
                .iter()
                .zip(mode_labels.iter())
                .map(|(s, m)| target_data_from(s, m))
                .collect(),
        };
        if let Err(e) = write_atomic(&self.path, &file) {
            crate::logfile::write(&format!("session: save failed: {}", e));
            return false;
        }
        if self.name.is_none() && !self.hidden {
            dedupe_unnamed(&self.path, &file);
        }
        rotate_unnamed();
        true
    }
}

// ── locations ────────────────────────────────────────────────────────────────

/// $VLAT_SESSION_DIR, else $XDG_STATE_HOME/vlat/sessions,
/// else ~/.local/state/vlat/sessions.
pub fn sessions_dir() -> PathBuf {
    if let Ok(p) = std::env::var("VLAT_SESSION_DIR") {
        return PathBuf::from(p);
    }
    crate::paths::xdg_state_dir().join("vlat").join("sessions")
}

fn named_session_path(name: &str) -> PathBuf {
    sessions_dir().join(format!("named-{}.json", slug(name)))
}

/// Filename-safe form of a session name.
fn slug(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "unnamed".to_string()
    } else {
        out
    }
}

pub fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Filesystem-safe ISO 8601 basic-format stamp for unnamed session filenames,
/// e.g. "20260703T181254123Z" (still lexicographically sortable).
fn filename_stamp(ms: u64) -> String {
    epoch_ms_to_iso(ms).replace(['-', ':', '.'], "")
}

// ── save side ────────────────────────────────────────────────────────────────

/// Why a session file couldn't be saved, loaded or renamed.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("no parent directory")]
    NoParentDir,
    #[error("create '{}': {error}", .path.display())]
    CreateDir { path: PathBuf, error: io::Error },
    #[error("{0}")]
    Encode(serde_json::Error),
    #[error("write '{}': {error}", .path.display())]
    Write { path: PathBuf, error: io::Error },
    #[error("rename to '{}': {error}", .path.display())]
    Rename { path: PathBuf, error: io::Error },
    #[error("cannot read '{}': {error}", .path.display())]
    Read { path: PathBuf, error: io::Error },
    #[error("cannot parse '{}': {error}", .path.display())]
    Parse {
        path: PathBuf,
        error: serde_json::Error,
    },
    #[error("'{}' was saved by a newer vlat (session version {version})", .path.display())]
    TooNew { path: PathBuf, version: u32 },
    #[error("a session named '{0}' already exists")]
    NameTaken(String),
}

fn write_atomic(path: &Path, file: &SessionFile) -> Result<(), SessionError> {
    let dir = path.parent().ok_or(SessionError::NoParentDir)?;
    std::fs::create_dir_all(dir).map_err(|error| SessionError::CreateDir {
        path: dir.to_path_buf(),
        error,
    })?;
    let json = serde_json::to_vec(file).map_err(SessionError::Encode)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).map_err(|error| SessionError::Write {
        path: tmp.clone(),
        error,
    })?;
    std::fs::rename(&tmp, path).map_err(|error| SessionError::Rename {
        path: path.to_path_buf(),
        error,
    })
}

/// True if two saved sessions amount to the same run: same targets and same
/// settings.  Two sessions like this are redundant clutter in the welcome dialog -
/// keeping both teaches the user nothing a single entry doesn't.
fn same_config(a: &SessionFile, b: &SessionFile) -> bool {
    a.targets == b.targets
        && a.args == b.args
        && a.extra_stats == b.extra_stats
        && a.single_switches() == b.single_switches()
        && a.hidden_base_stats == b.hidden_base_stats
        && a.column_vis == b.column_vis
}

/// Delete other auto-saved sessions whose configuration matches `current`, so
/// each unique config appears at most once among the automatic saves.  Named
/// sessions are never touched.
fn dedupe_unnamed(current_path: &Path, current: &SessionFile) {
    let Ok(entries) = std::fs::read_dir(sessions_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p == current_path {
            continue;
        }
        let is_auto = p
            .file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|f| f.starts_with("auto-") && f.ends_with(".json"));
        if !is_auto {
            continue;
        }
        let Ok(other) = load_session(&p) else {
            continue;
        };
        if same_config(&other, current) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Keep the SESSION_MAX_UNNAMED newest auto-saved sessions; named ones are exempt.
fn rotate_unnamed() {
    let Ok(entries) = std::fs::read_dir(sessions_dir()) else {
        return;
    };
    let mut unnamed: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let fname = p.file_name()?.to_str()?;
            if !fname.starts_with("auto-") || !fname.ends_with(".json") {
                return None;
            }
            let mtime = e
                .metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis() as u64;
            Some((mtime, p))
        })
        .collect();
    if unnamed.len() <= SESSION_MAX_UNNAMED {
        return;
    }
    unnamed.sort_by_key(|e| std::cmp::Reverse(e.0)); // newest first
    for (_, p) in unnamed.drain(SESSION_MAX_UNNAMED..) {
        let _ = std::fs::remove_file(p);
    }
}

fn target_data_from(s: &TargetState, mode_label: &str) -> TargetData {
    TargetData {
        label: s.label.clone(),
        custom_label: s.custom_label,
        mode_label: mode_label.to_string(),
        exec_cmd: s.exec_cmd.clone(),
        addr: s.current_ip.map(|ip| ip.to_string()),
        total_sent: s.total_sent,
        drops: s.drops,
        dups: s.dups,
        latency_sum: s.latency_sum,
        latency_sq_sum: s.latency_sq_sum,
        jitter_sum: s.jitter_sum,
        jitter_count: s.jitter_count,
        lifetime_min: s.lifetime_min,
        lifetime_max: s.lifetime_max,
        max_drop_streak: s.max_drop_streak,
        ip_changes: s.ip_changes,
        srtt: s.srtt,
        rtt_hist: s.life_rtt_hist.clone(),
        jitter_hist: s.life_jitter_hist.clone(),
    }
}

/// Serialize the current settings as CLI token groups.  Runtime-toggled
/// settings (view/theme/sort/keys/window) reflect their live values, so a
/// restarted session picks up the display state the user left off with, not
/// where they started. Values still at their clap default are omitted, so a
/// restarted/copied command line shows only what the user actually changed.
/// --count is deliberately not saved: restored totals already meet the limit,
/// so a restarted count-run would exit immediately.
fn settings_tokens(args: &Args, rt: &RuntimeSettings) -> Vec<Vec<String>> {
    let mut t = Tokens(Vec::new());
    display_tokens(&mut t, args, rt);
    probe_tokens(&mut t, args);
    t.0
}

/// Flag/value token groups for `settings_tokens`.
struct Tokens(Vec<Vec<String>>);

impl Tokens {
    /// `name` alone, when `on`.
    fn flag(&mut self, name: &str, on: bool) {
        if on {
            self.0.push(vec![name.to_string()])
        }
    }

    /// `name v`.
    fn val(&mut self, name: &str, v: String) {
        self.0.push(vec![name.to_string(), v])
    }

    /// `name v`, unless `cur` is still `default`.
    fn val_ne<T: PartialEq<U>, U>(&mut self, name: &str, cur: T, default: U, v: String) {
        if cur != default {
            self.val(name, v)
        }
    }

    /// `name v`, when there is a `v`.
    fn opt(&mut self, name: &str, v: Option<impl std::fmt::Display>) {
        if let Some(v) = v {
            self.val(name, v.to_string())
        }
    }
}

/// The view, theme, sort, timing and display settings.
fn display_tokens(t: &mut Tokens, args: &Args, rt: &RuntimeSettings) {
    t.val_ne("--view", rt.view, ViewMode::Single, rt.view.to_string());
    // Theme::colorful() is named "colorful" internally but "default" on the CLI.
    let theme = if args.theme.name == "colorful" {
        "default".to_string()
    } else {
        args.theme.name.to_string()
    };
    t.val_ne("--theme", theme.as_str(), "default", theme.clone());
    t.val_ne("--sort", rt.sort, SortMode::None, rt.sort.to_string());
    t.flag("--reverse-sort", args.reverse_sort);
    t.val_ne("--keys", rt.keys, true, rt.keys.to_string());
    t.val_ne(
        "--interval",
        args.interval,
        1000,
        format!("{}ms", args.interval),
    );
    t.val_ne(
        "--timeout",
        args.timeout,
        10.0,
        format!("{}s", args.timeout),
    );
    t.val_ne(
        "--window",
        args.window,
        crate::constants::DEFAULT_WINDOW_SECS,
        format!("{}s", args.window),
    );
    t.val_ne(
        "--graph-interval",
        args.graph_interval,
        1000,
        format!("{}ms", args.graph_interval),
    );
    t.val_ne(
        "--history-rows",
        args.history_rows,
        crate::constants::SINGLE_HISTORY_ROWS,
        args.history_rows.to_string(),
    );
    t.opt("--span", args.span.map(|s| format!("{}s", s)));
    t.opt("--max-range", args.max_range);
    if let Some(m) = &args.mode {
        t.val("--mode", format!("{:?}", m).to_lowercase());
    }
    t.flag("--ascii", args.ascii);
}

/// The address, probe-mode, output and alert settings.
fn probe_tokens(t: &mut Tokens, args: &Args) {
    t.flag("-4", args.ipv4);
    t.flag("-6", args.ipv6);
    t.flag("--dual-stack", args.dual_stack);
    t.opt("--bind", args.bind_addr.as_ref());
    t.val_ne(
        "--resolve-interval",
        args.resolve_interval,
        300,
        format!("{}s", args.resolve_interval),
    );
    t.opt("--dns-server", args.dns_server.as_ref());
    t.flag("--no-dns-refresh", args.no_dns_refresh);
    t.val_ne(
        "--tcp-port",
        args.tcp_port,
        crate::constants::DEFAULT_TCP_PORT,
        args.tcp_port.to_string(),
    );
    t.val_ne(
        "--udp-port",
        args.udp_port,
        crate::constants::DEFAULT_UDP_PORT,
        args.udp_port.to_string(),
    );
    t.val_ne(
        "--http-path",
        args.http_path.as_str(),
        "/",
        args.http_path.clone(),
    );
    t.val_ne(
        "--dns-query",
        args.dns_query.as_str(),
        crate::constants::DEFAULT_DNS_QUERY,
        args.dns_query.clone(),
    );
    t.flag("--tls-no-verify", args.tls_no_verify);
    t.opt("--tls-cert", args.tls_cert.as_ref());
    match args.tls_version {
        TlsVersionArg::Any => {}
        TlsVersionArg::V12 => t.val("--tls-version", "1.2".to_string()),
        TlsVersionArg::V13 => t.val("--tls-version", "1.3".to_string()),
    }
    t.opt("--exec-cmd", args.exec_cmd.as_ref());
    t.opt("--output", args.output.as_ref());
    if let Some(f) = &args.output_format {
        t.val("--output-format", format!("{:?}", f).to_lowercase());
    }
    t.opt("--debug-log", args.debug_log.as_ref());
    t.flag("--alert", args.alert);
    t.opt("--warn-rtt", args.warn_rtt);
    t.flag("--allow-elevated-exec", args.allow_elevated_exec);
}

// ── load / restart side ──────────────────────────────────────────────────────

pub fn load_session(path: &Path) -> Result<SessionFile, SessionError> {
    let content = std::fs::read_to_string(path).map_err(|error| SessionError::Read {
        path: path.to_path_buf(),
        error,
    })?;
    let file: SessionFile =
        serde_json::from_str(&content).map_err(|error| SessionError::Parse {
            path: path.to_path_buf(),
            error,
        })?;
    if file.version > SESSION_VERSION {
        return Err(SessionError::TooNew {
            path: path.to_path_buf(),
            version: file.version,
        });
    }
    Ok(file)
}

/// All readable sessions, newest first.  Unparseable files are skipped.
pub fn list_sessions() -> Vec<(PathBuf, SessionFile)> {
    let Ok(entries) = std::fs::read_dir(sessions_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, SessionFile)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            let s = load_session(&p).ok()?;
            Some((p, s))
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.1.saved_at_ms()));
    out
}

/// Find a saved session by its name (exact match, then slug match).
pub fn find_by_name(name: &str) -> Option<(PathBuf, SessionFile)> {
    let sessions = list_sessions();
    sessions
        .iter()
        .find(|(_, s)| s.name.as_deref() == Some(name))
        .or_else(|| {
            sessions
                .iter()
                .find(|(_, s)| s.name.as_deref().map(slug).as_deref() == Some(&slug(name)))
        })
        .cloned()
}

pub fn named_sessions() -> Vec<String> {
    list_sessions()
        .into_iter()
        .filter_map(|(_, s)| s.name)
        .collect()
}

/// Build the argv tokens to splice in ahead of the user's own arguments:
/// saved settings (minus any group whose flag the user passed explicitly)
/// followed by the saved target specs.
pub fn restart_argv(
    session: &SessionFile,
    cmd: &clap::Command,
    user_set: &HashSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for group in &session.args {
        let Some(first) = group.first() else { continue };
        match token_arg_id(cmd, first) {
            Some(id) if user_set.contains(&id) => continue, // CLI wins
            // Older versions saved values --max-range no longer accepts.
            Some(id) if id == "max_range" => {
                use crate::ui::dialogs::{SCALE_CUSTOM_MAX, SCALE_CUSTOM_MIN};
                if let Some(v) = group
                    .get(1)
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| !v.is_nan())
                {
                    out.extend([
                        first.clone(),
                        v.clamp(SCALE_CUSTOM_MIN, SCALE_CUSTOM_MAX).to_string(),
                    ]);
                }
            }
            Some(_) => out.extend(group.iter().cloned()),
            None => continue, // flag unknown to this vlat build - skip
        }
    }
    // Same "CLI wins" rule as every other saved setting: if the user typed
    // their own target(s) alongside --restart, those replace the saved list
    // rather than merging with it (clap would otherwise just concatenate
    // the two positional lists into one).
    if !user_set.contains("targets") {
        out.extend(session.targets.iter().cloned());
    }
    out
}

fn token_arg_id(cmd: &clap::Command, token: &str) -> Option<String> {
    if let Some(long) = token.strip_prefix("--") {
        cmd.get_arguments()
            .find(|a| a.get_long() == Some(long))
            .map(|a| a.get_id().to_string())
    } else if let Some(short) = token.strip_prefix('-').and_then(|s| s.chars().next()) {
        cmd.get_arguments()
            .find(|a| a.get_short() == Some(short))
            .map(|a| a.get_id().to_string())
    } else {
        None
    }
}

/// Apply the saved column state after arg parsing.  Skipped entirely when the
/// user passed --columns explicitly (their choice wins).
pub fn apply_saved_columns(args: &mut Args, session: &SessionFile, user_set_columns: bool) {
    if user_set_columns {
        return;
    }
    args.extra_stats = session
        .extra_stats
        .iter()
        .filter_map(|n| ExtraStat::stat_from_cli_name(n))
        .collect();
    crate::cli::sort_extra_stats(&mut args.extra_stats);
    (args.single_status, args.single_p95) = session.single_switches();
    args.hidden_base_stats = session
        .hidden_base_stats
        .iter()
        .filter_map(|n| BaseStat::from_name(n))
        .collect();
    args.column_vis = ColumnVis {
        mode: session.column_vis.mode,
        name: session.column_vis.name,
        port: session.column_vis.port,
        addr: session.column_vis.addr,
        resolve: session.column_vis.resolve,
    };
}

// ── equivalent commands ─────────────────────────────────────────────────────

/// The full CLI invocation equivalent to this saved session.
pub fn restart_command(s: &SessionFile) -> String {
    command_line(&s.args, &s.targets)
}

/// The CLI invocation equivalent to the running session - the same command a
/// session saved right now would restart with (live view/sort/keys included).
pub fn effective_command(args: &Args, rt: &RuntimeSettings) -> String {
    command_line(&settings_tokens(args, rt), &args.targets)
}

pub fn command_line(groups: &[Vec<String>], targets: &[String]) -> String {
    let mut tokens: Vec<String> = vec!["vlat".to_string()];
    for group in groups {
        tokens.extend(group.iter().cloned());
    }
    tokens.extend(targets.iter().cloned());
    tokens
        .iter()
        .map(|t| shell_quote(t))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quote a token for a POSIX shell if it contains anything unsafe.
pub fn shell_quote(t: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !t.is_empty() && t.chars().all(safe) {
        t.to_string()
    } else {
        format!("'{}'", t.replace('\'', "'\\''"))
    }
}

/// Rename a saved session in place: rewrite it under the new name and remove
/// the old file if the filename changed.  Updates `entry` on success.
pub fn rename_session(
    entry: &mut (PathBuf, SessionFile),
    new_name: &str,
) -> Result<(), SessionError> {
    let (path, sess) = entry;
    let new_path = named_session_path(new_name);
    if new_path != *path && new_path.exists() {
        return Err(SessionError::NameTaken(new_name.to_string()));
    }
    sess.name = Some(new_name.to_string());
    write_atomic(&new_path, sess)?;
    if new_path != *path {
        let _ = std::fs::remove_file(&path);
        *path = new_path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_extra_stat_name_round_trips() {
        use clap::ValueEnum;
        for stat in ExtraStat::value_variants() {
            let name = stat.cli_name();
            assert_eq!(name, stat.to_possible_value().unwrap().get_name());
            let is_stat = crate::cli::EXTRA_STAT_ALL.contains(stat);
            let back = ExtraStat::stat_from_cli_name(name);
            assert_eq!(back.as_ref(), is_stat.then_some(stat), "{name}");
        }
        for stat in BaseStat::ALL {
            assert_eq!(BaseStat::from_name(stat.name()), Some(stat));
        }
    }

    use super::*;

    /// All-default settings should produce no CLI tokens at all - only
    /// deviations from clap's defaults belong in a restarted/copied command.
    #[test]
    fn effective_command_lists_changed_settings_then_targets() {
        let mut args = <Args as clap::Parser>::parse_from([
            "vlat",
            "--interval",
            "500ms",
            "1.1.1.1",
            "my host",
        ]);
        args.targets = vec!["1.1.1.1".to_string(), "my host".to_string()];
        let rt = RuntimeSettings {
            view: ViewMode::List,
            sort: SortMode::None,
            keys: true,
        };
        assert_eq!(
            effective_command(&args, &rt),
            "vlat --view list --interval 500ms 1.1.1.1 'my host'"
        );
    }

    #[test]
    fn settings_tokens_omits_defaults() {
        use clap::Parser;
        let args = Args::parse_from(["vlat", "example.net"]);
        let rt = RuntimeSettings {
            view: ViewMode::Single,
            sort: SortMode::None,
            keys: true,
        };
        assert!(settings_tokens(&args, &rt).is_empty());
    }

    /// Non-default values are still emitted, defaults among them are not.
    #[test]
    fn settings_tokens_includes_only_changed_values() {
        use clap::Parser;
        let args = Args::parse_from(["vlat", "--tcp-port", "8080", "example.net"]);
        let rt = RuntimeSettings {
            view: ViewMode::Graph,
            sort: SortMode::None,
            keys: true,
        };
        let tokens = settings_tokens(&args, &rt);
        assert!(tokens.contains(&vec!["--view".to_string(), "graph".to_string()]));
        assert!(tokens.contains(&vec!["--tcp-port".to_string(), "8080".to_string()]));
        assert!(!tokens.iter().any(|g| g[0] == "--sort"));
        assert!(!tokens.iter().any(|g| g[0] == "--udp-port"));
        assert!(!tokens.iter().any(|g| g[0] == "--keys"));
    }

    /// Re-running the same targets/settings must collapse to a single
    /// auto-save instead of piling up one file per run.
    #[test]
    fn save_dedupes_matching_unnamed_config() {
        use clap::Parser;
        use std::sync::Mutex;
        // VLAT_SESSION_DIR is process-global; keep this test's mutation of it
        // from racing other tests that might read it.
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK.lock().unwrap();

        let dir = std::env::temp_dir().join(format!("vlat-test-dedupe-{}", epoch_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe {
            std::env::set_var("VLAT_SESSION_DIR", &dir);
        }

        let args = Args::parse_from(["vlat", "example.net"]);
        let rt = RuntimeSettings {
            view: ViewMode::List,
            sort: SortMode::None,
            keys: false,
        };

        let ctx1 = SessionCtx::new(true, None);
        ctx1.save(&args, &rt, &[], &[]);

        std::thread::sleep(std::time::Duration::from_millis(5));
        let ctx2 = SessionCtx::new(true, None);
        assert_ne!(
            ctx1.path, ctx2.path,
            "test setup must produce two distinct auto-save paths"
        );
        ctx2.save(&args, &rt, &[], &[]);

        let autos: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|f| f.starts_with("auto-"))
            })
            .collect();
        assert_eq!(
            autos.len(),
            1,
            "identical config should collapse to a single auto-save"
        );
        assert_eq!(
            autos[0].path(),
            ctx2.path,
            "the surviving file should be the most recent save"
        );

        // A preset run with the same config leaves it alone, and is hidden
        // unless it was given a name.
        SessionCtx::preset(true, None).save(&args, &rt, &[], &[]);
        SessionCtx::preset(true, None).save(&args, &rt, &[], &[]);
        SessionCtx::preset(true, Some("mine".into())).save(&args, &rt, &[], &[]);
        let hidden = |h: bool| list_sessions().iter().filter(|e| e.1.hidden == h).count();
        assert_eq!((hidden(true), hidden(false)), (1, 2));
        assert!(ctx2.path.exists());

        unsafe {
            std::env::remove_var("VLAT_SESSION_DIR");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Restarting with targets typed on the CLI must use only those targets -
    /// clap concatenates positional lists, so without this rule the saved
    /// targets would silently merge into whatever the user just typed.
    #[test]
    fn restart_argv_lets_cli_targets_replace_saved_ones() {
        use clap::CommandFactory;
        let sess = SessionFile {
            version: SESSION_VERSION,
            name: None,
            hidden: false,
            started_at: epoch_ms_to_iso(1_000),
            saved_at: epoch_ms_to_iso(2_000),
            targets: vec!["old-host.example".to_string()],
            args: vec![],
            extra_stats: vec![],
            single_stats: None,
            hidden_base_stats: vec![],
            column_vis: SavedColumnVis::default(),
            target_data: vec![],
        };
        let cmd = Args::command();

        // No CLI targets typed: the saved targets carry over as before.
        let argv = restart_argv(&sess, &cmd, &HashSet::new());
        assert_eq!(argv, vec!["old-host.example".to_string()]);

        // User typed their own target on the restart command line: it must
        // win outright, not merge with the saved list.
        let mut user_set = HashSet::new();
        user_set.insert("targets".to_string());
        let argv = restart_argv(&sess, &cmd, &user_set);
        assert!(
            argv.is_empty(),
            "saved targets must not be re-added when the CLI supplies its own"
        );

        // An out-of-range --max-range from an older version is brought into range.
        for (saved, restored) in [
            ("100000", "60000"),
            ("0.1", "0.5"),
            ("0.5", "0.5"),
            ("250", "250"),
        ] {
            let old = SessionFile {
                args: vec![vec!["--max-range".to_string(), saved.to_string()]],
                targets: vec![],
                ..sess.clone()
            };
            assert_eq!(
                restart_argv(&old, &cmd, &HashSet::new()),
                ["--max-range", restored]
            );
        }
    }

    #[test]
    fn slug_basic() {
        assert_eq!(slug("Home Lab"), "home-lab");
        assert_eq!(slug("a//b??c"), "a-b-c");
        assert_eq!(slug("---"), "unnamed");
    }

    fn make_state_with_data() -> TargetState {
        let mut s = TargetState::new("t".to_string());
        for i in 0..5 {
            s.record_sent(i);
            s.record_result(i, Ok(10.0 + i as f64), 86_400, false);
        }
        s.record_sent(5);
        s.record_result(5, Err(()), 86_400, false);
        s.flush_to_graph(100);
        s
    }

    #[test]
    fn session_file_json_roundtrip() {
        let src = make_state_with_data();
        let file = SessionFile {
            version: SESSION_VERSION,
            name: Some("test".to_string()),
            hidden: false,
            started_at: epoch_ms_to_iso(1_000),
            saved_at: epoch_ms_to_iso(2_000),
            targets: vec!["example.net:tcp:443".to_string()],
            args: vec![
                vec!["--interval".to_string(), "500ms".to_string()],
                vec!["-4".to_string()],
            ],
            extra_stats: vec!["recent".to_string(), "bar".to_string()],
            single_stats: None,
            hidden_base_stats: vec![],
            column_vis: SavedColumnVis::default(),
            target_data: vec![target_data_from(&src, "tcp:443")],
        };
        let json = serde_json::to_string(&file).unwrap();
        let back: SessionFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.targets, file.targets);
        assert_eq!(back.args, file.args);
        assert_eq!(back.started_at, "1970-01-01T00:00:01.000Z");
        assert_eq!(back.saved_at_ms(), 2_000);
        assert_eq!(back.target_data[0].total_sent, src.total_sent);
        assert_eq!(back.target_data[0].drops, src.drops);
        assert_eq!(back.target_data[0].mode_label, "tcp:443");
        // f64::MAX/MIN sentinels must survive the JSON roundtrip
        let empty = TargetState::new("e".to_string());
        let ed = target_data_from(&empty, "icmp");
        let j = serde_json::to_string(&ed).unwrap();
        let eb: TargetData = serde_json::from_str(&j).unwrap();
        assert_eq!(eb.lifetime_min, f64::MAX);
        assert_eq!(eb.lifetime_max, f64::MIN);
    }

    #[test]
    fn target_data_missing_new_fields_defaults() {
        // A minimal (v1-style) record without the identity fields must load.
        let j = r#"{"label":"t","total_sent":3,"drops":1,"dups":0,
            "latency_sum":30.0,"latency_sq_sum":300.0,"jitter_sum":0.0,
            "jitter_count":0,"lifetime_min":9.0,"lifetime_max":11.0,
            "max_drop_streak":1,"ip_changes":0,"srtt":10.0,
            "history":[],"window":[]}"#;
        let d: TargetData = serde_json::from_str(j).unwrap();
        assert_eq!(d.total_sent, 3);
        assert_eq!(d.mode_label, "");
        assert_eq!(d.exec_cmd, "");
        assert_eq!(d.addr, None);
        assert!(!d.custom_label);
    }

    #[test]
    fn restart_command_quotes_and_joins() {
        let file = SessionFile {
            version: SESSION_VERSION,
            name: None,
            hidden: false,
            started_at: epoch_ms_to_iso(0),
            saved_at: epoch_ms_to_iso(0),
            targets: vec![
                "example.net:tcp:443".to_string(),
                "svc,exec=./a b.sh".to_string(),
            ],
            args: vec![
                vec!["--interval".to_string(), "500ms".to_string()],
                vec!["-4".to_string()],
            ],
            extra_stats: vec![],
            single_stats: None,
            hidden_base_stats: vec![],
            column_vis: SavedColumnVis::default(),
            target_data: vec![],
        };
        assert_eq!(
            restart_command(&file),
            "vlat --interval 500ms -4 example.net:tcp:443 'svc,exec=./a b.sh'"
        );
    }

    #[test]
    fn summary_command_names_the_session_to_look_at() {
        let path = || PathBuf::from("/tmp/x.json");
        let ctx = |enabled: bool, name: Option<&str>| SessionCtx {
            enabled,
            name: name.map(String::from),
            hidden: false,
            path: path(),
            started_at_ms: 0,
        };
        assert_eq!(
            ctx(true, None).summary_command().as_deref(),
            Some("vlat --summary")
        );
        assert_eq!(
            ctx(true, Some("home")).summary_command().as_deref(),
            Some("vlat --summary home")
        );
        assert_eq!(
            ctx(true, Some("my home")).summary_command().as_deref(),
            Some("vlat --summary 'my home'")
        );
        assert_eq!(
            ctx(false, Some("home")).summary_command(),
            None,
            "not saved: nothing to point to"
        );
    }

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("plain-token"), "plain-token");
        assert_eq!(shell_quote("has space"), "'has space'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }
}
