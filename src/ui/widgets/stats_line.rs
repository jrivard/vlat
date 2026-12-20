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

//! The stats line and its column keys.

use super::*;
use crate::cli::{BaseStat, ExtraStat};
use crate::state::TargetState;
use crate::time::Instant;
use crate::ui::{
    fmt_count, fmt_cv, fmt_jitpct, fmt_loss_col, fmt_rtt_dec, fmt_rtt_nodec, fmt_since,
    probe_status_spans, ColWidths, Quality, QualityCell, RttColWidth, StatusSummary, Theme,
};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

/// Column-layout descriptor for `build_stats_keys_line`.
///
/// Each field maps to a visible or unlabeled column in the stats row:
/// ```text
/// [lead] [probe] [name] [addr] [trailer] [status] rtt [pings_gap] [pings] avg mtr …
/// ```
/// Zero-width fields are omitted.
pub struct KeysPrefix {
    /// Unlabeled leading chars (border, indent, etc.).
    pub lead: usize,
    /// Probe-type badge column total width (0 = absent). Label: "mode".
    pub probe: usize,
    /// Name column total width including separator (0 = absent). Label: "name".
    pub name: usize,
    /// Address/host column width. Label: "addr".
    pub addr: usize,
    /// Unlabeled gap before the resolve-counter slot (resolving-spinner spacing).
    pub trailer: usize,
    /// Resolve-counter (ip-changes) slot width (0 = absent). Label: "res".
    pub resolve: usize,
    /// UP/DN status badge width (0 = absent). Label: "up".
    pub status: usize,
    /// Gap between the rtt value and the pings area (0 if no circles).
    pub pings_gap: usize,
    /// Pings / trend-circles column width (0 = absent). Label: "pings".
    pub pings: usize,
    /// Scale over the `gauge` column, which precedes the range bar (empty = absent).
    pub gauge_spans: Vec<Span<'static>>,
    /// Width of the inline range-bar slot between rtt and the stats columns (0 = absent).
    /// Compact/spark view inserts a stripped 28-char bar body plus 1 leading space here.
    pub inline_range_w: usize,
    /// Scale label shown in the inline range-bar header slot, e.g. " 0 ────── 200".
    pub inline_range_label: String,
    /// When non-empty, rendered instead of `inline_range_label` (used for animated scale transitions).
    pub inline_range_spans: Vec<Span<'static>>,
}

/// Builds a dim column-name header line whose labels align with the live stats row.
pub fn build_stats_keys_line(
    pfx: &KeysPrefix,
    cw: &ColWidths,
    gap: usize,
    show_rtt: bool,
    show_drp: bool,
    show_dup: bool,
    ascii: bool,
) -> Line<'static> {
    let k = KeyLabels::default();
    let mut spans = keys_prefix_spans(pfx, &k);

    let rtt_w = cw.rtt.active_w();
    if show_rtt {
        if let Some(st_w) = cw.events {
            spans.push(k.lab(crate::ui::events_cell::events_header(ascii), st_w + 1));
        }
        spans.push(k.lab("rtt", rtt_w));
    }
    if pfx.pings_gap > 0 {
        spans.push(k.sp(pfx.pings_gap));
    }
    if pfx.pings > 0 {
        spans.push(k.lab("recent", pfx.pings));
    }
    spans.extend(pfx.gauge_spans.iter().cloned());
    if pfx.inline_range_w > 0 {
        if !pfx.inline_range_spans.is_empty() {
            spans.extend(pfx.inline_range_spans.iter().cloned());
        } else {
            spans.push(Span::styled(
                format!(
                    "{:<w$}",
                    pfx.inline_range_label.as_str(),
                    w = pfx.inline_range_w
                ),
                k.dim,
            ));
        }
    }

    let hide = |b: &BaseStat| cw.hidden_base_stats.contains(b);
    let rng_w = cw.range_compact;
    let mut col = |label: &str, w: usize| {
        spans.push(k.sp(gap));
        spans.push(k.lab(label, w));
    };
    if !hide(&BaseStat::Avg) {
        col("avg", 1 + rtt_w);
    }
    if !hide(&BaseStat::Range) {
        col("range", 1 + rng_w + 1 + rng_w);
    }
    if !hide(&BaseStat::Jitter) {
        col("jitter", 1 + cw.jitter.active_w());
    }
    if show_drp && !hide(&BaseStat::Drops) {
        col("loss", 1 + cw.drp);
    }
    if show_dup {
        col("dup", cw.dup + 6);
    }
    // events is labelled ahead of rtt (above).
    for stat in &cw.stat_order {
        let w = match extra_col(cw, stat) {
            _ if *stat == ExtraStat::Events => continue,
            Some(ExtraCol::Rtt(c)) => c.active_w(),
            Some(ExtraCol::Num(w) | ExtraCol::Text(w)) => w,
            None => continue,
        };
        col(extra_label(stat).2, 1 + w);
    }

    Line::from(spans)
}

/// Dim column labels that stay aligned with their columns.
///
/// A label wider than its column (e.g. "jitter" over a 5-wide value) would
/// push every later label right and run the line past the rows. Carry the
/// overflow as debt and pay it back out of later padding and gaps (always
/// leaving one space), so labels realign with their columns right after.
struct KeyLabels {
    debt: std::cell::Cell<usize>,
    pub(super) dim: Style,
}

impl Default for KeyLabels {
    fn default() -> Self {
        KeyLabels {
            debt: std::cell::Cell::new(0),
            dim: Style::default().add_modifier(Modifier::DIM),
        }
    }
}

impl KeyLabels {
    /// `text` padded to `w`, less any debt.
    fn lab(&self, text: &str, w: usize) -> Span<'static> {
        let debt = &self.debt;
        let n = text.chars().count();
        if n >= w {
            debt.set(debt.get() + n - w);
            Span::styled(text.to_string(), self.dim)
        } else {
            let take = debt.get().min(w - n);
            debt.set(debt.get() - take);
            Span::styled(format!("{text}{}", " ".repeat(w - n - take)), self.dim)
        }
    }

    /// A gap of `g` spaces, less any debt (keeping at least one).
    pub(super) fn sp(&self, g: usize) -> Span<'static> {
        let debt = &self.debt;
        let take = debt.get().min(g.saturating_sub(1));
        debt.set(debt.get() - take);
        Span::raw(" ".repeat(g - take))
    }
}

/// Labels over the identity columns that lead a target row.
fn keys_prefix_spans(pfx: &KeysPrefix, k: &KeyLabels) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if pfx.lead > 0 {
        spans.push(Span::raw(" ".repeat(pfx.lead)));
    }
    if pfx.probe > 0 {
        spans.push(k.lab("mode", pfx.probe));
    }
    if pfx.name > 0 {
        spans.push(k.lab("name", pfx.name));
    }
    if pfx.addr > 0 {
        spans.push(k.lab("addr", pfx.addr));
    }
    if pfx.trailer > 0 {
        spans.push(Span::raw(" ".repeat(pfx.trailer)));
    }
    if pfx.resolve > 0 {
        spans.push(k.lab("res", pfx.resolve));
    }
    if pfx.status > 0 {
        spans.push(k.lab("up", pfx.status));
    }
    spans
}

/// Render the column-key names line and its separator rule into their respective areas.
pub fn render_col_key_rule(
    frame: &mut Frame,
    hdr: Line<'_>,
    hdr_area: Rect,
    rule_area: Rect,
    ascii: bool,
    theme: &Theme,
) {
    let rule_w: usize = hdr.spans.iter().map(|s| s.content.chars().count()).sum();
    frame.render_widget(Paragraph::new(hdr), hdr_area);
    let rule_ch = if ascii { "-" } else { "\u{2500}" };
    let rule = Line::from(Span::styled(
        rule_ch.repeat(rule_w),
        Style::default().fg(theme.c(theme.col_key_rule)),
    ));
    frame.render_widget(Paragraph::new(rule), rule_area);
}

/// How `build_stats_line` lays out a target's stats.
pub struct StatsLineOpts<'a> {
    pub ascii: bool,
    /// The window's stats rather than the whole run's.
    pub stats_window: bool,
    pub shared_scale: f64,
    pub cw: &'a ColWidths,
    pub show_range: bool,
    pub show_status_badge: bool,
    pub show_current_rtt: bool,
    pub theme: &'a Theme,
    pub show_drp: bool,
    pub show_dup: bool,
    pub tick: u64,
    pub gap: usize,
    /// Full-word labels ("jitter ") instead of glyphs.
    pub verbose_labels: bool,
    pub interval_ms: u64,
    pub graph_interval_ms: u64,
}

pub fn build_stats_line<'a>(s: &TargetState, opts: &StatsLineOpts) -> Line<'a> {
    let &StatsLineOpts {
        ascii,
        stats_window,
        shared_scale,
        cw,
        show_range,
        show_status_badge,
        show_current_rtt,
        theme,
        show_drp,
        show_dup,
        tick,
        gap,
        verbose_labels,
        interval_ms,
        graph_interval_ms,
    } = opts;
    let is_drop = s
        .history
        .iter()
        .rev()
        .find(|s| !s.is_pending())
        .map(|s| s.is_drop())
        .unwrap_or(false);
    let ln = StatsLine {
        s,
        cw,
        theme,
        ascii,
        stats_window,
        verbose_labels,
        gap,
        interval_ms,
        dim: Style::default().add_modifier(Modifier::DIM),
        mid: Style::default().fg(Color::Gray),
        bright: Style::default().fg(Color::White),
    };

    let mut spans = Vec::new();
    if show_status_badge {
        spans.extend(build_status_badge_spans(s, tick, theme, ascii));
    }
    // Compact rows draw `evt` ahead of the current RTT (see build_events_lead_spans);
    // the single view draws it on its header line.
    if show_current_rtt && !verbose_labels {
        spans.extend(build_events_lead_spans(
            s,
            cw,
            ascii,
            theme,
            graph_interval_ms,
        ));
    }
    if is_drop {
        if show_current_rtt {
            push_dropped_rtt(&mut spans, &cw.rtt);
        }
    } else if s.waiting {
        ln.push_waiting(&mut spans, show_current_rtt);
        return Line::from(spans);
    } else if show_current_rtt {
        let lat_style = current_rtt_style(s, theme);
        push_rtt_val(
            &mut spans,
            s.last_rtt,
            &cw.rtt,
            lat_style,
            lat_style.add_modifier(Modifier::DIM),
        );
    }

    ln.push_base_stats(&mut spans);
    if show_drp && !ln.hidden(&BaseStat::Drops) {
        ln.push_drops(&mut spans);
    }
    if show_dup {
        ln.push_dups(&mut spans);
    }
    // Optional extra stat columns - rendered in stat_order
    for stat in &cw.stat_order {
        ln.push_gap(&mut spans);
        ln.push_extra(stat, &mut spans);
    }

    // Range bar (suppressed in fullscreen mode - shown separately)
    if show_range {
        for span in build_range_bar_spans(s, ascii, shared_scale, theme, 28, false) {
            spans.push(span);
        }
    }

    Line::from(spans)
}

/// Placeholder for values that aren't available.
const STAT_NONE: &str = "\u{2014}";

/// Render a decimal-aligned or compact RTT value into `spans`.
/// When col.frac_w > 0: int part right-aligned in col.int_w, frac part left-aligned in col.frac_w.
/// When col.frac_w == 0: whole string right-aligned in col.compact (original behaviour).
fn push_rtt_val(
    spans: &mut Vec<Span<'static>>,
    val: f64,
    col: &RttColWidth,
    int_style: Style,
    frac_style: Style,
) {
    let sv = fmt_rtt_dec(val, col.decimals);
    if col.frac_w > 0 {
        if let Some(dot) = sv.find('.') {
            spans.push(Span::styled(
                format!("{:>w$}", &sv[..dot], w = col.int_w),
                int_style,
            ));
            spans.push(Span::styled(
                format!("{:<w$}", &sv[dot..], w = col.frac_w),
                frac_style,
            ));
        } else {
            spans.push(Span::styled(
                format!("{:>w$}", sv, w = col.int_w),
                int_style,
            ));
            spans.push(Span::styled(
                format!("{:w$}", "", w = col.frac_w),
                frac_style,
            ));
        }
    } else {
        let full = format!("{:>w$}", sv, w = col.compact);
        if let Some(dot) = full.find('.') {
            spans.push(Span::styled(full[..dot].to_string(), int_style));
            spans.push(Span::styled(full[dot..].to_string(), frac_style));
        } else {
            spans.push(Span::styled(full, int_style));
        }
    }
}

/// Render ∞ or - for a slot that has no numeric value, filling the same column width.
fn push_rtt_placeholder(
    spans: &mut Vec<Span<'static>>,
    sym: &'static str,
    sym_style: Style,
    col: &RttColWidth,
) {
    if col.frac_w > 0 {
        spans.push(Span::styled(
            format!("{:>w$}", sym, w = col.int_w),
            sym_style,
        ));
        spans.push(Span::styled(
            format!("{:w$}", "", w = col.frac_w),
            Style::default().add_modifier(Modifier::DIM),
        ));
    } else {
        spans.push(Span::styled(
            format!("{:>w$}", sym, w = col.compact),
            sym_style,
        ));
    }
}

/// The current-RTT slot while the latest probe is a drop: dashes filling the column.
fn push_dropped_rtt(spans: &mut Vec<Span<'static>>, col: &RttColWidth) {
    let drop_style = Style::default()
        .fg(Color::DarkGray)
        .add_modifier(Modifier::DIM);
    if col.frac_w > 0 {
        let n_int = 2.min(col.int_w);
        let n_frac = 3usize.saturating_sub(n_int).min(col.frac_w);
        spans.push(Span::styled(
            format!("{:>w$}", "\u{2014}".repeat(n_int), w = col.int_w),
            drop_style,
        ));
        spans.push(Span::styled(
            format!("{:<w$}", "\u{2014}".repeat(n_frac), w = col.frac_w),
            drop_style,
        ));
    } else {
        let n = 3.min(col.compact);
        spans.push(Span::styled(
            format!("{:>w$}", "\u{2014}".repeat(n), w = col.compact),
            drop_style,
        ));
    }
}

/// How an extra stat column is laid out.
enum ExtraCol<'c> {
    /// An RTT value, decimal-aligned like the base stats.
    Rtt(&'c RttColWidth),
    /// A right-aligned number of this width, after a glyph.
    Num(usize),
    /// Left-aligned free text of this width, with no glyph.
    Text(usize),
}

/// Layout of `stat`'s column, when it is on.
fn extra_col<'c>(cw: &'c ColWidths, stat: &ExtraStat) -> Option<ExtraCol<'c>> {
    let rtt = |c: &'c Option<RttColWidth>| c.as_ref().map(ExtraCol::Rtt);
    match stat {
        ExtraStat::Mtr => rtt(&cw.mtr),
        ExtraStat::Std => rtt(&cw.std),
        ExtraStat::P01 => rtt(&cw.p01),
        ExtraStat::P10 => rtt(&cw.p10),
        ExtraStat::P50 => rtt(&cw.p50),
        ExtraStat::P95 => rtt(&cw.p95),
        ExtraStat::P99 => rtt(&cw.p99),
        ExtraStat::Srtt => rtt(&cw.srtt),
        ExtraStat::Cv => cw.cv.map(ExtraCol::Num),
        ExtraStat::Seen => cw.seen.map(ExtraCol::Num),
        ExtraStat::Lost => cw.lost.map(ExtraCol::Num),
        ExtraStat::Jitpct => cw.jitpct.map(ExtraCol::Num),
        ExtraStat::Loss => cw.loss.map(ExtraCol::Num),
        ExtraStat::Status => cw.status.map(ExtraCol::Text),
        ExtraStat::Lately => cw.lately.map(ExtraCol::Text),
        ExtraStat::Quality => cw.quality.map(ExtraCol::Text),
        ExtraStat::Events => cw.events.map(ExtraCol::Text),
        _ => None,
    }
}

/// (ascii glyph, unicode glyph, verbose word) labelling a stat column. The
/// free-text columns have no glyph, only a verbose word.
fn extra_label(stat: &ExtraStat) -> (&'static str, &'static str, &'static str) {
    match stat {
        ExtraStat::Mtr => ("w", "\u{03a9}", "mtr"), // Ω
        ExtraStat::Std => ("s", "\u{00b1}", "std"), // ±
        ExtraStat::P01 => ("0", "\u{2080}", "p01"), // ₀
        ExtraStat::P10 => ("1", "\u{2081}", "p10"), // ₁
        ExtraStat::P50 => ("p", "\u{00bd}", "p50"), // ½
        ExtraStat::P95 => ("5", "\u{2085}", "p95"), // ₅
        ExtraStat::P99 => ("9", "\u{2089}", "p99"), // ₉
        ExtraStat::Cv => ("%", "%", "cv"),
        ExtraStat::Srtt => ("t", "\u{03c4}", "srtt"), // τ
        ExtraStat::Seen => ("u", "\u{2191}", "seen"),
        ExtraStat::Lost => ("d", "\u{2193}", "lost"),
        ExtraStat::Jitpct => ("J", "\u{0394}", "jit%"), // Δ
        ExtraStat::Loss => ("L", "\u{2113}", "loss%"),  // ℓ
        ExtraStat::Status => ("", "", "status"),
        ExtraStat::Lately => ("", "", "lately"),
        ExtraStat::Quality => ("", "", "quality"),
        ExtraStat::Events => ("", "", "events"),
        _ => ("", "", ""),
    }
}

/// A per-target statistic, e.g. `TargetState::win_p95`.
/// The `lately` column's word, in its color: grey while a reply is overdue, as
/// it isn't confirmed right now.
pub fn lately_span(s: &TargetState, ascii: bool, theme: &Theme) -> Span<'static> {
    let mut span = quality_span(crate::ui::probe_quality_cell(s), ascii, theme);
    if s.overdue && crate::ui::probe_quality_cell(s) != QualityCell::NoData {
        span.style = Style::default().fg(Color::DarkGray);
    }
    span
}

/// A quality verdict's word, in its color.
pub fn quality_span(cell: QualityCell, ascii: bool, theme: &Theme) -> Span<'static> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let style = match cell {
        QualityCell::NoData => dim,
        QualityCell::NoReply | QualityCell::Struggling => Style::default().fg(theme.drop_color),
        QualityCell::Lossy => Style::default().fg(theme.rtt_warn),
        QualityCell::Good => dim.fg(theme.rtt_good),
        QualityCell::Word(Quality::Slow | Quality::Degraded, _) => {
            Style::default().fg(theme.rtt_warn)
        }
        QualityCell::Word(_, _) => Style::default().fg(theme.ip_change),
    };
    Span::styled(cell.text(ascii), style)
}

/// `quality_span` for a run that's over: too little data is final, not "probing".
pub fn run_quality_span(cell: QualityCell, ascii: bool, theme: &Theme) -> Span<'static> {
    let mut span = quality_span(cell, ascii, theme);
    if cell == QualityCell::NoData {
        span.content = "~".into();
    }
    span
}

type StatFn = fn(&TargetState) -> f64;

/// Settings and styles shared by the parts of one stats line.
struct StatsLine<'a> {
    pub(super) s: &'a TargetState,
    pub(super) cw: &'a ColWidths,
    pub(super) theme: &'a Theme,
    pub(super) ascii: bool,
    pub(super) stats_window: bool,
    pub(super) verbose_labels: bool,
    pub(super) gap: usize,
    pub(super) interval_ms: u64,
    pub(super) dim: Style,
    pub(super) mid: Style,
    pub(super) bright: Style,
}

impl StatsLine<'_> {
    /// Symbol/word for a stat label: verbose_labels swaps the single-char glyph for the
    /// full word (with a trailing space, since word labels don't glue to the value the
    /// way glyphs do).
    pub(super) fn sym(
        &self,
        ascii_c: &'static str,
        uni_c: &'static str,
        word: &'static str,
    ) -> String {
        if self.verbose_labels {
            format!("{} ", word)
        } else if self.ascii {
            ascii_c.to_string()
        } else {
            uni_c.to_string()
        }
    }

    fn push_gap(&self, spans: &mut Vec<Span<'static>>) {
        spans.push(Span::raw(" ".repeat(self.gap)));
    }

    /// Gap, then the dim label of a stat column.
    fn push_label(
        &self,
        spans: &mut Vec<Span<'static>>,
        label: (&'static str, &'static str, &'static str),
    ) {
        self.push_gap(spans);
        spans.push(Span::styled(self.sym(label.0, label.1, label.2), self.dim));
    }

    pub(super) fn hidden(&self, b: &BaseStat) -> bool {
        self.cw.hidden_base_stats.contains(b)
    }

    /// Placeholders for every column while the target waits for its first reply.
    fn push_waiting(&self, spans: &mut Vec<Span<'static>>, show_current_rtt: bool) {
        let (d, dim, cw) = (STAT_NONE, self.dim, self.cw);
        if show_current_rtt {
            push_rtt_placeholder(spans, d, dim, &cw.rtt);
        }
        if !self.hidden(&BaseStat::Avg) {
            self.push_label(spans, ("~", "\u{2248}", "avg"));
            push_rtt_placeholder(spans, d, dim, &cw.rtt);
        }
        if !self.hidden(&BaseStat::Range) {
            self.push_label(spans, ("r", "\u{21D5}", "range"));
            spans.push(Span::styled(
                format!("{:>w$}", d, w = cw.range_compact),
                dim,
            ));
            spans.push(Span::styled("-", dim));
            spans.push(Span::styled(
                format!("{:>w$}", d, w = cw.range_compact),
                dim,
            ));
        }
        if !self.hidden(&BaseStat::Jitter) {
            self.push_label(spans, ("j", "\u{03b4}", "jitter"));
            push_rtt_placeholder(spans, d, dim, &cw.jitter);
        }
        // Extra stat placeholders for waiting state - rendered in stat_order
        for stat in &cw.stat_order {
            let label = extra_label(stat);
            match extra_col(cw, stat) {
                None => {}
                Some(ExtraCol::Text(_)) if *stat == ExtraStat::Events => {}
                Some(ExtraCol::Text(w)) => {
                    self.push_gap(spans);
                    if self.verbose_labels {
                        spans.push(Span::styled(format!("{} ", label.2), dim));
                    }
                    spans.push(Span::styled(format!("{:<w$}", d, w = w + 1), dim));
                }
                Some(ExtraCol::Rtt(col)) => {
                    self.push_label(spans, label);
                    push_rtt_placeholder(spans, d, dim, col);
                }
                Some(ExtraCol::Num(w)) => {
                    self.push_label(spans, label);
                    spans.push(Span::styled(format!("{:>w$}", d, w = w), dim));
                }
            }
        }
    }

    /// avg, range and jitter, unless hidden.
    fn push_base_stats(&self, spans: &mut Vec<Span<'static>>) {
        let (s, cw, dim, mid, bright) = (self.s, self.cw, self.dim, self.mid, self.bright);
        let (avg_val, min_val, max_val, jit_val) = if self.stats_window {
            (s.win_avg(), s.win_min(), s.win_max(), s.win_jitter_avg())
        } else {
            (s.avg_latency(), s.life_min(), s.life_max(), s.avg_jitter())
        };
        if !self.hidden(&BaseStat::Avg) {
            self.push_label(spans, ("~", "\u{2248}", "avg"));
            push_rtt_val(spans, avg_val, &cw.rtt, bright, mid);
        }
        if !self.hidden(&BaseStat::Range) {
            let range_val = |val: f64| {
                Span::styled(
                    format!("{:>w$}", fmt_rtt_nodec(val), w = cw.range_compact),
                    bright,
                )
            };
            self.push_label(spans, ("r", "\u{21D5}", "range"));
            spans.push(range_val(min_val));
            spans.push(Span::styled("-", dim));
            spans.push(range_val(max_val));
        }
        if !self.hidden(&BaseStat::Jitter) {
            self.push_label(spans, ("j", "\u{03b4}", "jitter"));
            if jit_val > 0.0 {
                push_rtt_val(spans, jit_val, &cw.jitter, bright, mid);
            } else {
                push_rtt_placeholder(spans, STAT_NONE, dim, &cw.jitter);
            }
        }
    }

    /// Drop count over probes sent, coloured by loss rate (flashing on a new drop).
    fn push_drops(&self, spans: &mut Vec<Span<'static>>) {
        let (s, dim) = (self.s, self.dim);
        let (drop_count, drop_denom) = if self.stats_window {
            let total = s.win_drops as usize + s.window.len();
            (s.win_drops as u64, total as u64)
        } else {
            (s.drops as u64, s.total_sent)
        };
        let num_style = if s.drop_flash > 0 {
            Style::default()
                .fg(Color::White)
                .bg(self.theme.drop_color)
                .add_modifier(Modifier::BOLD)
        } else if drop_count > 0 && drop_denom > 0 {
            let rate = drop_count as f64 / drop_denom as f64;
            Style::default()
                .fg(self.theme.drop_num_color(rate))
                .add_modifier(Modifier::BOLD)
        } else {
            dim
        };
        self.push_label(spans, ("v", "\u{21e3}", "loss"));
        if drop_denom == 0 {
            spans.push(Span::styled(
                format!("{:>w$}", "\u{2014}", w = self.cw.drp),
                dim,
            ));
        } else {
            let num_str = fmt_count(drop_count);
            let denom_str = fmt_count(drop_denom);
            let pad = self
                .cw
                .drp
                .saturating_sub(num_str.len() + 1 + denom_str.len());
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(num_str, num_style));
            spans.push(Span::styled(if self.ascii { "/" } else { "\u{00b7}" }, dim)); // · (ASCII "." would read as a decimal)
            spans.push(Span::styled(denom_str, dim));
        }
    }

    /// Duplicate count and percentage.
    fn push_dups(&self, spans: &mut Vec<Span<'static>>) {
        let s = self.s;
        let (dup_count, dup_denom) = if self.stats_window {
            let total = s.win_drops as usize + s.window.len();
            (s.win_dups as u64, total as u64)
        } else {
            (s.dups as u64, s.total_sent)
        };
        let dup_pct = if dup_denom == 0 {
            0.0
        } else {
            dup_count as f64 / dup_denom as f64 * 100.0
        };
        let dup_style = if dup_count > 0 {
            Style::default()
                .fg(self.theme.rtt_warn)
                .add_modifier(Modifier::BOLD)
        } else {
            self.bright
        };
        let dup_pct_str = format!(
            "{:>4}",
            if dup_pct < 10.0 {
                format!("{:.1}%", dup_pct)
            } else {
                format!("{:.0}%", dup_pct)
            }
        );
        self.push_label(spans, ("+", "\u{2295}", "dup"));
        spans.push(Span::styled(
            format!("{:>w$}", fmt_count(dup_count), w = self.cw.dup),
            dup_style,
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(dup_pct_str, dup_style));
    }

    /// One extra stat column. The caller has already pushed the gap before it;
    /// columns drawn elsewhere (or not at all) take it back.
    fn push_extra(&self, stat: &ExtraStat, spans: &mut Vec<Span<'static>>) {
        let (s, cw, dim, mid, bright) = (self.s, self.cw, self.dim, self.mid, self.bright);
        let sym = |stat: &ExtraStat| {
            let (a, u, w) = extra_label(stat);
            Span::styled(self.sym(a, u, w), dim)
        };
        match stat {
            ExtraStat::Mtr => {
                if let Some(ref col) = cw.mtr {
                    spans.push(sym(stat));
                    let mtr_val = if self.stats_window {
                        s.win_mtr()
                    } else {
                        s.life_mtr()
                    };
                    let has_drops = if self.stats_window {
                        s.win_drops > 0
                    } else {
                        s.drops > 0
                    };
                    if let Some(mtr) = mtr_val {
                        push_rtt_val(spans, mtr, col, bright, mid);
                    } else {
                        push_rtt_placeholder(
                            spans,
                            if has_drops { "\u{221e}" } else { "~" },
                            if has_drops { bright } else { dim },
                            col,
                        );
                    }
                }
            }
            ExtraStat::Std => {
                if let Some(ref col) = cw.std {
                    spans.push(sym(stat));
                    let std_val = if self.stats_window {
                        s.win_stddev()
                    } else {
                        s.life_stddev()
                    };
                    push_rtt_val(spans, std_val, col, bright, mid);
                }
            }
            ExtraStat::P01 | ExtraStat::P10 | ExtraStat::P50 | ExtraStat::P95 | ExtraStat::P99 => {
                if let Some(ExtraCol::Rtt(col)) = extra_col(cw, stat) {
                    spans.push(sym(stat));
                    match self.percentile(stat) {
                        Some(v) => push_rtt_val(spans, v, col, bright, mid),
                        None => push_rtt_placeholder(spans, STAT_NONE, dim, col),
                    }
                }
            }
            ExtraStat::Cv => {
                if let Some(cv_w) = cw.cv {
                    spans.push(sym(stat));
                    let cv = if self.stats_window {
                        s.win_cv()
                    } else {
                        s.life_cv()
                    };
                    if cv > 0.0 {
                        spans.push(Span::styled(
                            format!("{:>w$}", fmt_cv(cv), w = cv_w),
                            bright,
                        ));
                    } else {
                        spans.push(Span::styled(format!("{:>w$}", STAT_NONE, w = cv_w), dim));
                    }
                }
            }
            ExtraStat::Srtt => {
                if let Some(ref col) = cw.srtt {
                    spans.push(sym(stat));
                    if s.srtt > 0.0 {
                        push_rtt_val(spans, s.srtt, col, bright, mid);
                    } else {
                        push_rtt_placeholder(spans, STAT_NONE, dim, col);
                    }
                }
            }
            ExtraStat::Seen | ExtraStat::Lost => self.push_since(stat, spans),
            ExtraStat::Status => self.push_status(spans),
            ExtraStat::Lately => self.push_lately(spans),
            ExtraStat::Quality => self.push_quality(spans),
            ExtraStat::Jitpct => self.push_jitpct(spans),
            ExtraStat::Loss => self.push_loss_pct(spans),
            // Remove the gap we pushed: events are drawn right after the up/down
            // badge instead, and the rest aren't text columns.
            _ => {
                spans.pop();
            }
        }
    }

    /// A percentile column's value over the window or lifetime, if there is data.
    fn percentile(&self, stat: &ExtraStat) -> Option<f64> {
        let s = self.s;
        let (win, life): (StatFn, StatFn) = match stat {
            ExtraStat::P01 => (TargetState::win_p01, TargetState::life_p01),
            ExtraStat::P10 => (TargetState::win_p10, TargetState::life_p10),
            ExtraStat::P50 => (TargetState::win_median, TargetState::life_median),
            ExtraStat::P95 => (TargetState::win_p95, TargetState::life_p95),
            ExtraStat::P99 => (TargetState::win_p99, TargetState::life_p99),
            _ => return None,
        };
        if self.stats_window && !s.window.is_empty() {
            Some(win(s))
        } else if !self.stats_window && s.has_life_rtts() {
            Some(life(s))
        } else {
            None
        }
    }

    /// Time since the last reply (seen, ↑) or drop (lost, ↓). Both read in
    /// the drop colour while the target is down; "~" (never) is dimmed.
    fn push_since(&self, stat: &ExtraStat, spans: &mut Vec<Span<'static>>) {
        let s = self.s;
        let (w_opt, at) = if *stat == ExtraStat::Seen {
            (self.cw.seen, s.last_up)
        } else {
            (self.cw.lost, s.last_drop_at)
        };
        let Some(w) = w_opt else { return };
        let style = if at.is_none() {
            self.dim
        } else if s.cur_drop_streak > 0 {
            Style::default()
                .fg(self.theme.drop_color)
                .add_modifier(Modifier::BOLD)
        } else {
            self.bright
        };
        let (a, u, word) = extra_label(stat);
        spans.push(Span::styled(self.sym(a, u, word), self.dim));
        spans.push(Span::styled(
            format!("{:>w$}", fmt_since(at, Instant::now()), w = w),
            style,
        ));
    }

    fn push_status(&self, spans: &mut Vec<Span<'static>>) {
        let Some(status_w) = self.cw.status else {
            return;
        };
        // No compact glyph (self-explanatory text, e.g. "ok · no loss for 30s") -
        // only the single-target verbose view gets a word label. Left-aligned,
        // unlike the numeric columns, since it's free text.
        if self.verbose_labels {
            spans.push(Span::styled("status ", self.dim));
        }
        // The lately column, when on, already says what the quality word would.
        let summary =
            StatusSummary::from_state(self.s, Instant::now(), self.interval_ms, self.stats_window)
                .with_quality(self.cw.lately.is_none());
        let parts = probe_status_spans(&summary, self.ascii, self.theme, self.bright);
        let text_w: usize = parts.iter().map(|p| p.content.chars().count()).sum();
        spans.extend(parts);
        // +1: glyph-less columns still take the 1-col glyph slot the header
        // and width budget reserve, so later columns line up with their labels.
        if text_w < status_w + 1 {
            spans.push(Span::raw(" ".repeat(status_w + 1 - text_w)));
        }
    }

    fn push_lately(&self, spans: &mut Vec<Span<'static>>) {
        let Some(w) = self.cw.lately else { return };
        self.push_word(spans, lately_span(self.s, self.ascii, self.theme), w);
    }

    fn push_quality(&self, spans: &mut Vec<Span<'static>>) {
        let Some(w) = self.cw.quality else { return };
        if self.verbose_labels {
            spans.push(Span::styled("quality ", self.dim));
        }
        let cell = crate::ui::quality_cell(self.s, self.stats_window);
        self.push_word(spans, quality_span(cell, self.ascii, self.theme), w);
    }

    fn push_word(&self, spans: &mut Vec<Span<'static>>, word: Span<'static>, w: usize) {
        // Self-explanatory word, so no glyph (like status). Left-aligned free text.
        spans.push(Span::styled(
            format!("{:<w$}", word.content, w = w + 1),
            word.style,
        )); // +1: see status
    }

    fn push_jitpct(&self, spans: &mut Vec<Span<'static>>) {
        let Some(jp_w) = self.cw.jitpct else { return };
        // Window or lifetime, like the other numeric columns. Coloured like
        // the lately column's "jittery" when it's past that grade's
        // thresholds (incl. the ms floor, so a high % on a sub-ms RTT stays
        // plain). Checked against the value shown, not the grade: the
        // grade judges only the last few minutes (with hysteresis), which
        // can differ from the window or lifetime this column covers.
        spans.push(Span::styled(self.sym("J", "\u{0394}", "jit%"), self.dim)); // Δ
        let pct = self.s.jitter_pct(self.stats_window);
        let hot = self.s.jitter_over_threshold(self.stats_window);
        let style = if pct.is_none() {
            self.dim
        } else if hot {
            Style::default().fg(self.theme.ip_change)
        } else {
            self.bright
        };
        spans.push(Span::styled(
            format!("{:>w$}", fmt_jitpct(pct), w = jp_w),
            style,
        ));
    }

    fn push_loss_pct(&self, spans: &mut Vec<Span<'static>>) {
        let Some(ls_w) = self.cw.loss else { return };
        // Window or lifetime, like the drops column, and coloured the same way.
        spans.push(Span::styled(self.sym("L", "\u{2113}", "loss%"), self.dim)); // ℓ
        let pct = self.s.loss_pct(self.stats_window);
        let style = match pct {
            Some(p) if p > 0.0 => Style::default()
                .fg(self.theme.drop_num_color(p / 100.0))
                .add_modifier(Modifier::BOLD),
            _ => self.dim,
        };
        spans.push(Span::styled(
            format!("{:>w$}", fmt_loss_col(pct), w = ls_w),
            style,
        ));
    }
}

#[cfg(test)]
mod quality_column_tests {
    use super::*;
    use crate::cli::ExtraStat;

    /// Stats line options for tests: no extras, gap 2, 1 s intervals.
    fn test_stats_opts<'a>(cw: &'a ColWidths, theme: &'a Theme) -> StatsLineOpts<'a> {
        StatsLineOpts {
            ascii: false,
            stats_window: false,
            shared_scale: 50.0,
            cw,
            show_range: false,
            show_status_badge: false,
            show_current_rtt: false,
            theme,
            show_drp: false,
            show_dup: false,
            tick: 0,
            gap: 2,
            verbose_labels: false,
            interval_ms: 1_000,
            graph_interval_ms: 1_000,
        }
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn lately_header_lines_up_with_its_value_after_status() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        for seq in 0..20usize {
            s.record_sent(seq);
            s.record_result(seq, Ok(if seq % 2 == 0 { 5.0 } else { 25.0 }), 0, false);
        }
        let states = vec![s];
        let extras = vec![ExtraStat::Status, ExtraStat::Lately];
        let cw = crate::ui::compute_col_widths(
            &states,
            false,
            &extras,
            &[],
            false,
            &crate::cli::ColumnVis::default(),
            1_000,
        );
        let theme = crate::cli::ThemeName::Default.to_theme();
        let pfx = KeysPrefix {
            lead: 0,
            probe: 0,
            name: 0,
            addr: 0,
            trailer: 0,
            resolve: 0,
            status: 0,
            pings_gap: 0,
            pings: 0,
            gauge_spans: vec![],
            inline_range_w: 0,
            inline_range_label: String::new(),
            inline_range_spans: vec![],
        };
        let hdr = text(&build_stats_keys_line(
            &pfx, &cw, 2, false, false, false, false,
        ));
        let row = text(&build_stats_line(&states[0], &test_stats_opts(&cw, &theme)));
        let col = |s: &str, needle: &str| {
            s.chars()
                .collect::<Vec<_>>()
                .windows(needle.chars().count())
                .rposition(|w| w.iter().collect::<String>() == needle)
        };
        // Compare offsets from the status column, so a label wider than its value
        // earlier in the line (e.g. "jitter" over a 5-char value) doesn't matter.
        let h = col(&hdr, "lately")
            .zip(col(&hdr, "status"))
            .map(|(q, st)| q - st);
        let r = col(&row, "jittery")
            .zip(col(&row, "ok \u{00b7}"))
            .map(|(q, st)| q - st);
        assert!(
            h.is_some() && h == r,
            "header {h:?} vs value {r:?}\n{hdr:?}\n{row:?}"
        );
        // The lately column is on, so the status text leaves the word to it.
        assert_eq!(row.matches("jittery").count(), 1, "{row:?}");
    }

    #[test]
    fn jitpct_header_lines_up_with_its_value() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        for seq in 0..20usize {
            s.record_sent(seq);
            s.record_result(seq, Ok(if seq % 2 == 0 { 5.0 } else { 25.0 }), 0, false);
        }
        let states = vec![s];
        let extras = vec![ExtraStat::Cv, ExtraStat::Jitpct];
        let cw = crate::ui::compute_col_widths(
            &states,
            false,
            &extras,
            &[],
            false,
            &crate::cli::ColumnVis::default(),
            1_000,
        );
        let theme = crate::cli::ThemeName::Default.to_theme();
        let pfx = KeysPrefix {
            lead: 0,
            probe: 0,
            name: 0,
            addr: 0,
            trailer: 0,
            resolve: 0,
            status: 0,
            pings_gap: 0,
            pings: 0,
            gauge_spans: vec![],
            inline_range_w: 0,
            inline_range_label: String::new(),
            inline_range_spans: vec![],
        };
        let hdr = text(&build_stats_keys_line(
            &pfx, &cw, 2, false, false, false, false,
        ));
        let row = text(&build_stats_line(&states[0], &test_stats_opts(&cw, &theme)));
        let col = |s: &str, needle: &str| {
            s.chars()
                .collect::<Vec<_>>()
                .windows(needle.chars().count())
                .position(|w| w.iter().collect::<String>() == needle)
        };
        // Offsets from the cv column, so a label wider than its value earlier in
        // the line (e.g. "jitter" over a 5-char value) doesn't matter.
        let h = col(&hdr, "jit%").zip(col(&hdr, "cv")).map(|(j, c)| j - c);
        let r = col(&row, "\u{0394}")
            .zip(col(&row, "%"))
            .map(|(j, c)| j - c);
        assert!(
            h.is_some() && h == r,
            "header {h:?} vs value {r:?}\n{hdr:?}\n{row:?}"
        );
        assert!(row.contains("\u{0394}133%"), "{row:?}");
    }
}
