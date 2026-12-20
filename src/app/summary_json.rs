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

//! `--summary-json`: what full stats shows (see `full_stats`), as JSON, for a
//! run in progress or a saved one. Both come from a `SessionFile`, so they have
//! the same fields.
//!
//! Every field is always there. It's null where there's nothing to say: no
//! replies, or an older version didn't save it. Everything is over the whole
//! run, whatever the `-w` window.

use std::io::{self, Write};

use serde::Serialize;

use super::full_stats::distribution;
use super::saved_target_state;
use super::summary::summary_label;
use crate::constants::GRADE_OUTAGE_MIN_DROPS;
use crate::session::{SessionFile, TargetData};
use crate::ui::status_text::{run_quality_cell, QualityCell};

#[derive(Serialize)]
struct Run {
    vlat_version: &'static str,
    /// The name of its targets.
    name: Option<String>,
    started_at: String,
    /// Null while it's running.
    ended_at: Option<String>,
    /// When these stats are from.
    updated_at: String,
    duration_secs: f64,
    totals: Totals,
    targets: Vec<Target>,
}

#[derive(Serialize)]
struct Totals {
    targets: usize,
    probes: Probes,
    loss_events: Option<u64>,
    outages: Option<u64>,
    bytes: Bytes,
}

#[derive(Serialize)]
struct Target {
    label: String,
    mode: Option<String>,
    address: Option<String>,
    port: Option<u16>,
    /// What an exec target runs.
    command: Option<String>,
    address_changes: u32,
    /// "up", "losing" (its last probes were lost) or "down" (in an outage).
    status: Option<&'static str>,
    /// The whole run's, in a word.
    quality: Option<String>,
    probes: Probes,
    losses: Losses,
    bytes: Bytes,
    latency_ms: Latency,
    jitter_ms: Jitter,
    rtt_distribution: Option<Vec<Range>>,
}

#[derive(Serialize)]
struct Probes {
    sent: u64,
    received: u64,
    lost: u64,
    loss_pct: Option<f64>,
    duplicates: u64,
    duplicate_pct: Option<f64>,
}

#[derive(Serialize)]
struct Losses {
    events: Option<u32>,
    outages: Option<u32>,
    longest_streak: u32,
    current_streak: Option<u32>,
    last_loss_at: Option<String>,
    last_outage_at: Option<String>,
}

#[derive(Serialize)]
struct Bytes {
    sent: Option<u64>,
    received: Option<u64>,
}

#[derive(Serialize)]
struct Latency {
    min: Option<f64>,
    avg: Option<f64>,
    max: Option<f64>,
    p01: Option<f64>,
    p10: Option<f64>,
    p50: Option<f64>,
    p90: Option<f64>,
    p95: Option<f64>,
    p99: Option<f64>,
    stddev: Option<f64>,
    cv_pct: Option<f64>,
    mtr: Option<f64>,
    srtt: Option<f64>,
}

#[derive(Serialize)]
struct Jitter {
    avg: Option<f64>,
    p50: Option<f64>,
    p95: Option<f64>,
    p99: Option<f64>,
    max: Option<f64>,
    /// Median jitter as a share of the median RTT.
    relative_pct: Option<f64>,
}

#[derive(Serialize)]
struct Range {
    from_ms: f64,
    to_ms: f64,
    count: u64,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

impl Probes {
    fn new(sent: u64, lost: u64, duplicates: u64) -> Self {
        let pct = |n: u64| (sent > 0).then(|| round3(n as f64 / sent as f64 * 100.0));
        Self {
            sent,
            received: sent.saturating_sub(lost),
            lost,
            loss_pct: pct(lost),
            duplicates,
            duplicate_pct: pct(duplicates),
        }
    }
}

fn target(d: &TargetData, warn_rtt: Option<f64>) -> Target {
    let s = saved_target_state(d);
    let (mode, label_port) = match d.mode_label.split_once(':') {
        Some((mode, port)) => (mode, port.parse().ok()),
        None => (d.mode_label.as_str(), None),
    };
    let is_exec = mode == "exec";
    let losses = d.losses.as_ref();
    let bytes = d.bytes.filter(|_| !is_exec); // what a command sends isn't known
    let replied = s.life_replies() > 0;
    let rtt = |v: f64| replied.then(|| round3(v));
    let rtts = |pct: f64| (!d.rtt_hist.is_empty()).then(|| round3(d.rtt_hist.percentile(pct)));
    let jitters =
        |pct: f64| (!d.jitter_hist.is_empty()).then(|| round3(d.jitter_hist.percentile(pct)));
    let quality = run_quality_cell(&s, warn_rtt);
    Target {
        label: summary_label(&s),
        mode: (!mode.is_empty()).then(|| mode.to_string()),
        address: d.addr.clone().filter(|_| !is_exec),
        port: d.port.or(label_port),
        command: is_exec.then(|| d.exec_cmd.clone()),
        address_changes: d.ip_changes,
        status: losses.filter(|_| d.total_sent > 0).map(|l| match l.streak {
            0 => "up",
            n if n < GRADE_OUTAGE_MIN_DROPS => "losing",
            _ => "down",
        }),
        quality: (quality != QualityCell::NoData).then(|| quality.text(true)),
        probes: Probes::new(d.total_sent, d.drops.into(), d.dups.into()),
        losses: Losses {
            events: losses.map(|l| l.events),
            outages: losses.map(|l| l.outages),
            longest_streak: d.max_drop_streak,
            current_streak: losses.map(|l| l.streak),
            last_loss_at: losses.and_then(|l| l.last_at.clone()),
            last_outage_at: losses.and_then(|l| l.last_outage_at.clone()),
        },
        bytes: Bytes {
            sent: bytes.map(|b| b.sent),
            received: bytes.map(|b| b.received),
        },
        latency_ms: Latency {
            min: rtt(s.life_min()),
            avg: rtt(s.avg_latency()),
            max: rtt(s.life_max()),
            p01: rtts(0.01),
            p10: rtts(0.10),
            p50: (!d.rtt_hist.is_empty()).then(|| round3(d.rtt_hist.median())),
            p90: rtts(0.90),
            p95: rtts(0.95),
            p99: rtts(0.99),
            stddev: rtt(s.life_stddev()),
            cv_pct: rtt(s.life_cv()),
            mtr: s.life_mtr().map(round3),
            srtt: rtt(s.srtt),
        },
        jitter_ms: Jitter {
            avg: (s.jitter_count > 0).then(|| round3(s.avg_jitter())),
            p50: (!d.jitter_hist.is_empty()).then(|| round3(d.jitter_hist.median())),
            p95: jitters(0.95),
            p99: jitters(0.99),
            max: jitters(1.0),
            relative_pct: s.life_jitter_pct().map(round3),
        },
        rtt_distribution: (!d.rtt_hist.is_empty()).then(|| {
            distribution(&d.rtt_hist)
                .into_iter()
                .map(|(from_ms, to_ms, count)| Range {
                    from_ms,
                    to_ms,
                    count,
                })
                .collect()
        }),
    }
}

/// `run`, whose targets are called `name`, as JSON.
pub(super) fn to_json(
    run: &SessionFile,
    name: Option<String>,
    running: bool,
) -> io::Result<String> {
    let data = &run.target_data;
    let warn_rtt = run.warn_rtt();
    let sum = |f: fn(&TargetData) -> u64| data.iter().map(f).sum::<u64>();
    // Null unless it's known for all of them.
    let all = |f: fn(&TargetData) -> Option<u64>| data.iter().map(f).sum::<Option<u64>>();
    let ms = run.saved_at_ms().saturating_sub(run.started_at_ms());
    let json = Run {
        vlat_version: env!("CARGO_PKG_VERSION"),
        name,
        started_at: run.started_at.clone(),
        ended_at: (!running).then(|| run.saved_at.clone()),
        updated_at: run.saved_at.clone(),
        duration_secs: ms as f64 / 1000.0,
        totals: Totals {
            targets: data.len(),
            probes: Probes::new(
                sum(|d| d.total_sent),
                sum(|d| d.drops.into()),
                sum(|d| d.dups.into()),
            ),
            loss_events: all(|d| d.losses.as_ref().map(|l| l.events.into())),
            outages: all(|d| d.losses.as_ref().map(|l| l.outages.into())),
            bytes: Bytes {
                sent: all(|d| d.bytes.map(|b| b.sent)),
                received: all(|d| d.bytes.map(|b| b.received)),
            },
        },
        targets: data.iter().map(|d| target(d, warn_rtt)).collect(),
    };
    serde_json::to_string_pretty(&json).map_err(io::Error::other)
}

/// Print a saved run's summary as JSON.
pub fn print_saved_json(run: &SessionFile) -> io::Result<()> {
    print_json(&to_json(run, run.targets_name(), false)?)
}

/// Print `json` to stdout.  It's fine if nobody's reading.
pub(super) fn print_json(json: &str) -> io::Result<()> {
    let mut out = io::stdout();
    match writeln!(out, "{json}").and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e),
        _ => Ok(()),
    }
}

/// Write `json` to `path`, atomically (write to a sibling `.tmp` file, then
/// rename over the target) so a reader never sees a half-written file even if
/// it polls mid-write.
pub(super) fn write_file(path: &str, json: &str) -> io::Result<()> {
    let tmp_path = format!("{path}.tmp");
    std::fs::write(&tmp_path, json)?;
    std::fs::rename(&tmp_path, path)
}

#[cfg(test)]
mod tests {
    use super::super::full_stats::tests::{data, old, run};
    use super::*;
    use serde_json::{json, Value};

    fn parse(data: Vec<TargetData>, running: bool) -> Value {
        let json = to_json(&run(data), Some("home".to_string()), running).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn it_has_what_full_stats_has() {
        let mut d = data("a", "tcp");
        d.port = Some(443);
        let v = parse(vec![d, data("b", "icmp")], false);
        for (path, want) in [
            ("/name", json!("home")),
            ("/started_at", json!("2026-12-20T14:02:11.000Z")),
            ("/ended_at", json!("2026-12-20T16:16:11.000Z")),
            ("/duration_secs", json!(8040.0)),
            ("/totals/targets", json!(2)),
            ("/totals/probes/sent", json!(200)),
            ("/totals/probes/loss_pct", json!(4.0)),
            ("/totals/outages", json!(2)),
            ("/totals/bytes/sent", json!(12_800)),
            ("/targets/0/mode", json!("tcp")),
            ("/targets/0/port", json!(443)),
            ("/targets/0/address", json!("192.0.2.1")),
            ("/targets/0/command", json!(null)),
            ("/targets/0/status", json!("down")),
            ("/targets/0/quality", json!("spiky")),
            ("/targets/0/probes/received", json!(96)),
            ("/targets/0/losses/events", json!(2)),
            ("/targets/0/losses/current_streak", json!(3)),
            (
                "/targets/0/losses/last_loss_at",
                json!("2026-12-20T15:41:07.000Z"),
            ),
            ("/targets/0/bytes/received", json!(6_144)),
            ("/targets/0/latency_ms/p99", json!(250.0)),
            ("/targets/0/jitter_ms/p50", json!(1.0)),
            (
                "/targets/0/rtt_distribution/0",
                json!({"from_ms": 10.0, "to_ms": 11.0, "count": 24}),
            ),
            ("/targets/1/port", json!(null)),
        ] {
            assert_eq!(v.pointer(path), Some(&want), "{path}");
        }
        // Until it ends, it says so.
        let v = parse(vec![data("a", "icmp")], true);
        assert!(v["ended_at"].is_null() && v["updated_at"].is_string());
    }

    #[test]
    fn whats_unknown_is_null_but_there() {
        /// The paths of every field.
        fn fields(v: &Value, at: &str, out: &mut Vec<String>) {
            if let Value::Object(map) = v {
                for (k, v) in map {
                    out.push(format!("{at}/{k}"));
                    fields(v, &format!("{at}/{k}"), out);
                }
            }
        }
        let of = |v: &Value| {
            let mut out = Vec::new();
            fields(&v["targets"][0], "", &mut out);
            out
        };
        let full = parse(vec![data("a", "tcp:8443")], false);
        let older = parse(vec![old(data("a", "tcp:8443"))], false);
        assert_eq!(of(&full), of(&older));
        let t = &older["targets"][0];
        assert_eq!(
            (&t["port"], &t["latency_ms"]["max"]),
            (&json!(8443), &json!(250.0))
        );
        assert!(older["totals"]["outages"].is_null() && t["status"].is_null());
        assert!(t["latency_ms"]["p50"].is_null() && t["rtt_distribution"].is_null());

        let mut d = data("a", "icmp");
        (d.drops, d.jitter_count) = (100, 0);
        (d.lifetime_min, d.lifetime_max) = (f64::MAX, f64::MIN);
        (d.latency_sum, d.srtt) = (0.0, 0.0);
        (d.rtt_hist, d.jitter_hist) = Default::default();
        let t = &parse(vec![d], false)["targets"][0];
        for part in ["latency_ms", "jitter_ms"] {
            let values = t[part].as_object().unwrap().values();
            assert!(values.into_iter().all(Value::is_null), "{}", t[part]);
        }
        assert_eq!(t["probes"]["loss_pct"], json!(100.0));
    }

    #[test]
    fn exec_has_its_command_but_no_address_or_bytes() {
        let t = &parse(vec![data("a", "exec")], false)["targets"][0];
        assert_eq!(t["command"], json!("./check.sh"));
        assert!(t["address"].is_null() && t["bytes"]["sent"].is_null());
    }
}
