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

//! The full stats of a saved run (`vlat --full-stats`, the welcome dialog's
//! "Print full stats and exit"): everything recorded about each target, one
//! block per target, whatever columns are on. Zeros are shown; what a target
//! has no data for is a dash, and what an older version didn't save says so.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::summary::{fmt_duration, line_to_ansi, summary_label, summary_width, SUMMARY_DASH};
use super::{fmt_thousands, saved_target_state};
use crate::cli::Args;
use crate::constants::GRADE_OUTAGE_MIN_DROPS;
use crate::hist::LogHistogram;
use crate::output::{epoch_ms_to_iso, iso_to_epoch_ms};
use crate::session::{SessionFile, TargetData};
use crate::state::TargetState;
use crate::ui::status_text::run_quality_cell;
use crate::ui::widgets::run_quality_span;
use crate::ui::{fmt_cv, fmt_jitpct, fmt_loss_col, fmt_rtt};

/// Widest the output gets, and its width when it isn't going to a terminal.
const MAX_W: usize = 80;
const NOT_RECORDED: &str = "not recorded";
/// Most rows in the RTT distribution.
const DIST_ROWS: usize = 10;
const BAR_W: usize = 30;

/// Prints everything recorded about a saved run. `name` is its targets'.
pub fn print_full_stats(sess: &SessionFile, name: Option<&str>, args: &Args) {
    if sess.target_data.is_empty() {
        println!("vlat: the run has no recorded probe data");
        return;
    }
    let width = summary_width().unwrap_or(MAX_W).min(MAX_W);
    for line in full_stats_lines(sess, name, args, width) {
        println!(
            "{}",
            line_to_ansi(&line, args.colorless(), args.theme.light)
        );
    }
}

/// A label and its value.
type Pair = (&'static str, Span<'static>);

fn full_stats_lines(
    sess: &SessionFile,
    name: Option<&str>,
    args: &Args,
    width: usize,
) -> Vec<Line<'static>> {
    let out = Out { args, width };
    let mut lines = vec![Line::from(vec![
        Span::styled(
            "vlat:",
            Style::default().fg(args.theme.c(args.theme.xaxis_dim)),
        ),
        Span::raw(" full stats"),
        Span::styled(name.map_or(String::new(), |n| format!("  {n}")), bold()),
    ])];
    let ran = sess.saved_at_ms().saturating_sub(sess.started_at_ms()) / 1000;
    out.grid(
        &mut lines,
        2,
        false,
        vec![
            ("started", Span::raw(date(&sess.started_at))),
            ("saved", Span::raw(date(&sess.saved_at))),
            ("ran", Span::raw(fmt_duration(ran))),
            ("targets", Span::raw(sess.target_data.len().to_string())),
        ],
    );
    let many = sess.target_data.len() > 1;
    for (i, d) in sess.target_data.iter().enumerate() {
        let color = if many {
            args.theme.c(args.theme.target_color(i))
        } else {
            args.theme.hostname
        };
        let state = saved_target_state(d);
        out.rule(&mut lines, &summary_label(&state), bold().fg(color));
        out.target(&mut lines, d, &state);
    }
    if many {
        out.rule(&mut lines, "All targets", bold());
        out.totals(&mut lines, &sess.target_data);
    }
    lines
}

fn bold() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

/// "2026-07-03 18:12:54 UTC" from ISO 8601 UTC.
fn date(iso: &str) -> String {
    let Some(ms) = iso_to_epoch_ms(iso) else {
        return iso.to_string();
    };
    format!("{} UTC", epoch_ms_to_iso(ms)[..19].replace('T', " "))
}

/// "9 (0.11%)"
fn count_of(n: u64, of: u64) -> String {
    let pct = n as f64 / of.max(1) as f64 * 100.0;
    format!("{} ({})", fmt_thousands(n), fmt_loss_col(Some(pct)))
}

/// Writes the parts of the output to fit `width`.
struct Out<'a> {
    args: &'a Args,
    width: usize,
}

impl Out<'_> {
    fn dash(&self) -> Span<'static> {
        let dash = if self.args.ascii { "-" } else { SUMMARY_DASH };
        Span::styled(dash, dim())
    }

    /// Milliseconds, or a dash without `has` data. Unlike in a column, 0 is a
    /// real value here.
    fn ms(&self, has: bool, v: f64) -> Span<'static> {
        match (has, v > 0.0) {
            (false, _) => self.dash(),
            (_, false) => Span::raw("0.00"),
            _ => Span::raw(fmt_rtt(v)),
        }
    }

    /// `value`, or that it wasn't recorded.
    fn recorded(&self, value: Option<String>) -> Span<'static> {
        value.map_or(Span::styled(NOT_RECORDED, dim()), Span::raw)
    }

    /// Losses in the theme's color, when there are any.
    fn lost(&self, n: u64, text: String) -> Span<'static> {
        if n == 0 {
            return Span::raw(text);
        }
        let theme = &self.args.theme;
        Span::styled(text, Style::default().fg(theme.c(theme.drop_marker)))
    }

    /// A blank line and a rule with `title` in it.
    fn rule(&self, lines: &mut Vec<Line<'static>>, title: &str, style: Style) {
        let ch = if self.args.ascii { "-" } else { "\u{2501}" };
        let title = Span::styled(title.to_string(), style);
        let rest = self.width.saturating_sub(title.width() + 4);
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", ch.repeat(2)), dim()),
            title,
            Span::styled(format!(" {}", ch.repeat(rest)), dim()),
        ]));
    }

    fn section(&self, lines: &mut Vec<Line<'static>>, title: &'static str) {
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(title, bold()),
        ]));
    }

    /// Label and value pairs in up to `cols` aligned columns, fewer if they
    /// don't fit. `right` lines up the values' right edges.
    fn grid(&self, lines: &mut Vec<Line<'static>>, cols: usize, right: bool, pairs: Vec<Pair>) {
        const INDENT: usize = 4;
        const GAP: usize = 4;
        let widths = |cols: usize| -> Vec<(usize, usize)> {
            let widest = |c: usize, w: fn(&Pair) -> usize| {
                pairs.iter().skip(c).step_by(cols).map(w).max().unwrap_or(0)
            };
            (0..cols)
                .map(|c| (widest(c, |p| p.0.len()), widest(c, |p| p.1.width())))
                .collect()
        };
        let total = |w: &[(usize, usize)]| {
            INDENT + GAP * (w.len() - 1) + w.iter().map(|(l, v)| l + 2 + v).sum::<usize>()
        };
        let cols = (2..=cols)
            .rev()
            .find(|&c| total(&widths(c)) <= self.width)
            .unwrap_or(1);
        let widths = widths(cols);
        for row in pairs.chunks(cols) {
            let mut spans = vec![Span::raw(" ".repeat(INDENT))];
            for (c, (label, value)) in row.iter().enumerate() {
                let (label_w, value_w) = widths[c];
                let pad = " ".repeat(value_w - value.width());
                spans.push(Span::styled(format!("{label:<label_w$}  "), dim()));
                if right {
                    spans.push(Span::raw(pad));
                    spans.push(value.clone());
                } else {
                    spans.push(value.clone());
                    if c + 1 < row.len() {
                        spans.push(Span::raw(pad));
                    }
                }
                if c + 1 < row.len() {
                    spans.push(Span::raw(" ".repeat(GAP)));
                }
            }
            lines.push(Line::from(spans));
        }
    }

    fn note(&self, lines: &mut Vec<Line<'static>>, text: &'static str) {
        lines.push(Line::from(Span::styled(format!("    {text}"), dim())));
    }

    fn target(&self, lines: &mut Vec<Line<'static>>, d: &TargetData, s: &TargetState) {
        let theme = &self.args.theme;
        let is_exec = d.mode_label.split(':').next() == Some("exec");
        let mode = if d.mode_label.is_empty() {
            self.recorded(None)
        } else {
            Span::raw(d.mode_label.clone())
        };
        let mut about = vec![("probe", mode)];
        if is_exec {
            about.push(("command", Span::raw(d.exec_cmd.clone())));
        } else {
            let addr = d.addr.clone().map_or(self.dash(), Span::raw);
            about.push(("address", addr));
            let changes = Span::raw(fmt_thousands(d.ip_changes.into()));
            about.push(("address changes", changes));
        }
        let quality = run_quality_cell(s, self.args.warn_rtt);
        let quality = run_quality_span(quality, self.args.ascii, theme);
        about.push(("quality", quality));
        self.grid(lines, 1, false, about);

        self.section(lines, "Delivery");
        self.grid(lines, 2, false, self.delivery(d, s, is_exec));
        self.grid(lines, 2, false, self.last_losses(d));

        let replied = s.life_replies() > 0;
        let hist = &d.rtt_hist;
        self.section(lines, "Latency (ms)");
        let mut latency = vec![
            ("min", self.ms(replied, s.life_min())),
            ("avg", self.ms(replied, s.avg_latency())),
            ("max", self.ms(replied, s.life_max())),
        ];
        // Without replies these are dashes; without a histogram, left out.
        if !hist.is_empty() || !replied {
            latency.extend([
                ("p01", self.ms(replied, hist.percentile(0.01))),
                ("p10", self.ms(replied, hist.percentile(0.10))),
                ("p50", self.ms(replied, hist.median())),
                ("p90", self.ms(replied, hist.percentile(0.90))),
                ("p95", self.ms(replied, hist.percentile(0.95))),
                ("p99", self.ms(replied, hist.percentile(0.99))),
            ]);
        }
        let cv = if replied {
            Span::raw(fmt_cv(s.life_cv()))
        } else {
            self.dash()
        };
        latency.extend([
            ("std", self.ms(replied, s.life_stddev())),
            ("cv", cv),
            ("mtr", self.ms(replied, s.life_mtr().unwrap_or(0.0))),
            ("srtt", self.ms(replied, s.srtt)),
        ]);
        self.grid(lines, 3, true, latency);

        let jittered = s.jitter_count > 0;
        let hist = &d.jitter_hist;
        self.section(lines, "Jitter (ms)");
        let mut jitter = vec![("avg", self.ms(jittered, s.avg_jitter()))];
        if !hist.is_empty() || !jittered {
            let pct = s.life_jitter_pct();
            let pct = pct.map_or(self.dash(), |_| Span::raw(fmt_jitpct(pct)));
            jitter.extend([
                ("p50", self.ms(jittered, hist.median())),
                ("p95", self.ms(jittered, hist.percentile(0.95))),
                ("p99", self.ms(jittered, hist.percentile(0.99))),
                ("max", self.ms(jittered, hist.percentile(1.0))),
                ("jitpct", pct),
            ]);
        }
        self.grid(lines, 3, true, jitter);

        self.section(lines, "RTT distribution (ms)");
        if !replied {
            self.note(lines, "no replies");
        } else if d.rtt_hist.is_empty() {
            self.note(lines, "percentiles and distribution not recorded");
        } else {
            self.distribution(lines, &d.rtt_hist);
        }
    }

    fn delivery(&self, d: &TargetData, s: &TargetState, is_exec: bool) -> Vec<Pair> {
        let losses = d.losses.as_ref();
        let lost = u64::from(d.drops);
        let count = |n: Option<u32>| match n {
            Some(n) => self.lost(n.into(), fmt_thousands(n.into())),
            None => self.recorded(None),
        };
        let at_exit = match losses.map(|l| l.streak) {
            None => self.recorded(None),
            Some(_) if d.total_sent == 0 => self.dash(),
            Some(0) => Span::raw("up"),
            Some(n) if n >= GRADE_OUTAGE_MIN_DROPS => self.lost(
                1,
                format!("down ({} lost in a row)", fmt_thousands(n.into())),
            ),
            Some(n) => self.lost(1, format!("losing ({n} lost in a row)")),
        };
        let bytes = |n: Option<u64>| match n {
            // Whatever the command sends is its own business.
            _ if is_exec => self.dash(),
            n => self.recorded(n.map(fmt_thousands)),
        };
        vec![
            ("sent", Span::raw(fmt_thousands(d.total_sent))),
            ("received", Span::raw(fmt_thousands(s.life_replies()))),
            ("lost", self.lost(lost, count_of(lost, d.total_sent))),
            (
                "duplicates",
                Span::raw(count_of(d.dups.into(), d.total_sent)),
            ),
            ("loss events", count(losses.map(|l| l.events))),
            ("longest loss", count(Some(d.max_drop_streak))),
            ("outages", count(losses.map(|l| l.outages))),
            ("at exit", at_exit),
            ("bytes sent", bytes(d.bytes.map(|b| b.sent))),
            ("bytes received", bytes(d.bytes.map(|b| b.received))),
        ]
    }

    /// On rows of their own: dates are too wide to line up with counts.
    fn last_losses(&self, d: &TargetData) -> Vec<Pair> {
        let losses = d.losses.as_ref();
        let when = |at: Option<&Option<String>>| match at {
            Some(Some(at)) => Span::raw(date(at)),
            Some(None) => Span::styled("never", dim()),
            None => self.recorded(None),
        };
        vec![
            ("last loss", when(losses.map(|l| &l.last_at))),
            ("last outage", when(losses.map(|l| &l.last_outage_at))),
        ]
    }

    /// One row per range of RTTs that had any, with its share as a bar.
    fn distribution(&self, lines: &mut Vec<Line<'static>>, hist: &LogHistogram) {
        let rows: Vec<(String, f64, u64)> = distribution(hist)
            .into_iter()
            .map(|(lo, hi, n)| (format!("{lo}-{hi}"), lo, n))
            .collect();
        let most = rows.iter().map(|r| r.2).max().unwrap_or(1).max(1);
        let label_w = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
        let count_w = fmt_thousands(most).len();
        // The indent, gaps and percentage around the bar.
        let room = self.width.saturating_sub(4 + label_w + 2 + 2 + count_w + 8);
        let bar_w = room.min(BAR_W);
        let ch = if self.args.ascii { "#" } else { "\u{2588}" };
        for (label, lo, n) in rows {
            let len = (n as f64 / most as f64 * bar_w as f64).round() as usize;
            let len = len.clamp(bar_w.min(1), bar_w);
            let color = self.args.theme.latency_threshold_color(lo);
            let pct = match n as f64 / hist.len() as f64 * 100.0 {
                p if p < 0.1 => "<0.1%".to_string(),
                p => format!("{p:.1}%"),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("    {label:>label_w$}  "), dim()),
                Span::styled(ch.repeat(len), Style::default().fg(color)),
                Span::raw(" ".repeat(bar_w - len + 2)),
                Span::raw(format!("{:>count_w$}", fmt_thousands(n))),
                Span::styled(format!("  {pct:>6}"), dim()),
            ]));
        }
    }

    fn totals(&self, lines: &mut Vec<Line<'static>>, data: &[TargetData]) {
        let sum = |f: fn(&TargetData) -> u64| data.iter().map(f).sum::<u64>();
        let sent = sum(|d| d.total_sent);
        let lost = sum(|d| d.drops.into());
        let dups = sum(|d| d.dups.into());
        // Only known if it is for all of them.
        let all = |f: fn(&TargetData) -> Option<u64>| data.iter().map(f).sum::<Option<u64>>();
        let count = |n: Option<u64>| match n {
            Some(n) => self.lost(n, fmt_thousands(n)),
            None => self.recorded(None),
        };
        let bytes = |n: Option<u64>| self.recorded(n.map(fmt_thousands));
        let pairs = vec![
            ("sent", Span::raw(fmt_thousands(sent))),
            (
                "received",
                Span::raw(fmt_thousands(sent.saturating_sub(lost))),
            ),
            ("lost", self.lost(lost, count_of(lost, sent))),
            ("duplicates", Span::raw(count_of(dups, sent))),
            (
                "loss events",
                count(all(|d| d.losses.as_ref().map(|l| l.events.into()))),
            ),
            (
                "outages",
                count(all(|d| d.losses.as_ref().map(|l| l.outages.into()))),
            ),
            ("bytes sent", bytes(all(|d| d.bytes.map(|b| b.sent)))),
            (
                "bytes received",
                bytes(all(|d| d.bytes.map(|b| b.received))),
            ),
        ];
        self.grid(lines, 2, false, pairs);
    }
}

/// The histogram in (from, to, count) ranges with round bounds, leaving out
/// empty ones: as fine as fits in `DIST_ROWS`.
pub(super) fn distribution(hist: &LogHistogram) -> Vec<(f64, f64, u64)> {
    /// Where each decade is split, finest first.
    const SPLITS: [&[f64]; 4] = [
        &[
            1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.7, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0,
        ],
        &[1.0, 1.2, 1.5, 2.0, 3.0, 5.0, 7.0],
        &[1.0, 2.0, 5.0],
        &[1.0],
    ];
    let mut rows = Vec::new();
    for split in SPLITS {
        // Through text, so that 12 is 12 and not 12.000000000000002.
        let edge = |decade: i32, m: f64| format!("{m}e{decade}").parse().unwrap_or(0.0);
        let mut edges: Vec<f64> = vec![0.0];
        edges.extend((-3..=6).flat_map(|d| split.iter().map(move |&m| edge(d, m))));
        rows.clear();
        for (v, n) in hist.counts() {
            let i = edges.partition_point(|&e| e <= v).clamp(1, edges.len() - 1);
            let (lo, hi) = (edges[i - 1], edges[i]);
            match rows.last_mut() {
                Some((from, _, count)) if *from == lo => *count += n,
                _ => rows.push((lo, hi, n)),
            }
        }
        if rows.len() <= DIST_ROWS {
            break;
        }
    }
    rows
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::session::{ByteData, LossData};
    use clap::Parser;

    fn hist(values: impl IntoIterator<Item = f64>) -> LogHistogram {
        let mut h = LogHistogram::new();
        values.into_iter().for_each(|v| h.insert(v));
        h
    }

    /// 100 probes: 4 lost, the rest 10-13 ms but for one of 250.
    pub fn data(label: &str, mode: &str) -> TargetData {
        let rtts: Vec<f64> = (0..96)
            .map(|i| {
                if i == 50 {
                    250.0
                } else {
                    10.0 + (i % 4) as f64
                }
            })
            .collect();
        let jitters: Vec<f64> = rtts.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        TargetData {
            label: label.into(),
            custom_label: true,
            mode_label: mode.into(),
            port: None,
            exec_cmd: "./check.sh".into(),
            addr: Some("192.0.2.1".into()),
            total_sent: 100,
            drops: 4,
            dups: 0,
            latency_sum: rtts.iter().sum(),
            latency_sq_sum: rtts.iter().map(|v| v * v).sum(),
            jitter_sum: jitters.iter().sum(),
            jitter_count: jitters.len() as u64,
            lifetime_min: 10.0,
            lifetime_max: 250.0,
            max_drop_streak: 3,
            ip_changes: 0,
            srtt: 11.5,
            rtt_hist: hist(rtts),
            jitter_hist: hist(jitters),
            losses: Some(LossData {
                events: 2,
                outages: 1,
                streak: 3,
                last_at: Some("2026-12-20T15:41:07.000Z".into()),
                last_outage_at: None,
            }),
            bytes: Some(ByteData {
                sent: 6_400,
                received: 6_144,
            }),
        }
    }

    /// The same as an older version saved it.
    pub fn old(mut d: TargetData) -> TargetData {
        (d.losses, d.bytes) = (None, None);
        (d.rtt_hist, d.jitter_hist) = Default::default();
        d
    }

    /// A run of 2h 14m with these targets.
    pub fn run(data: Vec<TargetData>) -> SessionFile {
        SessionFile {
            version: crate::session::SESSION_VERSION,
            hidden: false,
            started_at: "2026-12-20T14:02:11.000Z".into(),
            saved_at: "2026-12-20T16:16:11.000Z".into(),
            targets: vec![],
            args: vec![],
            extra_stats: vec![],
            single_stats: None,
            hidden_base_stats: vec!["avg".into()],
            column_vis: Default::default(),
            target_data: data,
        }
    }

    fn text(data: Vec<TargetData>, flags: &[&str], width: usize) -> String {
        let mut args = Args::parse_from(["vlat", "h"].iter().chain(flags));
        args.theme = args.theme_name.to_theme();
        let sess = run(data);
        let lines = full_stats_lines(&sess, Some("home"), &args, width);
        for l in &lines {
            assert!(l.width() <= width, "{} > {width}: {l}", l.width());
        }
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        lines.join("\n")
    }

    /// Whether some line has `label` followed by `value`.
    fn has(text: &str, label: &str, value: &str) -> bool {
        let squeeze = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        text.lines()
            .any(|l| squeeze(l).contains(&format!("{label} {value}")))
    }

    #[test]
    fn everything_recorded_is_there() {
        let t = text(vec![data("a", "tcp:443")], &[], 80);
        for (label, value) in [
            ("full stats", "home"),
            ("started", "2026-12-20 14:02:11 UTC"),
            ("ran", "2h 14m 00s"),
            ("probe", "tcp:443"),
            ("address", "192.0.2.1"),
            ("address changes", "0"),
            ("quality", "spiky"),
            ("sent", "100"),
            ("received", "96"),
            ("lost", "4 (4.00%)"),
            ("duplicates", "0 (0%)"),
            ("loss events", "2"),
            ("longest loss", "3"),
            ("outages", "1"),
            ("at exit", "down (3 lost in a row)"),
            ("last loss", "2026-12-20 15:41:07 UTC"),
            ("last outage", "never"),
            ("bytes sent", "6,400"),
            ("bytes received", "6,144"),
            ("min", "10.0"),
            ("max", "250"),
            ("p99", "250"),
            ("srtt", "11.5"),
            ("jitpct", "9%"),
        ] {
            assert!(has(&t, label, value), "no {label} {value}:\n{t}");
        }
        assert!(
            !t.contains("All targets") && !t.contains(NOT_RECORDED),
            "{t}"
        );
    }

    #[test]
    fn it_fits_narrow_terminals() {
        for width in [80, 72, 60, 50, 46] {
            let t = text(vec![data("a", "icmp"), data("b", "icmp")], &[], width);
            assert!(has(&t, "bytes received", "6,144"), "{t}");
        }
    }

    #[test]
    fn several_targets_are_added_up() {
        let t = text(vec![data("a", "icmp"), data("b", "icmp")], &[], 80);
        let totals = &t[t.find("All targets").unwrap()..];
        for (label, value) in [
            ("sent", "200"),
            ("lost", "8 (4.00%)"),
            ("outages", "2"),
            ("bytes sent", "12,800"),
        ] {
            assert!(has(totals, label, value), "no {label} {value}:\n{t}");
        }
        // One older target, and there's no telling.
        let t = text(vec![data("a", "icmp"), old(data("b", "icmp"))], &[], 80);
        let totals = &t[t.find("All targets").unwrap()..];
        assert!(has(totals, "outages", NOT_RECORDED), "{t}");
        assert!(has(totals, "sent", "200"), "{t}");
    }

    #[test]
    fn older_runs_say_what_they_lack() {
        let t = text(vec![old(data("a", "icmp"))], &[], 80);
        for label in ["loss events", "at exit", "last loss", "bytes sent"] {
            assert!(has(&t, label, NOT_RECORDED), "{label}:\n{t}");
        }
        assert!(
            t.contains("percentiles and distribution not recorded"),
            "{t}"
        );
        assert!(!t.contains("p95") && has(&t, "max", "250"), "{t}");
    }

    #[test]
    fn no_replies_are_dashes() {
        let mut d = data("a", "icmp");
        d.drops = 100;
        (d.lifetime_min, d.lifetime_max) = (f64::MAX, f64::MIN);
        (d.latency_sum, d.jitter_sum, d.jitter_count, d.srtt) = (0.0, 0.0, 0, 0.0);
        (d.rtt_hist, d.jitter_hist) = Default::default();
        let t = text(vec![d], &["--ascii"], 80);
        assert!(has(&t, "min", "- avg - max -"), "{t}");
        assert!(has(&t, "received", "0") && t.contains("no replies"), "{t}");
        assert!(t.is_ascii(), "{t}");
    }

    #[test]
    fn exec_has_its_command_and_no_bytes() {
        let t = text(vec![data("a", "exec")], &[], 80);
        assert!(has(&t, "command", "./check.sh") && !t.contains("address"));
        assert!(has(&t, "bytes sent", SUMMARY_DASH), "{t}");
    }

    #[test]
    fn the_distribution_has_round_ranges_and_every_reply() {
        let h = data("a", "icmp").rtt_hist;
        let rows = distribution(&h);
        assert_eq!(rows[0], (10.0, 11.0, 24));
        // The outlier is a row of its own, without the empty ones before it.
        assert_eq!((rows.len(), rows[4]), (5, (250.0, 300.0, 1)));
        // However spread out, it stays short and counts everything.
        for h in [
            hist((1..5_000).map(f64::from)),
            hist((0..90).map(|i| 0.0001 * 1.3f64.powi(i))),
        ] {
            let rows = distribution(&h);
            assert!(rows.len() <= DIST_ROWS + 1, "{rows:?}");
            assert_eq!(rows.iter().map(|r| r.2).sum::<u64>(), h.len());
        }
    }
}
