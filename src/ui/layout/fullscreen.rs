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

//! The fullscreen graph views and their axes.

use super::*;
use crate::cli::{Args, ViewMode};
use crate::state::TargetState;
use crate::ui::{
    trim_range_bar,
    widgets::{
        build_current_rtt_spans, build_gauge_spans, build_range_bar_spans,
        build_target_sparkline_spans, render_area_graph, render_area_graph_multi,
    },
    Theme,
};
use crate::ui::{SortIndicator, ViewCtx};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

/// Helper to render common fullscreen overlays (dialogs, window span, theme labels, freeze notice).
fn render_fullscreen_overlays(
    f: &mut Frame,
    area: Rect,
    states: &[TargetState],
    ctx: &ViewCtx,
    sort_indicator: SortIndicator,
    space_hidden: u32,
) {
    let &ViewCtx {
        args,
        sort_mode,
        show_headers,
        ..
    } = ctx;
    // Window span - bottom-right corner overlay (suppressed in fullscreen when showing lifetime stats)
    if args.is_window() {
        let stat_cols_shown =
            !crate::ui::dialogs::columns_hidden_by_headers(ViewMode::Graph, show_headers);
        render_window_label(
            f,
            area,
            states,
            args,
            sort_mode,
            sort_indicator,
            stat_cols_shown,
        );
    }
    render_theme_label(f, area, &args.theme, args.theme_changed);

    let dc = DialogCtx::for_view(ctx, states, ViewMode::Graph, space_hidden);
    render_dialogs(f, area, &dc);
}

pub fn draw_fullscreen_ui(f: &mut Frame, s: &TargetState, mode_label: &str, ctx: &ViewCtx) {
    let &ViewCtx {
        args,
        col_widths,
        shared_scale,
        log_fmt,
        tick,
        show_headers,
        show_col_keys,
        ..
    } = ctx;
    // Column keys label the per-target rows, so they hide along with them.
    let col_keys = crate::ui::col_keys_visible(ViewMode::Graph, show_col_keys, show_headers);
    let area = f.area();
    let ml = [mode_label.to_string()];
    if too_small_for(
        f,
        ViewMode::Graph,
        1,
        (show_col_keys, show_headers),
        &ml,
        ctx,
    ) {
        return;
    }

    let hdr_h = if show_headers { 1u16 } else { 0 };
    let keys_h = if col_keys { 2u16 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(keys_h.min(1)), // col-key names (0 or 1)
            Constraint::Length(if col_keys { 1 } else { 0 }), // col-key rule (0 or 1)
            Constraint::Length(hdr_h),         // combined header+stats
            Constraint::Min(4),                // graph
            Constraint::Length(1),             // x-axis time labels
            Constraint::Length(1),             // range bar
        ])
        .split(area);
    // chunks: [0]=key_names [1]=key_rule [2]=hdr [3]=graph [4]=x_axis [5]=range_bar

    let ml = [mode_label.to_string()];
    let fit = ListFit::new(
        std::slice::from_ref(s),
        args,
        &ml,
        col_widths,
        area.width as usize,
        show_col_keys,
        crate::ui::PLAIN_LEAD_W,
    );
    if col_keys {
        let keys_areas = (chunks[0], chunks[1]);
        render_list_keys(
            f,
            keys_areas,
            std::slice::from_ref(s),
            args,
            col_widths,
            &fit,
            shared_scale,
        );
    }
    if show_headers {
        let content_area = chunks[2];
        let line = fit_row_line(s, mode_label, args.theme.hostname, ctx, &fit, log_fmt);
        let combined_line = truncate_line(line, content_area.width as usize);
        f.render_widget(Paragraph::new(combined_line), content_area);
    }

    // Graph + x-axis - always render; dialogs are overlaid on top
    // chunks: [0]=key_names [1]=key_rule [2]=hdr [3]=graph [4]=x_axis [5]=range_bar
    let graph_area = chunks[3];
    {
        render_area_graph(f, graph_area, s, args, shared_scale);

        if s.waiting {
            draw_waiting_overlay(f, graph_area, tick);
        }

        // X-axis time labels
        let xaxis_line = build_xaxis_line(s, args, graph_area.width as usize);
        f.render_widget(Paragraph::new(xaxis_line), chunks[4]);
    }

    // Range bar
    let range_line = build_range_line(s, args.ascii, shared_scale, &args.theme);
    f.render_widget(Paragraph::new(range_line), chunks[5]);

    render_fullscreen_overlays(
        f,
        area,
        std::slice::from_ref(s),
        ctx,
        SortIndicator::default(),
        fit.space_hidden,
    );
}

/// "awaiting response..." centred on the graph, breathing with the tick
/// (~8 s cycle at 1 Hz probe rate).
fn draw_waiting_overlay(f: &mut Frame, graph_area: Rect, tick: u64) {
    let br_tick: u8 = match tick % 8 {
        0 | 7 => 200,
        1 | 6 => 150,
        2 | 5 => 100,
        _ => 70,
    };
    let text = "awaiting response...";
    let tw = text.len() as u16;
    let ox = graph_area.x + (graph_area.width.saturating_sub(tw)) / 2;
    let oy = graph_area.y + graph_area.height / 2;
    let wait_rect = Rect::new(ox, oy, tw.min(graph_area.width), 1);
    let wait_line = Line::from(Span::styled(
        text,
        Style::default()
            .fg(Color::Rgb(br_tick, br_tick, br_tick))
            .add_modifier(Modifier::ITALIC),
    ));
    f.render_widget(Paragraph::new(wait_line), wait_rect);
}

pub fn draw_fullscreen_multi_ui(
    f: &mut Frame,
    states: &[TargetState],
    ctx: &ViewCtx,
    fs_logo: Option<&crate::ui::logo::LogoAnim>,
) {
    let &ViewCtx {
        args,
        mode_labels,
        col_widths,
        shared_scale,
        show_headers,
        show_col_keys,
        ..
    } = ctx;
    // Column keys label the per-target rows, so they hide along with them.
    let col_keys = crate::ui::col_keys_visible(ViewMode::Graph, show_col_keys, show_headers);
    let area = f.area();
    let n = states.len() as u16;

    let rows_per_target: u16 = if show_headers { 1 } else { 0 };

    if too_small_for(
        f,
        ViewMode::Graph,
        states.len(),
        (show_col_keys, show_headers),
        mode_labels,
        ctx,
    ) {
        return;
    }

    // Build layout constraints: col-key header (optional), rows_per_target per target, graph fill, x-axis
    let mut constraints: Vec<Constraint> = Vec::new();
    if col_keys {
        constraints.push(Constraint::Length(1)); // col-key names
        constraints.push(Constraint::Length(1)); // col-key rule
    }
    for _ in 0..(n * rows_per_target) {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(4)); // graph
    constraints.push(Constraint::Length(1)); // x-axis
    let no_data_row = crate::ui::no_data::no_data_row_shown(states, show_headers);
    if no_data_row {
        constraints.push(Constraint::Length(1));
    } // no-data strip

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    // Shared column computations used by both col-keys header and per-target rows.
    let fit = ListFit::new(
        states,
        args,
        mode_labels,
        col_widths,
        area.width as usize,
        show_col_keys,
        crate::ui::TAGGED_LEAD_W,
    );
    let col_keys_offset = if col_keys { 2usize } else { 0 };
    if col_keys {
        let keys_areas = (chunks[0], chunks[1]);
        render_list_keys(f, keys_areas, states, args, col_widths, &fit, shared_scale);
    }

    // Per-target header + stats rows
    if show_headers {
        render_multi_header_rows(f, &chunks[col_keys_offset..], states, ctx, &fit);
    }

    // Ambient logo - top-right of header area when there are enough rows to fit it
    if let Some(logo) = fs_logo {
        render_ambient_logo(f, area, n * rows_per_target, logo, args);
    }

    let graph_chunk_idx = col_keys_offset + (n * rows_per_target) as usize;
    let xaxis_chunk_idx = graph_chunk_idx + 1;

    let no_data_area = no_data_row.then(|| chunks[xaxis_chunk_idx + 1]);
    render_multi_graph(
        f,
        (
            chunks[graph_chunk_idx],
            chunks[xaxis_chunk_idx],
            no_data_area,
        ),
        states,
        ctx,
    );

    render_fullscreen_overlays(f, area, states, ctx, ctx.sort_indicator(), fit.space_hidden);
}

/// One header-and-stats row per target, in sort order, into `row_areas`.
pub(in crate::ui) fn render_multi_header_rows(
    f: &mut Frame,
    row_areas: &[Rect],
    states: &[TargetState],
    ctx: &ViewCtx,
    fit: &ListFit,
) {
    let &ViewCtx {
        args,
        mode_labels,
        log_fmt,
        sort_order,
        ..
    } = ctx;
    let n = states.len();
    for (display_pos, &slot) in sort_order.iter().enumerate() {
        if slot >= states.len() {
            continue;
        }
        let state = &states[slot];
        let (cr, cg, cb) = args.theme.target_color(slot);
        let color = Color::Rgb(cr, cg, cb);

        let log_fmt = if display_pos == 0 { log_fmt } else { "" };
        let line = fit_row_line(state, &mode_labels[slot], color, ctx, fit, log_fmt);
        let row_chunk = row_areas[display_pos];
        let content_area = row_chunk;
        let chunk_w = content_area.width as usize;
        let spans = if n > 1 {
            crate::ui::lead_row_spans(line.spans, slot, ctx, true)
        } else {
            line.spans
        };
        f.render_widget(
            Paragraph::new(truncate_line(Line::from(spans), chunk_w))
                .style(crate::ui::target_row_style(slot, ctx)),
            content_area,
        );
    }
}

/// The fullscreen multi-target graph, its x-axis and (when shown) the strip
/// naming targets with no data.
fn render_multi_graph(
    f: &mut Frame,
    (graph_area, xaxis_area, no_data_area): (Rect, Rect, Option<Rect>),
    states: &[TargetState],
    ctx: &ViewCtx,
) {
    let &ViewCtx {
        args,
        shared_scale,
        tick,
        sort_order,
        sort_mode,
        show_headers,
        ..
    } = ctx;
    let area = f.area();
    render_area_graph_multi(
        f,
        graph_area,
        states,
        args,
        shared_scale,
        sort_order,
        show_headers,
    );
    if let Some(no_data_area) = no_data_area {
        let stat_cols_shown =
            !crate::ui::dialogs::columns_hidden_by_headers(ViewMode::Graph, show_headers);
        let avoid = args
            .is_window()
            .then(|| window_label_rect(area, states, args, sort_mode, stat_cols_shown));
        crate::ui::no_data::render_no_data_row(
            f.buffer_mut(),
            no_data_area,
            states,
            sort_order,
            args,
            tick,
            avoid,
        );
    }

    // X-axis
    let ref_state = states.iter().find(|s| !s.waiting).unwrap_or(&states[0]);
    let xaxis_line = build_xaxis_line(ref_state, args, graph_area.width as usize);
    f.render_widget(Paragraph::new(xaxis_line), xaxis_area);
}

/// The logo, top-right over the header rows, when there's room beside them.
fn render_ambient_logo(
    f: &mut Frame,
    area: Rect,
    header_rows: u16,
    logo: &crate::ui::logo::LogoAnim,
    args: &Args,
) {
    use crate::ui::logo::LogoAnim;
    if !args.ascii && header_rows >= LogoAnim::HEIGHT && area.width >= LogoAnim::WIDTH + 30 {
        let logo_x = area.x + area.width - LogoAnim::WIDTH;
        let logo_area = Rect::new(logo_x, area.y, LogoAnim::WIDTH, LogoAnim::HEIGHT);
        logo.render(f, logo_area, &args.theme);
    }
}

/// Standalone range bar line (bar + scale) for the fullscreen footer.
pub fn build_range_line<'a>(
    s: &TargetState,
    ascii: bool,
    shared_scale: f64,
    theme: &Theme,
) -> Line<'a> {
    let mut spans = Vec::new();
    spans.push(Span::raw("  "));
    for span in build_range_bar_spans(s, ascii, shared_scale, theme, 28, false)
        .into_iter()
        .skip(2)
    {
        spans.push(span);
    }
    Line::from(spans)
}

/// X-axis time labels for the fullscreen graph.
/// Data grows left-to-right; once full it scrolls. "now" tracks the rightmost
/// real sample, time markers fan out leftward from there.
pub fn build_xaxis_line<'a>(s: &TargetState, args: &Args, total_width: usize) -> Line<'a> {
    let y_label_w: usize = 9; // must match render_area_graph
    let graph_w = total_width.saturating_sub(y_label_w);
    if graph_w == 0 {
        return Line::from("");
    }

    let dim = Style::default().fg(args.theme.c(args.theme.xaxis_dim));
    let white = Style::default().fg(args.theme.xaxis_now);

    // ms each output column represents - fixed at span/width regardless of
    // how much history exists (horizontal scale never changes).
    let ms_per_col = args.span_ms() as f64 / graph_w as f64;

    // Use the cache's data_end for a stable "now" column that tracks the same
    // fill level as the rendered graph (no recomputation drift).
    let data_cols = s.graph_col_cache.borrow().data_end.min(graph_w);
    let now_col = data_cols.saturating_sub(1);

    // Total time the visible data represents
    let total_secs = data_cols as f64 * ms_per_col / 1000.0;

    // Occupancy bitmap (true = column is taken by a label)
    let mut occupied = vec![false; graph_w];
    // Labels to render: (start_col, text, is_now)
    let mut labels: Vec<(usize, String, bool)> = Vec::new();

    // Place "now" at now_col
    let now_label = "now";
    let now_start = now_col.saturating_sub(now_label.len().saturating_sub(1));
    if now_start + now_label.len() <= graph_w {
        occupied[now_start..now_start + now_label.len()].fill(true);
        labels.push((now_start, now_label.to_string(), true));
    }

    // Time markers fanning leftward from now_col
    let marker_interval_secs: f64 = if total_secs <= 120.0 {
        30.0
    } else if total_secs <= 600.0 {
        60.0
    } else if total_secs <= 1800.0 {
        300.0
    } else if total_secs <= 5400.0 {
        600.0
    } else if total_secs <= 14_400.0 {
        1800.0
    } else if total_secs <= 28_800.0 {
        3600.0
    } else {
        10_800.0
    };

    let mut t = marker_interval_secs;
    while t < total_secs - marker_interval_secs * 0.3 {
        let col_offset = (t * 1000.0 / ms_per_col) as usize;
        if col_offset > now_col {
            break;
        }
        let col = now_col - col_offset;

        let label = if t < 60.0 {
            format!("{}s", t as u64)
        } else if t < 3600.0 {
            let m = (t / 60.0) as u64;
            let sec = (t as u64) % 60;
            if sec == 0 {
                format!("{}m", m)
            } else {
                format!("{}m{}s", m, sec)
            }
        } else {
            let h = (t / 3600.0) as u64;
            let rem_min = (t as u64 % 3600) / 60;
            if rem_min == 0 {
                format!("{}h", h)
            } else {
                format!("{}h{}m", h, rem_min)
            }
        };

        let half = label.len() / 2;
        let start = col.saturating_sub(half);
        let end = (start + label.len()).min(graph_w);
        if end <= graph_w && !occupied[start..end].iter().any(|&c| c) {
            occupied[start..end].fill(true);
            labels.push((start, label, false));
        }

        t += marker_interval_secs;
    }

    // Sort labels by column for left-to-right rendering
    labels.sort_unstable_by_key(|&(col, _, _)| col);

    // Render
    let mut spans: Vec<Span<'static>> = Vec::new();
    spans.push(Span::raw(" ".repeat(y_label_w)));

    let mut col = 0;
    let mut label_idx = 0;
    while col < graph_w {
        if label_idx < labels.len() && labels[label_idx].0 == col {
            let (_, ref text, is_now) = labels[label_idx];
            let style = if is_now { white } else { dim };
            let len = text.len();
            spans.push(Span::styled(text.clone(), style));
            col += len;
            label_idx += 1;
        } else {
            // Find next label start (or end of buffer)
            let next_label_col = labels.get(label_idx).map(|l| l.0).unwrap_or(graph_w);
            let run = next_label_col - col;
            if run > 0 {
                spans.push(Span::raw(" ".repeat(run)));
                col += run;
            }
        }
    }

    Line::from(spans)
}

/// What follows the status badge on a list-style row: the current RTT, then
/// the recent-trend circles, the gauge and the range bar when they have room.
pub(in crate::ui) fn row_post_badge(
    state: &TargetState,
    args: &Args,
    cw: &crate::ui::ColWidths,
    (circles_w, gauge_w, bar_w): (usize, usize, usize),
    shared_scale: f64,
    show_col_keys: bool,
) -> Vec<Span<'static>> {
    let mut post_badge: Vec<Span<'static>> =
        build_current_rtt_spans(state, cw, args.ascii, &args.theme, args.graph_interval);
    if circles_w > 0 {
        post_badge.push(Span::raw(" "));
        post_badge.extend(build_target_sparkline_spans(
            state,
            args,
            circles_w,
            shared_scale,
        ));
    }
    if gauge_w > 0 {
        post_badge.push(Span::raw(" "));
        post_badge.extend(gauge_spans(state, args, shared_scale, gauge_w));
    }
    if bar_w > 0 {
        post_badge.push(Span::raw(" "));
        post_badge.extend(trim_range_bar(build_range_bar_spans(
            state,
            args.ascii,
            shared_scale,
            &args.theme,
            bar_w,
            show_col_keys,
        )));
    }
    post_badge
}

/// The `gauge` column, its tick at the same max as the `range` column's.
pub(in crate::ui) fn gauge_spans(
    state: &TargetState,
    args: &Args,
    shared_scale: f64,
    width: usize,
) -> Vec<Span<'static>> {
    let max = if args.is_window() {
        state.win_max()
    } else {
        state.life_max()
    };
    build_gauge_spans(state, args.ascii, shared_scale, &args.theme, width, max)
}

#[cfg(test)]
mod xaxis_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn long_spans_get_spaced_labels() {
        for hours in [1u64, 2, 4, 6, 8, 12, 24] {
            let mut args = Args::parse_from(["vlat", "127.0.0.1"]);
            args.span = Some(hours * 3600);
            let s = TargetState::new("127.0.0.1".to_string());
            s.graph_col_cache.borrow_mut().data_end = 71;
            let text: String = build_xaxis_line(&s, &args, 80)
                .spans
                .iter()
                .map(|sp| sp.content.to_string())
                .collect();
            let labels: Vec<&str> = text.split_whitespace().collect();
            assert!(labels.len() >= 4, "{hours}h: {text:?}");
            // Labels that touch would merge into one longer word.
            assert!(labels.iter().all(|l| l.len() <= 5), "{hours}h: {text:?}");
        }
    }
}

#[cfg(test)]
mod target_key_tests {
    use super::*;
    use crate::cli::Args;
    use crate::time::Instant;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    const HOSTS: [&str; 3] = ["1.1.1.1", "8.8.8.8", "9.9.9.9"];

    /// The multi-target graph view's text lines, with the given display order.
    fn render_graph(
        show_headers: bool,
        show_col_keys: bool,
        sort_order: &[usize],
        sort_arrows: &[Option<crate::ui::SortArrow>],
    ) -> Vec<String> {
        let buf = render_graph_buffer(show_headers, show_col_keys, sort_order, sort_arrows);
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn render_graph_buffer(
        show_headers: bool,
        show_col_keys: bool,
        sort_order: &[usize],
        sort_arrows: &[Option<crate::ui::SortArrow>],
    ) -> ratatui::buffer::Buffer {
        let mut argv = vec!["vlat"];
        argv.extend_from_slice(&HOSTS);
        let mut args = Args::parse_from(argv);
        args.theme = args.theme_name.to_theme();
        let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
        args.extra_stats = stats;
        args.column_vis = vis;
        let states: Vec<TargetState> = HOSTS
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let mut s = TargetState::new(h.to_string());
                s.current_ip = h.parse().ok();
                for seq in 0..60usize {
                    s.record_sent(seq);
                    s.record_result(seq, Ok(10.0 + i as f64 * 5.0), 3600, false);
                }
                s
            })
            .collect();
        let col_widths = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let mode_labels = vec!["icmp".to_string(); HOSTS.len()];
        let dialog = crate::ui::DialogMode::None;
        let ctx = crate::ui::ViewCtx {
            args: &args,
            mode_labels: &mode_labels,
            col_widths: &col_widths,
            shared_scale: 50.0,
            log_fmt: "",
            tick: 0,
            dialog: &dialog,
            sort_order,
            sort_arrows,
            sort_mode: &args.sort,
            sort_mode_changed: None,
            sort_gliding: false,
            frozen: false,
            show_headers,
            show_col_keys,
            history_hint: false,
        };
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        terminal
            .draw(|f| draw_fullscreen_multi_ui(f, &states, &ctx, None))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn target_rows_lead_with_slot_letters_and_no_key_row() {
        let lines = render_graph(true, false, &[2, 0, 1], &[None, None, None]);
        // Tags follow the slot, not the display position.
        assert!(lines[0].starts_with(" C 9.9.9.9"), "{:?}", lines[0]);
        assert!(lines[1].starts_with(" A 1.1.1.1"), "{:?}", lines[1]);
        assert!(lines[2].starts_with(" B 8.8.8.8"), "{:?}", lines[2]);
        let last = lines.last().unwrap();
        assert!(
            !last.contains("9.9.9.9") && !last.contains("1.1.1.1"),
            "no key row while target rows are shown: {lines:#?}"
        );
    }

    #[test]
    fn a_row_that_just_moved_has_an_arrow_before_its_tag() {
        let now = Instant::now();
        let soon = now + std::time::Duration::from_secs(60);
        let arrow = |until, up| {
            Some(crate::ui::SortArrow {
                since: now,
                until,
                up,
            })
        };
        let arrows = [arrow(now, true), arrow(soon, true), arrow(soon, false)];
        let lines = render_graph(true, false, &[1, 0, 2], &arrows);
        // Either frame, in case drawing is slow.
        let starts = |line: &str, a: &str, b: &str| line.starts_with(a) || line.starts_with(b);
        assert!(
            starts(&lines[0], "↑B 8.8.8.8", "⇡B 8.8.8.8"),
            "{:?}",
            lines[0]
        );
        assert!(lines[1].starts_with(" A 1.1.1.1"), "{:?}", lines[1]);
        assert!(
            starts(&lines[2], "↓C 9.9.9.9", "⇣C 9.9.9.9"),
            "{:?}",
            lines[2]
        );
    }

    #[test]
    fn a_row_with_an_arrow_is_highlighted_across() {
        let now = Instant::now();
        let soon = now + std::time::Duration::from_secs(60);
        let lit = Some(crate::ui::SortArrow {
            since: now,
            until: soon,
            up: true,
        });
        let buf = render_graph_buffer(true, false, &[1, 0, 2], &[None, lit, None]);
        let lit = |y: u16| {
            let cells = (0..buf.area.width).map(|x| buf[(x, y)].bg);
            cells.filter(|&bg| bg != Color::Reset).count()
        };
        assert_eq!(lit(0), buf.area.width as usize);
        assert_eq!((lit(1), lit(2)), (0, 0));
    }

    #[test]
    fn hidden_target_rows_take_the_key_row_and_column_keys_with_them() {
        let lines = render_graph(false, true, &[2, 0, 1], &[None, None, None]);
        let text = lines.join("\n");
        assert!(
            !text.contains("9.9.9.9") && !text.contains("1.1.1.1"),
            "no key row while target rows are hidden: {lines:#?}"
        );
        assert!(
            !text.contains("addr") && !text.contains("rtt"),
            "no column keys while target rows are hidden: {lines:#?}"
        );
    }

    #[test]
    fn column_keys_show_with_target_rows() {
        let lines = render_graph(true, true, &[0, 1, 2], &[None, None, None]);
        assert!(lines[0].contains("addr"), "{lines:#?}");
        assert!(lines[2].starts_with(" A 1.1.1.1"), "{lines:#?}");
    }
}
