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

//! Cards grid view.
//!
//! One bordered panel per target, laid out in a grid that fills the terminal.
//! Each panel shows the current RTT, a recent-history sparkline, a range bar,
//! and as many additional stat pairs (avg, loss, jitter, p95, …) as fit in the
//! remaining rows.  Panels are capped at a maximum size so a typical fullscreen
//! console shows roughly three across; targets past the bottom edge are clipped.

use super::ViewCtx;
use super::{
    accent_color, fmt_cv, fmt_loss, fmt_rtt_dec, fmt_rtt_nodec, fmt_since,
    layout::{render_window_label, truncate_line},
    probe_status_text, trim_range_bar, widgets, StatPrecision,
};
use crate::cli::{Args, BaseStat, ExtraStat, ViewMode};
use crate::state::TargetState;
use crate::time::Instant;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

// Outer panel width is capped here so panels stay readable; on an ~80-col
// console this yields about three panels per row.
pub const MAX_PANEL_W: u16 = 34;
// Smallest outer panel width that still reads usefully.
pub const MIN_PANEL_W: u16 = 20;
// Panel height is content-fit (sized to the rows the card actually draws),
// clamped to this range so it never collapses to nothing or grows unbounded.
pub const MIN_PANEL_H: u16 = 5;
const MAX_PANEL_H: u16 = 13;
// Gap (in cells) between adjacent panels.
const HGAP: u16 = 1;
const VGAP: u16 = 0;

/// Discriminator / freeze-snapshot holder for the cards view.  The panels read
/// their history directly from each `TargetState`, so no extra buffers are kept.
#[derive(Clone)]
#[allow(dead_code)]
pub struct CardsState {
    pub n_targets: usize,
}

impl CardsState {
    pub fn new(n_targets: usize) -> Self {
        CardsState { n_targets }
    }
}

/// Decide the horizontal grid geometry for the available area.
/// Returns (n_cols, panel_w).  Panel *height* is content-fit (see `panel_height`).
fn grid_geometry(area_w: u16, n_targets: u16) -> (u16, u16) {
    // Fewest columns such that each panel is no wider than MAX_PANEL_W.
    let by_max = ((area_w + HGAP) as f32 / (MAX_PANEL_W + HGAP) as f32).ceil() as u16;
    // Most columns such that each panel is still at least MIN_PANEL_W.
    let by_min = ((area_w + HGAP) / (MIN_PANEL_W + HGAP)).max(1);
    let n_cols = by_max.clamp(1, by_min).min(n_targets.max(1));

    let panel_w = (((area_w + HGAP) / n_cols).saturating_sub(HGAP)).clamp(2, MAX_PANEL_W);
    (n_cols, panel_w)
}

/// Base stats in the order a card draws them, with their column dialog ids.
const CARD_BASE_STATS: [(BaseStat, u32); 4] = [
    (BaseStat::Avg, 5),
    (BaseStat::Range, 6),
    (BaseStat::Jitter, 7),
    (BaseStat::Drops, 8),
];

/// Whether `stat` is drawn as a stat cell (recent/gauge/bar are their own rows).
fn is_stat_cell(stat: &ExtraStat) -> bool {
    matches!(
        stat,
        ExtraStat::Mtr
            | ExtraStat::Std
            | ExtraStat::P01
            | ExtraStat::P10
            | ExtraStat::P50
            | ExtraStat::P95
            | ExtraStat::P99
            | ExtraStat::Cv
            | ExtraStat::Srtt
            | ExtraStat::Seen
            | ExtraStat::Lost
            | ExtraStat::Status
            | ExtraStat::Lately
            | ExtraStat::Quality
            | ExtraStat::Jitpct
            | ExtraStat::Loss
            | ExtraStat::Events
    )
}

/// Column dialog ids of the stat cells a card draws, in drawn order: visible
/// base stats, then the enabled cell extras (mirrors `stat_cells`).
fn stat_cell_ids(args: &Args) -> impl Iterator<Item = u32> + '_ {
    let base = CARD_BASE_STATS
        .iter()
        .filter(|(b, _)| !args.hidden_base_stats.contains(b))
        .map(|&(_, id)| id);
    let extras = args
        .extra_stats
        .iter()
        .filter(|e| is_stat_cell(e))
        .filter_map(super::extra_stat_bit);
    base.chain(extras)
}

/// Number of stat *cells* a card will draw given the active column selection:
/// visible base stats plus enabled numerical extras (recent/gauge/bar are their own rows).
fn stat_cell_count(args: &Args) -> usize {
    stat_cell_ids(args).count()
}

/// Column dialog mask (bit = column id) of the enabled columns a `panel_w` x
/// `panel_h` card has no room for: rows past the panel's height, and the range
/// bar when the panel is too narrow for it. Mirrors `render_panel`'s layout.
fn cards_space_hidden(args: &Args, panel_w: u16, panel_h: u16) -> u32 {
    let inner_w = panel_w.saturating_sub(2) as usize;
    let inner_h = panel_h.saturating_sub(2);
    let mut mask = 0u32;
    let mut row: u16 = 1; // current RTT
    for (stat, id, wide_enough) in [
        (ExtraStat::Recent, 20, true),
        (ExtraStat::Gauge, 28, true),
        (ExtraStat::Bar, 21, inner_w >= 4),
    ] {
        if !args.extra_stats.contains(&stat) {
            continue;
        }
        if row < inner_h && wide_enough {
            row += 1;
        } else {
            mask |= 1 << id;
        }
    }
    let per_row = if inner_w >= 18 { 2 } else { 1 };
    let fits = inner_h.saturating_sub(row) as usize * per_row;
    for id in stat_cell_ids(args).skip(fits) {
        mask |= 1 << id;
    }
    mask
}

/// Content-fit outer panel height for the given inner width and column selection:
/// border (2) + RTT row (1) + optional recent/gauge/range rows + stat rows, clamped.
fn panel_height(args: &Args, panel_w: u16) -> u16 {
    let inner_w = panel_w.saturating_sub(2) as usize;
    let per_row = if inner_w >= 18 { 2 } else { 1 };
    let stat_rows = stat_cell_count(args).div_ceil(per_row) as u16;
    let recent = if args.extra_stats.contains(&ExtraStat::Recent) {
        1
    } else {
        0
    };
    let bar = if args.extra_stats.contains(&ExtraStat::Bar) && inner_w >= 4 {
        1
    } else {
        0
    };
    let gauge = u16::from(args.extra_stats.contains(&ExtraStat::Gauge));
    let content = 1 + recent + gauge + bar + stat_rows; // inner rows
    (content + 2).clamp(MIN_PANEL_H, MAX_PANEL_H)
}

/// Build the ordered list of stat cells (label or "", value, value-style) shown
/// below the sparklines.  Mirrors the column system: visible base stats first (avg,
/// range, jitter, loss), then the enabled `extra_stats` in display order.  The
/// `Recent`/`Gauge`/`Bar` extras are handled as dedicated rows by the caller, not here.
fn stat_cells(
    state: &TargetState,
    args: &Args,
    theme: &super::Theme,
    precision: StatPrecision,
) -> Vec<(&'static str, String, Style)> {
    let win = args.is_window();
    let val = Style::default().fg(Color::Gray);
    let hide = |b: BaseStat| args.hidden_base_stats.contains(&b);
    let mut v: Vec<(&'static str, String, Style)> = Vec::new();

    // ── Base stats (same order as the stats line) ─────────────────────────────
    if !hide(BaseStat::Avg) {
        let avg = if win {
            state.win_avg()
        } else {
            state.avg_latency()
        };
        v.push(("avg", fmt_rtt_dec(avg, precision.rtt), val));
    }
    if !hide(BaseStat::Range) {
        let (min, max) = if win {
            (state.win_min(), state.win_max())
        } else {
            (state.life_min(), state.life_max())
        };
        v.push((
            "rng",
            format!("{}-{}", fmt_rtt_nodec(min), fmt_rtt_nodec(max)),
            val,
        ));
    }
    if !hide(BaseStat::Jitter) {
        let jit = if win {
            state.win_jitter_avg()
        } else {
            state.avg_jitter()
        };
        v.push(("jit", fmt_rtt_dec(jit, precision.spread()), val));
    }
    if !hide(BaseStat::Drops) {
        let loss = if win {
            state.win_loss_pct()
        } else {
            state.life_loss_pct()
        };
        let loss_style = if loss > 0.0 {
            Style::default().fg(theme.drop_color)
        } else {
            val
        };
        v.push(("loss", fmt_loss(loss), loss_style));
    }

    // ── Optional extra stats, in the user's column order ──────────────────────
    v.extend(
        args.extra_stats
            .iter()
            .filter_map(|stat| extra_stat_cell(stat, state, args, theme, precision)),
    );

    v
}

/// Style of a `lately` / `quality` word: greyed while there's nothing to judge,
/// or when `stale` (a reply is overdue, so it isn't confirmed right now).
fn verdict_style(cell: super::QualityCell, stale: bool) -> Style {
    Style::default().fg(if stale || cell == super::QualityCell::NoData {
        Color::DarkGray
    } else {
        Color::Gray
    })
}

/// The cell for one of the optional extra stats, or `None` for those that
/// aren't cells (`Recent` / `Bar` are dedicated rows; identity / meta
/// variants never appear here).
fn extra_stat_cell(
    stat: &ExtraStat,
    state: &TargetState,
    args: &Args,
    theme: &super::Theme,
    precision: StatPrecision,
) -> Option<(&'static str, String, Style)> {
    let win = args.is_window();
    let ascii = args.ascii;
    let val = Style::default().fg(Color::Gray);
    let decimals = precision.decimals(stat);
    // An RTT stat over the window, or the whole session.
    let rtt = |w: fn(&TargetState) -> f64, l: fn(&TargetState) -> f64| {
        fmt_rtt_dec(if win { w(state) } else { l(state) }, decimals)
    };
    let cell = match stat {
        ExtraStat::Mtr => {
            let m = if win {
                state.win_mtr()
            } else {
                state.life_mtr()
            };
            (
                "mtr",
                m.map_or_else(|| "~".into(), |m| fmt_rtt_dec(m, precision.rtt)),
                val,
            )
        }
        ExtraStat::Std => (
            "std",
            rtt(TargetState::win_stddev, TargetState::life_stddev),
            val,
        ),
        ExtraStat::P01 => ("p01", rtt(TargetState::win_p01, TargetState::life_p01), val),
        ExtraStat::P10 => ("p10", rtt(TargetState::win_p10, TargetState::life_p10), val),
        ExtraStat::P50 => (
            "p50",
            rtt(TargetState::win_median, TargetState::life_median),
            val,
        ),
        ExtraStat::P95 => ("p95", rtt(TargetState::win_p95, TargetState::life_p95), val),
        ExtraStat::P99 => ("p99", rtt(TargetState::win_p99, TargetState::life_p99), val),
        ExtraStat::Cv => {
            let cv = if win { state.win_cv() } else { state.life_cv() };
            ("cv", fmt_cv(cv), val)
        }
        ExtraStat::Srtt => (
            "srtt",
            if state.srtt > 0.0 {
                fmt_rtt_dec(state.srtt, precision.rtt)
            } else {
                "~".into()
            },
            val,
        ),
        ExtraStat::Seen => ("seen", fmt_since(state.last_up, Instant::now()), val),
        ExtraStat::Lost => ("lost", fmt_since(state.last_drop_at, Instant::now()), val),
        ExtraStat::Status => (
            "stat",
            probe_status_text(
                state,
                Instant::now(),
                args.interval,
                win,
                args.ascii,
                !args.extra_stats.contains(&ExtraStat::Lately),
            ),
            val,
        ),
        // The word needs no label, and the room goes to it instead.
        ExtraStat::Lately => {
            let cell = super::probe_quality_cell(state);
            ("", cell.text(ascii), verdict_style(cell, state.overdue))
        }
        // Labelled, to tell it from `lately`.
        ExtraStat::Quality => {
            let cell = super::quality_cell(state, win);
            ("qual", cell.text(ascii), verdict_style(cell, false))
        }
        ExtraStat::Jitpct => ("jit%", super::fmt_jitpct(state.jitter_pct(win)), val),
        ExtraStat::Loss => {
            let pct = state.loss_pct(win);
            let style = if pct.is_some_and(|p| p > 0.0) {
                Style::default().fg(theme.drop_color)
            } else {
                val
            };
            ("los%", super::fmt_loss_col(pct), style)
        }
        ExtraStat::Events => {
            let cell = super::events_cell::events_cell(
                state,
                Instant::now(),
                state.mtr_trend(args.graph_interval),
                ascii,
            );
            (
                super::events_cell::events_header(ascii),
                cell.text(),
                cell.lead_style(theme),
            )
        }
        _ => return None,
    };
    Some(cell)
}

/// Render a single target panel into `rect`.
fn render_panel(
    frame: &mut Frame,
    rect: Rect,
    state: &TargetState,
    slot: usize,
    args: &Args,
    shared_scale: f64,
    precision: StatPrecision,
) {
    if rect.width < 4 || rect.height < 3 {
        return;
    }

    let (cr, cg, cb) = args.theme.target_color(slot);
    let target_color = Color::Rgb(cr, cg, cb);
    let border_color = accent_color(state, args, target_color);
    let label_style = Style::default()
        .fg(target_color)
        .add_modifier(Modifier::BOLD);
    let lbl_dim = Style::default().fg(Color::DarkGray);

    // Title: truncated label in the top border.
    let title_budget = rect.width.saturating_sub(4) as usize;
    let title: String = state.label.chars().take(title_budget).collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if args.ascii {
            BorderType::Plain
        } else {
            BorderType::Rounded
        })
        .border_style(Style::default().fg(border_color))
        .title(Span::styled(format!(" {} ", title), label_style));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let inner_w = inner.width as usize;
    let inner_h = inner.height;

    // Running cursor over inner rows; each section claims rows top-down and the
    // next section starts wherever the previous one left off (so toggling the
    // recent/range rows collapses the layout instead of leaving gaps).
    let mut row: u16 = 0;
    macro_rules! row_rect {
        () => {{
            let r = Rect::new(inner.x, inner.y + row, inner.width, 1);
            row += 1;
            r
        }};
    }

    // ── Current RTT + trend arrow (always shown) ──────────────────────────────
    let line = panel_rtt_line(state, args, target_color, precision);
    frame.render_widget(Paragraph::new(truncate_line(line, inner_w)), row_rect!());

    // ── Recent-history sparkline (gated on the `recent` column) ────────────────
    if args.extra_stats.contains(&ExtraStat::Recent) && row < inner_h {
        let spans = widgets::build_target_sparkline_spans(state, args, inner_w, shared_scale);
        frame.render_widget(
            Paragraph::new(truncate_line(Line::from(spans), inner_w)),
            row_rect!(),
        );
    }

    // ── Gauge (gated on the `gauge` column) ───────────────────────────────────
    if args.extra_stats.contains(&ExtraStat::Gauge) && row < inner_h {
        let gauge = super::layout::gauge_spans(state, args, shared_scale, inner_w);
        frame.render_widget(Paragraph::new(Line::from(gauge)), row_rect!());
    }

    // ── Range bar (gated on the `bar` column) ─────────────────────────────────
    if args.extra_stats.contains(&ExtraStat::Bar) && row < inner_h && inner_w >= 4 {
        let bar = trim_range_bar(widgets::build_range_bar_spans(
            state,
            args.ascii,
            shared_scale,
            &args.theme,
            inner_w,
            false,
        ));
        frame.render_widget(
            Paragraph::new(truncate_line(Line::from(bar), inner_w)),
            row_rect!(),
        );
    }

    // ── Stat pairs, as many as fit ────────────────────────────────────────────
    if row < inner_h {
        let stat_rows = (inner_h - row) as usize;
        let per_row = if inner_w >= 18 { 2 } else { 1 };
        let cell_w = inner_w / per_row;
        let cells = stat_cells(state, args, &args.theme, precision);

        for chunk in cells.chunks(per_row).take(stat_rows) {
            let mut spans: Vec<Span> = Vec::new();
            for (lbl, value, vstyle) in chunk {
                let body_w = cell_w.saturating_sub(1); // leave a column between cells
                let prefix = if lbl.is_empty() {
                    String::new()
                } else {
                    format!("{lbl} ")
                };
                let plen = prefix.chars().count();
                let val_room = body_w.saturating_sub(plen);
                let val_str: String = value.chars().take(val_room).collect();
                let used = plen + val_str.chars().count();
                spans.push(Span::styled(prefix, lbl_dim));
                spans.push(Span::styled(val_str, *vstyle));
                let pad = (cell_w).saturating_sub(used);
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
            }
            frame.render_widget(
                Paragraph::new(truncate_line(Line::from(spans), inner_w)),
                row_rect!(),
            );
        }
    }
}

/// A panel's first row: the current RTT (or DROP / a placeholder) and the
/// trend arrow.
fn panel_rtt_line(
    state: &TargetState,
    args: &Args,
    target_color: Color,
    precision: StatPrecision,
) -> Line<'static> {
    let is_drop = state
        .history
        .iter()
        .rev()
        .find(|h| !h.is_pending())
        .map(|h| h.is_drop())
        .unwrap_or(false);
    let (rtt_str, rtt_style) = if state.waiting || state.resolve_error.is_some() {
        ("…".to_string(), Style::default().fg(Color::DarkGray))
    } else if is_drop {
        (
            "DROP".to_string(),
            Style::default()
                .fg(args.theme.drop_color)
                .add_modifier(Modifier::BOLD),
        )
    } else if state.overdue {
        // The last value heard, not how it's doing now.
        (
            fmt_rtt_dec(state.last_rtt, precision.rtt),
            Style::default().fg(Color::DarkGray),
        )
    } else if state.last_rtt > 0.0 {
        (
            fmt_rtt_dec(state.last_rtt, precision.rtt),
            Style::default()
                .fg(accent_color(state, args, target_color))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("~".to_string(), Style::default().fg(Color::DarkGray))
    };
    let mut spans = vec![Span::styled(rtt_str, rtt_style)];
    spans.push(Span::raw("  "));
    spans.push(widgets::trend_spark_span(
        state.mtr_trend(args.graph_interval),
        args.ascii,
        &args.theme,
    ));
    Line::from(spans)
}

// ── public draw entry point ───────────────────────────────────────────────────

pub fn draw_cards(
    frame: &mut Frame,
    states: &[TargetState],
    _cards: &mut CardsState,
    ctx: &ViewCtx,
) {
    let &ViewCtx {
        args,
        mode_labels,
        col_widths,
        shared_scale,
        sort_order,
        sort_mode,
        show_headers,
        show_col_keys,
        ..
    } = ctx;
    let area = frame.area();
    {
        let (min_w, min_h) = super::min_size(
            ViewMode::Cards,
            states.len(),
            show_col_keys,
            show_headers,
            col_widths,
            mode_labels,
            &args.column_vis,
        );
        if area.width < min_w || area.height < min_h {
            super::layout::draw_too_small(
                frame,
                area.width,
                area.height,
                min_w,
                min_h,
                &args.theme,
            );
            return;
        }
    }

    // Black background.
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Black)),
        area,
    );

    let n = states.len();
    if n == 0 {
        return;
    }

    let (n_cols, panel_w) = grid_geometry(area.width, n as u16);
    let panel_h = panel_height(args, panel_w);
    if panel_w < 4 || panel_h < 3 {
        return;
    }

    let space_hidden = cards_space_hidden(args, panel_w, panel_h);
    let n_rows = ((area.height + VGAP) / (panel_h + VGAP)).max(1);
    let capacity = (n_cols * n_rows) as usize;

    for (disp_idx, &slot) in sort_order.iter().enumerate().take(n.min(capacity)) {
        if slot >= states.len() {
            continue;
        }
        let col = disp_idx as u16 % n_cols;
        let row = disp_idx as u16 / n_cols;
        let px = area.x + col * (panel_w + HGAP);
        let py = area.y + row * (panel_h + VGAP);
        if px + panel_w > area.x + area.width || py + panel_h > area.y + area.height {
            continue;
        }
        let rect = Rect::new(px, py, panel_w, panel_h);
        render_panel(
            frame,
            rect,
            &states[slot],
            slot,
            args,
            shared_scale,
            col_widths.precision,
        );
    }

    render_window_label(
        frame,
        area,
        states,
        args,
        sort_mode,
        ctx.sort_indicator(),
        true,
    );
    super::layout::render_view_dialogs(frame, states, ctx, ViewMode::Cards, space_hidden);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn args(columns: &str) -> Args {
        let mut a = Args::parse_from(["vlat", "h", "--columns", columns]);
        a.settle_columns().unwrap();
        a
    }

    #[test]
    fn a_card_with_room_hides_nothing() {
        let a = args("default");
        let w = MAX_PANEL_W;
        assert_eq!(cards_space_hidden(&a, w, panel_height(&a, w)), 0);
    }

    #[test]
    fn cells_past_the_tallest_card_are_reported_as_space_hidden() {
        let a = args("all");
        let w = MAX_PANEL_W;
        let h = panel_height(&a, w);
        assert_eq!(
            h, MAX_PANEL_H,
            "'all' should need more than the tallest card"
        );
        let mask = cards_space_hidden(&a, w, h);
        let ids: Vec<u32> = stat_cell_ids(&a).collect();
        let fits = ids.iter().take_while(|&&id| mask & (1 << id) == 0).count();
        assert!(fits > 0 && fits < ids.len(), "{fits} of {}", ids.len());
        // Everything from the first dropped cell on is flagged, nothing before it.
        assert!(ids[fits..].iter().all(|&id| mask & (1 << id) != 0));
        // The dedicated rows come first, so they always fit.
        assert_eq!(mask & (1 << 20 | 1 << 28 | 1 << 21), 0);
    }

    #[test]
    fn a_card_too_narrow_for_the_bar_flags_it() {
        let a = args("default,bar");
        assert_ne!(cards_space_hidden(&a, 5, MAX_PANEL_H) & 1 << 21, 0);
        assert_eq!(
            cards_space_hidden(&a, MAX_PANEL_W, MAX_PANEL_H) & 1 << 21,
            0
        );
    }
}
