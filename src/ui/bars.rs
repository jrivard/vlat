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

//! Vertical bar chart screensaver.
//!
//! One column per target, filling terminal width.  Bar height = current RTT.
//! Two ghost columns (1-probe-ago, 2-probes-ago) fade left of each bar.
//! A horizontal avg-line overlay marks the rolling average.
//! Footer rows below the chart show the label (bold, target colour) and
//! current RTT + avg.  A Y-axis scale runs down the left edge.

use super::ViewCtx;
use super::{accent_color, fmt_rtt, layout::render_window_label};
use crate::cli::Args;
use crate::state::TargetState;
use crate::types::Sample;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
    Frame,
};
use std::collections::VecDeque;

// Width of the Y-axis scale strip on the left (4 chars for the label + 1 for │).
const SCALE_W: u16 = 5;
// Footer rows at the bottom of the body area.
const FOOTER_H: u16 = 2;
// Minimum viable column width per target.
const MIN_COL_W: u16 = 6;
// History depth (only 2-3 entries are used for ghosts, but keep more for robustness).
const KEEP: usize = 32;

// Braille fill-from-bottom: 1 row (⣀), 2 rows (⣤), 3 rows (⣶), 4 rows/full (⣿).
// Used for the fractional top cell of bars and ghost trails.
const BRAILLE_FRAC: [&str; 4] = ["⣀", "⣤", "⣶", "⣿"];

type Entry = Option<f64>; // None = drop

/// Per-target probe history used for the ghost-trail rendering.
#[derive(Clone)]
pub struct BarsState {
    pub history: Vec<VecDeque<Entry>>,
    pub n_targets: usize,
    prev_sent: Vec<u64>,
    prev_drops: Vec<u64>,
    backfilled: bool,
}

impl BarsState {
    pub fn new(n_targets: usize) -> Self {
        BarsState {
            history: (0..n_targets).map(|_| VecDeque::new()).collect(),
            n_targets,
            prev_sent: vec![0u64; n_targets],
            prev_drops: vec![0u64; n_targets],
            backfilled: false,
        }
    }

    fn backfill(&mut self, states: &[TargetState]) {
        let n = self.n_targets.min(states.len());
        for (slot, state) in states.iter().enumerate().take(n) {
            if state.waiting {
                continue;
            }
            let hist = &state.graph_history;
            let take = hist.len().min(KEEP);
            // push in chronological order (oldest first)
            for sample in hist
                .iter()
                .rev()
                .take(take)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                let val = match sample {
                    Sample::Hit(v) => Some(*v),
                    _ => None,
                };
                self.history[slot].push_back(val);
            }
            self.prev_sent[slot] = state.total_sent;
            self.prev_drops[slot] = state.drops as u64;
        }
    }

    fn push(&mut self, states: &[TargetState]) {
        if !self.backfilled {
            self.backfill(states);
            self.backfilled = true;
        }
        let n = self.n_targets.min(states.len());
        for (slot, state) in states.iter().enumerate().take(n) {
            if state.waiting {
                continue;
            }
            if state.total_sent == self.prev_sent[slot] {
                continue;
            }
            self.prev_sent[slot] = state.total_sent;
            let cur_drops = state.drops as u64;
            let is_drop = cur_drops > self.prev_drops[slot];
            if is_drop {
                self.prev_drops[slot] = cur_drops;
            }
            let entry = if is_drop || state.last_rtt <= 0.0 {
                None
            } else {
                Some(state.last_rtt)
            };
            self.history[slot].push_back(entry);
            while self.history[slot].len() > KEEP {
                self.history[slot].pop_front();
            }
        }
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

/// Map an RTT value to a fractional cell-height within the chart area.
fn rtt_to_h(rtt: f64, scale: f64, chart_h: u16) -> f64 {
    if scale <= 0.0 || rtt <= 0.0 {
        0.0
    } else {
        (rtt / scale * chart_h as f64).clamp(0.0, chart_h as f64)
    }
}

/// Multiply an RGB colour by a brightness factor in [0, 1].
fn dim(r: u8, g: u8, b: u8, f: f64) -> Color {
    Color::Rgb(
        (r as f64 * f) as u8,
        (g as f64 * f) as u8,
        (b as f64 * f) as u8,
    )
}

// ── buffer-only chart renderer ────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn render_bars_chart(
    buf: &mut ratatui::buffer::Buffer,
    body: Rect,
    states: &[TargetState],
    bars: &mut BarsState,
    shared_scale: f64,
    sort_order: &[usize],
    args: &Args,
    chart_h: u16,
    col_w: u16,
) {
    let n = states.len();
    let ascii = args.ascii;
    let clip_x = body.x + body.width;

    if n == 0 || chart_h == 0 || col_w < 2 {
        return;
    }

    let axis_x = body.x + SCALE_W - 1;
    let gray = Style::default().fg(Color::DarkGray);
    draw_bars_axis(buf, body, chart_h, shared_scale, ascii);

    // ── Per-target columns ─────────────────────────────────────────────────────
    bars.push(states);
    for (disp_idx, &slot) in sort_order.iter().enumerate().take(n) {
        if slot >= states.len() {
            break;
        }
        let col_x = body.x + SCALE_W + disp_idx as u16 * col_w;
        if col_x >= clip_x {
            break;
        }
        let column = BarColumn {
            col_x,
            col_right: (col_x + col_w).min(clip_x),
            col_w,
            bottom: body.y + chart_h - 1,
            chart_h,
            scale: shared_scale,
            color: args.theme.target_color(slot),
        };
        draw_bar_column(buf, &column, &states[slot], &bars.history[slot], args);
    }

    // ── Top horizontal line (dotted, marks scale maximum; drawn last to stay on top) ──
    {
        let top_row = body.y;
        let top_sym = if ascii { "." } else { "╌" };
        for cx in (axis_x + 1)..clip_x {
            let cell = &mut buf[(cx, top_row)];
            cell.set_symbol(top_sym);
            cell.set_style(gray);
        }
    }
}

/// The Y axis left of the bars, with right-justified scale labels and ticks
/// at the top, ¾, ½ and ¼ of the scale.
fn draw_bars_axis(
    buf: &mut ratatui::buffer::Buffer,
    body: Rect,
    chart_h: u16,
    shared_scale: f64,
    ascii: bool,
) {
    // ── Y-axis vertical bar ────────────────────────────────────────────────────
    let axis_x = body.x + SCALE_W - 1;
    let axis_ch = if ascii { "|" } else { "│" };
    let gray = Style::default().fg(Color::DarkGray);
    for row in body.y..body.y + chart_h {
        let cell = &mut buf[(axis_x, row)];
        cell.set_symbol(axis_ch);
        cell.set_style(gray);
    }

    // ── Y-axis scale labels (right-justified, 4 chars wide) ───────────────────
    if shared_scale <= 0.0 {
        return;
    }
    let label_w = (SCALE_W - 1) as usize;
    let mut used: std::collections::HashSet<u16> = Default::default();
    for &frac in &[1.0f64, 0.75, 0.5, 0.25] {
        let rfb = ((chart_h as f64 * frac).round() as u16).min(chart_h.saturating_sub(1));
        let row = body.y + chart_h - 1 - rfb;
        if used.contains(&row) {
            continue;
        }
        used.insert(row);
        let ms = shared_scale * frac;
        let label = fmt_rtt(ms);
        let label: String = label.chars().take(label_w).collect();
        let pad = label_w.saturating_sub(label.len());
        // Write right-justified label
        for (i, ch) in label.chars().enumerate() {
            let cx = body.x + pad as u16 + i as u16;
            if cx >= axis_x {
                break;
            }
            let s = ch.to_string();
            let cell = &mut buf[(cx, row)];
            cell.set_symbol(&s);
            cell.set_style(gray);
        }
        // Replace the axis char at this row with a tick mark
        let tick = if ascii { "+" } else { "┤" };
        let cell = &mut buf[(axis_x, row)];
        cell.set_symbol(tick);
        cell.set_style(gray);
    }
}

/// Where one target's column sits and how it's scaled.
struct BarColumn {
    col_x: u16,
    /// One past the last x the column may draw at.
    col_right: u16,
    col_w: u16,
    /// The baseline row (rows-from-bottom 0).
    bottom: u16,
    chart_h: u16,
    scale: f64,
    color: (u8, u8, u8),
}

impl BarColumn {
    /// Fractional bar height for `rtt`, in rows.
    fn h(&self, rtt: f64) -> f64 {
        rtt_to_h(rtt, self.scale, self.chart_h)
    }

    /// Fills cells `xs` of the row `rfb` rows up from the baseline.
    fn fill(&self, buf: &mut Buffer, xs: std::ops::Range<u16>, rfb: u16, sym: &str, style: Style) {
        for x in xs {
            let cell = &mut buf[(x, self.bottom - rfb)];
            cell.set_symbol(sym);
            cell.set_style(style);
        }
    }
}

/// One target's column: ghosts of its last few probes (oldest leftmost), its
/// current bar, then its average and (wide columns only) p95 lines on top.
fn draw_bar_column(
    buf: &mut Buffer,
    c: &BarColumn,
    state: &TargetState,
    hist: &VecDeque<Entry>,
    args: &Args,
) {
    let ascii = args.ascii;
    let (cr, cg, cb) = c.color;
    let col_w = c.col_w;

    // Ghost count and bar width within the column.
    // Layout (left-to-right): [ghost_oldest][ghost_newer][bar...][gap]
    let n_ghosts: usize = if col_w >= 20 {
        4
    } else if col_w >= 14 {
        3
    } else if col_w >= 9 {
        2
    } else if col_w >= 7 {
        1
    } else {
        0
    };
    let bar_w = (col_w as usize).saturating_sub(n_ghosts + 1).max(2);
    let bar_x = c.col_x + n_ghosts as u16;
    let bar_end = (bar_x + bar_w as u16).min(c.col_right);

    // Ghost probe entries: index 0 = 1-probe-ago, index 1 = 2-probes-ago.
    // age_idx=0 → leftmost/oldest column, age_idx=n_ghosts-1 → innermost/newest ghost.
    for age_idx in 0..n_ghosts {
        let ghost_x = c.col_x + age_idx as u16;
        if ghost_x >= c.col_right {
            continue;
        }
        if let Some(&entry) = hist.iter().rev().nth(n_ghosts - age_idx) {
            draw_ghost(buf, c, ghost_x, entry, age_idx, n_ghosts, args);
        }
    }

    // ── Main bar ───────────────────────────────────────────────────────────────
    // Drops: single-row indicator at the baseline (rfb==0) using the bar
    // char in drop_color, distinguishing them from tall RTT bars.
    let is_drop = state.last_was_drop;
    let is_waiting = state.waiting || state.resolve_error.is_some();
    let bar_style = Style::default().fg(if is_drop {
        args.theme.drop_color
    } else {
        Color::Rgb(cr, cg, cb)
    });
    if is_waiting || is_drop {
        let sym = if ascii { "x" } else { "✗" };
        c.fill(buf, bar_x..bar_end, 0, sym, bar_style);
    } else {
        let cur_h = c.h(state.last_rtt);
        let cur_full = cur_h.floor() as u16;
        let cur_frac = cur_h - cur_h.floor();
        for rfb in 0..c.chart_h {
            let sym = if rfb < cur_full {
                if ascii {
                    "#"
                } else {
                    "⣿"
                }
            } else if rfb == cur_full && cur_frac > 0.1 {
                // fractional top cell
                if ascii {
                    "#"
                } else {
                    BRAILLE_FRAC[((cur_frac * 4.0) as usize).clamp(0, 3)]
                }
            } else {
                continue;
            };
            c.fill(buf, bar_x..bar_end, rfb, sym, bar_style);
        }
    }

    // ── Avg line (rendered on top, spans ghost + bar zone) ─────────────────────
    let avg_rtt = if args.is_window() {
        state.win_avg()
    } else {
        state.avg_latency()
    };
    let avg_rfb = c.h(avg_rtt).round() as u16;
    if avg_rtt > 0.0 && avg_rfb < c.chart_h {
        let avg_style = Style::default().fg(dim(cr, cg, cb, 0.65));
        c.fill(
            buf,
            c.col_x..bar_end,
            avg_rfb,
            if ascii { "-" } else { "─" },
            avg_style,
        );
    }
    // ── p95 reference line (wide columns only) ────────────────────────────────
    let p95_rtt = match (col_w >= 12, args.is_window()) {
        (false, _) => 0.0,
        (true, true) => state.win_p95(),
        (true, false) => state.life_p95(),
    };
    if p95_rtt > 0.0 {
        let p95_rfb = c.h(p95_rtt).round() as u16;
        if p95_rfb < c.chart_h && p95_rfb != avg_rfb {
            let p95_style = Style::default().fg(dim(cr, cg, cb, 0.45));
            c.fill(
                buf,
                c.col_x..bar_end,
                p95_rfb,
                if ascii { "." } else { "╌" },
                p95_style,
            );
        }
    }
}

/// One ghost column showing an earlier probe, dimmer the older it is: a
/// braille bar for a reply, a mark at the baseline for a drop.
fn draw_ghost(
    buf: &mut Buffer,
    c: &BarColumn,
    ghost_x: u16,
    entry: Entry,
    age_idx: usize,
    n_ghosts: usize,
    args: &Args,
) {
    let ascii = args.ascii;
    let (cr, cg, cb) = c.color;
    // Gradient: innermost (newest) = brightest, outermost (oldest) = dimmest.
    let alpha = if n_ghosts == 1 {
        0.55_f64
    } else {
        let t = age_idx as f64 / (n_ghosts - 1) as f64;
        0.22_f64 + 0.38_f64 * t
    };
    let Some(v) = entry else {
        let (drop_r, drop_g, drop_b) = args.theme.drop_color_rgb();
        let color = dim(drop_r, drop_g, drop_b, (alpha * 1.5_f64).min(1.0));
        let sym = if ascii { "x" } else { "⣿" };
        c.fill(
            buf,
            ghost_x..ghost_x + 1,
            0,
            sym,
            Style::default().fg(color),
        );
        return;
    };
    let ghost_h = c.h(v);
    let ghost_full = ghost_h.floor() as u16;
    let ghost_frac = ghost_h - ghost_h.floor();
    let style = Style::default().fg(dim(cr, cg, cb, alpha));
    for rfb in 0..c.chart_h {
        let in_ghost = rfb < ghost_full || (rfb == ghost_full && ghost_frac > 0.1);
        if !in_ghost {
            continue;
        }
        let sym = if ascii {
            if age_idx == n_ghosts - 1 {
                ":"
            } else {
                "."
            }
        } else if rfb < ghost_full {
            "⣿"
        } else {
            // fractional top cell
            BRAILLE_FRAC[((ghost_frac * 4.0) as usize).clamp(0, 3)]
        };
        c.fill(buf, ghost_x..ghost_x + 1, rfb, sym, style);
    }
}

// ── public draw entry point ───────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub fn draw_bars(frame: &mut Frame, states: &[TargetState], bars: &mut BarsState, ctx: &ViewCtx) {
    let &ViewCtx {
        args,
        mode_labels,
        shared_scale,
        sort_order,
        sort_mode,
        sort_mode_changed,
        show_headers,
        show_col_keys,
        ..
    } = ctx;
    // Column keys label the per-target rows, so they hide along with them.
    let col_keys = super::col_keys_visible("bars", show_col_keys, show_headers);
    let area = frame.area();
    let n = states.len() as u16;
    let keys_headers = (show_col_keys, show_headers);
    if super::layout::too_small_for(frame, "bars", states.len(), keys_headers, mode_labels, ctx) {
        return;
    }

    let rows_per_target: u16 = if !show_headers { 0 } else { 1 };

    let mut constraints: Vec<Constraint> = Vec::new();
    if col_keys {
        constraints.push(Constraint::Length(1));
        constraints.push(Constraint::Length(1));
    }
    for _ in 0..(n * rows_per_target) {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(1)); // body (chart + footer)

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let col_keys_offset = if col_keys { 2usize } else { 0 };
    let header_rows = (n * rows_per_target) as usize;
    let body_idx = col_keys_offset + header_rows;
    let body = chunks[body_idx];

    // Black background
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Black)),
        area,
    );

    let col_key_areas = if col_keys {
        Some((chunks[0], chunks[1]))
    } else {
        None
    };
    super::render_screensaver_headers(
        frame,
        states,
        ctx,
        &chunks[col_keys_offset..],
        true,
        col_key_areas,
    );

    // Compute chart dimensions.  Bail if the body area is too small.
    let chart_h = body.height.saturating_sub(FOOTER_H);
    let bars_w = body.width.saturating_sub(SCALE_W);
    if n == 0 || bars_w < MIN_COL_W {
        return;
    }
    let col_w = (bars_w / n).max(1);
    if col_w < 2 {
        return;
    }

    // Buffer pass: Y-axis, scale labels, bar columns, ghost trails, avg lines.
    {
        let buf = frame.buffer_mut();
        render_bars_chart(
            buf,
            body,
            states,
            bars,
            shared_scale,
            sort_order,
            args,
            chart_h,
            col_w,
        );
    }

    // Widget pass: per-column footer (bold label + current RTT / avg line).
    if body.height > chart_h {
        render_bars_footer(frame, body, chart_h, col_w, states, sort_order, args);
    }

    render_window_label(
        frame,
        area,
        states,
        args,
        sort_mode,
        sort_mode_changed,
        !super::dialogs::columns_hidden_by_headers("bars", show_headers),
    );
    super::layout::render_view_dialogs(frame, states, ctx, "bars", 0);
}

/// Under each bar: the target's name, then its current RTT and average.
fn render_bars_footer(
    frame: &mut Frame,
    body: Rect,
    chart_h: u16,
    col_w: u16,
    states: &[TargetState],
    sort_order: &[usize],
    args: &Args,
) {
    let label_y = body.y + chart_h;
    let stats_y = label_y + 1;

    for (disp_idx, &slot) in sort_order.iter().enumerate().take(states.len()) {
        if slot >= states.len() {
            break;
        }
        let state = &states[slot];
        let col_x = body.x + SCALE_W + disp_idx as u16 * col_w;
        if col_x >= body.x + body.width {
            break;
        }
        let avail = col_w.min(body.x + body.width - col_x) as usize;

        let (cr, cg, cb) = args.theme.target_color(slot);
        let target_color = Color::Rgb(cr, cg, cb);
        let rect_col = Rect::new(col_x, label_y, avail as u16, 1);

        // Label row: truncated hostname/label in bold target colour.
        if label_y < body.y + body.height {
            let label: String = state.label.chars().take(avail).collect();
            frame.render_widget(
                Paragraph::new(Span::styled(
                    label,
                    Style::default()
                        .fg(target_color)
                        .add_modifier(Modifier::BOLD),
                )),
                rect_col,
            );
        }

        // Stats row: "RTT  a:AVG" with separate colours.
        if stats_y < body.y + body.height {
            let spans = bars_stats_spans(state, args, target_color, avail);
            frame.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect::new(col_x, stats_y, avail as u16, 1),
            );
        }
    }
}

/// "RTT  a:AVG" for a bar's footer, cut to `avail` columns - the average
/// first, then the RTT.
fn bars_stats_spans(
    state: &TargetState,
    args: &Args,
    target_color: Color,
    avail: usize,
) -> Vec<Span<'static>> {
    let is_drop = state.last_was_drop;
    let avg_rtt = if args.is_window() {
        state.win_avg()
    } else {
        state.avg_latency()
    };
    let rtt_str = if state.waiting {
        "...".to_string()
    } else if is_drop {
        "DROP".to_string()
    } else if state.last_rtt > 0.0 {
        fmt_rtt(state.last_rtt)
    } else {
        "~".to_string()
    };
    let avg_str = format!(" a:{}", fmt_rtt(avg_rtt));
    let rtt_color = if is_drop {
        args.theme.drop_color
    } else {
        accent_color(state, args, target_color)
    };

    let rtt_len = rtt_str.chars().count();
    let avg_len = avg_str.chars().count();

    if rtt_len + avg_len <= avail {
        vec![
            Span::styled(rtt_str, Style::default().fg(rtt_color)),
            Span::styled(avg_str, Style::default().fg(Color::DarkGray)),
        ]
    } else if rtt_len <= avail {
        let short: String = avg_str.chars().take(avail - rtt_len).collect();
        vec![
            Span::styled(rtt_str, Style::default().fg(rtt_color)),
            Span::styled(short, Style::default().fg(Color::DarkGray)),
        ]
    } else {
        let short: String = rtt_str.chars().take(avail).collect();
        vec![Span::styled(short, Style::default().fg(rtt_color))]
    }
}
