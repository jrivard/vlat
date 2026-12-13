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

//! EKG / hospital-monitor screensaver.
//!
//! N horizontal bands (one per target) stacked vertically, each showing a
//! scrolling RTT trace.  RTT maps to vertical height within the band.
//! Packet drops break the trace and stamp a red × marker.
//!
//! In Unicode mode each terminal cell is rendered as a braille character,
//! giving 2× horizontal and 4× vertical sub-cell resolution compared to
//! one-character-per-sample ASCII mode.
//!
//! With `--span auto` the trace has one point per probe. A fixed span is drawn
//! from `graph_history` instead, fitted to the full width.

use super::layout::render_window_label;
use super::ViewCtx;
use crate::cli::{Args, ViewMode};
use crate::constants::GRAPH_ANIM_SECS;
use crate::state::TargetState;
use crate::types::Sample;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::Block,
    Frame,
};
use std::collections::VecDeque;

// ── braille bit layout ────────────────────────────────────────────────────────
//
//  Sub-row │ left col │ right col
//    0 (top)│  0x01    │  0x08
//    1      │  0x02    │  0x10
//    2      │  0x04    │  0x20
//    3 (bot)│  0x40    │  0x80
//
const BL: [u8; 4] = [0x01, 0x02, 0x04, 0x40]; // left braille column, sub-rows 0-3
const BR: [u8; 4] = [0x08, 0x10, 0x20, 0x80]; // right braille column, sub-rows 0-3

// ── state ─────────────────────────────────────────────────────────────────────

/// One column of the trace (half a terminal column in braille mode). Neither
/// field set = blank.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Point {
    rtt: Option<f64>,
    /// Draws the x marker. With no `rtt` it also breaks the trace.
    drop: bool,
    /// `rtt` is carried over from earlier: no result came in here.
    held: bool,
}

/// What a fixed-span trace was built from: push count, history length, span
/// in samples and width in points.
type SpanKey = (usize, usize, usize, usize);

/// Fit the newest `span` samples of `hist` to `out` points, newest on the
/// right. The scale is fixed, so a span that isn't full yet leaves the left
/// blank.
///
/// Samples sharing a point show the highest RTT, and any drop among them still
/// gets its marker. Where a sample covers several points, only the first is
/// marked, so one drop is one x. Points are tied to absolute tick numbers, so
/// the trace scrolls without old points changing.
///
/// Ticks with no result (probing slower than `--graph-interval`) hold the last
/// reply; after a drop they stay blank.
fn span_points(
    hist: &[Sample],
    drop_ticks: &VecDeque<usize>,
    push_count: usize,
    span: usize,
    out: usize,
) -> Vec<Point> {
    let mut points = vec![Point::default(); out];
    if hist.is_empty() || span == 0 || out == 0 {
        return points;
    }

    let first_tick = push_count.saturating_sub(hist.len());
    let start = |tick: usize| tick * out / span;
    let end = |tick: usize| start(tick + 1).max(start(tick) + 1);
    let right = end(first_tick + hist.len() - 1);

    // The oldest point can hold up to one point's worth of samples more.
    let from = hist.len().saturating_sub(span + span / out + 1);
    let mut held = hist[..from]
        .iter()
        .rev()
        .find(|s| !s.is_pending())
        .and_then(Sample::rtt);

    for (i, sample) in hist.iter().enumerate().skip(from) {
        let tick = first_tick + i;
        match sample {
            Sample::Hit(rtt) => held = Some(*rtt),
            Sample::Drop => held = None,
            Sample::Pending => {}
        }
        let dropped = sample.is_drop() || drop_ticks.binary_search(&tick).is_ok();
        for pos in start(tick)..end(tick) {
            // Left of the visible part.
            let Some(x) = (pos + out).checked_sub(right) else {
                continue;
            };
            let p = &mut points[x];
            match sample {
                Sample::Hit(rtt) => {
                    p.rtt = Some(if p.held {
                        *rtt
                    } else {
                        p.rtt.map_or(*rtt, |v| v.max(*rtt))
                    });
                    p.held = false;
                }
                Sample::Drop if p.held => {
                    p.rtt = None;
                    p.held = false;
                }
                Sample::Pending if p.rtt.is_none() && !p.drop && held.is_some() => {
                    p.rtt = held;
                    p.held = true;
                }
                _ => {}
            }
            if dropped && pos == start(tick) {
                p.drop = true;
            }
        }
    }
    points
}

#[derive(Clone)]
pub struct EkgState {
    /// Per-target ring buffer: Some(rtt_ms) or None (drop / no data).
    /// Raw millisecond values - normalized to [0,1] at render time so rescale animates smoothly.
    pub traces: Vec<VecDeque<Option<f64>>>,
    pub n_targets: usize,
    /// Per target: results not yet in its trace (see `release`).
    queued: Vec<VecDeque<Option<f64>>>,
    /// The most points a trace keeps.
    max_points: usize,
    prev_sent: Vec<u64>,  // last total_sent seen per slot
    prev_drops: Vec<u64>, // last drops seen per slot
    backfilled: bool,
    /// Per-target points for a fixed span, rebuilt only when the key changes
    /// (a 24h span is 86400 samples).
    span_cache: Vec<Option<(SpanKey, Vec<Point>)>>,
}

impl EkgState {
    pub fn new(n_targets: usize) -> Self {
        EkgState {
            traces: (0..n_targets).map(|_| VecDeque::new()).collect(),
            n_targets,
            queued: vec![VecDeque::new(); n_targets],
            max_points: 1,
            prev_sent: vec![0u64; n_targets],
            prev_drops: vec![0u64; n_targets],
            backfilled: false,
            span_cache: vec![None; n_targets],
        }
    }

    /// The `out` points to draw for a target, newest on the right. `span` is in
    /// graph samples; `None` (auto) draws one point per probe.
    fn points(
        &mut self,
        slot: usize,
        state: &TargetState,
        span: Option<usize>,
        out: usize,
    ) -> Vec<Point> {
        let Some(span) = span else {
            let trace = &self.traces[slot];
            let shown = trace.len().min(out);
            let mut points = vec![Point::default(); out - shown];
            points.extend(trace.iter().skip(trace.len() - shown).map(|&rtt| Point {
                rtt,
                drop: rtt.is_none(),
                held: false,
            }));
            return points;
        };
        let key = (state.graph_push_count, state.graph_history.len(), span, out);
        match &self.span_cache[slot] {
            Some((k, points)) if *k == key => points.clone(),
            _ => {
                let points = span_points(
                    &state.graph_history,
                    &state.graph_drop_ticks,
                    state.graph_push_count,
                    span,
                    out,
                );
                self.span_cache[slot] = Some((key, points.clone()));
                points
            }
        }
    }

    /// Populate traces from existing graph_history so the view isn't blank on entry.
    fn backfill(&mut self, states: &[TargetState], max_w: usize) {
        let n = self.n_targets.min(states.len());
        for (slot, state) in states.iter().enumerate().take(n) {
            if state.waiting {
                continue;
            }

            // Pending ticks had no probe result, so they aren't points (or drops).
            for sample in state
                .graph_history
                .iter()
                .rev()
                .filter(|s| !s.is_pending())
                .take(max_w)
            {
                self.traces[slot].push_front(sample.rtt());
            }

            // Sync counters so the first live push doesn't double-count.
            self.prev_sent[slot] = state.total_sent;
            self.prev_drops[slot] = state.drops as u64;
        }
    }

    /// Called after each probe result, and each fast tick.  Queues one new
    /// sample per target when `total_sent` has advanced.
    /// Raw ms values are stored; normalization happens at render time so rescale animates.
    pub fn push(&mut self, states: &[TargetState], max_w: usize) {
        self.max_points = max_w.max(1);
        if !self.backfilled {
            self.backfill(states, max_w);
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

            let raw_ms = if is_drop
                || state.last_rtt <= 0.0
                || state.last_rtt == f64::MAX
                || state.last_rtt == f64::MIN
            {
                None
            } else {
                Some(state.last_rtt)
            };

            self.queued[slot].push_back(raw_ms);
        }
    }

    /// Scroll the queued samples onto the traces, all but the newest `keep` of
    /// each (but always at least one).
    ///
    /// Called once per tick of the data clock, with a `keep` of 1.  A target
    /// whose replies come in close to the tick gets none on some ticks and two
    /// on others; holding the second back for a tick keeps its trace moving
    /// steadily with the rest.
    pub fn release(&mut self, keep: usize) {
        for (trace, queued) in self.traces.iter_mut().zip(&mut self.queued) {
            let n = queued.len().min(queued.len().saturating_sub(keep).max(1));
            trace.extend(queued.drain(..n));
            let excess = trace.len().saturating_sub(self.max_points);
            trace.drain(..excess);
        }
    }
}

// ── rendering ─────────────────────────────────────────────────────────────────

pub fn draw_ekg(frame: &mut Frame, states: &[TargetState], ekg: &mut EkgState, ctx: &ViewCtx) {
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
    let col_keys = super::col_keys_visible(ViewMode::Ekg, show_col_keys, show_headers);
    let area = frame.area();
    let n = states.len() as u16;
    let keys_headers = (show_col_keys, show_headers);
    if super::layout::too_small_for(
        frame,
        ViewMode::Ekg,
        states.len(),
        keys_headers,
        mode_labels,
        ctx,
    ) {
        return;
    }

    let rows_per_target: u16 = if !show_headers { 0 } else { 1 };

    let mut constraints: Vec<Constraint> = Vec::new();
    if col_keys {
        constraints.push(Constraint::Length(1));
        constraints.push(Constraint::Length(1));
    }
    constraints.extend((0..(n * rows_per_target)).map(|_| Constraint::Length(1)));
    constraints.push(Constraint::Min(1)); // ekg field

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let col_keys_offset = if col_keys { 2usize } else { 0 };
    let header_rows = (n * rows_per_target) as usize;
    let ekg_chunk_idx = col_keys_offset + header_rows;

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

    render_window_label(
        frame,
        area,
        states,
        args,
        sort_mode,
        sort_mode_changed,
        !super::dialogs::columns_hidden_by_headers(ViewMode::Ekg, show_headers),
    );

    let ekg_area = chunks[ekg_chunk_idx];
    let trace_w = ekg_area.width as usize;

    if trace_w == 0 || ekg_area.height == 0 {
        return;
    }

    let render_scale = ekg_render_scale(states, shared_scale);

    // ── divide EKG area into N horizontal bands (stacked vertically) ──────────
    if states.is_empty() {
        return;
    }
    draw_ekg_bands(
        frame.buffer_mut(),
        ekg_area,
        states,
        sort_order,
        ekg,
        args,
        render_scale,
    );

    // ── frozen / dialog overlay ───────────────────────────────────────────────
    super::layout::render_view_dialogs(frame, states, ctx, ViewMode::Ekg, 0);
}

/// The scale to draw at this frame, easing from the old scale to
/// `shared_scale` during a rescale. Reuses the same graph_anim_start /
/// scale_anim_old that start_scale_anim sets.
fn ekg_render_scale(states: &[TargetState], shared_scale: f64) -> f64 {
    let lerped_scale: f64 = {
        let anim = states
            .iter()
            .find(|s| !s.waiting && s.graph_anim_start.is_some());
        match anim {
            Some(s) => {
                let t = (s.graph_anim_start.unwrap().elapsed().as_secs_f64() / GRAPH_ANIM_SECS)
                    .min(1.0);
                let eased = t * t * (3.0 - 2.0 * t);
                let old = if s.scale_anim_old > 0.0 {
                    s.scale_anim_old
                } else {
                    shared_scale
                };
                old + (shared_scale - old) * eased
            }
            None => shared_scale,
        }
    };
    if lerped_scale > 0.0 {
        lerped_scale
    } else {
        shared_scale.max(1.0)
    }
}

/// One band per target, in sort order: separator, trace and (with more than
/// one target) the target's name.
fn draw_ekg_bands(
    buf: &mut Buffer,
    ekg_area: Rect,
    states: &[TargetState],
    sort_order: &[usize],
    ekg: &mut EkgState,
    args: &Args,
    render_scale: f64,
) {
    let trace_w = ekg_area.width as usize;
    let n_targets = states.len();
    let span_samples = args.span.map(|_| args.graph_span_cols());

    // Equal-height bands; last band gets any remainder rows.
    let band_h_base = ekg_area.height / n_targets as u16;
    let remainder = ekg_area.height % n_targets as u16;

    // Precompute per-band top offsets.
    let mut band_tops: Vec<u16> = Vec::with_capacity(n_targets);
    let mut cursor = 0u16;
    for i in 0..n_targets {
        band_tops.push(cursor);
        let ex = if (i as u16) < remainder { 1u16 } else { 0 };
        cursor += band_h_base + ex;
    }

    for (band_idx, &slot) in sort_order.iter().enumerate() {
        if band_idx >= n_targets {
            break;
        }

        let extra = if (band_idx as u16) < remainder {
            1u16
        } else {
            0
        };
        let bh = (band_h_base + extra).max(1);
        let band_top = ekg_area.y + band_tops[band_idx];

        if band_top >= ekg_area.y + ekg_area.height {
            break;
        }

        let is_last = band_idx == n_targets - 1;

        // Draw separator line at the bottom of every non-last band.
        if !is_last && bh >= 2 {
            let sep_y = band_top + bh - 1;
            for x in 0..trace_w {
                let cx = ekg_area.x + x as u16;
                let cell = &mut buf[(cx, sep_y)];
                cell.set_symbol("─");
                cell.set_style(Style::default().fg(Color::Rgb(28, 28, 28)));
            }
        }

        // Draw height: leave 1 row for the separator on non-last bands.
        let draw_h = if !is_last && bh >= 2 { bh - 1 } else { bh };
        if draw_h == 0 {
            continue;
        }

        let (tr, tg, tb) = args.theme.target_color(slot);
        let points = ekg.points(
            slot,
            &states[slot],
            span_samples,
            if args.ascii { trace_w } else { trace_w * 2 },
        );

        if args.ascii {
            draw_trace_ascii(
                buf,
                ekg_area,
                (band_top, draw_h),
                &points,
                render_scale,
                (tr, tg, tb),
            );
        } else {
            draw_trace_braille(
                buf,
                ekg_area,
                (band_top, draw_h),
                &points,
                render_scale,
                (tr, tg, tb),
            );
        }

        // Target label: top-left of the band, styled like the name in its stats row -
        // omitted for single-target sessions.
        if n_targets > 1 {
            let label = &states[slot].label;
            let label_style = Style::default()
                .fg(Color::Rgb(tr, tg, tb))
                .add_modifier(Modifier::BOLD);
            for (col, ch) in label.chars().enumerate() {
                let cx = ekg_area.x + col as u16;
                if cx >= ekg_area.x + ekg_area.width {
                    break;
                }
                let cell = &mut buf[(cx, band_top)];
                cell.set_symbol(&ch.to_string());
                cell.set_style(label_style);
            }
        }
    }
}

/// An ASCII trace: one point per column, joined by vertical strokes.
fn draw_trace_ascii(
    buf: &mut Buffer,
    ekg_area: Rect,
    (band_top, draw_h): (u16, u16),
    points: &[Point],
    render_scale: f64,
    (tr, tg, tb): (u8, u8, u8),
) {
    let trace_w = ekg_area.width as usize;
    let newest = points.last().and_then(|p| p.rtt);
    // ── ASCII: 1 point per terminal column ────────────────────────────
    let mut prev_y: Option<u16> = None;

    for (x, point) in points.iter().enumerate() {
        let cx = ekg_area.x + x as u16;
        let brightness = 0.35 + 0.65 * (x as f64 / trace_w.max(1) as f64);

        match point.rtt {
            None => prev_y = None,
            Some(rtt_ms) => {
                let norm = (rtt_ms / render_scale).clamp(0.0, 1.0);
                let raw_y = ((1.0 - norm) * (draw_h as f64 - 1.0)).round() as u16;
                let this_y = band_top + raw_y.min(draw_h - 1);
                let fg = Color::Rgb(
                    (tr as f64 * brightness) as u8,
                    (tg as f64 * brightness) as u8,
                    (tb as f64 * brightness) as u8,
                );
                if let Some(py) = prev_y {
                    let (y_lo, y_hi) = if py <= this_y {
                        (py, this_y)
                    } else {
                        (this_y, py)
                    };
                    for y in y_lo..=y_hi {
                        let cell = &mut buf[(cx, y)];
                        if y == this_y {
                            cell.set_symbol("·");
                        } else {
                            cell.set_symbol("│");
                        }
                        cell.set_style(Style::default().fg(fg));
                    }
                } else {
                    let cell = &mut buf[(cx, this_y)];
                    cell.set_symbol("·");
                    cell.set_style(Style::default().fg(fg));
                }
                prev_y = Some(this_y);
            }
        }
        // Drawn over the trace, so a drop still shows beside replies.
        if point.drop {
            let cell = &mut buf[(cx, band_top + draw_h / 2)];
            cell.set_symbol("×");
            cell.set_style(
                Style::default()
                    .fg(Color::Rgb(200, 50, 50))
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    // Bright cursor dot at newest sample.
    if let Some(rtt_ms) = newest {
        let norm = (rtt_ms / render_scale).clamp(0.0, 1.0);
        let raw_y = ((1.0 - norm) * (draw_h as f64 - 1.0)).round() as u16;
        let this_y = band_top + raw_y.min(draw_h - 1);
        let cx = ekg_area.x + trace_w.min(ekg_area.width as usize) as u16 - 1;
        if cx < ekg_area.x + ekg_area.width {
            let cell = &mut buf[(cx, this_y)];
            cell.set_symbol("●");
            cell.set_style(
                Style::default()
                    .fg(Color::Rgb(
                        (tr as u16 + 100).min(255) as u8,
                        (tg as u16 + 100).min(255) as u8,
                        (tb as u16 + 100).min(255) as u8,
                    ))
                    .add_modifier(Modifier::BOLD),
            );
        }
    }
}

/// A braille trace: two points per column, four dot rows per cell.
fn draw_trace_braille(
    buf: &mut Buffer,
    ekg_area: Rect,
    (band_top, draw_h): (u16, u16),
    points: &[Point],
    render_scale: f64,
    (tr, tg, tb): (u8, u8, u8),
) {
    let trace_w = ekg_area.width as usize;
    let newest = points.last().and_then(|p| p.rtt);
    // ── Braille: 2 points per terminal column, 4 sub-rows per row ───
    //
    // Virtual columns: n_vcols = trace_w * 2 (one per braille half-column)
    // Virtual rows:    n_vrows = draw_h * 4  (one per braille dot row)
    //
    // Each terminal cell (cell_x, cell_y) covers virtual columns
    // [cell_x*2, cell_x*2+1] and virtual rows [cell_y*4 .. cell_y*4+3].
    // We accumulate braille bits per cell, then render in one pass.

    let n_vcols = trace_w * 2;
    let n_vrows = draw_h as usize * 4;

    let mut bits: Vec<Vec<u8>> = vec![vec![0u8; draw_h as usize]; trace_w];
    let mut colors: Vec<Vec<Color>> = vec![vec![Color::Black; draw_h as usize]; trace_w];
    let mut drops: Vec<(u16, u16)> = Vec::new();

    let mut prev_vy: Option<i32> = None;

    for (v, point) in points.iter().enumerate() {
        let cell_x = v / 2;
        let braille_col = v % 2; // 0 = left half-column, 1 = right

        let brightness = 0.35 + 0.65 * (v as f64 / n_vcols.max(1) as f64);
        let fg = Color::Rgb(
            (tr as f64 * brightness) as u8,
            (tg as f64 * brightness) as u8,
            (tb as f64 * brightness) as u8,
        );

        if point.drop {
            drops.push((cell_x as u16, band_top + draw_h / 2));
        }
        match point.rtt {
            None => prev_vy = None,
            Some(rtt_ms) => {
                let norm = (rtt_ms / render_scale).clamp(0.0, 1.0);
                let this_vy = ((1.0 - norm) * (n_vrows as f64 - 1.0)).round() as i32;
                let this_vy = this_vy.clamp(0, n_vrows as i32 - 1);
                let (vy_lo, vy_hi) = match prev_vy {
                    Some(p) => (p.min(this_vy), p.max(this_vy)),
                    None => (this_vy, this_vy),
                };
                let col_bits = if braille_col == 0 { &BL } else { &BR };
                for vy in vy_lo..=vy_hi {
                    let cy = vy as usize / 4;
                    let sub_row = vy as usize % 4;
                    if cy < draw_h as usize {
                        bits[cell_x][cy] |= col_bits[sub_row];
                        colors[cell_x][cy] = fg;
                    }
                }
                prev_vy = Some(this_vy);
            }
        }
    }

    // Render accumulated braille cells.
    for cell_x in 0..trace_w {
        for cell_y in 0..draw_h as usize {
            if bits[cell_x][cell_y] == 0 {
                continue;
            }
            let cx = ekg_area.x + cell_x as u16;
            let cy = band_top + cell_y as u16;
            if cx >= ekg_area.x + ekg_area.width {
                continue;
            }
            let ch = char::from_u32(0x2800 | bits[cell_x][cell_y] as u32).unwrap_or(' ');
            let cell = &mut buf[(cx, cy)];
            cell.set_symbol(&ch.to_string());
            cell.set_style(Style::default().fg(colors[cell_x][cell_y]));
        }
    }

    // Drop markers (overwrite braille at that cell).
    for (cx_off, cy) in drops {
        let cx = ekg_area.x + cx_off;
        if cx < ekg_area.x + ekg_area.width && cy < band_top + draw_h {
            let cell = &mut buf[(cx, cy)];
            cell.set_symbol("×");
            cell.set_style(
                Style::default()
                    .fg(Color::Rgb(200, 50, 50))
                    .add_modifier(Modifier::BOLD),
            );
        }
    }

    // Bright cursor dot at newest sample's terminal position.
    if let Some(rtt_ms) = newest {
        let norm = (rtt_ms / render_scale).clamp(0.0, 1.0);
        let this_vy = ((1.0 - norm) * (n_vrows as f64 - 1.0)).round() as i32;
        let cell_y = (this_vy.clamp(0, n_vrows as i32 - 1) as usize / 4) as u16;
        let cx = ekg_area.x + trace_w as u16 - 1;
        let cy = band_top + cell_y;
        if cx < ekg_area.x + ekg_area.width && cy < band_top + draw_h {
            let cell = &mut buf[(cx, cy)];
            cell.set_symbol("●");
            cell.set_style(
                Style::default()
                    .fg(Color::Rgb(
                        (tr as u16 + 100).min(255) as u8,
                        (tg as u16 + 100).min(255) as u8,
                        (tb as u16 + 100).min(255) as u8,
                    ))
                    .add_modifier(Modifier::BOLD),
            );
        }
    }
}

#[cfg(test)]
mod span_tests {
    use super::*;

    const DROP: Point = Point {
        rtt: None,
        drop: true,
        held: false,
    };
    const BLANK: Point = Point {
        rtt: None,
        drop: false,
        held: false,
    };
    fn hit(v: f64) -> Point {
        Point {
            rtt: Some(v),
            ..BLANK
        }
    }
    fn held(v: f64) -> Point {
        Point {
            rtt: Some(v),
            held: true,
            ..BLANK
        }
    }
    fn build(hist: &[Sample], span: usize, out: usize) -> Vec<Point> {
        span_points(hist, &VecDeque::new(), hist.len(), span, out)
    }

    #[test]
    fn a_span_that_is_not_full_keeps_its_scale() {
        let p = build(&vec![Sample::Hit(5.0); 30], 120, 40);
        assert!(p[..30].iter().all(|p| *p == BLANK), "{p:?}");
        assert!(p[30..].iter().all(|p| *p == hit(5.0)), "{p:?}");
        assert!(build(&[], 120, 40).iter().all(|p| *p == BLANK));
        // Only the newest `span` samples are shown.
        let mut hist = vec![Sample::Hit(99.0); 100];
        hist.extend(vec![Sample::Hit(5.0); 60]);
        assert_eq!(build(&hist, 40, 20), vec![hit(5.0); 20]);
    }

    #[test]
    fn samples_sharing_a_point_keep_the_spike_and_the_drop() {
        for spike in 0..100 {
            for drop in (0..100).filter(|&d| d != spike) {
                let mut hist = vec![Sample::Hit(5.0); 100];
                hist[spike] = Sample::Hit(80.0);
                hist[drop] = Sample::Drop;
                let p = build(&hist, 100, 10);
                assert!(
                    p.iter().any(|p| p.rtt == Some(80.0)),
                    "spike {spike} lost beside drop {drop}: {p:?}"
                );
                assert_eq!(p.iter().filter(|p| p.drop).count(), 1, "{p:?}");
                // The other replies keep the trace unbroken.
                assert!(p.iter().all(|p| p.rtt.is_some()), "{p:?}");
            }
        }
    }

    #[test]
    fn a_drop_in_the_same_tick_as_a_reply_is_still_marked() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.waiting = false;
        for tick in 0..20 {
            s.graph_interval_max = 5.0;
            s.graph_interval_drop = tick == 12;
            s.flush_to_graph(15);
        }
        // 15 kept (ticks 5-19), so tick 12 is the 8th.
        assert!(s.graph_history.iter().all(|s| !s.is_drop()));
        let p = EkgState::new(1).points(0, &s, Some(15), 15);
        assert_eq!(
            p[7],
            Point {
                rtt: Some(5.0),
                drop: true,
                held: false
            }
        );
        assert_eq!(p.iter().filter(|p| p.drop).count(), 1);
        // The record goes when its sample does.
        for _ in 0..8 {
            s.graph_interval_max = 5.0;
            s.flush_to_graph(15);
        }
        assert!(s.graph_drop_ticks.is_empty());
    }

    #[test]
    fn a_short_span_stretches_but_marks_each_drop_once() {
        let hist = [Sample::Hit(1.0), Sample::Drop, Sample::Hit(3.0)];
        assert_eq!(
            build(&hist, 3, 9),
            [
                hit(1.0),
                hit(1.0),
                hit(1.0),
                DROP,
                BLANK,
                BLANK,
                hit(3.0),
                hit(3.0),
                hit(3.0)
            ]
        );
    }

    #[test]
    fn ticks_without_a_result_hold_the_last_reply_but_not_past_a_drop() {
        use Sample::{Drop, Hit, Pending};
        let hist = [Pending, Hit(2.0), Pending, Drop, Pending, Hit(4.0), Pending];
        assert_eq!(
            build(&hist, 7, 7),
            [BLANK, hit(2.0), held(2.0), DROP, BLANK, hit(4.0), held(4.0)]
        );
        // A held value never hides a real, lower one in the same point, and
        // the value held may be from before the span.
        assert_eq!(
            build(&[Hit(9.0), Hit(9.0), Pending, Hit(1.0)], 2, 1)[0],
            hit(1.0)
        );
        let mut hist = vec![Hit(6.0)];
        hist.extend(vec![Pending; 10]);
        assert_eq!(build(&hist, 4, 4), [held(6.0); 4]);
    }

    #[test]
    fn old_points_do_not_change_as_the_trace_scrolls() {
        let all: Vec<Sample> = (0..400)
            .map(|i| Sample::Hit((i * 37 % 101) as f64 + 1.0))
            .collect();
        for (span, out) in [(100, 30), (100, 160), (70, 70)] {
            for n in 200..300 {
                let at = |n: usize| span_points(&all[n - 150..n], &VecDeque::new(), n, span, out);
                let (a, b) = (at(n), at(n + 1));
                // The same trace moved left; the two edge points may still fill up.
                let shift = (0..=out).find(|&k| a[1 + k..out - 1] == b[1..out - 1 - k]);
                assert!(
                    shift.is_some_and(|k| k <= out / span + 1),
                    "span {span} out {out} n {n}"
                );
            }
        }
    }

    #[test]
    fn auto_stays_one_point_per_probe() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.waiting = false;
        s.graph_history = vec![
            Sample::Hit(1.0),
            Sample::Pending,
            Sample::Pending,
            Sample::Drop,
            Sample::Hit(2.0),
        ];
        let mut ekg = EkgState::new(1);
        ekg.push(std::slice::from_ref(&s), 100);
        // Pending ticks aren't probes, so they aren't drawn as drops.
        assert_eq!(
            ekg.points(0, &s, None, 5),
            [BLANK, BLANK, hit(1.0), DROP, hit(2.0)]
        );
        assert_eq!(ekg.points(0, &s, None, 2), [DROP, hit(2.0)]);
        // A fixed span is rebuilt when a new sample arrives.
        s.graph_push_count = 5;
        assert_eq!(ekg.points(0, &s, Some(5), 5)[4], hit(2.0));
        s.graph_interval_max = 7.0;
        s.flush_to_graph(100);
        assert_eq!(ekg.points(0, &s, Some(5), 5)[4], hit(7.0));
    }
}
