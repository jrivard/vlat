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

//! The single view's history rows (`--history-rows`, Up/Down): one row per
//! probe, newest at the bottom, each an RTT label and a bar on the shared
//! scale.
//!
//! - The block is bottom-anchored: rows not filled yet are the top ones.
//! - A row's label is highlighted briefly when its probe resolves
//!   (`HISTORY_ARRIVAL_MS`), wherever it is; its bar isn't.
//! - A bar is green up to the average plus the mean jitter, orange past it;
//!   the average is marked. A bar past the scale ends in an overflow mark.
//! - A drop fills its bar with a dim pattern in the drop color, so an outage
//!   reads as a band.
//! - A probe still in flight holds its place with a dim `?` row once a newer
//!   one has resolved, so the rows don't shift when it does. While the target
//!   is overdue or down, the newest ones show too.
//! - A pause in sending (the machine slept, vlat was stopped) gets a
//!   separator row saying how long it was, since rows count probes, not time.
//! - While the scale changes, the bars slide to it, and with more than 3 rows
//!   showing (or while the block's top row is still blank), the top row
//!   becomes a ruler whose ticks slide with it. The
//!   ruler marks and labels the average, stays up a few seconds after the
//!   change and then fades out (`RULER_HOLD_SECS`, `RULER_FADE_SECS`). Up/Down
//!   and a terminal resize show it too, for `RULER_SHOW_SECS`.

use super::truncate_line;
use crate::cli::Args;
use crate::constants::{BAR_ANIM_SECS, HISTORY_ARRIVAL_MS};
use crate::state::TargetState;
use crate::time::Instant;
use crate::types::Sample;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::time::Duration;

fn dim_color(color: Color, factor: f64) -> Color {
    let (r, g, b) = crate::ui::theme::color_to_rgb(color);
    Color::Rgb(
        (r as f64 * factor).min(255.0) as u8,
        (g as f64 * factor).min(255.0) as u8,
        (b as f64 * factor).min(255.0) as u8,
    )
}

/// Width of the gap between a row's label and its bar.
const GAP: usize = 1;
/// Brightness of the bars' average marker, of the theme's `graph_avg`.
const AVG_MARK_BRIGHTNESS: f64 = 0.55;
/// The ruler takes the block's top row: always while that row is still
/// blank, and over a sample only with more sample rows than this.
const RULER_MIN_ROWS: usize = 3;
/// Brightness boost of the newest row just after it arrives.
const ARRIVAL_BOOST: f64 = 1.35;

/// One row of the block.
#[derive(Clone, Debug, PartialEq)]
enum HistRow {
    Sample {
        /// Index into `TargetState::history`.
        idx: usize,
        /// `Pending` is a probe still in flight, holding its place.
        sample: Sample,
        tier: u8,
    },
    /// A pause in sending of this many seconds, above the first sample after it.
    Pause(f64),
}

/// The block's rows, oldest first: at most `n` of them, from the first
/// successful reply on. A probe still in flight gets a row only once a newer one
/// has resolved, or while the target is overdue or down: normally the newest
/// would just flicker by. Cancelled probes never get one. A marked pause
/// (`TargetState::history_pauses`) goes above the sample sent after it.
fn history_rows(state: &TargetState, n: usize) -> Vec<HistRow> {
    // Starting at the first successful reply keeps a long pre-success drop
    // backlog out of the block.
    let since = state.first_success_idx.unwrap_or(0);
    let mut show_waiting = state.overdue || state.is_currently_down();
    let mut rows = Vec::with_capacity(n);
    for (i, s) in state.history.iter().enumerate().skip(since).rev() {
        if rows.len() >= n {
            break;
        }
        if !s.is_pending() {
            show_waiting = true;
        } else if !show_waiting || !state.is_waiting_for(i) {
            continue;
        }
        rows.push(HistRow::Sample {
            idx: i,
            sample: s.clone(),
            tier: state.circle_history.get(i).copied().unwrap_or(1),
        });
        if let Some(secs) = state.pause_before_sample(i) {
            rows.push(HistRow::Pause(secs));
        }
    }
    rows.truncate(n);
    rows.reverse();
    rows
}

/// The single view's recent-history rows, into the first `n_hist` of `chunks`.
pub(super) fn render_single_target_history(
    f: &mut Frame,
    chunks: &[Rect],
    n_hist: usize,
    max_bar_w: usize,
    state: &TargetState,
    args: &Args,
    shared_scale: f64,
) {
    let rows = history_rows(state, n_hist);
    let samples = || {
        rows.iter().filter_map(|r| match r {
            HistRow::Sample { sample, .. } => Some(sample),
            HistRow::Pause(_) => None,
        })
    };
    let label = HistoryLabelFmt::for_samples(samples());
    let scale = HistoryScale::of(state, shared_scale);
    let now = Instant::now();
    let ruler = state
        .ruler_alpha(now)
        .filter(|_| ruler_fits(rows.len(), samples().count(), n_hist))
        .map(|alpha| {
            // A scale change still showing names where it went; a ruler shown
            // without one (Up/Down, a resize) just the scale.
            let (from, to) = state
                .rescaled
                .filter(|r| r.ruler_alpha(now).is_some())
                .map_or((scale.now, scale.now), |r| (r.from, r.to));
            RulerSpec {
                now: scale.now,
                from,
                to,
                avg: history_avg(state, args),
                alpha,
                avg_color: args.theme.c(args.theme.graph_avg),
            }
        });
    let arrived = state
        .last_resolved_at()
        .is_some_and(|t| t.elapsed() < Duration::from_millis(HISTORY_ARRIVAL_MS));
    let ctx = RowCtx {
        label,
        scale,
        avg: history_avg(state, args),
        warn_from: history_warn_from(state, args),
        args,
    };

    // Bottom-anchored: the newest row sits just above the status line.
    let top = n_hist - rows.len();
    for (i, row) in rows.iter().enumerate() {
        let pos = top + i;
        if ruler.is_some() && pos == 0 {
            continue; // the ruler takes the top row
        }
        let chunk = chunks[pos];
        let content_w = chunk.width as usize;
        if content_w <= label.width + GAP {
            continue;
        }
        let resolved_last =
            matches!(row, HistRow::Sample { idx, .. } if state.last_resolved_idx == Some(*idx));
        let fmt = HistoryRowFmt {
            bar_w: (content_w - label.width - GAP).min(max_bar_w),
            arrived: resolved_last && arrived,
        };
        let spans = match row {
            HistRow::Sample { sample, tier, .. } => sample_row_spans(sample, *tier, &fmt, &ctx),
            HistRow::Pause(secs) => pause_row_spans(*secs, &fmt, &ctx),
        };
        let line = truncate_line(Line::from(spans), content_w);
        f.render_widget(Paragraph::new(line), chunk);
    }
    if let Some(spec) = ruler {
        let chunk = chunks[0];
        let content_w = chunk.width as usize;
        if content_w > label.width + GAP {
            let bar_w = (content_w - label.width - GAP).min(max_bar_w);
            let spans = ruler_spans(&spec, label.width, bar_w, args.ascii);
            f.render_widget(
                Paragraph::new(truncate_line(Line::from(spans), content_w)),
                chunk,
            );
        }
    }
}

/// Whether the scale ruler can take the block's top row: when nothing is
/// there yet (`rows` filled of `n_hist`), or when covering the oldest row
/// still leaves more than `RULER_MIN_ROWS` samples showing.
fn ruler_fits(rows: usize, samples: usize, n_hist: usize) -> bool {
    n_hist > 0 && (rows < n_hist || samples > RULER_MIN_ROWS)
}

/// The average the bars mark: the stats window's, or the lifetime one when
/// the window is empty or off.
fn history_avg(state: &TargetState, args: &Args) -> f64 {
    let win = if args.is_window() {
        state.win_avg()
    } else {
        0.0
    };
    if win > 0.0 {
        win
    } else {
        state.avg_latency()
    }
}

/// Where a bar turns from green to orange: the average plus the mean jitter,
/// so ordinary variation stays green. None until there's an average.
fn history_warn_from(state: &TargetState, args: &Args) -> Option<f64> {
    let avg = history_avg(state, args);
    let jitter = if args.is_window() && !state.jitter_window.is_empty() {
        state.win_jitter_avg()
    } else {
        state.avg_jitter()
    };
    (avg > 0.0).then_some(avg + jitter)
}

/// The scale the bars are drawn against, mid-animation included.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HistoryScale {
    /// The scale this frame: the target, or partway to it.
    now: f64,
}

impl HistoryScale {
    fn of(state: &TargetState, shared_scale: f64) -> Self {
        let animating = state.scale_anim.is_some() && state.bar_anim_old > 0.0;
        if !animating {
            return HistoryScale { now: shared_scale };
        }
        let elapsed = state
            .bar_anim_start
            .map_or(0.0, |t| t.elapsed().as_secs_f64());
        let frac = (elapsed / BAR_ANIM_SECS).clamp(0.0, 1.0);
        // Ease out: most of the move up front, settling gently.
        let eased = 1.0 - (1.0 - frac).powi(3);
        let from = state.bar_anim_old;
        HistoryScale {
            now: from + (shared_scale - from) * eased,
        }
    }
}

/// How the history rows' RTT labels are written: one precision for every row
/// on screen, chosen by the largest value (2 decimals under 10ms, 1 under
/// 100ms, else none, as `fmt_rtt` does for a single value), and one width, so
/// the labels right-align with their decimal points in a column.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HistoryLabelFmt {
    decimals: usize,
    /// At least 5, the width of a 2-decimal value under 10ms.
    width: usize,
}

impl HistoryLabelFmt {
    fn for_samples<'a>(samples: impl Iterator<Item = &'a Sample> + Clone) -> Self {
        let max = samples.clone().filter_map(Sample::rtt).fold(0.0, f64::max);
        let decimals = if max < 10.0 {
            2
        } else if max < 100.0 {
            1
        } else {
            0
        };
        let width = samples
            .filter_map(Sample::rtt)
            .map(|v| format!("{v:.decimals$}").len())
            .fold(5, usize::max);
        HistoryLabelFmt { decimals, width }
    }

    /// The RTT label, right-aligned to the shared width.
    fn rtt(&self, ms: f64) -> String {
        let (w, d) = (self.width, self.decimals);
        if ms <= 0.0 {
            format!("{:>w$}", "~")
        } else {
            format!("{ms:>w$.d$}")
        }
    }
}

/// What every row of one frame shares.
struct RowCtx<'a> {
    label: HistoryLabelFmt,
    scale: HistoryScale,
    avg: f64,
    warn_from: Option<f64>,
    args: &'a Args,
}

/// Layout and look of one row.
struct HistoryRowFmt {
    bar_w: usize,
    /// The probe that resolved last, just now: its label is highlighted.
    arrived: bool,
}

impl HistoryRowFmt {
    fn style(&self, color: Color, factor: f64) -> Style {
        Style::default().fg(dim_color(color, factor))
    }

    /// The label's style: bold and brighter on a row that just arrived. Only
    /// the label is highlighted; the bar keeps its usual look.
    fn label_style(&self, color: Color) -> Style {
        if self.arrived {
            self.style(color, ARRIVAL_BOOST)
                .add_modifier(Modifier::BOLD)
        } else {
            self.style(color, 1.0)
        }
    }
}

/// A sample's row: its label, a gap and its bar.
fn sample_row_spans(
    sample: &Sample,
    tier: u8,
    fmt: &HistoryRowFmt,
    ctx: &RowCtx,
) -> Vec<Span<'static>> {
    let theme = &ctx.args.theme;
    let ascii = ctx.args.ascii;
    match sample {
        Sample::Hit(rtt) => {
            let color = match tier {
                0 => theme.rtt_good,
                2 => theme.rtt_warn,
                255 => theme.drop_color,
                _ => theme.rtt_normal,
            };
            let mut spans = vec![
                Span::styled(ctx.label.rtt(*rtt), fmt.label_style(color)),
                Span::raw(" ".repeat(GAP)),
            ];
            let scale = ctx.scale.now;
            let on_scale = |v: f64| (scale > 0.0).then(|| v / scale);
            let bar = BarSpec {
                w: fmt.bar_w,
                ratio: on_scale(*rtt).unwrap_or(0.0),
                avg: on_scale(ctx.avg).filter(|_| ctx.avg > 0.0),
                warn_from: ctx.warn_from.and_then(on_scale),
            };
            let colors = BarColors {
                bar: fmt.style(color, 0.8),
                good: fmt.style(theme.rtt_good, 0.8),
                warn: fmt.style(theme.rtt_warn, 0.8),
                // The theme's average color (as in the graph view), dimmed so
                // the marker sits behind the bars.
                avg: fmt.style(theme.c(theme.graph_avg), AVG_MARK_BRIGHTNESS),
                over: fmt.style(theme.rtt_warn, 1.2).add_modifier(Modifier::BOLD),
            };
            push_cells(&mut spans, &bar_cells(&bar, &colors, ascii));
            spans
        }
        Sample::Drop => {
            let sym = if ascii { "x" } else { "\u{d7}" };
            let w = ctx.label.width;
            let pattern = if ascii { "~" } else { "\u{254c}" };
            vec![
                Span::styled(format!("{sym:^w$}"), fmt.label_style(theme.drop_color)),
                Span::raw(" ".repeat(GAP)),
                Span::styled(pattern.repeat(fmt.bar_w), fmt.style(theme.drop_color, 0.5)),
            ]
        }
        // Dimmer and sparser than a drop: no verdict yet.
        Sample::Pending => {
            let w = ctx.label.width;
            let pattern = if ascii { "." } else { "\u{2508}" };
            let color = theme.rtt_warn;
            vec![
                Span::styled(format!("{:^w$}", "?"), fmt.style(color, 0.8)),
                Span::raw(" ".repeat(GAP)),
                Span::styled(pattern.repeat(fmt.bar_w), fmt.style(color, 0.35)),
            ]
        }
    }
}

/// A pause separator: "┄┄ paused 2m 15s ┄┄┄…" across the bar, dim.
fn pause_row_spans(secs: f64, fmt: &HistoryRowFmt, ctx: &RowCtx) -> Vec<Span<'static>> {
    let fill = if ctx.args.ascii { "." } else { "\u{2504}" };
    let text = format!(" paused {} ", crate::ui::status_text::format_elapsed(secs));
    let lead = 2.min(fmt.bar_w);
    let rest = fmt.bar_w.saturating_sub(lead + text.chars().count());
    let style = fmt.style(Color::White, 0.6);
    vec![
        Span::raw(" ".repeat(ctx.label.width + GAP)),
        Span::styled(fill.repeat(lead), style),
        Span::styled(text, style),
        Span::styled(fill.repeat(rest), style),
    ]
}

/// A history bar's geometry, as fractions of the scale.
struct BarSpec {
    w: usize,
    /// The sample on the scale; over 1.0 when it's past it.
    ratio: f64,
    /// Where to mark the average, if there is one.
    avg: Option<f64>,
    /// Where green turns orange, if there's an average to judge by.
    warn_from: Option<f64>,
}

/// Styles of a bar's parts.
struct BarColors {
    /// The fill when there's no average to judge by.
    bar: Style,
    good: Style,
    warn: Style,
    avg: Style,
    /// The overflow mark.
    over: Style,
}

/// A bar's cells, `spec.w` of them: a small square per cell (`▪`, or `-` in
/// ASCII), green then orange past `warn_from`, the average marked with a dim
/// dotted line in the theme's average color (`┊` / `|`) and an
/// overflow mark (`▸` / `>`) at the end when the sample is past the scale.
/// Blank cells have no style.
fn bar_cells(spec: &BarSpec, c: &BarColors, ascii: bool) -> Vec<(&'static str, Option<Style>)> {
    let w = spec.w;
    if w == 0 {
        return Vec::new();
    }
    let ratio = spec.ratio.clamp(0.0, 1.0);
    // Whole cells, rounded.
    let full = ((ratio * w as f64).round() as usize).min(w);
    let full_ch = if ascii { "-" } else { "\u{25aa}" };
    let fill_style = |i: usize| match (spec.avg, spec.warn_from) {
        (None, _) => c.bar,
        (_, Some(t)) if (i as f64 + 0.5) / w as f64 > t => c.warn,
        _ => c.good,
    };
    let mut cells: Vec<(&'static str, Option<Style>)> = (0..w)
        .map(|i| {
            if i < full {
                (full_ch, Some(fill_style(i)))
            } else {
                (" ", None)
            }
        })
        .collect();
    if let Some(a) = spec.avg {
        let at = ((a * w as f64).round() as usize).min(w - 1);
        cells[at] = (if ascii { "|" } else { "\u{250a}" }, Some(c.avg));
    }
    if spec.ratio > 1.0 {
        cells[w - 1] = (if ascii { ">" } else { "\u{25b8}" }, Some(c.over));
    }
    cells
}

/// Appends `cells`, merging runs of the same style into one span each.
fn push_cells<S: AsRef<str>>(spans: &mut Vec<Span<'static>>, cells: &[(S, Option<Style>)]) {
    let mut run = String::new();
    let mut run_style: Option<Option<Style>> = None;
    for (ch, style) in cells {
        let style = *style;
        if run_style.is_some_and(|s| s != style) {
            spans.push(styled_run(std::mem::take(&mut run), run_style.flatten()));
        }
        run.push_str(ch.as_ref());
        run_style = Some(style);
    }
    if let Some(style) = run_style {
        spans.push(styled_run(run, style));
    }
}

fn styled_run(text: String, style: Option<Style>) -> Span<'static> {
    match style {
        Some(style) => Span::styled(text, style),
        None => Span::raw(text),
    }
}

/// The tick spacing for a ruler up to `max` ms: 1, 2 or 5 times a power of
/// ten, for at most about 6 ticks.
fn ruler_step(max: f64) -> f64 {
    let raw = (max / 6.0).max(f64::MIN_POSITIVE);
    let pow = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * pow)
        .find(|&s| s >= raw)
        .unwrap_or(10.0 * pow)
}

/// What the scale ruler shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct RulerSpec {
    /// The scale this frame, mid-change or settled.
    now: f64,
    from: f64,
    to: f64,
    /// The average to mark; 0 for none.
    avg: f64,
    /// How visible the ruler is, 0-1 (it fades out after the change).
    alpha: f64,
    /// The average mark's and label's color: the theme's `graph_avg`.
    avg_color: Color,
}

/// The scale ruler shown on the top row after the scale changes: "scale",
/// then a dotted line `bar_w` wide with a tick every few ms at the scale this
/// frame, so the ticks slide as it changes, the average marked (`▾`) and
/// labelled where there's room, ending with where the scale went ("▲ 120"),
/// or just the scale ("120") when it's shown without a change.
/// The tick spacing is fixed for the whole change (from the larger of its two
/// ends), so the ticks move rather than jump. Everything is drawn at
/// `spec.alpha` brightness.
fn ruler_spans(spec: &RulerSpec, label_w: usize, bar_w: usize, ascii: bool) -> Vec<Span<'static>> {
    let shade = |factor: f64| Style::default().fg(dim_color(Color::White, factor * spec.alpha));
    let (base, tick, text) = (shade(0.4), shade(0.7), shade(0.85));
    let avg_style = Style::default()
        .fg(dim_color(spec.avg_color, spec.alpha))
        .add_modifier(Modifier::BOLD);
    let (line_ch, tick_ch, avg_ch) = if ascii {
        ("-", "+", "|")
    } else {
        ("\u{2508}", "\u{250a}", "\u{25be}")
    };
    let mut cells: Vec<(String, Option<Style>)> = vec![(line_ch.to_string(), Some(base)); bar_w];
    if spec.now > 0.0 && bar_w > 0 {
        let step = ruler_step(spec.from.max(spec.to));
        let mut v = step;
        while v < spec.now {
            let at = ((v / spec.now) * bar_w as f64).round() as usize;
            if at < bar_w {
                cells[at] = (tick_ch.to_string(), Some(tick));
            }
            v += step;
        }
    }

    let arrow = match (ascii, spec.to.partial_cmp(&spec.from)) {
        (_, Some(std::cmp::Ordering::Equal) | None) => "",
        (true, Some(std::cmp::Ordering::Greater)) => "^ ",
        (true, _) => "v ",
        (false, Some(std::cmp::Ordering::Greater)) => "\u{25b2} ",
        (false, _) => "\u{25bc} ",
    };
    let target = format!(" {}{}", arrow, crate::ui::fmt_rtt_nodec(spec.to));
    let target_w = target.chars().count();
    // The target only where there's room to spare for the ruler itself.
    let keep = if bar_w >= target_w + 8 {
        bar_w - target_w
    } else {
        bar_w
    };

    // The average: a mark at its place on the scale, then its label to the
    // right of it, or the left if it doesn't fit there, or none at all.
    if spec.avg > 0.0 && spec.now > 0.0 && spec.avg < spec.now {
        let at = ((spec.avg / spec.now) * bar_w as f64).round() as usize;
        if at < keep {
            cells[at] = (avg_ch.to_string(), Some(avg_style));
            let label = format!("avg {}", crate::ui::fmt_rtt(spec.avg));
            let w = label.chars().count();
            let start = if at + 2 + w < keep {
                Some(at + 2)
            } else if at >= w + 2 {
                Some(at - 1 - w)
            } else {
                None
            };
            if let Some(start) = start {
                for (i, ch) in label.chars().enumerate() {
                    cells[start + i] = (ch.to_string(), Some(avg_style));
                }
            }
        }
    }

    let mut spans = vec![
        Span::styled(format!("{:>label_w$}", "scale"), text),
        Span::raw(" ".repeat(GAP)),
    ];
    push_cells(&mut spans, &cells[..keep]);
    if keep < bar_w {
        spans.push(Span::styled(target, text));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Instant;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn plain_colors() -> BarColors {
        let s = |c| Style::default().fg(c);
        BarColors {
            bar: s(Color::Blue),
            good: s(Color::Green),
            warn: s(Color::Yellow),
            avg: s(Color::White),
            over: s(Color::Red),
        }
    }

    fn cells_text(spec: &BarSpec, ascii: bool) -> String {
        bar_cells(spec, &plain_colors(), ascii)
            .iter()
            .map(|(c, _)| *c)
            .collect()
    }

    #[test]
    fn history_labels_share_one_precision_and_align_their_decimals() {
        let fmt = |v: &[f64]| {
            let samples: Vec<Sample> = v.iter().map(|&ms| Sample::Hit(ms)).collect();
            let f = HistoryLabelFmt::for_samples(samples.iter());
            v.iter().map(|&ms| f.rtt(ms)).collect::<Vec<_>>()
        };
        assert_eq!(fmt(&[3.456, 8.0]), [" 3.46", " 8.00"]);
        // One value past 10ms sets 1 decimal for every row.
        assert_eq!(fmt(&[3.456, 12.34]), ["  3.5", " 12.3"]);
        // Past 100ms, none.
        assert_eq!(fmt(&[3.456, 12.34, 250.0]), ["    3", "   12", "  250"]);
        // Wider than 5: every label widens with it.
        assert_eq!(fmt(&[5.0, 123456.0]), ["     5", "123456"]);
        // Drops and pending samples don't count toward the precision.
        let f = HistoryLabelFmt::for_samples([Sample::Drop, Sample::Hit(4.0)].iter());
        assert_eq!(
            f,
            HistoryLabelFmt {
                decimals: 2,
                width: 5
            }
        );
    }

    #[test]
    fn bars_stay_green_until_past_average_plus_jitter() {
        let spec = BarSpec {
            w: 10,
            ratio: 0.8,
            avg: Some(0.3),
            warn_from: Some(0.5),
        };
        let cells = bar_cells(&spec, &plain_colors(), true);
        let colors: Vec<_> = cells.iter().map(|(_, s)| s.and_then(|s| s.fg)).collect();
        // Cells 0-4 are green (cell 3 is the average mark), 5-7 orange.
        assert_eq!(colors[0], Some(Color::Green));
        assert_eq!(colors[3], Some(Color::White));
        assert_eq!(colors[4], Some(Color::Green));
        assert_eq!(colors[5], Some(Color::Yellow));
        assert_eq!(colors[7], Some(Color::Yellow));
        assert_eq!(colors[8], None);
    }

    #[test]
    fn a_bar_past_the_scale_ends_in_an_overflow_mark() {
        let over = BarSpec {
            w: 8,
            ratio: 3.0,
            avg: None,
            warn_from: None,
        };
        assert_eq!(cells_text(&over, true), "------->");
        assert!(cells_text(&over, false).ends_with('\u{25b8}'));
        let full = BarSpec { ratio: 1.0, ..over };
        assert_eq!(cells_text(&full, true), "--------");
    }

    #[test]
    fn bars_are_squares_rounded_to_whole_cells() {
        let spec = |ratio| BarSpec {
            w: 4,
            ratio,
            avg: None,
            warn_from: None,
        };
        // 0.3 of 4 cells is 1.2: 1 cell. 0.4 is 1.6: 2 cells.
        assert_eq!(cells_text(&spec(0.3), true), "-   ");
        assert_eq!(cells_text(&spec(0.3), false), "\u{25aa}   ");
        assert_eq!(cells_text(&spec(0.4), false), "\u{25aa}\u{25aa}  ");
        // The average marker past the bar's end.
        let marked = BarSpec {
            avg: Some(0.9),
            ..spec(0.3)
        };
        assert_eq!(cells_text(&marked, false), "\u{25aa}  \u{250a}");
    }

    #[test]
    fn push_cells_merges_runs_of_one_style() {
        let g = Some(Style::default().fg(Color::Green));
        let mut spans = Vec::new();
        push_cells(&mut spans, &[("a", g), ("b", g), (" ", None), ("c", g)]);
        assert_eq!(spans.len(), 3);
        assert_eq!(text(&spans), "ab c");
    }

    #[test]
    fn arrival_highlights_only_the_label() {
        let args = <crate::cli::Args as clap::Parser>::parse_from(["vlat", "127.0.0.1"]);
        let ctx = RowCtx {
            label: HistoryLabelFmt {
                decimals: 1,
                width: 5,
            },
            scale: HistoryScale { now: 50.0 },
            avg: 0.0,
            warn_from: None,
            args: &args,
        };
        let row = |arrived| {
            let fmt = HistoryRowFmt { bar_w: 10, arrived };
            sample_row_spans(&Sample::Hit(20.0), 1, &fmt, &ctx)
        };
        let (plain, fresh) = (row(false), row(true));
        assert!(fresh[0].style.add_modifier.contains(Modifier::BOLD));
        assert_ne!(fresh[0].style.fg, plain[0].style.fg, "label brighter");
        assert_eq!(fresh[1..], plain[1..], "bar unchanged");
    }

    #[test]
    fn the_ruler_uses_a_blank_top_row_or_covers_one_of_many() {
        // Early on, with the top row still blank, it shows however few samples.
        assert!(ruler_fits(1, 1, 10));
        assert!(ruler_fits(0, 0, 10));
        assert!(ruler_fits(1, 1, 2));
        // A full block: only over the oldest of more than RULER_MIN_ROWS.
        assert!(!ruler_fits(3, 3, 3));
        assert!(ruler_fits(10, 10, 10));
        // A pause row counts as filling a row, not as a sample.
        assert!(!ruler_fits(4, 3, 4));
        assert!(!ruler_fits(0, 0, 0));
    }

    #[test]
    fn ruler_steps_are_round_numbers() {
        assert_eq!(ruler_step(50.0), 10.0);
        assert_eq!(ruler_step(120.0), 20.0);
        assert_eq!(ruler_step(300.0), 50.0);
        assert_eq!(ruler_step(6.0), 1.0);
    }

    fn ruler(now: f64, avg: f64, alpha: f64, bar_w: usize) -> Vec<Span<'static>> {
        let spec = RulerSpec {
            now,
            from: 50.0,
            to: 100.0,
            avg,
            alpha,
            avg_color: Color::Cyan,
        };
        ruler_spans(&spec, 5, bar_w, true)
    }

    #[test]
    fn ruler_ticks_slide_with_the_scale_and_name_the_target() {
        let early = text(&ruler(50.0, 0.0, 1.0, 40));
        let late = text(&ruler(100.0, 0.0, 1.0, 40));
        assert!(early.starts_with("scale "), "{early:?}");
        assert!(early.ends_with(" ^ 100"), "{early:?}");
        // Step 20: on a 50ms ruler, ticks at 20 and 40; on 100ms they've moved
        // left and there are more of them.
        let ticks = |s: &str| {
            s.char_indices()
                .filter(|&(_, c)| c == '+')
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        };
        assert_ne!(ticks(&early), ticks(&late));
        assert!(ticks(&late).len() > ticks(&early).len());
    }

    #[test]
    fn ruler_marks_and_labels_the_average_where_it_fits() {
        // avg 25 of 100 over 40 cells: the mark at cell 10, label after it.
        let row = text(&ruler(100.0, 25.0, 1.0, 40));
        let bar = &row[6..];
        assert_eq!(bar.find('|'), Some(10), "{row:?}");
        assert_eq!(bar.find("avg 25.0"), Some(12), "{row:?}");
        // Near the target text: the label goes left of the mark.
        let row = text(&ruler(100.0, 80.0, 1.0, 40));
        let bar = &row[6..];
        let mark = bar.find('|').unwrap();
        assert!(bar.find("avg 80.0").unwrap() < mark, "{row:?}");
        // No room either side: the mark alone.
        let row = text(&ruler(100.0, 25.0, 1.0, 14));
        assert!(row.contains('|') && !row.contains("avg"), "{row:?}");
        // Off the scale: neither.
        let row = text(&ruler(50.0, 75.0, 1.0, 40));
        assert!(!row.contains("avg"), "{row:?}");
    }

    #[test]
    fn a_ruler_without_a_scale_change_has_no_arrow() {
        let spec = RulerSpec {
            now: 100.0,
            from: 100.0,
            to: 100.0,
            avg: 0.0,
            alpha: 1.0,
            avg_color: Color::Cyan,
        };
        let row = text(&ruler_spans(&spec, 5, 40, true));
        assert!(row.ends_with("- 100") || row.ends_with("+ 100"), "{row:?}");
        assert!(!row.contains('^') && !row.contains(" v "), "{row:?}");
    }

    #[test]
    fn ruler_fades_with_alpha() {
        let fg = |alpha| ruler(100.0, 25.0, alpha, 40)[0].style.fg;
        assert_ne!(fg(1.0), fg(0.3));
        assert_eq!(fg(0.0), Some(Color::Rgb(0, 0, 0)));
    }

    /// The rows as text, oldest first: '.' reply, 'x' drop, '?' in flight.
    fn row_marks(s: &TargetState) -> String {
        history_rows(s, 20)
            .iter()
            .map(|r| match r {
                HistRow::Pause(_) => 'p',
                HistRow::Sample { sample, .. } => match sample {
                    Sample::Hit(_) => '.',
                    Sample::Drop => 'x',
                    Sample::Pending => '?',
                },
            })
            .collect()
    }

    #[test]
    fn probes_in_flight_hold_their_place_until_they_resolve() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.probe_interval_ms = 1_000;
        s.probe_timeout_ms = 10_000.0;
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        for seq in 0..3usize {
            s.record_sent_at(at(seq as u64 * 1_000), seq);
            s.record_result_at(at(seq as u64 * 1_000 + 10), seq, Ok(10.0), 0, false);
        }
        s.record_sent_at(at(3_000), 3);
        assert_eq!(row_marks(&s), "...", "the newest in flight isn't shown");
        s.record_sent_at(at(4_000), 4);
        s.record_result_at(at(4_010), 4, Ok(10.0), 0, false);
        assert_eq!(row_marks(&s), "...?.", "a skipped one is");

        // Replies stop: overdue shows the ones being waited for.
        for seq in 5..8usize {
            s.record_sent_at(at(seq as u64 * 1_000), seq);
        }
        assert_eq!(row_marks(&s), "...?.");
        s.refresh_waiting(at(7_100));
        assert!(s.overdue);
        assert_eq!(row_marks(&s), "...?.???");

        // Each resolves in place: the first timeout, then going down.
        s.record_result_at(at(13_000), 3, Err(()), 0, false);
        assert_eq!(row_marks(&s), "...x.???");
        assert_eq!(s.last_resolved_idx, Some(3), "the row to highlight");
        s.record_result_at(at(15_000), 5, Err(()), 0, false);
        assert!(s.is_currently_down());
        assert_eq!(row_marks(&s), "...x.x??");

        // Probes cancelled midway never resolve, so they stop being shown.
        s.refresh_waiting(at(18_500));
        assert_eq!(row_marks(&s), "...x.x?", "past its timeout and the grace");
        s.refresh_waiting(at(19_500));
        assert_eq!(row_marks(&s), "...x.x");
    }

    #[test]
    fn waiting_rows_are_as_wide_as_the_others() {
        for flag in [None, Some("--ascii")] {
            let argv = ["vlat", "127.0.0.1"].into_iter().chain(flag);
            let args = <crate::cli::Args as clap::Parser>::parse_from(argv);
            let ctx = RowCtx {
                label: HistoryLabelFmt {
                    decimals: 1,
                    width: 5,
                },
                scale: HistoryScale { now: 50.0 },
                avg: 0.0,
                warn_from: None,
                args: &args,
            };
            let fmt = HistoryRowFmt {
                bar_w: 10,
                arrived: false,
            };
            let row = text(&sample_row_spans(&Sample::Pending, 0, &fmt, &ctx));
            assert!(row.starts_with("  ?  "), "{row:?}");
            assert_eq!(row.chars().count(), 5 + GAP + 10);
        }
    }

    #[test]
    fn rows_put_pauses_above_the_sample_after_them() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.probe_interval_ms = 1_000;
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        for (seq, secs) in [(0usize, 0u64), (1, 1), (2, 2), (3, 300), (4, 301)] {
            s.record_sent_at(at(secs), seq);
            s.record_result_at(at(secs), seq, Ok(10.0), 0, false);
        }
        let rows = history_rows(&s, 10);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[3], HistRow::Pause(298.0));
        assert!(matches!(rows[4], HistRow::Sample { .. }));
        // Only the newest rows fit; the pause counts as a row.
        let rows = history_rows(&s, 3);
        assert_eq!(rows[0], HistRow::Pause(298.0));
    }

    #[test]
    fn pause_rows_say_how_long() {
        let args = <crate::cli::Args as clap::Parser>::parse_from(["vlat", "127.0.0.1"]);
        let ctx = RowCtx {
            label: HistoryLabelFmt {
                decimals: 1,
                width: 5,
            },
            scale: HistoryScale { now: 50.0 },
            avg: 0.0,
            warn_from: None,
            args: &args,
        };
        let fmt = HistoryRowFmt {
            bar_w: 30,
            arrived: false,
        };
        let row = text(&pause_row_spans(135.0, &fmt, &ctx));
        assert!(row.contains("paused 2m 15s"), "{row:?}");
        assert_eq!(row.chars().count(), 5 + GAP + 30);
    }
}
