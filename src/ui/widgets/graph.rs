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

//! The single-target area graph.

use super::*;
use crate::cli::Args;
use crate::constants::GRAPH_ANIM_SECS;
use crate::state::TargetState;
use crate::types::Sample;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

/// Shared layout and animation state for both single and multi-target graphs.
pub(super) struct GraphLayout {
    pub(super) graph_h: usize,
    pub(super) blank_top_rows: usize,
    pub(super) sub_rows: usize,
    bg_start: usize,
    bg_end: usize,
    bg_opacity: f64,
    grid_lines: Vec<(usize, usize, f64)>, // (sub_row, cell_row, ms_value)
    grid_sub_rows: Vec<usize>,
    pub(super) effective_scale: f64,
    /// The scale actually on screen this frame: eased blend from
    /// `anim_old_scale` to `effective_scale` while animating, else `effective_scale`.
    /// Everything plotted against the y axis must use this, or it jumps.
    pub(super) lerped_scale: f64,
    anim_lerp_t: f64,
    anim_lerp_eased: f64,
    anim_old_scale: f64,
    anim_is_up: bool,
}

pub(super) fn compute_graph_layout(area: Rect, states: &[TargetState], scale: f64) -> GraphLayout {
    let effective_scale = if scale > 0.0 { scale } else { 1.0 };
    let (anim_old_scale, anim_lerp_t, anim_is_up) = graph_scale_anim(states, effective_scale);
    // Smoothstep easing: slow start, fast middle, slow end - used for all position-driven values.
    let anim_lerp_eased = {
        let t = anim_lerp_t;
        t * t * (3.0 - 2.0 * t)
    };
    let lerped_scale = anim_old_scale + (effective_scale - anim_old_scale) * anim_lerp_eased;

    // The graph always fills the full area; lerped_scale drives line movement.
    // Animating graph_h independently caused lines to jump at animation start/end.
    let graph_h = area.height as usize;
    let sub_rows = graph_h * 4;

    let mut layout = GraphLayout {
        graph_h,
        blank_top_rows: 0,
        sub_rows,
        bg_start: 0,
        bg_end: 0,
        bg_opacity: 0.0,
        grid_lines: Vec::new(),
        grid_sub_rows: Vec::new(),
        effective_scale,
        lerped_scale,
        anim_lerp_t,
        anim_lerp_eased,
        anim_old_scale,
        anim_is_up,
    };
    (layout.bg_start, layout.bg_end, layout.bg_opacity) = layout.y_axis_background();
    layout.grid_lines = layout.animated_grid_lines();
    layout.grid_sub_rows = layout.grid_lines.iter().map(|&(sr, _, _)| sr).collect();
    layout
}

/// (scale animating from, progress 0..=1, growing?) of the graph's rescale
/// animation - (the scale itself, 1.0, true) when none is running.
fn graph_scale_anim(states: &[TargetState], effective_scale: f64) -> (f64, f64, bool) {
    // Find a state that has an active animation to use as the baseline for shared layout.
    // Animations are started on every state at once (waiting ones included, so a
    // waiting single target's axis still animates), so any one will do.
    let Some(s) = states.iter().find(|s| s.graph_anim_start.is_some()) else {
        return (effective_scale, 1.0, true);
    };
    let lerp_t = (s.graph_anim_start.unwrap().elapsed().as_secs_f64() / GRAPH_ANIM_SECS).min(1.0);
    let old_sc = if s.scale_anim_old > 0.0 {
        s.scale_anim_old
    } else {
        effective_scale
    };
    (old_sc, lerp_t, s.scale_anim_up)
}

impl GraphLayout {
    /// Cell row (0 = top) holding sub-row `sr` (0 = bottom).
    pub(super) fn sub_to_cell(&self, sr: usize) -> usize {
        if sr >= self.sub_rows {
            0
        } else {
            self.graph_h - 1 - sr / 4
        }
    }

    /// Cell row of a line drawn at height `h` sub-rows (0 = the bottom row).
    pub(super) fn height_cell(&self, h: usize) -> usize {
        if h > 0 {
            self.sub_to_cell(h - 1)
        } else {
            self.graph_h - 1
        }
    }

    /// Y-axis background: 3-phase animation (shade area contracts/fades during
    /// scale change). Returns (first row, end row, opacity).
    fn y_axis_background(&self) -> (usize, usize, f64) {
        let (graph_h, t) = (self.graph_h, self.anim_lerp_t);
        if t >= 1.0 || self.anim_old_scale <= 0.0 {
            return (0, 0, 0.0);
        }
        let final_frac = if self.anim_is_up {
            self.anim_old_scale / self.effective_scale
        } else {
            1.0 - self.effective_scale / self.anim_old_scale
        };
        let (covered, opacity): (usize, f64) = if t < 0.10 {
            (graph_h, 1.0)
        } else if t < 0.80 {
            let p = (t - 0.10) / 0.70;
            let phase2_t = p * p * (3.0 - 2.0 * p); // smoothstep within contraction
            let frac = 1.0 + (final_frac - 1.0) * phase2_t;
            ((graph_h as f64 * frac).round() as usize, 1.0)
        } else {
            let p = (t - 0.80) / 0.20;
            ((graph_h as f64 * final_frac).round() as usize, 1.0 - p)
        };
        if covered == 0 || opacity < 0.05 {
            (0, 0, 0.0)
        } else if self.anim_is_up {
            (graph_h.saturating_sub(covered), graph_h, opacity)
        } else {
            (0, covered, opacity)
        }
    }

    /// Y-axis gridlines: fixed ms values that animate to new positions on
    /// scale change, as (sub_row, cell_row, ms_value), at most one per row.
    fn animated_grid_lines(&self) -> Vec<(usize, usize, f64)> {
        let (old, new) = (self.anim_old_scale, self.effective_scale);
        // Whole ms, except on a scale too small for that.
        let lines = |scale: f64| {
            [0.25, 0.50, 0.75].map(|f| {
                let ms = scale * f;
                if scale >= 10.0 {
                    ms.trunc()
                } else {
                    ms
                }
            })
        };
        let mut all_grid_ms: Vec<f64> = lines(new).to_vec();
        for ms in lines(old) {
            if !all_grid_ms.contains(&ms) {
                all_grid_ms.push(ms);
            }
        }
        let mut result: Vec<(usize, usize, f64)> = Vec::new();
        let mut used_cells: Vec<usize> = Vec::new();
        for &ms in &all_grid_ms {
            if ms <= 0.0 {
                continue;
            }
            let old_sub = (ms / old) * self.sub_rows as f64;
            let new_sub = (ms / new) * self.sub_rows as f64;
            let lerped = (old_sub * (1.0 - self.anim_lerp_eased) + new_sub * self.anim_lerp_eased)
                .round() as usize;
            if lerped == 0 || lerped >= self.sub_rows {
                continue;
            }
            let cell_row = self.sub_to_cell(lerped);
            if used_cells.contains(&cell_row) {
                continue;
            }
            used_cells.push(cell_row);
            result.push((lerped, cell_row, ms));
        }
        result
    }

    /// Whether a gridline falls in the cell row whose lowest sub-row is `base_sub`.
    pub(super) fn is_grid_row(&self, base_sub: usize) -> bool {
        self.grid_sub_rows
            .iter()
            .any(|&gs| gs >= base_sub && gs < base_sub + 4)
    }
}

/// Box-drawing character of a step-line at `cell_row`, for a column whose line
/// sits at row `curr` after the previous data column's row `prev`.
pub(super) fn step_line_char(cell_row: usize, curr: usize, prev: Option<usize>) -> Option<char> {
    if cell_row == curr {
        Some(match prev {
            None => '─',
            Some(p) if p == curr => '─',
            Some(p) if p > curr => '╭',
            _ => '╰',
        })
    } else if let Some(pc) = prev {
        let (top_row, bot_row) = (curr.min(pc), curr.max(pc));
        if cell_row > top_row && cell_row < bot_row {
            Some('│')
        } else if cell_row == pc {
            Some(if pc > curr { '╯' } else { '╮' })
        } else {
            None
        }
    } else {
        None
    }
}

/// ASCII stand-in for a step-line character.
pub(super) fn step_line_ascii(c: char) -> &'static str {
    if c == '│' {
        "|"
    } else {
        "-"
    }
}

/// The avg / p95 y-axis markers' value, in 3 columns (more from 1000ms up):
/// " 24", "2.4", ".24".
fn fmt_marker_ms(ms: f64) -> String {
    if ms < 0.995 {
        format!("{ms:.2}").trim_start_matches('0').to_string()
    } else if ms < 9.95 {
        format!("{ms:.1}")
    } else {
        format!("{:>3}", ms as u64)
    }
}

/// Helper to render a consistent Y-axis label with optional animation background.
pub(super) fn render_y_axis_label(
    cell_row: usize,
    layout: &GraphLayout,
    args: &Args,
    avg_ms: Option<f64>,
    p95_ms: Option<f64>,
    y_label_w: u16,
    claimed: impl Fn(usize) -> bool,
) -> Span<'static> {
    let sub_to_cell = |sr: usize| -> usize {
        if sr >= layout.sub_rows {
            0
        } else {
            layout.graph_h - 1 - sr / 4
        }
    };
    let avg_cell = avg_ms
        .map(|ms| {
            sub_to_cell(
                ((ms / layout.lerped_scale).clamp(0.0, 1.0) * layout.sub_rows as f64).round()
                    as usize,
            )
        })
        .unwrap_or(usize::MAX);
    let p95_cell = p95_ms
        .map(|ms| {
            sub_to_cell(
                ((ms / layout.lerped_scale).clamp(0.0, 1.0) * layout.sub_rows as f64).round()
                    as usize,
            )
        })
        .unwrap_or(usize::MAX);

    let is_avg_row = avg_ms.is_some() && cell_row == avg_cell;
    let is_p95_row = p95_ms.is_some() && cell_row == p95_cell && p95_cell != avg_cell;
    let grid_label = layout
        .grid_lines
        .iter()
        .find(|&&(_, gr, _)| gr == cell_row && !claimed(cell_row));

    // Mid-change, to the precision of the larger step, so it doesn't flicker
    // through long decimals.
    let lerp_ylabel_ms = |old: f64, new: f64| -> f64 {
        if old == new || layout.anim_lerp_eased >= 1.0 {
            return new;
        }
        let ms = old + (new - old) * layout.anim_lerp_eased;
        if ms < 10.0 {
            (ms * 10.0).round() / 10.0
        } else {
            ms.round()
        }
    };

    let fmt_ylabel = |s: &str| -> String {
        let w = y_label_w as usize;
        if s.len() >= w {
            s[..w].to_string()
        } else {
            format!("{:<w$}", s, w = w)
        }
    };

    let (label, mut style) = if cell_row == 0 {
        (" ".repeat(y_label_w as usize), Style::default())
    } else if cell_row == 1 {
        let disp_ms = lerp_ylabel_ms(layout.anim_old_scale, layout.effective_scale);
        (
            fmt_ylabel(&format!("{:>4}ms", crate::ui::fmt_scale(disp_ms))),
            Style::default().fg(args.theme.xaxis_now),
        )
    } else if is_avg_row {
        (
            fmt_ylabel(&format!("avg {}ms", fmt_marker_ms(avg_ms.unwrap()))),
            Style::default().fg(args.theme.c(args.theme.graph_avg)),
        )
    } else if is_p95_row {
        (
            fmt_ylabel(&format!("p95 {}ms", fmt_marker_ms(p95_ms.unwrap()))),
            Style::default().fg(args.theme.c(args.theme.graph_p95)),
        )
    } else if let Some(&(_, _, ms_val)) = grid_label {
        (
            fmt_ylabel(&format!("{:>4}ms", crate::ui::fmt_scale(ms_val))),
            Style::default().fg(args.theme.xaxis_now),
        )
    } else if cell_row == layout.graph_h - 1 {
        (fmt_ylabel("0ms"), Style::default().fg(args.theme.xaxis_now))
    } else {
        (" ".repeat(y_label_w as usize), Style::default())
    };

    if cell_row >= layout.bg_start && cell_row < layout.bg_end {
        let (ar, ag, ab) = args.theme.anim_amber;
        let (rr, _, _) = args.theme.anim_red;
        let amber_bg = Color::Rgb(
            (layout.bg_opacity * ar as f64) as u8,
            (layout.bg_opacity * ag as f64) as u8,
            (layout.bg_opacity * ab as f64) as u8,
        );
        if is_avg_row || is_p95_row || label.trim().is_empty() {
            style = style.bg(amber_bg);
        } else {
            style = Style::default()
                .fg(Color::Rgb(255, 255, 255))
                .bg(Color::Rgb((layout.bg_opacity * rr as f64) as u8, 0, 0));
        }
    }
    Span::styled(label, style)
}

/// Helper to render the scale-change annotation overlay.
pub(super) fn render_scale_annotation(
    f: &mut Frame,
    area: Rect,
    layout: &GraphLayout,
    args: &Args,
    _states: &[TargetState],
    y_label_w: u16,
) {
    if layout.anim_lerp_t >= 1.0 {
        return;
    }

    let arrow = if layout.anim_is_up {
        if args.ascii {
            "^"
        } else {
            "\u{2191}"
        }
    } else {
        if args.ascii {
            "v"
        } else {
            "\u{2193}"
        }
    };
    let text = format!(
        " {} {}ms ",
        arrow,
        crate::ui::fmt_scale(layout.effective_scale)
    );
    let tw = text.len() as u16;
    let data_w = area.width.saturating_sub(y_label_w);

    if data_w >= tw && area.height > 2 {
        let ox = area.x + y_label_w + data_w - tw;
        let oy = area.y + layout.blank_top_rows as u16 + 1;
        let brightness: u8 = ((1.0 - layout.anim_lerp_t) * 220.0) as u8;
        let style = Style::default()
            .fg(Color::Rgb(brightness, brightness / 2, 0))
            .add_modifier(Modifier::BOLD);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(text, style))),
            Rect::new(ox, oy, tw, 1),
        );
    }
}

/// Render a filled-area braille graph into `area`.
pub fn render_area_graph(f: &mut Frame, area: Rect, s: &TargetState, args: &Args, scale: f64) {
    if area.height < 2 || area.width < 4 {
        return;
    }

    let y_label_w: u16 = 9;
    let layout = compute_graph_layout(area, std::slice::from_ref(s), scale);
    let total_cols = area.width.saturating_sub(y_label_w) as usize;

    // Update the per-target column cache (incremental scroll, stable columns).
    {
        let mut cache = s.graph_col_cache.borrow_mut();
        update_col_cache(
            &mut cache,
            &s.graph_history,
            s.graph_push_count,
            args.graph_span_cols(),
            total_cols,
        );
    }
    let col_cache = s.graph_col_cache.borrow();
    let cols = SingleGraphCols::new(&col_cache, total_cols, &layout);

    // Reference lines for avg and p95
    let avg_ms = s.win_avg();
    let p95_ms = s.win_p95();
    let refs = RefLines::new(avg_ms, p95_ms, &layout);
    let claimed =
        |row: usize| -> bool { row <= 1 || row == layout.graph_h - 1 || refs.claims(row) };

    // Build output: blank_top_rows spacer (height animation) + graph_h rows of content.
    let mut lines: Vec<Line> = Vec::with_capacity(area.height as usize + 1);
    for _ in 0..layout.blank_top_rows {
        lines.push(Line::from(""));
    }
    for cell_row in 0..layout.graph_h {
        let mut spans: Vec<Span<'static>> = Vec::new();
        spans.push(render_y_axis_label(
            cell_row,
            &layout,
            args,
            Some(avg_ms),
            Some(p95_ms),
            y_label_w,
            claimed,
        ));
        let row = refs.row(cell_row, &layout);
        for col in 0..total_cols {
            spans.push(cols.cell(col, &row, &layout, args));
        }
        lines.push(Line::from(spans));
    }

    f.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x, area.y, area.width, area.height),
    );
    render_scale_annotation(f, area, &layout, args, std::slice::from_ref(s), y_label_w);
}

/// Where the single-target graph's avg and p95 reference lines fall
/// (usize::MAX = no line).
struct RefLines {
    has_ref: bool,
    avg_sub: usize,
    p95_sub: usize,
    avg_cell: usize,
    p95_cell: usize,
}

impl RefLines {
    pub(super) fn new(avg_ms: f64, p95_ms: f64, layout: &GraphLayout) -> Self {
        let has_ref = avg_ms > 0.0;
        if !has_ref {
            return RefLines {
                has_ref,
                avg_sub: usize::MAX,
                p95_sub: usize::MAX,
                avg_cell: usize::MAX,
                p95_cell: usize::MAX,
            };
        }
        let ms_to_sub = |ms: f64| -> usize {
            ((ms / layout.lerped_scale).clamp(0.0, 1.0) * layout.sub_rows as f64).round() as usize
        };
        let (avg_sub, p95_sub) = (ms_to_sub(avg_ms), ms_to_sub(p95_ms));
        RefLines {
            has_ref,
            avg_sub,
            p95_sub,
            avg_cell: layout.sub_to_cell(avg_sub),
            p95_cell: layout.sub_to_cell(p95_sub),
        }
    }

    /// Whether a reference line's y-axis label takes cell row `row`.
    fn claims(&self, row: usize) -> bool {
        (self.has_ref && row == self.avg_cell)
            || (self.has_ref && row == self.p95_cell && self.p95_cell != self.avg_cell)
    }

    /// Which sub-row (if any) of `cell_row` each reference line crosses.
    pub(super) fn row(&self, cell_row: usize, layout: &GraphLayout) -> GraphRow {
        let base_sub = (layout.graph_h - 1 - cell_row) * 4;
        let dot = |sub: usize| (sub >= base_sub && sub < base_sub + 4).then(|| sub - base_sub);
        GraphRow {
            cell_row,
            base_sub,
            avg_dot: dot(self.avg_sub),
            p95_dot: dot(self.p95_sub),
        }
    }
}

/// One cell row of the single-target graph.
struct GraphRow {
    pub(super) cell_row: usize,
    /// Lowest sub-row in the cell row.
    pub(super) base_sub: usize,
    /// Sub-row within the cell of the avg / p95 reference line, if it crosses it.
    avg_dot: Option<usize>,
    p95_dot: Option<usize>,
}

/// Per-column data of the single-target graph.
struct SingleGraphCols<'a> {
    pub(super) samples: &'a [Sample],
    pub(super) data_end: usize,
    pub(super) drain_count: usize,
    /// Line height per column, in sub-rows (eased lerped scale, so the
    /// step-line moves with the animation).
    pub(super) heights: Vec<Option<usize>>,
    /// Column is a pending probe holding the last known height.
    pub(super) pending: Vec<bool>,
    /// Cell row of the most recent hit (used to place ✕ on drop columns).
    last_known_cell: Vec<Option<usize>>,
    /// Height of the most recent prior column with data - used by the
    /// step-line renderer. Precomputed in O(N) so the inner loop doesn't
    /// re-scan back through earlier columns for every cell.
    prev_heights: Vec<Option<usize>>,
}

impl<'a> SingleGraphCols<'a> {
    pub(super) fn new(
        cache: &'a crate::state::GraphColCache,
        total_cols: usize,
        layout: &GraphLayout,
    ) -> Self {
        let (samples, data_end) = (cache.cols.as_slice(), cache.data_end);
        let mut heights = Vec::with_capacity(total_cols);
        let mut pending = Vec::with_capacity(total_cols);
        let mut last_h: Option<usize> = None;
        for (col, smp) in samples.iter().enumerate() {
            let h = smp.rtt().map(|ms| {
                let norm = (ms / layout.lerped_scale).clamp(0.0, 0.95);
                ((norm * layout.sub_rows as f64).round() as usize).min(layout.sub_rows)
            });
            if h.is_some() {
                last_h = h;
            }
            if smp.is_pending() && col < data_end {
                heights.push(last_h); // hold last known; None if no prior hit yet
                pending.push(true);
            } else {
                heights.push(h);
                pending.push(false);
            }
        }

        let mut last_known_cell = Vec::with_capacity(total_cols);
        let mut prev_heights = Vec::with_capacity(total_cols);
        let (mut last_cell, mut prev): (Option<usize>, Option<usize>) = (None, None);
        for h in heights.iter().take(total_cols) {
            if let Some(h) = h.filter(|&h| h > 0) {
                last_cell = Some(layout.sub_to_cell(h - 1));
            }
            last_known_cell.push(last_cell);
            prev_heights.push(prev);
            if h.is_some() {
                prev = *h;
            }
        }
        SingleGraphCols {
            samples,
            data_end,
            drain_count: cache.drain_count,
            heights,
            pending,
            last_known_cell,
            prev_heights,
        }
    }

    /// The graph cell at (`col`, `row`).
    pub(super) fn cell(
        &self,
        col: usize,
        row: &GraphRow,
        layout: &GraphLayout,
        args: &Args,
    ) -> Span<'static> {
        let in_data = col < self.data_end;
        // Real drop - subtle column shading with ✕ marker at last known line position
        if self.samples[col].is_drop() && in_data {
            let marker_row = self.last_known_cell[col].unwrap_or(layout.graph_h - 1);
            let show_x = row.cell_row == marker_row && (self.drain_count + col).is_multiple_of(2);
            return graph_drop_cell(show_x, row.cell_row, args);
        }
        let Some(filled) = self.heights[col] else {
            return Span::raw(" ");
        };

        // Step-line chart: determine box-drawing character for this (cell_row, col)
        let data_char = if in_data {
            let curr = layout.height_cell(filled);
            let prev = self.prev_heights[col].map(|h| layout.height_cell(h));
            step_line_char(row.cell_row, curr, prev)
        } else {
            None
        };
        let theme = &args.theme;
        let line_color = if self.pending[col] {
            theme.c(theme.graph_pending)
        } else {
            theme.c(theme.targets[0])
        };
        let has_ref_dot = in_data && (row.avg_dot.is_some() || row.p95_dot.is_some());
        let grid = |ch: &'static str| {
            if in_data && layout.is_grid_row(row.base_sub) {
                Span::styled(ch, Style::default().fg(theme.c(theme.graph_grid)))
            } else {
                Span::styled(" ", Style::default())
            }
        };

        if args.ascii {
            let ref_color = if row.p95_dot.is_some() {
                theme.graph_p95
            } else {
                theme.graph_avg
            };
            return match data_char {
                Some(_) if has_ref_dot => Span::styled(
                    "-",
                    Style::default().fg(Color::Rgb(ref_color.0, ref_color.1, ref_color.2)),
                ),
                Some(dc) => Span::styled(step_line_ascii(dc), Style::default().fg(line_color)),
                None => grid("-"),
            };
        }
        if let Some(dc) = data_char {
            return Span::styled(dc.to_string(), Style::default().fg(line_color));
        }
        if has_ref_dot {
            // Braille dot-bit for a single sub-row within a cell (left column only = dashed look)
            const REF_LEFT_BIT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
            let mut bits = 0u32;
            let mut color = theme.graph_avg;
            if let Some(dot) = row.avg_dot {
                bits |= REF_LEFT_BIT[dot];
            }
            if let Some(dot) = row.p95_dot {
                bits |= REF_LEFT_BIT[dot];
                color = theme.graph_p95;
            }
            let ch = char::from_u32(0x2800 + bits)
                .unwrap_or('\u{2508}')
                .to_string();
            return Span::styled(
                ch,
                Style::default().fg(Color::Rgb(color.0, color.1, color.2)),
            );
        }
        grid("\u{2508}")
    }
}

/// A cell in a dropped probe's column: the ✕ marker, or the column's shading.
fn graph_drop_cell(show_x: bool, cell_row: usize, args: &Args) -> Span<'static> {
    let theme = &args.theme;
    let x_style = Style::default()
        .fg(theme.c(theme.drop_marker))
        .add_modifier(Modifier::BOLD);
    match (args.ascii, show_x) {
        (true, true) => Span::styled("X", x_style),
        (true, false) => {
            let c = if cell_row.is_multiple_of(2) { "." } else { " " };
            Span::styled(c, Style::default().fg(theme.c(theme.drop_bg_ascii)))
        }
        (false, true) => Span::styled("\u{2715}", x_style),
        (false, false) => Span::styled(
            "\u{2591}",
            Style::default().fg(theme.c(theme.drop_bg_unicode)),
        ),
    }
}
