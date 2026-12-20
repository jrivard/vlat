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

//! The explain dialog ('e'): what every number, column and glyph means.

use super::*;
use crate::ui::Theme;
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
    Frame,
};

// Minimum visible content rows needed to show the explain dialog usefully.
const EXPLAIN_MIN_ROWS: u16 = 6;

/// Returns the clamped max scroll for the explain dialog given a terminal height.
pub fn explain_max_scroll(ascii: bool, terminal_height: u16) -> u16 {
    let dialog_h = terminal_height.saturating_sub(2).max(1);
    let visible_rows = dialog_h.saturating_sub(2);
    // Any theme: they only change the colors.
    let total = explain_content_lines(ascii, &Theme::default()).len() as u16;
    total.saturating_sub(visible_rows)
}

pub(super) fn span(text: impl Into<String>, style: Style) -> Span<'static> {
    Span::styled(text.into(), style)
}

pub(super) fn raw(text: impl Into<String>) -> Span<'static> {
    Span::raw(text.into())
}

/// How the text columns relate to the window setting - shared by `vlat
/// --explain`, the in-app explain dialog and the rolling-window section.
pub const TEXT_COLUMNS_WINDOW_NOTE: &str =
    "status and lately describe recent behaviour: the last 2m, or 25 probes if that takes longer (at most the window); status's loss count and % cover the window";

fn fmt_secs_short(secs: u64) -> String {
    if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Heading of the events column's section, shared like `events_column_notes`.
pub fn events_column_title(ascii: bool) -> String {
    format!(
        "Events column (headed {}) {} what just happened to each target:",
        crate::ui::events_cell::events_header(ascii),
        if ascii { "-" } else { "\u{2014}" }
    )
}

/// What the events column's glyphs mean, shared by `vlat --explain` and the
/// in-app explain dialog: (glyph, text) rows; an empty glyph continues the row
/// above. Times come from `constants.rs` so the text can't drift.
pub fn events_column_notes(ascii: bool) -> Vec<(&'static str, String)> {
    use crate::constants::*;
    let g = |plain: &'static str, uni: &'static str| if ascii { plain } else { uni };
    let event = fmt_secs_short(EVENTS_EVENT_SECS as u64);
    let repeat = fmt_secs_short(EVENTS_REPEAT_SECS as u64);
    let beat = fmt_secs_short(EVENTS_BEAT_SECS as u64);
    let mut notes = vec![
        (g("X", "\u{2715}"), "a drop".into()),
        (
            g("XX", "\u{2715}\u{2715}"),
            format!("repeated drops: another began less than {repeat} before"),
        ),
        (
            g("XXX", "\u{2715}\u{2715}\u{2715}"),
            format!("an outage: {GRADE_OUTAGE_MIN_DROPS}+ drops in a row"),
        ),
        (
            g("XX+", "\u{2715}\u{2715}\u{2934}"),
            "recovered from an outage".into(),
        ),
        (
            g("*", "\u{21c4}"),
            "DNS moved the target to a new IP".into(),
        ),
        (
            g("~", "\u{21bb}"),
            "DNS is being re-resolved, or just was".into(),
        ),
        (
            g("v ^", "\u{2198} \u{2197}"),
            "latency+loss trend turned worse / better".into(),
        ),
        ("?", "replies are overdue, but not timed out yet".into()),
        (
            g(".", "\u{00b7}"),
            format!("steady: nothing new (or an outage older than {event})"),
        ),
    ];
    if ascii {
        notes[8].1.push_str(", or no result yet");
    } else {
        notes.push(("\u{25f7}", "waiting for the first result".into()));
    }
    notes.push((
        "",
        format!("Events show for {event}. Drops, recoveries and new IPs blink once, then fade"),
    ));
    notes.push(("", format!("in {beat} steps:")));
    notes.push((
        "",
        g(
            "X, then x; + and * only dim",
            "\u{2715} \u{2192} \u{00d7} \u{2192} \u{02e3}   \u{2934} \u{2192} \u{2191} \u{2192} \u{02c4}   \u{21c4} \u{2192} \u{2194}",
        )
        .into(),
    ));
    notes.push(("", "Not shown in the single view.".into()));
    notes
}

/// The "cv vs jitpct" note shared by `vlat --explain` and the in-app explain
/// dialog: (bold term, text) rows; an empty term continues the row above.
/// Thresholds come from `constants.rs` so the text can't drift from the grade.
pub fn cv_vs_jitpct_notes(ascii: bool) -> Vec<(&'static str, String)> {
    use crate::constants::*;
    let (ge, dash) = if ascii {
        (">=", "-")
    } else {
        ("\u{2265}", "\u{2014}")
    };
    let pct = |r: f64| format!("{:.0}%", r * 100.0);
    vec![
        (
            "cv    ",
            "how spread out the RTTs are overall (stddev / avg). Order doesn't".into(),
        ),
        (
            "      ",
            "matter, so slow drift and rare big outliers both push it up.".into(),
        ),
        (
            "jitpct",
            "how much RTT jumps from one reply to the next (median jitter / median".into(),
        ),
        (
            "      ",
            "RTT). Medians, so one outlier barely moves it, and neither does slow".into(),
        ),
        (
            "      ",
            "drift. High = a choppy link (bad for voice, video, games).".into(),
        ),
        (
            "e.g.  ",
            "steady 10ms with one 1000ms spike: cv over 100%, jitpct about 0%.".into(),
        ),
        (
            "      ",
            "Alternating 5ms/25ms: both high (jitpct 133%).".into(),
        ),
        (
            "jittery",
            format!(
                "lately/quality word: jitpct {ge} {} and median jitter {ge} {}ms {dash} the ms floor",
                pct(GRADE_JITTERY_ENTER_RATIO),
                GRADE_JITTERY_ENTER_MS
            ),
        ),
        (
            "      ",
            format!(
                "keeps fast LAN hosts \"good\". Clears below {} or {}ms. In lately it",
                pct(GRADE_JITTERY_STAY_RATIO),
                GRADE_JITTERY_STAY_MS
            ),
        ),
        (
            "      ",
            format!(
                "judges the last {} (or {} probes), so it can differ from the jitpct column.",
                fmt_secs_short(GRADE_SPAN_SECS),
                GRADE_SPAN_PROBES
            ),
        ),
        (
            "spiky ",
            format!(
                "is the outlier check: p99 {ge} {}x median.",
                GRADE_SPIKY_ENTER_RATIO
            ),
        ),
    ]
}

/// Styles shared by the sections of the explain screen.
#[derive(Clone, Copy)]
struct ExplainStyles {
    hdr: Style,
    bld: Style,
    pub(super) dim: Style,
    good: Style,
    normal: Style,
    warn: Style,
    bad: Style,
    /// The timeline's, from low to high, and its drops.
    low: Style,
    mid: Style,
    high: Style,
    drop: Style,
}

impl ExplainStyles {
    /// The colors `theme` draws the things explained in.
    pub(super) fn new(theme: &Theme) -> Self {
        let fg = |c: Color| Style::default().fg(c);
        ExplainStyles {
            hdr: fg(theme.dlg_help_title).add_modifier(Modifier::BOLD),
            bld: Style::default().add_modifier(Modifier::BOLD),
            dim: Style::default().add_modifier(Modifier::DIM),
            good: fg(theme.rtt_good),
            normal: fg(theme.rtt_normal),
            warn: fg(theme.rtt_warn),
            bad: fg(theme.drop_color),
            low: fg(theme.c(theme.grad_low)),
            mid: fg(theme.c(theme.grad_mid)),
            high: fg(theme.c(theme.grad_high)),
            drop: fg(theme.c(theme.drop_sparkline)),
        }
    }
}

pub fn explain_content_lines(ascii: bool, theme: &Theme) -> Vec<Line<'static>> {
    let st = ExplainStyles::new(theme);
    // ── OUTPUT LEGEND ────────────────────────────────────────────────────────
    let mut lines: Vec<Line<'static>> =
        vec![Line::from(""), Line::from(span("OUTPUT LEGEND", st.hdr))];

    explain_numerical_stats(&mut lines, ascii, st);
    explain_stat_columns(&mut lines, ascii, st);
    explain_events_column(&mut lines, ascii, st);
    explain_identity_columns(&mut lines, st);
    explain_trend_direction(&mut lines, ascii, st);
    explain_response_history(&mut lines, ascii, st);
    explain_range_bar(&mut lines, ascii, st);
    explain_gauge(&mut lines, ascii, st);
    explain_timeline(&mut lines, ascii, st);
    explain_view_switching(&mut lines, st);
    explain_rolling_window(&mut lines, st);
    explain_sorting(&mut lines, ascii, st);
    explain_exit_summary(&mut lines, st);
    explain_probe_modes(&mut lines, st);
    lines
}

/// Numerical stats: the stats line and its symbols.
fn explain_numerical_stats(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr,
        bld,
        good,
        dim,
        ..
    } = st;
    // ── NUMERICAL STATS (first) ───────────────────────────────────────────────
    lines.push(Line::from(""));
    lines.push(Line::from(span("Numerical stats:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("23.3ms", good),
            raw("  ~ 27.5ms  r 21ms<>34ms  j 2.1ms  "),
            span("v 0 0.0%", dim),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("23.3ms", good),
            raw("  \u{2248} 27.5ms  \u{21D5} 21ms-34ms  \u{03b4} 2.1ms  "),
            span("\u{21e3} 0 0.0%", dim),
        ]));
    }
    lines.push(Line::from(""));
    if ascii {
        for (sym, desc) in [
            ("~", "window average RTT"),
            ("r", "range \u{2014} best and worst RTT seen in the window"),
            (
                "j",
                "average jitter \u{2014} mean abs. difference between consecutive RTTs",
            ),
            (
                "v",
                "drop count and loss %  (dim = none, colored by how many otherwise)",
            ),
            ("+", "duplicate count and %  (shown only when non-zero)"),
        ] {
            lines.push(Line::from(vec![
                raw("  "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, desc) in [
            ("\u{2248}", "window average RTT"),
            (
                "\u{21D5}",
                "range \u{2014} best \u{2194} worst RTT seen in the window",
            ),
            (
                "\u{03b4}",
                "average jitter \u{2014} mean abs. difference between consecutive RTTs",
            ),
            (
                "\u{21e3}",
                "drop count and loss %  (dim = none, colored by how many otherwise)",
            ),
            (
                "\u{2295}",
                "duplicate count and %  (shown only when non-zero)",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("  "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    }
}

/// Optional extra stat columns, and how cv differs from jitpct.
fn explain_stat_columns(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Optional extra stat columns \u{2014} enable with "),
        span("--columns", bld),
        raw(":"),
    ]));
    if ascii {
        for (sym, name, desc) in [
            ("w", "mtr   ", "mean time to reliability: avg \u{00f7} (1 \u{2212} loss)"),
            ("s", "std   ", "standard deviation of RTT"),
            ("0", "p01   ", "1st-percentile RTT"),
            ("1", "p10   ", "10th-percentile RTT"),
            ("p", "p50   ", "median RTT"),
            ("5", "p95   ", "95th-percentile RTT"),
            ("9", "p99   ", "99th-percentile RTT"),
            ("%", "cv    ", "coefficient of variation (stddev/avg %)"),
            ("t", "srtt  ", "RFC 6298 smoothed RTT"),
            ("u", "seen  ", "time since the last successful reply"),
            ("d", "lost  ", "time since the last drop (~ = none yet)"),
            ("i", "status", "verdict, loss record and coverage, e.g. lossy, worsening  (*)"),
            ("l", "lately", "slow / degraded / jittery / spiky / good / lossy / struggling / no reply  (probing = too soon to tell)  (*)"),
            ("q", "quality", "the same verdict over the whole window; never degraded"),
            ("J", "jitpct", "relative jitter: median jitter / median RTT %  (~ = too soon)"),
            ("L", "loss  ", "packet loss %  (~ = nothing sent yet)"),
            ("e", "events", "what just happened, as glyphs (on by default; explained below)"),
        ] {
            lines.push(Line::from(vec![raw("    "), span(sym, bld), raw("  "), raw(format!("{name:<7}")), raw("  "), raw(desc)]));
        }
    } else {
        for (sym, name, desc) in [
            ("\u{03a9}", "mtr   ", "mean time to reliability: avg \u{00f7} (1 \u{2212} loss)"),
            ("\u{00b1}", "std   ", "standard deviation of RTT"),
            ("\u{2080}", "p01   ", "1st-percentile RTT"),
            ("\u{2081}", "p10   ", "10th-percentile RTT"),
            ("\u{00bd}", "p50   ", "median RTT"),
            ("\u{2085}", "p95   ", "95th-percentile RTT"),
            ("\u{2089}", "p99   ", "99th-percentile RTT"),
            ("%",        "cv    ", "coefficient of variation (stddev/avg %)"),
            ("\u{03c4}", "srtt  ", "RFC 6298 smoothed RTT"),
            ("\u{2191}", "seen  ", "time since the last successful reply"),
            ("\u{2193}", "lost  ", "time since the last drop (~ = none yet)"),
            ("\u{2139}", "status", "verdict, loss record and coverage, e.g. lossy, worsening  (*)"),
            ("\u{25c6}", "lately", "slow / degraded / jittery / spiky / good / lossy / struggling / no reply  (probing = too soon to tell)  (*)"),
            ("\u{25c7}", "quality", "the same verdict over the whole window; never degraded"),
            ("\u{0394}", "jitpct", "relative jitter: median jitter / median RTT %  (~ = too soon)"),
            ("\u{2113}", "loss  ", "packet loss %  (~ = nothing sent yet)"),
            ("\u{2301}", "events", "what just happened, as glyphs (on by default; explained below)"),
        ] {
            lines.push(Line::from(vec![raw("    "), span(sym, bld), raw("  "), raw(format!("{name:<7}")), raw("  "), raw(desc)]));
        }
    }
    lines.push(Line::from(format!("    (*) {}", TEXT_COLUMNS_WINDOW_NOTE)));
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  cv vs jitpct \u{2014} both are variation relative to RTT, but not the same kind:",
    )));
    for (term, text) in cv_vs_jitpct_notes(ascii) {
        lines.push(Line::from(vec![
            raw("    "),
            span(format!("{term:<7}"), bld),
            raw("  "),
            raw(text),
        ]));
    }
}

/// The events column's glyphs.
fn explain_events_column(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    lines.push(Line::from(""));
    lines.push(Line::from(raw(format!("  {}", events_column_title(ascii)))));
    for (glyph, text) in events_column_notes(ascii) {
        lines.push(Line::from(vec![
            raw("    "),
            span(format!("{glyph:<5}"), st.bld),
            raw("  "),
            raw(text),
        ]));
    }
}

/// Identity columns, `--columns` shorthands and the current-RTT colors.
fn explain_identity_columns(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles {
        bld,
        good,
        normal,
        bad,
        ..
    } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Identity columns \u{2014} automatic by default, force on with "),
        span("--columns", bld),
        raw(", off via "),
        span("none", bld),
        raw(":"),
    ]));
    for (name, desc) in [
        (
            "mode   ",
            "probe-type badge  (auto: shown when targets have mixed modes)",
        ),
        (
            "name   ",
            "custom label or hostname  (auto: shown when one exists)",
        ),
        (
            "port   ",
            "port suffix on the mode badge, e.g. tcp:443  (auto: non-default ports)",
        ),
        ("addr   ", "resolved IP address  (auto: always shown)"),
        (
            "resolve",
            "DNS re-resolve counter \u{21bb}N  (off by default)",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(vec![
        raw("  "),
        span("--columns all", bld),
        raw(" \u{2014} all columns   "),
        span("--columns none", bld),
        raw(" \u{2014} no columns   "),
        span("--columns default", bld),
        raw(" \u{2014} default set, composable (e.g. "),
        span("--columns default,mtr", bld),
        raw(")"),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Current RTT: "),
        span("fast", good),
        raw("   "),
        span("normal", normal),
        raw("   "),
        span("elevated", bad),
    ]));
}

/// Trend indicators: the MTR direction arrows.
fn explain_trend_direction(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr,
        dim,
        good,
        warn,
        bad,
        ..
    } = st;
    // ── TREND INDICATORS ─────────────────────────────────────────────────────
    lines.push(Line::from(""));
    lines.push(Line::from(span("Trend indicators:", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  MTR direction (shown left of target name):",
    )));
    lines.push(Line::from(""));
    if ascii {
        for (sym, style, desc) in [
            ("^", good.add_modifier(Modifier::BOLD), "improving steeply"),
            ("^", good, "improving gently"),
            ("-", dim, "stable"),
            ("v", warn, "degrading gently"),
            ("v", warn.add_modifier(Modifier::BOLD), "degrading steeply"),
            (
                "x",
                bad.add_modifier(Modifier::BOLD),
                "all recent probes dropped",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, style),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, style, desc) in [
            (
                "\u{2191}",
                good.add_modifier(Modifier::BOLD),
                "improving steeply",
            ),
            ("\u{2197}", good, "improving gently"),
            ("\u{2192}", dim, "stable"),
            ("\u{2198}", warn, "degrading gently"),
            (
                "\u{2193}",
                warn.add_modifier(Modifier::BOLD),
                "degrading steeply",
            ),
            (
                "\u{2715}",
                bad.add_modifier(Modifier::BOLD),
                "all recent probes dropped",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, style),
                raw("  "),
                raw(desc),
            ]));
        }
    }
}

/// Per-response history glyphs.
fn explain_response_history(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  Per-response history (shown right of stats, newest on left):",
    )));
    lines.push(Line::from(""));
    if ascii {
        for (sym, desc) in [
            (
                "o",
                "fast     (RTT < 25% of recent baseline)  \u{2014}  bright",
            ),
            ("o", "normal   (within normal range)  \u{2014}  medium"),
            (
                "O",
                "elevated (RTT > 175% of recent baseline)  \u{2014}  dim",
            ),
            ("X", "dropped"),
            (".", "pending / in-flight"),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, desc) in [
            (
                "\u{25CB}",
                "fast     (RTT < 25% of recent baseline)  \u{2014}  bright",
            ),
            (
                "\u{25CB}",
                "normal   (within normal range)  \u{2014}  medium",
            ),
            (
                "O",
                "elevated (RTT > 175% of recent baseline)  \u{2014}  dim",
            ),
            ("X", "dropped"),
            (".", "pending / in-flight"),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(raw("  Baseline = recent p95 RTT.  fast and normal both use \u{25CB} \u{2014} normal is dimmer.")));
    lines.push(Line::from(raw(
        "  All three speed levels use shades of the theme\u{2019}s color for low RTTs.",
    )));
}

/// Range bar.
fn explain_range_bar(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr,
        dim,
        good,
        warn,
        ..
    } = st;
    // Range bar
    lines.push(Line::from(""));
    lines.push(Line::from(span("Range bar:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("range  0ms [----", dim),
            span("|", good),
            span("------", dim),
            span("o", warn),
            span("----*..----------------]  100ms", dim),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("range  0ms [\u{2500}\u{2500}\u{2500}\u{2500}", dim),
            span("\u{2577}", good),
            span("\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}", dim),
            span("\u{25cf}", warn),
            span("\u{2500}\u{2500}\u{2500}\u{2500}\u{2022}\u{00b7}\u{00b7}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}]  100ms", dim),
        ]));
    }
    lines.push(Line::from(""));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("|", good),
            raw("  window minimum \u{2014} best RTT in the rolling window"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("o", warn),
            raw("  current RTT position  ("),
            span("^ rising", warn),
            raw("  "),
            span("v falling", warn),
            raw(")"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("*..", dim),
            raw("  fading trail \u{2014} up to 4 previous positions"),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{2577}", good),
            raw("  window minimum \u{2014} best RTT in the rolling window"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{25cf}", warn),
            raw("  current RTT position  ("),
            span("\u{2197} rising", warn),
            raw("  "),
            span("\u{2198} falling", warn),
            raw(")"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{2022}\u{00b7}\u{00b7}", dim),
            raw("   fading trail \u{2014} up to 4 previous positions"),
        ]));
    }
    lines.push(Line::from("  X    most recent probe was a drop"));
}

/// Gauge column.
fn explain_gauge(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let (fill, tick) = if ascii {
        ("##########", "|")
    } else {
        (
            "\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{258d}",
            "|",
        )
    };
    lines.push(Line::from(""));
    lines.push(Line::from(span(
        "Gauge (gauge column, off by default):",
        st.hdr,
    )));
    lines.push(Line::from(vec![
        raw("  "),
        span(fill, st.good),
        raw("    "),
        span(tick, st.dim),
    ]));
    lines.push(Line::from(
        "  Length = current RTT, on one scale for all targets, so rows compare.",
    ));
    lines.push(Line::from(
        "  Color = against the target\u{2019}s own usual RTT, as in the rtt column.",
    ));
    lines.push(Line::from(vec![
        raw("  "),
        span(tick, st.dim),
        raw("  highest RTT in the window, when past the end of the bar"),
    ]));
}

/// Timeline.
fn explain_timeline(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr,
        dim,
        low,
        mid,
        high,
        drop,
        ..
    } = st;
    // Timeline
    lines.push(Line::from(""));
    lines.push(Line::from(span("Timeline:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("timeline  now ", dim),
            span("____##", low),
            span("@@@@", mid),
            span("***", high),
            span("@", drop),
            span("@@##", mid),
            span("____", low),
            raw("  30s"),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("timeline  now ", dim),
            span("\u{28c0}\u{28c0}\u{28c0}\u{28c4}\u{28c4}", low),
            span("\u{28f6}\u{28f6}\u{28f7}\u{28f7}", mid),
            span("\u{28ff}\u{28ff}\u{28ff}", high),
            span("\u{28f7}", drop),
            span("\u{28f6}\u{28c4}", mid),
            span("\u{28c0}\u{28c0}\u{28c0}\u{28c0}", low),
            raw("  30s"),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  Past on the left; newest samples on the right (now).",
    ));
    if ascii {
        lines.push(Line::from(
            "  Each character encodes 2 samples across 4 height levels.",
        ));
    } else {
        lines.push(Line::from(
            "  Each braille cell encodes 2 samples across 4 height levels.",
        ));
    }
    lines.push(Line::from(vec![
        raw("  "),
        span("low", low),
        raw("  "),
        span("mid", mid),
        raw("  "),
        span("high", high),
        raw("  "),
        span("drop", drop),
    ]));
    if ascii {
        lines.push(Line::from(
            "  Omit --ascii to use braille characters (requires a UTF-8 terminal).",
        ));
    } else {
        lines.push(Line::from(
            "  Use --ascii for block characters instead of braille.",
        ));
    }
}

/// View switching.
fn explain_view_switching(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, dim, .. } = st;
    // View switching
    lines.push(Line::from(""));
    lines.push(Line::from(span("View switching  (v / 0-8):", hdr)));
    lines.push(Line::from("  v  opens the view picker"));
    lines.push(Line::from(
        "  0=list/single  1=graph  2=ekg  3=bars  4=cards  5=scatter  6=radar  7=worm  8=bubble",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  "),
        span("list   ", bld),
        raw("  one line per target, no graph - useful for many targets"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("graph  ", bld),
        raw("  fullscreen area chart with labelled Y-axis, gridlines, and "),
        span("avg", dim),
        raw(" / "),
        span("p95", dim),
        raw(" reference lines  ("),
        span("y", bld),
        raw(" sets the chart scale, "),
        span("x", bld),
        raw(" the time axis)"),
    ]));
    lines.push(Line::from("          arrow keys adjust them directly: Up/Down scale (also in ekg, bars), Left/Right time axis (also in ekg)"));
    lines.push(Line::from(vec![
        raw("  "),
        span("worm   ", bld),
        raw("  retro worm screensaver - classic CGA palette"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("radar  ", bld),
        raw("  radar sweep - targets plotted by current RTT"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("ekg    ", bld),
        raw("  EKG monitor - scrolling latency trace"),
    ]));
}

/// Rolling window.
fn explain_rolling_window(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    // Rolling window
    lines.push(Line::from(""));
    lines.push(Line::from(span("Rolling window  (-w):", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Stats are computed over a sliding time window (10s\u{2013}24h; default 1h) or lifetime (-w 0)."),
    ]));
    lines.push(Line::from(
        "  Only probes sent within the window are counted; older results expire automatically.",
    ));
    lines.push(Line::from(
        "  Set the window with -w:  vlat -w 60s   vlat -w 10m   vlat -w 1h   vlat -w 0 (lifetime)",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from("  Window-based:"));
    for (name, what) in [
        ("avg", "mean RTT over the window"),
        ("min", "best RTT seen in the window"),
        ("max", "worst RTT seen in the window"),
        (
            "jtr",
            "average jitter (mean abs. diff. between consecutive RTTs)",
        ),
        (
            "mtr",
            "mean time to reliability \u{2014} avg \u{00f7} (1 \u{2212} loss rate)",
        ),
        ("drp", "drops and loss % in the window"),
        (
            "RTT color",
            "fast or elevated is relative to the recent baseline",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(what),
        ]));
    }
    lines.push(Line::from(
        "  Every numeric column (cv, jitpct, p50, ...) and every sort key follows the setting.",
    ));
    lines.push(Line::from("  Lifetime percentiles (p01\u{2013}p99, jitpct) use a compact histogram: within 1%, exact min/max."));
    lines.push(Line::from(format!(
        "  Text columns: {}.",
        TEXT_COLUMNS_WINDOW_NOTE
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Press "),
        span("w", bld),
        raw(" to change the window at runtime (0 = lifetime; resets the graph)."),
    ]));
    lines.push(Line::from(vec![
        raw("  Use "),
        span("x", bld),
        raw(" or "),
        span("--span", bld),
        raw(" to set the graph and ekg time axis, and "),
        span("-w", bld),
        raw(" to set the starting window (default 1h; 0 = lifetime)."),
    ]));
}

/// Sorting.
fn explain_sorting(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let (up, down) = if ascii {
        ("^", "v")
    } else {
        ("\u{2191}", "\u{2193}")
    };
    let ExplainStyles { hdr, bld, .. } = st;
    // Sorting
    lines.push(Line::from(""));
    lines.push(Line::from(span("Sorting  (multi-target):", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  When watching multiple targets, rows can be sorted automatically in any view.",
    ));
    lines.push(Line::from(vec![
        raw("  Press "),
        span("s", bld),
        raw(" to cycle through modes, or set a default with "),
        span("--sort", bld),
        raw("."),
    ]));
    lines.push(Line::from(""));
    for (mode, desc) in [
        (
            "auto",
            "starts in mtr order \u{2014} best performers rise, worst sink (default)",
        ),
        (
            "mtr ",
            "best performers rise to the top; worst sink \u{2014} re-evaluated periodically",
        ),
        (
            "name",
            "alphabetical by label, hostname, or IP \u{2014} grouped by probe type",
        ),
        (
            "none",
            "specified order matching the command-line argument list",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(mode, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  A target that moves gets an arrow ("),
        span(up, bld),
        raw(" or "),
        span(down, bld),
        raw(") and a highlight for a few seconds."),
    ]));
    lines.push(Line::from(vec![
        raw("  mtr sort key: "),
        span("avg \u{00f7} (1 \u{2212} loss rate)", bld),
        raw(" \u{2014} penalises both high latency and packet loss."),
    ]));
    lines.push(Line::from(vec![raw(
        "  Targets with fewer than 3 samples or still waiting for a reply are not reordered.",
    )]));
}

/// Exit summary.
fn explain_exit_summary(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(span("Exit summary:", hdr)));
    lines.push(Line::from(
        "  (every value covers the whole run, whatever the -w window)",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  One target: three lines shaped like the single view, in every view:",
    ));
    lines.push(Line::from(
        "    vlat: example.org  93.184.216.34  ran 2h 14m 05s",
    ));
    lines.push(Line::from("          avg 12.4  range 10-88  jitter 1.58  loss 9\u{00b7}8,040 (0.11%)  quality good  p95 15.0"));
    lines.push(Line::from(
        "          sent 8,040  received 8,031  address changes 2",
    ));
    lines.push(Line::from("    line 2: the base stats not hidden with x, then the quality word (if lately or quality is on) and number columns that are on"));
    lines.push(Line::from("    quality: judged over the whole run (slow / jittery / spiky / lossy / struggling / good; never degraded, which needs a recent baseline)"));
    lines.push(Line::from(
        "    dup and address changes appear only when non-zero",
    ));
    lines.push(Line::from("  Several targets: a table, columns:"));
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
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(
        "  One line per target, times in milliseconds. Too wide for the terminal: columns drop",
    ));
    lines.push(Line::from("  right to left (extras, then dup / changes, received, sent, jitter, range; never avg or loss),"));
    lines.push(Line::from("  then names shorten, then the address goes; a note below the table lists what was left out"));
    lines.push(Line::from(
        "  and how to see it: vlat --summary prints a saved run's summary with every column.",
    ));
    lines.push(Line::from("  vlat --full-stats prints everything recorded about a saved run, whatever columns are on."));
}

/// Probe modes and ICMP permissions.
fn explain_probe_modes(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    // Probe modes
    lines.push(Line::from(""));
    lines.push(Line::from(span("Probe modes:", hdr)));
    lines.push(Line::from(
        "  (RTT is measured from probe start to first valid response for all types)",
    ));
    lines.push(Line::from(""));
    for (name, desc) in [
        ("icmp ", "Raw ICMP echo \u{2014} most accurate; requires root or CAP_NET_RAW."),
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
        ("quic ", "QUIC handshake \u{2014} UDP-based, measures QUIC+TLS 1.3 setup time (default port: 443); cert validated as for https."),
    ] {
        lines.push(Line::from(vec![raw("  "), span(name, bld), raw("  "), raw(desc)]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  exec probes set VLAT_HOST, VLAT_IP, VLAT_PORT in the child environment.",
    ));
    lines.push(Line::from(
        "  All probes are killed after the timeout (max 60s); exec procs receive SIGKILL.",
    ));

    // ICMP permissions
    lines.push(Line::from(""));
    lines.push(Line::from(span("ICMP permissions:", hdr)));
    lines.push(Line::from(
        "  ICMP is the default mode; if it is unavailable vlat exits with an error.",
    ));
    lines.push(Line::from(
        "  Use --mode udp (or host:udp / host:tcp:443 per target) to probe without privileges.",
    ));
    lines.push(Line::from("  To enable ICMP:"));
    lines.push(Line::from("    sudo vlat ..."));
    lines.push(Line::from("    sudo setcap cap_net_raw+ep $(which vlat)"));
    lines.push(Line::from(""));
}

pub fn draw_explain_dialog(f: &mut Frame, area: Rect, scroll: u16, ascii: bool, theme: &Theme) {
    let dialog_w = 96u16.min(area.width.saturating_sub(2));
    let dialog_h = area.height.saturating_sub(2).max(1);
    let visible_rows = dialog_h.saturating_sub(2); // subtract borders

    let title_style = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);

    if visible_rows < EXPLAIN_MIN_ROWS {
        // Viewport too small - show a short notice instead
        let msg = Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "terminal too small \u{2014} resize to see explain",
                Style::default().fg(theme.c(theme.dlg_timer)),
            ),
        ]);
        let small_w = 52u16.min(area.width);
        let small_h = 3u16.min(area.height);
        let small_area = centered_rect(small_w, small_h, area);
        clear_behind(f, small_area);
        f.render_widget(
            Paragraph::new(vec![msg]).block(
                dialog_block(theme).title(Line::from(Span::styled(" explain ", title_style))),
            ),
            small_area,
        );
        return;
    }

    let lines = explain_content_lines(ascii, theme);
    let total = lines.len() as u16;
    let max_scroll = total.saturating_sub(visible_rows);
    let scroll = scroll.min(max_scroll);

    let nav_hint = Style::default()
        .fg(theme.c(theme.dlg_timer))
        .add_modifier(Modifier::DIM);
    let title = if total > visible_rows {
        Line::from(vec![
            Span::styled(" explain ", title_style),
            Span::styled(" \u{2191}\u{2193} scroll  Esc close ", nav_hint),
        ])
    } else {
        Line::from(vec![
            Span::styled(" explain ", title_style),
            Span::styled(" Esc close ", nav_hint),
        ])
    };

    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    clear_behind(f, dialog_area);
    f.render_widget(
        Paragraph::new(lines)
            .block(dialog_block(theme).title(title))
            .scroll((scroll, 0))
            .alignment(Alignment::Left),
        dialog_area,
    );
    let mut sb_state = ScrollbarState::new(total as usize).position(scroll as usize);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .style(Style::default().fg(theme.c(theme.dlg_help_label))),
        dialog_area,
        &mut sb_state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legend_is_drawn_in_the_themes_colors() {
        for theme in [Theme::default(), Theme::okabe()] {
            let used = |ascii: bool| -> Vec<Color> {
                explain_content_lines(ascii, &theme)
                    .iter()
                    .flat_map(|line| line.spans.iter())
                    .flat_map(|span| [span.style.fg, span.style.bg])
                    .flatten()
                    .collect()
            };
            let allowed = [
                theme.dlg_help_title,
                theme.rtt_good,
                theme.rtt_normal,
                theme.rtt_warn,
                theme.drop_color,
                theme.c(theme.grad_low),
                theme.c(theme.grad_mid),
                theme.c(theme.grad_high),
                theme.c(theme.drop_sparkline),
            ];
            for color in used(false).into_iter().chain(used(true)) {
                assert!(allowed.contains(&color), "{}: {color:?}", theme.name);
            }
        }
    }

    #[test]
    fn the_events_column_is_explained_without_being_clipped() {
        for ascii in [false, true] {
            let lines: Vec<String> = explain_content_lines(ascii, &Theme::default())
                .iter()
                .map(|line| line.to_string())
                .collect();
            let title = format!("  {}", events_column_title(ascii));
            let start = lines.iter().position(|l| *l == title).expect("a section");
            let notes = events_column_notes(ascii);
            let section = &lines[start..=start + notes.len()];
            for line in section {
                // The dialog is 96 wide with its borders, and doesn't wrap.
                assert!(line.chars().count() <= 94, "clipped: {line}");
            }
            let glyphs: &[&str] = if ascii {
                &["X", "+", "*", "~", "v", "^", "?", "."]
            } else {
                &[
                    "\u{2715}", "\u{2934}", "\u{21c4}", "\u{21bb}", "\u{2198}", "\u{2197}", "?",
                    "\u{00b7}", "\u{25f7}",
                ]
            };
            if !ascii {
                // Each event's lighter shapes, which are what's on screen longest.
                for faded in ["\u{00d7}", "\u{02e3}", "\u{2191}", "\u{02c4}", "\u{2194}"] {
                    assert!(notes.iter().any(|(_, t)| t.contains(faded)), "{faded}");
                }
            }
            for glyph in glyphs {
                assert!(notes.iter().any(|(g, _)| g.contains(glyph)), "{glyph}");
            }
        }
    }

    #[test]
    fn the_legend_does_not_name_colors_that_depend_on_the_theme() {
        for ascii in [false, true] {
            let text: String = explain_content_lines(ascii, &Theme::default())
                .iter()
                .map(|line| format!("{line} ").to_lowercase())
                .collect();
            for word in text.split(|c: char| !c.is_alphabetic()) {
                assert!(
                    !["green", "red", "yellow", "magenta"].contains(&word),
                    "{word}"
                );
            }
        }
    }
}
