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

//! The multi-target line graph.

use super::*;
use crate::cli::Args;
use crate::state::TargetState;
use crate::types::Sample;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::cell::RefCell;

struct MultiGraphColCache {
    pub(super) area: Rect,
    pub(super) effective_scale: u64,
    pub(super) span_cols: usize,
    num_targets: usize,
    drain_counts: Vec<usize>,
    push_counts: Vec<usize>,
    data_ends: Vec<usize>,
    pub(super) graph_h: usize,
    pub(super) sub_rows: usize,
    pub(super) blank_top_rows: usize,
    pub(super) paint_order: Vec<usize>, // global back-to-front z-order
    col_spans: Vec<Vec<Option<Span<'static>>>>, // [col][row]
    pub(super) col_heights: Vec<Vec<Option<usize>>>, // [col][target]
    pub(super) theme_name: &'static str,
}

thread_local! {
    static MULTI_GRAPH_CACHE: RefCell<Option<MultiGraphColCache>> = const { RefCell::new(None) };
}

pub(super) struct MultiTargetInfo {
    pub(super) state_idx: usize,
    pub(super) samples: Vec<Sample>,
    pub(super) data_end: usize,
    pub(super) drain_count: usize,
    pub(super) push_count: usize,
    pub(super) cr: u8,
    pub(super) cg: u8,
    pub(super) cb: u8,
    pub(super) line_color: Color,
}

/// Everything the multi-target graph's columns share for one frame.
struct MultiColumns<'a> {
    pub(super) targets: &'a [MultiTargetInfo],
    pub(super) paint_order: &'a [usize],
    pub(super) graph_h: usize,
    pub(super) sub_rows: usize,
    render_scale: f64,
    pub(super) ascii: bool,
}

impl MultiColumns<'_> {
    /// Every column from scratch: (cells per column, heights per column).
    #[allow(clippy::type_complexity)]
    pub(super) fn all(
        &self,
        total_cols: usize,
    ) -> (Vec<Vec<Option<Span<'static>>>>, Vec<Vec<Option<usize>>>) {
        let mut col_spans = Vec::with_capacity(total_cols);
        let mut col_heights: Vec<Vec<Option<usize>>> = Vec::with_capacity(total_cols);
        for col in 0..total_cols {
            let (sp, ht) = self.column(col, &col_heights);
            col_spans.push(sp);
            col_heights.push(ht);
        }
        (col_spans, col_heights)
    }

    /// One column's cells (top row first; None = empty) and each target's line
    /// height in it, given the heights of the columns to its left.
    pub(super) fn column(
        &self,
        col: usize,
        prev_col_heights: &[Vec<Option<usize>>],
    ) -> (Vec<Option<Span<'static>>>, Vec<Option<usize>>) {
        let (graph_h, sub_rows) = (self.graph_h, self.sub_rows);
        let sub_to_cell = |sr: usize| -> usize {
            if sr >= sub_rows {
                0
            } else {
                graph_h - 1 - sr / 4
            }
        };
        let height_cell = |h: usize| {
            if h > 0 {
                sub_to_cell(h - 1)
            } else {
                graph_h - 1
            }
        };
        let (heights, drops, pending, prev_h) = self.column_heights(col, prev_col_heights);

        // Paint order is uniform for the whole graph (back-to-front): the caller
        // ranks targets once per frame so the z-layering is identical in every
        // column.  Positions come from `heights` (data only), so the layering never
        // moves a line - it only decides which line wins a shared cell and which
        // crossover glyph is drawn.
        // Several targets dropping in one column share the single ▾ cell, so the
        // marker cycles through them by absolute sample column: each dead target
        // gets an equal share of the ▾ row, and a cell keeps its color as the
        // graph scrolls (drain counts advance in lockstep across targets).
        let droppers: Vec<usize> = self
            .paint_order
            .iter()
            .copied()
            .filter(|&ti| drops[ti])
            .collect();
        let drop_owner = (!droppers.is_empty()).then(|| {
            let abs_col = self.targets.first().map_or(0, |t| t.drain_count) + col;
            droppers[abs_col % droppers.len()]
        });

        let mut spans: Vec<Option<Span<'static>>> = vec![None; graph_h];
        for &ti in self.paint_order {
            let t = &self.targets[ti];
            if drops[ti] {
                if drop_owner == Some(ti) {
                    let mark = if self.ascii { "v" } else { "\u{25be}" };
                    spans[graph_h - 1] = Some(Span::styled(
                        mark,
                        Style::default()
                            .fg(t.line_color)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                continue;
            }
            let Some(filled) = heights[ti] else { continue };
            if col >= t.data_end {
                continue;
            }
            let curr_cell = height_cell(filled);
            let prev_cell = prev_h[ti].map(height_cell);
            let color = if pending[ti] {
                Color::Rgb(t.cr / 4, t.cg / 4, t.cb / 4)
            } else {
                t.line_color
            };
            for (cell_row, span_slot) in spans.iter_mut().enumerate().take(graph_h) {
                if let Some(c) = step_line_char(cell_row, curr_cell, prev_cell) {
                    let ch = if self.ascii {
                        step_line_ascii(c).to_string()
                    } else {
                        c.to_string()
                    };
                    *span_slot = Some(Span::styled(ch, Style::default().fg(color)));
                }
            }
        }
        (spans, heights)
    }

    /// Per target in column `col`: line height (a pending probe holds the last
    /// known one), whether it's a drop, whether it's pending, and the height of
    /// the nearest earlier column with data.
    #[allow(clippy::type_complexity)]
    fn column_heights(
        &self,
        col: usize,
        prev_col_heights: &[Vec<Option<usize>>],
    ) -> (Vec<Option<usize>>, Vec<bool>, Vec<bool>, Vec<Option<usize>>) {
        let nt = self.targets.len();
        let mut heights: Vec<Option<usize>> = Vec::with_capacity(nt);
        let mut drops: Vec<bool> = Vec::with_capacity(nt);
        let mut pending: Vec<bool> = Vec::with_capacity(nt);
        let mut prev_h: Vec<Option<usize>> = Vec::with_capacity(nt);
        for (ti, t) in self.targets.iter().enumerate() {
            let smp = &t.samples[col];
            let in_range = col < t.data_end;
            drops.push(smp.is_drop() && in_range);
            let h = smp.rtt().map(|ms| {
                let norm = (ms / self.render_scale).clamp(0.0, 0.95);
                ((norm * self.sub_rows as f64).round() as usize).min(self.sub_rows)
            });
            let last_h = (0..prev_col_heights.len())
                .rev()
                .find_map(|c| prev_col_heights[c][ti]);
            prev_h.push(last_h);
            if smp.is_pending() && in_range {
                heights.push(last_h);
                pending.push(true);
            } else {
                heights.push(h);
                pending.push(false);
            }
        }
        (heights, drops, pending, prev_h)
    }
}

/// Render an overlaid step-line graph for multiple targets.
pub fn render_area_graph_multi(
    f: &mut Frame,
    area: Rect,
    states: &[TargetState],
    args: &Args,
    scale: f64,
    sort_order: &[usize],
    show_tags: bool,
) {
    if area.height < 2 || area.width < 4 || states.is_empty() {
        return;
    }

    let y_label_w: u16 = 9;
    let layout = compute_graph_layout(area, states, scale);
    let graph_w = area.width.saturating_sub(y_label_w) as usize;
    // With several targets, the rightmost column is reserved for the line-end
    // tag letters (see `render_line_end_labels`), so the newest point never
    // has to be covered by its label. Tag letters only appear alongside the
    // per-target header rows that carry them (`show_tags`).
    let captions = states.len() > 1;
    let label_col = captions && show_tags;
    let total_cols = if label_col {
        graph_w.saturating_sub(1)
    } else {
        graph_w
    };
    let span_cols = args.graph_span_cols();
    // Plot against the on-screen (animated) scale so the lines move with the
    // axis.  The column cache is keyed on it, so it rebuilds each animation frame.
    let render_scale = layout.lerped_scale;
    let cache_key_scale = render_scale.to_bits();

    let targets = multi_graph_targets(states, args, span_cols, total_cols);
    let paint_order = multi_paint_order(&targets, sort_order);
    let columns = MultiColumns {
        targets: &targets,
        paint_order: &paint_order,
        graph_h: layout.graph_h,
        sub_rows: layout.sub_rows,
        render_scale,
        ascii: args.ascii,
    };

    MULTI_GRAPH_CACHE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        update_multi_graph_cache(
            &mut borrow,
            &columns,
            area,
            span_cols,
            total_cols,
            &layout,
            args.theme.name,
        );
        let c = borrow.as_ref().unwrap();
        f.render_widget(
            Paragraph::new(multi_graph_lines(c, &layout, args, y_label_w, total_cols)),
            Rect::new(area.x, area.y, area.width, area.height),
        );

        if captions {
            let origin = (area.x + y_label_w, area.y + c.blank_top_rows as u16);
            let geometry = (area, c.graph_h, cache_key_scale);
            let lines = PlottedLines {
                targets: &targets,
                paint_order: &paint_order,
                col_heights: &c.col_heights,
                graph_h: c.graph_h,
                sub_rows: c.sub_rows,
                total_cols,
            };
            render_left_captions(f, origin, states, &lines, geometry, label_col, args);
            if label_col {
                render_line_end_labels(f, origin, &lines, args);
            }
        }
    });

    render_scale_annotation(f, area, &layout, args, states, y_label_w);
}

/// Brings the thread's multi-graph column cache up to date for this frame:
/// rebuilt from scratch when the geometry, scale, targets, z-order or theme
/// changed, refreshed incrementally otherwise.
fn update_multi_graph_cache(
    slot: &mut Option<MultiGraphColCache>,
    columns: &MultiColumns,
    area: Rect,
    span_cols: usize,
    total_cols: usize,
    layout: &GraphLayout,
    theme_name: &'static str,
) {
    let targets = columns.targets;
    let cache_key_scale = columns.render_scale.to_bits();
    let needs_rebuild = match slot.as_ref() {
        None => true,
        Some(c) => {
            c.area != area
                || c.effective_scale != cache_key_scale
                || c.span_cols != span_cols
                || c.num_targets != targets.len()
                || c.graph_h != layout.graph_h
                || c.sub_rows != layout.sub_rows
                || c.paint_order != columns.paint_order
                || c.theme_name != theme_name
        }
    };
    if needs_rebuild {
        let (col_spans, col_heights) = columns.all(total_cols);
        *slot = Some(MultiGraphColCache {
            area,
            effective_scale: cache_key_scale,
            span_cols,
            num_targets: targets.len(),
            drain_counts: targets.iter().map(|t| t.drain_count).collect(),
            push_counts: targets.iter().map(|t| t.push_count).collect(),
            data_ends: targets.iter().map(|t| t.data_end).collect(),
            graph_h: layout.graph_h,
            sub_rows: layout.sub_rows,
            blank_top_rows: layout.blank_top_rows,
            paint_order: columns.paint_order.to_vec(),
            col_spans,
            col_heights,
            theme_name,
        });
    } else {
        let c = slot.as_mut().unwrap();
        refresh_multi_graph_cache(c, columns, total_cols);
        c.blank_top_rows = layout.blank_top_rows;
    }
}

/// The plotted targets (waiting and no-data ones aren't, see `no_data`),
/// with their column caches brought up to date.
fn multi_graph_targets(
    states: &[TargetState],
    args: &Args,
    span_cols: usize,
    total_cols: usize,
) -> Vec<MultiTargetInfo> {
    let mut targets: Vec<MultiTargetInfo> = Vec::new();
    for (ti, s) in states.iter().enumerate() {
        if crate::ui::no_data::hidden_from_plot(s) {
            continue;
        }
        let (cr, cg, cb) = args.theme.target_color(ti);
        {
            let mut cache = s.graph_col_cache.borrow_mut();
            update_col_cache(
                &mut cache,
                &s.graph_history,
                s.graph_push_count,
                span_cols,
                total_cols,
            );
        }
        let col_cache = s.graph_col_cache.borrow();
        targets.push(MultiTargetInfo {
            state_idx: ti,
            samples: col_cache.cols.clone(),
            data_end: col_cache.data_end,
            drain_count: col_cache.drain_count,
            push_count: s.graph_push_count,
            cr,
            cg,
            cb,
            line_color: Color::Rgb(cr, cg, cb),
        });
    }
    targets
}

/// Global z-order (back-to-front), uniform across every column.  Ranked by
/// the active sort order: the target at sort_order[0] (top of the list -
/// lowest MTR when sorted by mtr) is painted LAST so it sits in front.  When
/// the sort order changes the layering changes with it; positions are
/// unaffected because they derive solely from each target's cached samples.
fn multi_paint_order(targets: &[MultiTargetInfo], sort_order: &[usize]) -> Vec<usize> {
    let rank_of = |state_idx: usize| -> usize {
        sort_order
            .iter()
            .position(|&s| s == state_idx)
            .unwrap_or(usize::MAX)
    };
    let mut po: Vec<usize> = (0..targets.len()).collect();
    // Descending by rank so rank 0 (top of the list) is painted last = in front.
    po.sort_by(|&a, &b| rank_of(targets[b].state_idx).cmp(&rank_of(targets[a].state_idx)));
    po
}

/// Brings a still-valid column cache up to date: scrolls it by the columns
/// that drained off the left, or rebuilds it when the targets scrolled
/// unevenly, too far, or their data ends moved; otherwise redraws the newest
/// column when a sample landed in it.
fn refresh_multi_graph_cache(
    c: &mut MultiGraphColCache,
    columns: &MultiColumns,
    total_cols: usize,
) {
    let targets = columns.targets;
    let mut scroll_n = 0usize;
    let mut ok = true;
    for (i, t) in targets.iter().enumerate() {
        let delta = t.drain_count.saturating_sub(c.drain_counts[i]);
        if i == 0 {
            scroll_n = delta;
        } else if delta != scroll_n {
            ok = false;
            break;
        }
    }
    let data_end_changed = targets
        .iter()
        .enumerate()
        .any(|(i, t)| t.data_end != c.data_ends[i]);
    let push_changed = targets
        .iter()
        .enumerate()
        .any(|(i, t)| t.push_count != c.push_counts[i]);
    if !ok || scroll_n > total_cols || (scroll_n == 0 && data_end_changed) {
        (c.col_spans, c.col_heights) = columns.all(total_cols);
    } else if scroll_n > 0 {
        c.col_spans.drain(..scroll_n);
        c.col_heights.drain(..scroll_n);
        for _ in 0..scroll_n {
            let (sp, ht) = columns.column(c.col_spans.len(), &c.col_heights);
            c.col_spans.push(sp);
            c.col_heights.push(ht);
        }
    } else if push_changed && !c.col_spans.is_empty() {
        let last = c.col_spans.len() - 1;
        c.col_heights.truncate(last);
        let (sp, ht) = columns.column(last, &c.col_heights);
        c.col_spans[last] = sp;
        c.col_heights.push(ht);
    }
    c.drain_counts = targets.iter().map(|t| t.drain_count).collect();
    c.push_counts = targets.iter().map(|t| t.push_count).collect();
    c.data_ends = targets.iter().map(|t| t.data_end).collect();
}

/// The multi-target graph's rows from its column cache: y-axis label, then
/// each column's cell, gridline or blank.
fn multi_graph_lines(
    c: &MultiGraphColCache,
    layout: &GraphLayout,
    args: &Args,
    y_label_w: u16,
    total_cols: usize,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(layout.graph_h + c.blank_top_rows);
    for _ in 0..c.blank_top_rows {
        lines.push(Line::from(""));
    }
    for cell_row in 0..c.graph_h {
        let mut spans: Vec<Span<'static>> = Vec::new();
        spans.push(render_y_axis_label(
            cell_row,
            layout,
            args,
            None,
            None,
            y_label_w,
            |r| r <= 1 || r == c.graph_h - 1,
        ));

        let base_sub = (c.graph_h - 1 - cell_row) * 4;
        let is_grid_row = layout.is_grid_row(base_sub);
        for col in c.col_spans.iter().take(total_cols) {
            if let Some(ref span) = col[cell_row] {
                spans.push(span.clone());
            } else if is_grid_row {
                let ch = if args.ascii { "-" } else { "\u{2508}" };
                spans.push(Span::styled(
                    ch,
                    Style::default().fg(args.theme.c(args.theme.graph_grid)),
                ));
            } else {
                spans.push(Span::raw(" "));
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}
