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
//! to a JSON file of its own under the XDG state directory.  Names are kept
//! apart from the runs: one file, `targets.json`, has every named target list,
//! and a run belongs to the name whose targets are its own.  So naming,
//! renaming or pointing a name elsewhere never touches a run.  Runs rotate: the
//! last few of each target list are kept, for every named list and the most
//! recent unnamed ones.
//!
//! Settings are stored as CLI token groups (e.g. `["--interval","1000ms"]`) so
//! restart can splice them into argv ahead of the user's own arguments and
//! re-use the normal parsing pipeline - which is also what makes "CLI flags
//! override the session" fall out naturally: groups whose flag the user passed
//! explicitly are dropped before splicing.
//!
//! Raw probe history is deliberately not persisted: restarting starts probing
//! fresh with the saved settings and targets.  The per-target summary
//! aggregates exist only so a run's end-of-session summary and full stats can be
//! printed later.

use crate::hist::LogHistogram;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cli::{Args, BaseStat, ColumnVis, ExtraStat, SortMode, TlsVersionArg, ViewMode};
use crate::constants::{SESSION_MAX_PER_TARGET_LIST, SESSION_MAX_TARGET_LISTS};
use crate::output::{epoch_ms_to_iso, iso_timestamp, iso_to_epoch_ms};
use crate::state::TargetState;

pub const SESSION_VERSION: u32 = 2;

// ── file format ──────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionFile {
    pub version: u32,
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

    /// Its targets in a fixed order: equal for sessions that watch the same
    /// things, however they were typed.
    pub fn target_key(&self) -> Vec<String> {
        target_key(&self.targets)
    }

    /// Everything about it that isn't a default, as (name, value): see
    /// `setting_pairs`, and the columns as "+p95" (shown) or "-avg" (hidden).
    pub fn settings(&self) -> Vec<(String, String)> {
        let sign = |on: bool| if on { '+' } else { '-' };
        let mut settings = setting_pairs(&self.args);
        let mut columns: Vec<String> = Vec::new();
        let default = crate::cli::default_extra_stats();
        let default: Vec<&str> = default.iter().map(|s| s.cli_name()).collect();
        let shown = |s: &str| self.extra_stats.iter().any(|shown| shown == s);
        let added = self.extra_stats.iter();
        let added = added.filter(|s| !default.contains(&s.as_str()));
        columns.extend(added.map(|s| format!("+{s}")));
        let removed = default.iter().filter(|s| !shown(s));
        columns.extend(removed.map(|s| format!("-{s}")));
        columns.extend(self.hidden_base_stats.iter().map(|s| format!("-{s}")));
        let vis = &self.column_vis;
        for (name, on) in [
            ("mode", vis.mode),
            ("name", vis.name),
            ("port", vis.port),
            ("addr", vis.addr),
            ("resolve", vis.resolve),
        ] {
            columns.extend(on.map(|on| format!("{}{name}", sign(on))));
        }
        if !columns.is_empty() {
            settings.push(("columns".to_string(), columns.join(" ")));
        }
        // The single view's own: status when it isn't as in the other views, and
        // p95, which only the others show by default.
        let (status, p95) = self.single_switches();
        let mut own = Vec::new();
        if status != shown(ExtraStat::Status.cli_name()) {
            own.push(format!("{}status", sign(status)));
        }
        if p95 {
            own.push("+p95".to_string());
        }
        if !own.is_empty() {
            settings.push(("single view".to_string(), own.join(" ")));
        }
        settings
    }

    /// The --warn-rtt it ran with, if any.
    pub fn warn_rtt(&self) -> Option<f64> {
        self.args.iter().find_map(|g| match g.as_slice() {
            [flag, ms] if flag == "--warn-rtt" => ms.parse().ok(),
            _ => None,
        })
    }

    /// The name its targets have, if any.
    pub fn targets_name(&self) -> Option<String> {
        if self.hidden {
            return None;
        }
        let key = self.target_key();
        let lists = load_target_lists(&sessions_dir()).unwrap_or_default();
        let list = lists.into_iter().find(|l| l.target_key() == key)?;
        Some(list.name)
    }

    /// Whether restarting it is the same as restarting `other`.
    pub fn starts_like(&self, other: &Self) -> bool {
        self.targets == other.targets
            && self.args == other.args
            && self.extra_stats == other.extra_stats
            && self.single_switches() == other.single_switches()
            && self.hidden_base_stats == other.hidden_base_stats
            && self.column_vis == other.column_vis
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

/// CLI token groups as (name, value) in plain words: `--tcp-port 80` is
/// ("tcp port", "80"), and a flag is "on".
pub fn setting_pairs(args: &[Vec<String>]) -> Vec<(String, String)> {
    let pair = |group: &Vec<String>| {
        let flag = group.first()?.as_str();
        let name = match flag {
            "-4" => "IPv4 only".to_string(),
            "-6" => "IPv6 only".to_string(),
            "--keys" => "column keys".to_string(),
            _ => flag.trim_start_matches('-').replace('-', " "),
        };
        let value = match (flag, group[1..].join(" ")) {
            (_, v) if v.is_empty() => "on".to_string(),
            ("--keys", v) => if v == "true" { "on" } else { "off" }.to_string(),
            ("--window" | "--span", v) => match v.strip_suffix('s').map(str::parse) {
                Some(Ok(secs)) => crate::cli::format_window_hms(secs),
                _ => v,
            },
            (_, v) => v,
        };
        Some((name, value))
    };
    args.iter().filter_map(pair).collect()
}

/// See `SessionFile::target_key`.
pub fn target_key(targets: &[String]) -> Vec<String> {
    let mut key = targets.to_vec();
    key.sort_unstable();
    key
}

/// A name for a list of targets, and so for every run of them.  No two lists
/// have the same name, or the same targets.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TargetList {
    pub name: String,
    pub targets: Vec<String>,
}

impl TargetList {
    pub fn target_key(&self) -> Vec<String> {
        target_key(&self.targets)
    }
}

/// `targets.json`: every named target list.
#[derive(Serialize, Deserialize)]
struct TargetsFile {
    version: u32,
    lists: Vec<TargetList>,
}

const TARGETS_FILE: &str = "targets.json";
const TARGETS_VERSION: u32 = 1;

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
    /// The port probed, if any: `mode_label` only has it when it's shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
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
    /// Absent, like `bytes`, in sessions saved before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub losses: Option<LossData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<ByteData>,
}

/// How a target's lost probes were spread over the run.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LossData {
    /// Runs of lost probes.
    pub events: u32,
    /// Runs long enough to count as an outage.
    pub outages: u32,
    /// Probes lost in a row when the run was saved; 0 if it was replying.
    pub streak: u32,
    /// ISO 8601 UTC.
    pub last_at: Option<String>,
    /// ISO 8601 UTC.
    pub last_outage_at: Option<String>,
}

/// What a target's probes sent and received (see `probe::Traffic`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ByteData {
    pub sent: u64,
    pub received: u64,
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
    /// What became of the name, if the user should know: shown at exit.
    pub notice: RefCell<Option<String>>,
}

/// Runtime display state that lives outside `Args` in the app loop.
pub struct RuntimeSettings {
    pub view: ViewMode,
    pub sort: SortMode,
    pub keys: bool,
}

impl SessionCtx {
    /// A run of its own, in a new file.  `name` is for its targets, from
    /// --name.
    pub fn new(enabled: bool, name: Option<String>) -> Self {
        let started_at_ms = epoch_ms();
        SessionCtx {
            enabled,
            name,
            hidden: false,
            path: run_path(&sessions_dir(), started_at_ms),
            started_at_ms,
            notice: RefCell::new(None),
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

    /// The command that prints this run's summary from its saved session -
    /// `vlat --summary`, with the name for a named session - or `None` when
    /// this run isn't being saved (`--no-save`, an unnamed `--demo`).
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
        let file = self.snapshot(args, rt, states, mode_labels);
        let is_new = !self.path.exists();
        if let Err(e) = write_atomic(&self.path, &file) {
            crate::logfile::write(&format!("session: save failed: {}", e));
            return false;
        }
        // Once a run: the name may be changed while it's running, and rotating
        // reads every session.
        if is_new {
            let dir = self.path.parent().unwrap_or(Path::new("."));
            self.settle_name(dir, &file.targets);
            rotate(dir);
        }
        true
    }

    /// The run so far, as it's saved.
    pub fn snapshot(
        &self,
        args: &Args,
        rt: &RuntimeSettings,
        states: &[TargetState],
        mode_labels: &[String],
    ) -> SessionFile {
        SessionFile {
            version: SESSION_VERSION,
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
        }
    }

    /// Gives the run's targets its name, if it has one.
    fn settle_name(&self, dir: &Path, targets: &[String]) {
        let Some(name) = &self.name else { return };
        let notice = match name_targets(dir, name, targets) {
            Ok(None) => return,
            Ok(Some(notice)) => notice,
            Err(e) => format!("couldn't save the name '{name}': {e}"),
        };
        crate::logfile::write(&format!("session: {notice}"));
        self.notice.replace(Some(notice));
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

/// The file for a run started at `ms`.
fn run_path(dir: &Path, ms: u64) -> PathBuf {
    dir.join(format!("auto-{}.json", filename_stamp(ms)))
}

/// Whether two names are the same but for case and punctuation, so that
/// "My home" can be typed as my-home.
fn same_name(a: &str, b: &str) -> bool {
    let words = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let key = words(a);
    a == b || (!key.is_empty() && key == words(b))
}

pub fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Filesystem-safe ISO 8601 basic-format stamp for session filenames,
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
    #[error("'{}' was saved by a newer vlat (version {version})", .path.display())]
    TooNew { path: PathBuf, version: u32 },
    #[error("other targets are already named '{0}'")]
    NameTaken(String),
}

fn write_atomic(path: &Path, file: &impl Serialize) -> Result<(), SessionError> {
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

/// Delete the runs there's no room for.
fn rotate(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let runs: Vec<(u64, PathBuf)> = entries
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
    if runs.len() <= SESSION_MAX_PER_TARGET_LIST {
        return; // within both limits, whatever their targets
    }
    let named: HashSet<Vec<String>> = match load_target_lists(dir) {
        Ok(lists) => lists.iter().map(TargetList::target_key).collect(),
        Err(e) => {
            // Better too many than to lose a named list's.
            crate::logfile::write(&format!("session: not rotating: {e}"));
            return;
        }
    };
    let runs = runs
        .into_iter()
        .map(|(mtime, p)| {
            // One that can't be read counts as a target list of its own.
            let key = load_session(&p).map_or_else(
                |_| vec![p.to_string_lossy().into_owned()],
                |s| s.target_key(),
            );
            (mtime, key, p)
        })
        .collect();
    for p in surplus(runs, &named) {
        let _ = std::fs::remove_file(p);
    }
}

/// Which of these (mtime, target key, path) sessions to drop: all but the
/// newest few for each `named` target list and the most recent others.
fn surplus(
    mut sessions: Vec<(u64, Vec<String>, PathBuf)>,
    named: &HashSet<Vec<String>>,
) -> Vec<PathBuf> {
    sessions.sort_by_key(|e| std::cmp::Reverse(e.0)); // newest first
    let mut kept: HashMap<Vec<String>, usize> = HashMap::new();
    let mut unnamed_lists = 0;
    let mut drop = Vec::new();
    for (_, key, path) in sessions {
        let is_named = named.contains(&key);
        match kept.get_mut(&key) {
            Some(n) if *n < SESSION_MAX_PER_TARGET_LIST => *n += 1,
            None if is_named || unnamed_lists < SESSION_MAX_TARGET_LISTS => {
                unnamed_lists += usize::from(!is_named);
                kept.insert(key, 1);
            }
            _ => drop.push(path),
        }
    }
    drop
}

fn target_data_from(s: &TargetState, mode_label: &str) -> TargetData {
    TargetData {
        label: s.label.clone(),
        custom_label: s.custom_label,
        mode_label: mode_label.to_string(),
        port: s.port,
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
        losses: Some(LossData {
            events: s.drop_events,
            outages: s.outages,
            streak: s.cur_drop_streak,
            last_at: s.last_drop_ms.map(epoch_ms_to_iso),
            last_outage_at: s.last_outage_ms.map(epoch_ms_to_iso),
        }),
        bytes: Some(ByteData {
            sent: s.bytes_sent,
            received: s.bytes_received,
        }),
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

/// All readable runs, newest first.  Unparseable files are skipped.
pub fn list_sessions() -> Vec<(PathBuf, SessionFile)> {
    let Ok(entries) = std::fs::read_dir(sessions_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, SessionFile)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") || p.ends_with(TARGETS_FILE) {
                return None;
            }
            let s = load_session(&p).ok()?;
            Some((p, s))
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.1.saved_at_ms()));
    out
}

/// The target list called `name`, and its latest run if any is saved.
#[allow(clippy::type_complexity)]
pub fn find_by_name(
    name: &str,
) -> Result<Option<(TargetList, Option<(PathBuf, SessionFile)>)>, SessionError> {
    let runs = list_sessions();
    let mut lists = load_target_lists(&sessions_dir())?;
    let Some(i) = find_list(&lists, name) else {
        return Ok(None);
    };
    let list = lists.swap_remove(i);
    let key = list.target_key();
    let latest = runs
        .into_iter()
        .find(|(_, s)| !s.hidden && s.target_key() == key);
    Ok(Some((list, latest)))
}

// ── names ────────────────────────────────────────────────────────────────────

/// The exact name, else one that's the same but for case and punctuation.
fn find_list(lists: &[TargetList], name: &str) -> Option<usize> {
    let exact = lists.iter().position(|l| l.name == name);
    exact.or_else(|| lists.iter().position(|l| same_name(&l.name, name)))
}

/// Every named target list.
pub fn load_target_lists(dir: &Path) -> Result<Vec<TargetList>, SessionError> {
    let path = dir.join(TARGETS_FILE);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(SessionError::Read { path, error }),
    };
    let file: TargetsFile = match serde_json::from_str(&content) {
        Ok(file) => file,
        Err(error) => return Err(SessionError::Parse { path, error }),
    };
    if file.version > TARGETS_VERSION {
        let version = file.version;
        return Err(SessionError::TooNew { path, version });
    }
    // Each list has one name, also if the file was edited by hand.
    let mut lists = file.lists;
    let mut seen = HashSet::new();
    lists.retain(|l| seen.insert(l.target_key()));
    Ok(lists)
}

/// Changes the named target lists on disk, unless `change` fails or they can't
/// be read: a damaged file is left for the user to fix, not replaced.  Returns
/// the lists as they are now, and what `change` did.
fn update_target_lists<T>(
    dir: &Path,
    change: impl FnOnce(&mut Vec<TargetList>) -> Result<T, SessionError>,
) -> Result<(Vec<TargetList>, T), SessionError> {
    std::fs::create_dir_all(dir).map_err(|error| SessionError::CreateDir {
        path: dir.to_path_buf(),
        error,
    })?;
    // Another vlat may be changing them too.  Best effort: not every file
    // system has locks.  Let go when it's dropped.
    let lock = std::fs::File::create(dir.join("targets.lock"));
    let _lock = lock.inspect(|f| drop(f.lock()));
    let before = load_target_lists(dir)?;
    let mut lists = before.clone();
    let done = change(&mut lists)?;
    if lists != before {
        let file = TargetsFile {
            version: TARGETS_VERSION,
            lists,
        };
        write_atomic(&dir.join(TARGETS_FILE), &file)?;
        lists = file.lists;
    }
    Ok((lists, done))
}

/// Makes `name` stand for `targets`, and not any name they had.  Returns what
/// to tell the user, if that changed an earlier name.
fn name_targets(
    dir: &Path,
    name: &str,
    targets: &[String],
) -> Result<Option<String>, SessionError> {
    let key = target_key(targets);
    let (_, notice) = update_target_lists(dir, |lists| {
        let mut notice = Vec::new();
        let renamed = |l: &TargetList| l.target_key() == key && !same_name(&l.name, name);
        if let Some(i) = lists.iter().position(renamed) {
            let old = lists.remove(i).name;
            notice.push(format!("These targets were '{old}', and are now '{name}'."));
        }
        match find_list(lists, name) {
            Some(i) if lists[i].target_key() != key => {
                lists[i].targets = targets.to_vec();
                notice.push(format!(
                    "'{name}' now stands for these targets. \
                     Runs of its old ones are still saved, without the name."
                ));
            }
            Some(_) => {}
            None => lists.push(TargetList {
                name: name.to_string(),
                targets: targets.to_vec(),
            }),
        }
        Ok((!notice.is_empty()).then(|| notice.join(" ")))
    })?;
    Ok(notice)
}

/// Gives `targets` the name `new`, in place of any they had.  Unlike
/// `name_targets` it doesn't take the name from others.  Returns the lists as
/// they are now.
pub fn rename_list(
    dir: &Path,
    new: &str,
    targets: &[String],
) -> Result<Vec<TargetList>, SessionError> {
    let key = target_key(targets);
    let (lists, ()) = update_target_lists(dir, |lists| {
        let taken = |l: &TargetList| same_name(&l.name, new) && l.target_key() != key;
        if lists.iter().any(taken) {
            return Err(SessionError::NameTaken(new.to_string()));
        }
        match lists.iter_mut().find(|l| l.target_key() == key) {
            Some(list) => list.name = new.to_string(),
            None => lists.push(TargetList {
                name: new.to_string(),
                targets: targets.to_vec(),
            }),
        }
        Ok(())
    })?;
    Ok(lists)
}

/// Forgets a name; runs of its targets stay.  Returns the lists left.
pub fn remove_list(dir: &Path, name: &str) -> Result<Vec<TargetList>, SessionError> {
    let (lists, ()) = update_target_lists(dir, |lists| {
        lists.retain(|l| l.name != name);
        Ok(())
    })?;
    Ok(lists)
}

// ── restarting ───────────────────────────────────────────────────────────────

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

    fn temp_dir(what: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vlat-test-{what}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A run in `dir`, as `SessionCtx::new` has it.
    fn ctx(dir: &Path, at: u64, name: Option<&str>) -> SessionCtx {
        SessionCtx {
            enabled: true,
            name: name.map(String::from),
            hidden: false,
            path: run_path(dir, at),
            started_at_ms: at,
            notice: RefCell::new(None),
        }
    }

    fn save(ctx: &SessionCtx, targets: &[&str]) {
        let argv = std::iter::once("vlat").chain(targets.iter().copied());
        let args = <Args as clap::Parser>::parse_from(argv);
        let rt = RuntimeSettings {
            view: ViewMode::List,
            sort: SortMode::None,
            keys: false,
        };
        assert!(ctx.save(&args, &rt, &[], &[]));
    }

    fn files(dir: &Path, prefix: &str) -> usize {
        let names = std::fs::read_dir(dir).unwrap().flatten();
        names
            .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
            .count()
    }

    fn list(name: &str, targets: &[&str]) -> TargetList {
        TargetList {
            name: name.to_string(),
            targets: targets.iter().map(|t| t.to_string()).collect(),
        }
    }

    /// Every run has a file, also one just like another; names are elsewhere.
    #[test]
    fn every_run_is_kept_and_names_are_kept_apart() {
        let dir = temp_dir("runs-kept");
        save(&ctx(&dir, 1, None), &["a", "b"]);
        save(&ctx(&dir, 2, None), &["a", "b"]);
        assert!(load_target_lists(&dir).unwrap().is_empty());
        for at in [3, 4] {
            let c = ctx(&dir, at, Some("home"));
            save(&c, &["b", "a"]);
            assert!(c.notice.borrow().is_none());
        }
        assert_eq!(files(&dir, "auto-"), 4);
        assert_eq!(files(&dir, "named-"), 0);
        assert_eq!(
            load_target_lists(&dir).unwrap(),
            [list("home", &["b", "a"])]
        );
        let run = std::fs::read_to_string(run_path(&dir, 3)).unwrap();
        assert!(!run.contains("home"), "{run}");

        // With other targets the name moves to them, and says so; its old runs
        // stay.
        let c = ctx(&dir, 5, Some("Home"));
        save(&c, &["c"]);
        assert!(c
            .notice
            .borrow()
            .as_ref()
            .unwrap()
            .contains("now stands for"));
        assert_eq!(load_target_lists(&dir).unwrap(), [list("home", &["c"])]);
        assert_eq!(files(&dir, "auto-"), 5);

        // Another name for the same targets replaces it, and says so too.
        let c = ctx(&dir, 6, Some("work"));
        save(&c, &["c"]);
        let notice = c.notice.take().unwrap();
        assert_eq!(notice, "These targets were 'home', and are now 'work'.");
        assert_eq!(load_target_lists(&dir).unwrap(), [list("work", &["c"])]);

        // Saving again doesn't bring back a name removed meanwhile.
        remove_list(&dir, "work").unwrap();
        save(&c, &["c"]);
        assert!(load_target_lists(&dir).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn each_list_has_one_name_and_each_name_one_list() {
        let dir = temp_dir("names");
        let t = |t: &str| [t.to_string()];
        rename_list(&dir, "home", &t("a")).unwrap();
        rename_list(&dir, "work", &t("b")).unwrap();
        // A name that others have is refused, in any spelling.
        for targets in [t("b"), t("c")] {
            let e = rename_list(&dir, "HOME", &targets);
            assert!(matches!(e, Err(SessionError::NameTaken(_))));
        }
        let lists = rename_list(&dir, "Home", &t("a")).unwrap();
        assert_eq!(lists, [list("Home", &["a"]), list("work", &["b"])]);
        // --name takes it anyway, and the name the targets had goes.
        let notice = name_targets(&dir, "home", &t("b")).unwrap().unwrap();
        assert!(notice.contains("were 'work'") && notice.contains("now stands for"));
        assert_eq!(load_target_lists(&dir).unwrap(), [list("Home", &["b"])]);
        assert!(remove_list(&dir, "Home").unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_damaged_targets_file_is_left_alone() {
        let dir = temp_dir("damaged");
        let path = dir.join(TARGETS_FILE);
        for bad in ["{oops", r#"{"version":99,"lists":[]}"#] {
            std::fs::write(&path, bad).unwrap();
            let c = ctx(&dir, 1, Some("home"));
            std::fs::remove_file(&c.path).ok();
            save(&c, &["a"]);
            assert!(c
                .notice
                .borrow()
                .as_ref()
                .unwrap()
                .contains("couldn't save"));
            assert!(rename_list(&dir, "x", &[]).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rotation_limits_target_lists_and_sessions_for_each() {
        let entry = |at: u64, key: &str| {
            let path = PathBuf::from(format!("{key}-{at}"));
            (at, vec![key.to_string()], path)
        };
        let none = HashSet::new();
        let (lists, each) = (
            SESSION_MAX_TARGET_LISTS as u64,
            SESSION_MAX_PER_TARGET_LIST as u64,
        );
        // One list run many times doesn't push the others out.
        let busy = 1000..1000 + each + 5;
        let mut sessions: Vec<_> = busy.map(|at| entry(at, "busy")).collect();
        sessions.extend((1..lists).map(|at| entry(at, &format!("list{at}"))));
        let mut dropped = surplus(sessions.clone(), &none);
        dropped.sort();
        let oldest: Vec<_> = (1000..1005).map(|at| entry(at, "busy").2).collect();
        assert_eq!(dropped, oldest);
        // One list too many does push the oldest one out, unless it's named.
        sessions.push(entry(2000, "new"));
        let first = entry(1, "list1");
        assert!(surplus(sessions.clone(), &none).contains(&first.2));
        let named = HashSet::from([first.1]);
        let mut dropped = surplus(sessions, &named);
        dropped.sort();
        assert_eq!(dropped, oldest);
    }

    /// Restarting with targets typed on the CLI must use only those targets -
    /// clap concatenates positional lists, so without this rule the saved
    /// targets would silently merge into whatever the user just typed.
    #[test]
    fn restart_argv_lets_cli_targets_replace_saved_ones() {
        use clap::CommandFactory;
        let sess = SessionFile {
            version: SESSION_VERSION,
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
    fn names_match_but_for_case_and_punctuation() {
        assert!(same_name("My  Home!", "my-home"));
        assert!(same_name("!!", "!!") && !same_name("!!", "??"));
        assert!(!same_name("home", "homes") && !same_name("日本", "東京"));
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
        let mut src = make_state_with_data();
        src.last_drop_ms = Some(1_000);
        (src.bytes_sent, src.bytes_received) = (48, 40);
        let file = SessionFile {
            version: SESSION_VERSION,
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
        let losses = LossData {
            events: 1,
            outages: 0,
            streak: 1,
            last_at: Some("1970-01-01T00:00:01.000Z".to_string()),
            last_outage_at: None,
        };
        assert_eq!(back.target_data[0].losses, Some(losses));
        let bytes = ByteData {
            sent: 48,
            received: 40,
        };
        assert_eq!(back.target_data[0].bytes, Some(bytes));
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
        assert_eq!((d.losses, d.bytes), (None, None));
    }

    #[test]
    fn restart_command_quotes_and_joins() {
        let file = SessionFile {
            version: SESSION_VERSION,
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
            notice: RefCell::new(None),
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
