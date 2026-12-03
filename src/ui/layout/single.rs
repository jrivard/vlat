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

//! The single-target view: per-return history, status line and stat pages.

use super::*;
use crate::cli::{Args, BaseStat, ExtraStat, ViewMode};
use crate::constants::BAR_ANIM_SECS;
use crate::state::TargetState;
use crate::time::{Instant, SystemTime, UNIX_EPOCH};
use crate::types::Sample;
use crate::ui::ViewCtx;
use crate::ui::{
    show_dups_any,
    widgets::{
        build_header_line, build_stats_line, build_status_badge_spans,
        build_target_sparkline_spans, SINGLE_RECENT_MAX_W, TARGET_SPARK_MIN,
    },
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

fn dim_color(color: Color, factor: f64) -> Color {
    let (r, g, b) = crate::ui::theme::color_to_rgb(color);
    Color::Rgb(
        (r as f64 * factor).min(255.0) as u8,
        (g as f64 * factor).min(255.0) as u8,
        (b as f64 * factor).min(255.0) as u8,
    )
}

/// The single view's recent-history rows, one per sample, into the first
/// `n_hist` of `chunks`.
fn render_single_target_history(
    f: &mut Frame,
    chunks: &[Rect],
    n_hist: usize,
    max_bar_w: usize,
    state: &TargetState,
    args: &Args,
    shared_scale: f64,
) {
    // Starting at `since` (the first successful reply's index) keeps a long
    // pre-success drop backlog out of the block: with `n_hist` now reserved at
    // its final size (see draw_single_ui), taking the last `n_hist`
    // non-pending samples unrestricted would reach back past the first success
    // into that backlog to pad itself out.
    let since = state.first_success_idx.unwrap_or(0);
    let mut recent: Vec<(Sample, u8)> = state
        .history
        .iter()
        .enumerate()
        .rev()
        .filter(|(i, s)| *i >= since && !s.is_pending())
        .take(n_hist)
        .map(|(i, s)| (s.clone(), state.circle_history.get(i).copied().unwrap_or(1)))
        .collect();
    recent.reverse(); // oldest at index 0

    for row in 0..n_hist {
        let chunk = chunks[row];

        if row >= recent.len() {
            continue;
        } // blank space until history fills in

        // Oldest rows fade out; newest row is full brightness.
        let brightness = 0.35 + 0.65 * ((row + 1) as f64 / recent.len() as f64);

        let content_w = chunk.width as usize;
        const RTT_W: usize = 5;
        const GAP: usize = 1;
        if content_w <= RTT_W + GAP {
            continue;
        }
        let bar_w = (content_w - RTT_W - GAP).min(max_bar_w);

        let (ref sample, tier) = recent[row];
        let Some(spans) =
            history_row_spans(sample, tier, bar_w, brightness, state, args, shared_scale)
        else {
            continue;
        };
        let line = truncate_line(Line::from(spans), content_w);
        f.render_widget(Paragraph::new(line), chunk);
    }
}

/// One history row: the sample's RTT (or drop mark) then its bar, faded to
/// `brightness`. `None` for a pending sample.
fn history_row_spans(
    sample: &Sample,
    tier: u8,
    bar_w: usize,
    brightness: f64,
    state: &TargetState,
    args: &Args,
    shared_scale: f64,
) -> Option<Vec<Span<'static>>> {
    let is_animating = state.scale_anim.is_some() && state.bar_anim_old > 0.0;
    let effective_scale = if is_animating {
        let elapsed = state
            .bar_anim_start
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let frac = (elapsed / BAR_ANIM_SECS).clamp(0.0, 1.0);
        state.bar_anim_old + (shared_scale - state.bar_anim_old) * frac
    } else {
        shared_scale
    };
    let (rtt_label, base_color, fill_ratio): (String, Color, f64) = match sample {
        Sample::Hit(rtt) => {
            let color = match tier {
                0 => args.theme.rtt_good,
                2 => args.theme.rtt_warn,
                255 => args.theme.drop_color,
                _ => args.theme.rtt_normal,
            };
            let ratio = if effective_scale > 0.0 {
                rtt / effective_scale
            } else {
                0.0
            };
            (
                format!("{:>5}", crate::ui::fmt_rtt(*rtt)),
                color,
                ratio.clamp(0.0, 1.0),
            )
        }
        Sample::Drop => {
            let sym = if args.ascii { "x" } else { "\u{d7}" };
            (format!("{:^5}", sym), args.theme.drop_color, 0.0)
        }
        Sample::Pending => return None,
    };

    let label_col = dim_color(base_color, brightness);
    let colors = HistoryBarColors {
        bar: dim_color(base_color, brightness * 0.8),
        good: dim_color(args.theme.rtt_good, brightness * 0.8),
        warn: dim_color(args.theme.rtt_warn, brightness * 0.8),
        avg: dim_color(Color::White, brightness),
    };

    // Avg RTT for the ⋮ marker — non-zero only for Hit samples.
    let avg_rtt: f64 = if matches!(sample, Sample::Hit(_)) {
        // Use window avg when in window mode; fall back to lifetime avg when window is
        // empty (e.g. early in session or after a window-size change).
        let r = if args.is_window() {
            state.win_avg()
        } else {
            0.0
        };
        if r > 0.0 {
            r
        } else {
            state.avg_latency()
        }
    } else {
        0.0
    };
    // Avg marker position in character units across a bar `w` wide.
    let avg_pos = |w: usize| -> Option<usize> {
        if avg_rtt > 0.0 && effective_scale > 0.0 && w > 0 {
            let pos = ((avg_rtt / effective_scale) * w as f64).round() as usize;
            Some(pos.min(w - 1))
        } else {
            None
        }
    };

    let mut spans = vec![
        Span::styled(rtt_label, Style::default().fg(label_col)),
        Span::raw(" "),
    ];
    if is_animating {
        // Border arrows at the outermost columns; fill renders in inner_w columns.
        let arrow = match (args.ascii, state.bar_anim_up) {
            (true, true) => ">",
            (true, false) => "<",
            (false, true) => "\u{25b6}",
            (false, false) => "\u{25c0}",
        };
        spans.push(Span::styled(arrow, Style::default().fg(label_col)));
        let inner_w = bar_w.saturating_sub(2);
        if inner_w > 0 {
            push_history_bar(
                &mut spans,
                inner_w,
                fill_ratio,
                avg_pos(inner_w),
                &colors,
                args.ascii,
            );
        }
        spans.push(Span::styled(arrow, Style::default().fg(label_col)));
    } else {
        push_history_bar(
            &mut spans,
            bar_w,
            fill_ratio,
            avg_pos(bar_w),
            &colors,
            args.ascii,
        );
    }
    Some(spans)
}

/// Colors of a history bar, already faded to its row's brightness.
struct HistoryBarColors {
    /// The fill when there's no average marker.
    pub(super) bar: Color,
    /// Fill below the average marker.
    pub(super) good: Color,
    /// Fill past the average marker.
    pub(super) warn: Color,
    /// The average marker.
    avg: Color,
}

/// A history bar `w` wide filled to `fill_ratio`, with the average marked at
/// `avg_pos` when given: `-`/`|` in ASCII, braille half-steps and `⋮` otherwise.
fn push_history_bar(
    spans: &mut Vec<Span<'static>>,
    w: usize,
    fill_ratio: f64,
    avg_pos: Option<usize>,
    c: &HistoryBarColors,
    ascii: bool,
) {
    let fg = |color: Color| Style::default().fg(color);
    if ascii {
        let fill = (fill_ratio * w as f64).round() as usize;
        match avg_pos {
            Some(ap) if fill <= ap => {
                spans.push(Span::styled("-".repeat(fill), fg(c.good)));
                spans.push(Span::raw(" ".repeat(ap - fill)));
                spans.push(Span::styled("|", fg(c.avg)));
                spans.push(Span::raw(" ".repeat(w - ap - 1)));
            }
            Some(ap) => {
                spans.push(Span::styled("-".repeat(ap), fg(c.good)));
                spans.push(Span::styled("|", fg(c.avg)));
                spans.push(Span::styled("-".repeat(fill - ap - 1), fg(c.warn)));
                spans.push(Span::raw(" ".repeat(w - fill)));
            }
            None => {
                spans.push(Span::styled("-".repeat(fill), fg(c.bar)));
                spans.push(Span::raw(" ".repeat(w - fill)));
            }
        }
        return;
    }
    let sub = (fill_ratio * w as f64 * 2.0) as usize;
    let full = (sub / 2).min(w);
    let half = sub % 2 == 1 && full < w;
    let empty = w - full - if half { 1 } else { 0 };
    let Some(ap) = avg_pos else {
        spans.push(Span::styled("\u{2836}".repeat(full), fg(c.bar)));
        if half {
            spans.push(Span::styled("\u{2806}", fg(c.bar)));
        }
        spans.push(Span::raw(" ".repeat(empty)));
        return;
    };
    let below_avg = full <= ap;
    let green_full = if below_avg { full } else { ap };
    // Half char lands before the marker only when fill doesn't reach marker position.
    let green_half = half && full < ap;
    spans.push(Span::styled("\u{2836}".repeat(green_full), fg(c.good)));
    if green_half {
        spans.push(Span::styled("\u{2806}", fg(c.good)));
    }
    if below_avg {
        let gap = ap - green_full - if green_half { 1 } else { 0 };
        spans.push(Span::raw(" ".repeat(gap)));
    }
    spans.push(Span::styled("\u{22ee}", fg(c.avg)));
    if below_avg {
        spans.push(Span::raw(" ".repeat(w - ap - 1)));
    } else {
        let orange_full = full.saturating_sub(ap + 1);
        spans.push(Span::styled("\u{2836}".repeat(orange_full), fg(c.warn)));
        if half {
            spans.push(Span::styled("\u{2806}", fg(c.warn)));
        }
        spans.push(Span::raw(" ".repeat(empty)));
    }
}

/// One item in the single-target view's stat row(s); packed by `compute_single_layout`
/// into as many rows as needed and rendered with full-word labels ("jitter ", not "j").
#[derive(Clone)]
enum StatItem {
    Avg,
    Range,
    Jitter,
    Drops,
    Dup,
    Extra(ExtraStat),
}

impl StatItem {
    pub(super) fn base(&self) -> Option<BaseStat> {
        match self {
            StatItem::Avg => Some(BaseStat::Avg),
            StatItem::Range => Some(BaseStat::Range),
            StatItem::Jitter => Some(BaseStat::Jitter),
            StatItem::Drops => Some(BaseStat::Drops),
            _ => None,
        }
    }
}

/// Layout metrics for the single-target view that don't depend on `--history-rows`
/// itself. Shared between `draw_single_ui` (to render) and `single_history_avail`
/// (to cap the Up/Down history-rows adjustment at what the current terminal can
/// actually display).
struct SingleLayout {
    effective_cw: crate::ui::ColWidths,
    pub(super) gap: usize,
    pub(super) content_w: usize,
    pub(super) show_drp: bool,
    pub(super) show_dup: bool,
    recent_w: usize,
    recent_row_h: u16,
    stat_pages: Vec<Vec<StatItem>>,
    /// Rows available for scrolling history once the name row, recent bar, stat
    /// row(s), and status line have each claimed their space.
    avail: usize,
}

fn compute_single_layout(
    area: Rect,
    states: &[TargetState],
    args: &Args,
    col_widths: &crate::ui::ColWidths,
) -> SingleLayout {
    const INDENT_W: usize = 2;
    const FIXED_ROWS: usize = 1; // combined name/address + status line (stats/recent-bar rows counted separately)

    let show_drp = true;
    let show_dup = show_dups_any(states, args);
    let content_w = area.width as usize; // full row width (name/address, history)
    let content_w2 = (area.width as usize).saturating_sub(INDENT_W); // 2-space indent (status, recent bar, stats)
    let show_recent = args.extra_stats.contains(&ExtraStat::Recent);

    // The stats line gets the full row width; compensate for the status-badge + rtt
    // slot it doesn't render itself (the avg column reuses cw.rtt's width, so that
    // width has to be settled before the status line below can borrow it).
    let stats_budget = content_w2 + crate::ui::STATUS_BADGE_W + col_widths.rtt.active_w();
    let effective_cw = col_widths.with_budget(stats_budget, show_drp, show_dup);
    let gap = if effective_cw.stats_width_with_gap(2, show_drp, show_dup) <= content_w2 {
        2
    } else {
        1
    };

    let hide = |b: &BaseStat| effective_cw.hidden_base_stats.contains(b);
    let mut stat_items: Vec<StatItem> = Vec::new();
    if !hide(&BaseStat::Avg) {
        stat_items.push(StatItem::Avg);
    }
    if !hide(&BaseStat::Range) {
        stat_items.push(StatItem::Range);
    }
    if !hide(&BaseStat::Jitter) {
        stat_items.push(StatItem::Jitter);
    }
    if show_drp && !hide(&BaseStat::Drops) {
        stat_items.push(StatItem::Drops);
    }
    if show_dup {
        stat_items.push(StatItem::Dup);
    }
    // Status is drawn on the header line (see render), not as a stat-row item.
    for stat in effective_cw
        .stat_order
        .iter()
        .filter(|s| **s != ExtraStat::Status)
    {
        stat_items.push(StatItem::Extra(stat.clone()));
    }
    let stat_pages = pack_stat_pages(stat_items, content_w2, |item| {
        single_stat_item_w(item, &effective_cw, gap)
    });
    let n_stats_rows = stat_pages.len();

    // The recent-trend bar gets its own row, capped at SINGLE_RECENT_MAX_W rather
    // than stretching to fill a wide terminal - see that constant's doc comment.
    let recent_w = if show_recent && content_w2 >= TARGET_SPARK_MIN {
        content_w2.min(SINGLE_RECENT_MAX_W)
    } else {
        0
    };
    let recent_row_h: u16 = if recent_w > 0 { 1 } else { 0 };

    let avail = area
        .height
        .saturating_sub(FIXED_ROWS as u16)
        .saturating_sub(recent_row_h)
        .saturating_sub(n_stats_rows as u16) as usize;

    SingleLayout {
        effective_cw,
        gap,
        content_w,
        show_drp,
        show_dup,
        recent_w,
        recent_row_h,
        stat_pages,
        avail,
    }
}

/// Width a stat item takes on a single-view stat row: gap, label and value
/// (0 for an item with nothing to show).
fn single_stat_item_w(item: &StatItem, cw: &crate::ui::ColWidths, gap: usize) -> usize {
    let (label_w, val_w): (usize, usize) = match item {
        StatItem::Avg => (4, cw.rtt.active_w()),          // "avg "
        StatItem::Range => (6, 2 * cw.range_compact + 1), // "range " min-max
        StatItem::Jitter => (7, cw.jitter.active_w()),    // "jitter "
        StatItem::Drops => (5, cw.drp),                   // "loss "
        StatItem::Dup => (4, cw.dup + 1 + 4),             // "dup " count " " pct
        StatItem::Extra(ExtraStat::Mtr) => (4, cw.mtr.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::Std) => (4, cw.std.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::P01) => (4, cw.p01.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::P10) => (4, cw.p10.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::P50) => (4, cw.p50.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::P95) => (4, cw.p95.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::P99) => (4, cw.p99.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::Cv) => (3, cw.cv.unwrap_or(0)),
        StatItem::Extra(ExtraStat::Srtt) => (5, cw.srtt.as_ref().map_or(0, |c| c.active_w())),
        StatItem::Extra(ExtraStat::Seen) => (5, cw.seen.unwrap_or(0)), // "seen "
        StatItem::Extra(ExtraStat::Lost) => (5, cw.lost.unwrap_or(0)), // "lost "
        StatItem::Extra(ExtraStat::Quality) => (8, cw.quality.map_or(0, |w| w + 1)), // "quality " + padded word
        StatItem::Extra(ExtraStat::Jitpct) => (5, cw.jitpct.unwrap_or(0)),           // "jit% "
        StatItem::Extra(ExtraStat::Loss) => (6, cw.loss.unwrap_or(0)),               // "loss% "
        StatItem::Extra(ExtraStat::Events) => (7, cw.events.map_or(0, |w| w + 1)), // "events " + padded text
        StatItem::Extra(_) => (0, 0),
    };
    if label_w == 0 && val_w == 0 {
        0
    } else {
        gap + label_w + val_w
    }
}

/// Packs the stat items, in display order, into as many rows of `row_w` as
/// they need instead of truncating whatever doesn't fit on one line. Always at
/// least one row, even when empty.
fn pack_stat_pages(
    stat_items: Vec<StatItem>,
    row_w: usize,
    item_w: impl Fn(&StatItem) -> usize,
) -> Vec<Vec<StatItem>> {
    let mut stat_pages: Vec<Vec<StatItem>> = Vec::new();
    let mut cur: Vec<StatItem> = Vec::new();
    let mut cur_w = 0usize;
    for item in stat_items {
        let w = item_w(&item);
        if !cur.is_empty() && cur_w + w > row_w {
            stat_pages.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur_w += w;
        cur.push(item);
    }
    stat_pages.push(cur);
    stat_pages
}

/// Max `--history-rows` the single-target view can actually display given the
/// current terminal size - used to cap the Up/Down history-rows key adjustment so
/// it stops at what fits on screen instead of an arbitrary constant.
pub fn single_history_avail(
    area: Rect,
    states: &[TargetState],
    args: &Args,
    col_widths: &crate::ui::ColWidths,
) -> usize {
    compute_single_layout(area, states, args, col_widths).avail
}

/// Detailed single-target view. Only ever invoked with exactly one target.
///
/// Layout: a name/address row, a scrolling per-return history (height set by
/// `--history-rows`), a large recent-trend bar on its own row, a line of whichever
/// stat columns are enabled (labelled with words rather than the single-char
/// glyphs used elsewhere, since there's no column-key legend row here to
/// define them), and a compact status line (up/down badge, total probes sent,
/// elapsed time) - the same style used for the pre-first-reply waiting line.
/// The data lines share a 2-space indent.
/// The column-key legend used by `draw_list_ui` is not shown here - there is only
/// ever one target, so there is nothing to disambiguate.
pub fn draw_single_ui(f: &mut Frame, states: &[TargetState], ctx: &ViewCtx) {
    let &ViewCtx {
        args,
        mode_labels,
        col_widths,
        sort_order,
        ..
    } = ctx;
    let area = f.area();
    let n = states.len();
    if too_small_for(f, ViewMode::Single, n, (false, false), mode_labels, ctx) {
        return;
    }

    let slot = sort_order[0];
    let state = &states[slot];
    let mode_label = &mode_labels[slot];
    let layout = compute_single_layout(area, states, args, col_widths);

    // Until the first successful reply comes back, skip the full row layout
    // (history/bar/stats/status) entirely and show one line: name/address, a
    // spinner (or DOWN once a probe has timed out), the probe counter, and the
    // total elapsed wait time. This avoids reserving a tall block of blank
    // history rows before there's anything real to show in them.
    if state.last_up.is_none() {
        render_single_waiting(f, area, state, mode_label, ctx);
    } else {
        render_single_nominal(f, area, state, mode_label, ctx, &layout);
    }

    // Stats now wrap across as many rows as needed rather than being cut off, so
    // nothing is width-hidden here; pass an unbounded budget to compute_space_hidden.
    let space_hidden = crate::ui::compute_space_hidden(
        &layout.effective_cw,
        false,
        0,
        usize::MAX,
        layout.gap,
        layout.show_drp,
        layout.show_dup,
    );
    // The single view has neither column keys nor statistics rows.
    let dc = DialogCtx {
        show_col_keys: false,
        show_headers: false,
        ..DialogCtx::for_view(ctx, states, ViewMode::Single, space_hidden)
    };
    render_dialogs(f, area, &dc);
}

/// The single view's name/address line, `width` wide.
fn single_header_line(
    state: &TargetState,
    mode_label: &str,
    ctx: &ViewCtx,
    width: u16,
) -> Line<'static> {
    let args = ctx.args;
    let show_mode_badge =
        crate::ui::mode_badge_visible(args.column_vis.mode, &[mode_label.to_string()]);
    let badge_pad_w = if show_mode_badge { mode_label.len() } else { 0 };
    let opts = crate::ui::widgets::HeaderLineOpts {
        is_multi: false,
        mode_label,
        log_fmt: ctx.log_fmt,
        tick_count: ctx.tick,
        label_color: None,
        show_mode_badge,
        badge_pad_w,
        max_width: width,
        sort_arrow: None,
        show_trailing_trend: false,
    };
    build_header_line(state, args, &opts)
}

/// The one line shown before the first successful reply.
fn render_single_waiting(
    f: &mut Frame,
    area: Rect,
    state: &TargetState,
    mode_label: &str,
    ctx: &ViewCtx,
) {
    let &ViewCtx { args, tick, .. } = ctx;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(area);
    let mut line = single_header_line(state, mode_label, ctx, chunks[0].width);
    if state.current_ip.is_some() {
        let is_down = state.is_currently_down();
        line.spans.push(Span::raw("  "));
        if is_down {
            line.spans.push(Span::styled(
                "DOWN",
                Style::default()
                    .fg(args.theme.drop_color)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            let spin_tick = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| (d.as_millis() / 100) as usize)
                .unwrap_or(tick as usize);
            let frame_str = if args.ascii {
                ["|", "/", "-", "\\"][spin_tick % 4].to_string()
            } else {
                // 3-dot blob tracing the 12-position perimeter of the 4×4 braille grid CW -
                // matches the "waiting for first probe result" spinner used elsewhere.
                const FRAMES: &[&str] = &[
                    "\u{2809}\u{2801}",
                    "\u{2808}\u{2809}",
                    "\u{2800}\u{2819}",
                    "\u{2800}\u{2838}",
                    "\u{2800}\u{28b0}",
                    "\u{2800}\u{28e0}",
                    "\u{2880}\u{28c0}",
                    "\u{28c0}\u{2840}",
                    "\u{28c4}\u{2800}",
                    "\u{2846}\u{2800}",
                    "\u{2807}\u{2800}",
                    "\u{280b}\u{2800}",
                ];
                FRAMES[spin_tick % FRAMES.len()].to_string()
            };
            line.spans
                .push(Span::styled(frame_str, Style::default().fg(Color::Gray)));
        }

        if args.single_status {
            line.spans.push(Span::raw("  "));
            line.spans.extend(single_status_spans(state, args));
        }
    }

    let w = chunks[0].width as usize;
    f.render_widget(Paragraph::new(truncate_line(line, w)), chunks[0]);
}

/// The single view once a reply has come back: history rows, the status line,
/// the stat rows and the recent-trend bar.
fn render_single_nominal(
    f: &mut Frame,
    area: Rect,
    state: &TargetState,
    mode_label: &str,
    ctx: &ViewCtx,
    layout: &SingleLayout,
) {
    const INDENT_W: usize = 2;
    let &ViewCtx {
        args, shared_scale, ..
    } = ctx;
    let &SingleLayout {
        content_w,
        recent_w,
        recent_row_h,
        avail,
        ..
    } = layout;
    let stat_pages = &layout.stat_pages;
    // Reserve the history block at its eventual full size (bounded by the terminal
    // and --history-rows) the instant nominal view is entered, rather than growing
    // it one row at a time as replies arrive. Growing it used to push the recent-
    // bar/stats/status block down the screen a little further on every reply until
    // the history block filled up, which read as the terminal scrolling. Reserving
    // the final size up front means that block paints once, in its final spot, and
    // stays there; `render_single_target_history` already leaves not-yet-filled
    // rows blank (see its `row >= recent.len()` check) so the real rows it does
    // have just fill in from the top, immediately above the pinned block below,
    // with no repositioning of anything already on screen.
    let n_hist: usize = (args.history_rows as usize).min(avail);

    // A trend bar/jitter/std built from a single sample is meaningless, so its
    // content doesn't appear until the second reply - but the rows below still
    // reserve their eventual space (via recent_row_h/stat_pages, computed above
    // for the final layout) so the status line never has to jump when that
    // content does appear; only its rendering is gated on `reveal_extra` below.
    let filled_hist = match state.first_success_idx {
        Some(start) => state.history[start..]
            .iter()
            .filter(|s| !s.is_pending())
            .count(),
        None => 0, // unreachable here - last_up.is_some() (checked above) implies this is Some too
    };
    let reveal_extra = filled_hist >= 2;
    let n_stats_rows = stat_pages.len();

    let mut constraints: Vec<Constraint> = Vec::new();
    for _ in 0..n_hist {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Length(1)); // name/address + status badge + probe summary, combined
    for _ in 0..n_stats_rows {
        constraints.push(Constraint::Length(1)); // remaining enabled stat columns (as many rows as needed)
    }
    constraints.push(Constraint::Length(recent_row_h)); // large recent-trend bar, own row (closes out the block)
    constraints.push(Constraint::Min(0));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let indent_row = |chunk: Rect| -> Rect {
        let horiz = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(INDENT_W as u16), Constraint::Min(0)])
            .split(chunk);
        horiz[1]
    };

    if n_hist > 0 {
        const HIST_LINE_MAX_W: usize = 80; // RTT label + gap + bar
        let hist_content_w = content_w.min(HIST_LINE_MAX_W);
        let hist_max_bar_w = hist_content_w.saturating_sub(6); // 5 RTT label + 1 gap
        render_single_target_history(
            f,
            &chunks,
            n_hist,
            hist_max_bar_w,
            state,
            args,
            shared_scale,
        );
    }

    // ── Line: name/address · up/down status badge · probe summary ──────────────
    // Leads the block below the history rows - header, badge, probe/uptime
    // text - the same shape as the pre-first-reply waiting line, whether or not a
    // reply has ever come back.
    let line = single_status_line(state, mode_label, ctx, chunks[n_hist].width);
    let w = chunks[n_hist].width as usize;
    f.render_widget(Paragraph::new(truncate_line(line, w)), chunks[n_hist]);

    // ── Lines: remaining enabled statistic columns (wrapped across rows as needed) ──
    // Same reasoning as the recent-trend bar below: the rows are always reserved,
    // content is gated on `reveal_extra`.
    if reveal_extra {
        for (i, page) in stat_pages.iter().enumerate() {
            // build_stats_line always leads with a `gap`-wide separator (meant to follow
            // the rtt column it doesn't render here); fold that into the indent so the
            // rendered text lines up flush with the status line's 2-space indent.
            let stats_indent = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(INDENT_W.saturating_sub(layout.gap) as u16),
                    Constraint::Min(0),
                ])
                .split(chunks[1 + n_hist + i]);
            let content_area = stats_indent[1];
            let line = single_stat_page_line(state, page, layout, ctx);
            let w = content_area.width as usize;
            f.render_widget(Paragraph::new(truncate_line(line, w)), content_area);
        }
    }

    // ── Line: large recent-trend bar (own row, closes out the block) ──────────
    // The row is reserved as soon as it's enabled (folded into `avail` above)
    // regardless of `reveal_extra`; only its content waits for the second reply.
    if recent_w > 0 && reveal_extra {
        let content_area = indent_row(chunks[n_hist + 1 + n_stats_rows]);
        let spans = build_target_sparkline_spans(state, args, recent_w, shared_scale);
        let w = content_area.width as usize;
        f.render_widget(
            Paragraph::new(truncate_line(Line::from(spans), w)),
            content_area,
        );
    }
}

/// The probe-status text for the single view's header line. The quality word
/// is left out while the quality column is on: the stat rows below already
/// show it, so the text would only repeat it.
fn single_status_spans(state: &TargetState, args: &crate::cli::Args) -> Vec<Span<'static>> {
    let summary = crate::ui::StatusSummary::from_state(
        state,
        Instant::now(),
        args.interval,
        args.is_window(),
    )
    .with_quality(!args.extra_stats.contains(&ExtraStat::Quality));
    crate::ui::probe_status_spans(&summary, args.ascii, &args.theme, Style::default())
}

/// The status line under the history rows: name/address, then the up/down
/// badge (or DOWN) and, when enabled, the probe summary.
fn single_status_line(
    state: &TargetState,
    mode_label: &str,
    ctx: &ViewCtx,
    width: u16,
) -> Line<'static> {
    let &ViewCtx { args, tick, .. } = ctx;
    let mut line = single_header_line(state, mode_label, ctx, width);

    // Currently down reads as the same bold "DOWN" word used by the pre-first-reply
    // line, rather than the compact "××"/"xx" badge used elsewhere - it reads better
    // paired with the probe-status text than the 3-char badge does.
    line.spans.push(Span::raw("  "));
    if state.is_currently_down() {
        line.spans.push(Span::styled(
            "DOWN",
            Style::default()
                .fg(args.theme.drop_color)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        line.spans.extend(build_status_badge_spans(
            state,
            tick,
            &args.theme,
            args.ascii,
        ));
    }
    // The column dialog's 'status' row controls this text in the single view (via
    // args.single_status) - it lives here on the header line, not in the stat rows below.
    if args.single_status {
        line.spans.push(Span::raw("  "));
        line.spans.extend(single_status_spans(state, args));
    }
    line
}

/// One wrapped row of the single view's stat columns: `page`'s items only.
fn single_stat_page_line(
    state: &TargetState,
    page: &[StatItem],
    layout: &SingleLayout,
    ctx: &ViewCtx,
) -> Line<'static> {
    let &ViewCtx {
        args,
        shared_scale,
        tick,
        ..
    } = ctx;
    let gap = layout.gap;
    let page_present_bases: Vec<BaseStat> = page.iter().filter_map(StatItem::base).collect();
    let mut page_hidden = vec![
        BaseStat::Avg,
        BaseStat::Range,
        BaseStat::Jitter,
        BaseStat::Drops,
    ];
    page_hidden.retain(|b| !page_present_bases.contains(b));
    let page_stat_order: Vec<ExtraStat> = page
        .iter()
        .filter_map(|it| {
            if let StatItem::Extra(e) = it {
                Some(e.clone())
            } else {
                None
            }
        })
        .collect();
    let page_show_drp = page.iter().any(|it| matches!(it, StatItem::Drops));
    let page_show_dup = page.iter().any(|it| matches!(it, StatItem::Dup));

    let mut page_cw = layout.effective_cw.clone();
    page_cw.hidden_base_stats = page_hidden;
    page_cw.stat_order = page_stat_order;
    let opts = crate::ui::widgets::StatsLineOpts {
        ascii: args.ascii,
        stats_window: args.is_window(),
        shared_scale,
        cw: &page_cw,
        show_range: false,
        show_status_badge: false,
        show_current_rtt: false,
        theme: &args.theme,
        show_drp: page_show_drp,
        show_dup: page_show_dup,
        tick,
        gap,
        verbose_labels: true,
        interval_ms: args.interval,
        graph_interval_ms: args.graph_interval,
    };
    build_stats_line(state, &opts)
}

#[cfg(test)]
mod single_view_layout_tests {
    use super::*;
    use crate::cli::Args;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};
    use std::time::Duration;

    fn render_single_with_args(width: u16, height: u16, extra: &[&str]) -> String {
        let mut argv = vec!["vlat", "127.0.0.1", "-v", "single"];
        argv.extend_from_slice(extra);
        let mut args = Args::parse_from(argv);
        args.theme = args.theme_name.to_theme();
        let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
        args.extra_stats = stats;
        args.column_vis = vis;

        let mut state = TargetState::new("127.0.0.1".to_string());
        for seq in 0..6usize {
            state.record_sent(seq);
            state.record_result(seq, Ok(12.3 + seq as f64), 0, false);
        }

        let states = vec![state];
        let col_widths = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let mode_labels = vec!["tcp".to_string()];
        let sort_order = vec![0usize];
        let sort_arrows: Vec<Option<(Instant, bool)>> = vec![None];
        let dialog = crate::ui::DialogMode::None;

        let ctx = crate::ui::ViewCtx {
            args: &args,
            mode_labels: &mode_labels,
            col_widths: &col_widths,
            shared_scale: 50.0,
            log_fmt: "",
            tick: 0,
            dialog: &dialog,
            sort_order: &sort_order,
            sort_arrows: &sort_arrows,
            sort_mode: &args.sort,
            sort_mode_changed: None,
            frozen: false,
            show_headers: false,
            show_col_keys: false,
        };

        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw_single_ui(f, &states, &ctx)).unwrap();
        let buf = terminal.backend().buffer().clone();

        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// Like `render_single_with_args`, but the caller builds the target's history
    /// itself instead of getting the fixed 6-hit fixture - needed for the
    /// pre-first-reply / gradual-growth tests below.
    fn render_single_state(width: u16, height: u16, extra: &[&str], state: TargetState) -> String {
        let mut argv = vec!["vlat", "127.0.0.1", "-v", "single"];
        argv.extend_from_slice(extra);
        let mut args = Args::parse_from(argv);
        args.theme = args.theme_name.to_theme();
        let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
        args.extra_stats = stats;
        args.column_vis = vis;
        // Mirrors main.rs: an explicit --columns decides the single view's status text.
        if extra.contains(&"--columns") {
            args.single_status = args.extra_stats.contains(&crate::cli::ExtraStat::Status);
        }

        let states = vec![state];
        let col_widths = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let mode_labels = vec!["tcp".to_string()];
        let sort_order = vec![0usize];
        let sort_arrows: Vec<Option<(Instant, bool)>> = vec![None];
        let dialog = crate::ui::DialogMode::None;

        let ctx = crate::ui::ViewCtx {
            args: &args,
            mode_labels: &mode_labels,
            col_widths: &col_widths,
            shared_scale: 50.0,
            log_fmt: "",
            tick: 0,
            dialog: &dialog,
            sort_order: &sort_order,
            sort_arrows: &sort_arrows,
            sort_mode: &args.sort,
            sort_mode_changed: None,
            frozen: false,
            show_headers: false,
            show_col_keys: false,
        };

        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw_single_ui(f, &states, &ctx)).unwrap();
        let buf = terminal.backend().buffer().clone();

        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// A history row leads with its 5-col RTT label (a number, or the centred
    /// drop glyph) and a gap, starting in column 0.
    fn is_history_row(l: &str) -> bool {
        let c: Vec<char> = l.chars().collect();
        if c.len() <= 6 || c[5] != ' ' {
            return false;
        }
        let label: String = c[..5].iter().collect();
        let t = label.trim();
        t.parse::<f64>().is_ok()
            || (t.chars().count() == 1 && !t.chars().any(|ch| ch.is_alphanumeric()))
    }

    fn history_row_count(out: &str, width: u16) -> usize {
        out.lines()
            .filter(|l| is_history_row(l))
            .count()
            .min(width as usize)
    }

    #[test]
    fn waiting_for_first_reply_renders_a_single_compact_line() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        // Three probes in flight, none resolved yet - last_up is still None.
        state.record_sent(0);
        state.record_sent(1);
        state.record_sent(2);

        let out = render_single_state(100, 20, &[], state);
        let non_blank: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(
            non_blank.len(),
            1,
            "only one line should render while waiting for the first reply: {non_blank:?}"
        );
        assert!(
            non_blank[0].contains("waiting for reply"),
            "should say it's waiting for the first reply: {:?}",
            non_blank[0]
        );
        assert!(
            !non_blank[0].contains("DOWN"),
            "should not claim DOWN before any probe has timed out: {:?}",
            non_blank[0]
        );
    }

    #[test]
    fn timed_out_probe_before_first_reply_shows_down() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Err(()), 0, false); // times out - still never had a successful reply

        let out = render_single_state(100, 20, &[], state);
        let non_blank: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(
            non_blank.len(),
            1,
            "still just one compact line once down, not the full row layout: {non_blank:?}"
        );
        assert!(
            non_blank[0].contains("DOWN"),
            "should show DOWN once a probe has timed out with no reply ever: {:?}",
            non_blank[0]
        );
        assert!(
            non_blank[0].trim_end().ends_with("unreachable"),
            "should read as just \"unreachable\": {:?}",
            non_blank[0]
        );
    }

    #[test]
    fn history_rows_grow_one_at_a_time_after_first_reply() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false); // one real sample - last_up now Some

        let extra = ["--history-rows", "10"];
        let (width, height) = (100u16, 20u16);
        let out = render_single_state(width, height, &extra, state.clone());
        assert_eq!(
            history_row_count(&out, width),
            1,
            "1 history row, not the full 10"
        );

        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);
        let out2 = render_single_state(width, height, &extra, state);
        assert_eq!(
            history_row_count(&out2, width),
            2,
            "a second real sample should grow the block by exactly one row"
        );
    }

    #[test]
    fn history_still_grows_gradually_after_a_long_down_backlog() {
        // A target that was down for a while before finally answering already has
        // a pile of resolved (Drop) samples in history by the time the first Hit
        // lands. n_hist must not count that backlog - it should grow exactly the
        // same way as history_rows_grow_one_at_a_time_after_first_reply, not jump
        // straight to the full --history-rows count the instant it answers.
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        for seq in 0..30usize {
            state.record_sent(seq);
            state.record_result(seq, Err(()), 0, false);
        }
        state.record_sent(30);
        state.record_result(30, Ok(12.3), 0, false); // finally answers

        let extra = ["--history-rows", "10"];
        let (width, height) = (100u16, 20u16);
        let out = render_single_state(width, height, &extra, state.clone());
        assert_eq!(history_row_count(&out, width), 1, "should still start at 1 history row despite the 30-drop backlog, not jump to 10: {out:?}");

        state.record_sent(31);
        state.record_result(31, Ok(13.0), 0, false);
        let out2 = render_single_state(width, height, &extra, state);
        assert_eq!(
            history_row_count(&out2, width),
            2,
            "a second reply since answering should grow the block by exactly one row"
        );
    }

    #[test]
    fn status_line_does_not_shift_as_history_fills_in() {
        // The recent-bar/stats/status block must paint at its final row position
        // the moment nominal view is entered (the first reply), and stay there -
        // not migrate down the screen reply by reply as the history block above it
        // fills in, which would read as the terminal scrolling.
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);

        let extra = ["--history-rows", "10"];
        let (width, height) = (100u16, 20u16);
        let status_row = |out: &str| {
            out.lines()
                .position(|l| l.contains("no loss"))
                .expect("status line present")
        };

        let out = render_single_state(width, height, &extra, state.clone());
        let first_row = status_row(&out);

        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);
        let out2 = render_single_state(width, height, &extra, state.clone());
        assert_eq!(
            status_row(&out2),
            first_row,
            "status line moved after the second reply: {out2:?}"
        );

        for seq in 2..8usize {
            state.record_sent(seq);
            state.record_result(seq, Ok(12.0 + seq as f64), 0, false);
        }
        let out3 = render_single_state(width, height, &extra, state);
        assert_eq!(
            status_row(&out3),
            first_row,
            "status line moved while the history block kept filling in: {out3:?}"
        );
    }

    #[test]
    fn bar_and_stats_rows_wait_for_a_second_sample() {
        // The default columns include the range bar and the base stats (avg/range/
        // jitter/loss), which are meaningless (or literally just one flat point)
        // with a single sample - they should stay off screen until reply #2 so the
        // transition out of the compact waiting-line isn't 1 line -> everything at once.
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);

        let (width, height) = (100u16, 20u16);
        let out = render_single_state(width, height, &[], state.clone());
        assert!(
            !out.contains("avg"),
            "stats row shouldn't render from a single sample: {out:?}"
        );

        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);
        let out2 = render_single_state(width, height, &[], state);
        assert!(
            out2.contains("avg"),
            "stats row should appear once a second sample lands: {out2:?}"
        );
    }

    #[test]
    fn no_return_line_reads_no_response_once_down() {
        // Never had a successful reply, so there's no "last seen" reference point -
        // the text should read "no replies \u{00b7} N sent over <elapsed>" instead.
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Err(()), 0, false);

        let out = render_single_state(100, 20, &[], state);
        let non_blank: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(non_blank.len(), 1);
        assert!(
            non_blank[0].trim_end().ends_with("unreachable"),
            "should read just \"unreachable\": {:?}",
            non_blank[0]
        );
        assert!(
            !non_blank[0].contains("last seen"),
            "never having been up, must not say \"last seen\": {:?}",
            non_blank[0]
        );
    }

    #[test]
    fn nominal_status_line_shows_down_note_once_past_the_threshold() {
        // Had a successful reply before, then dropped - "down" measures time since
        // that last successful reply. Suppressed until the drop is old enough to be
        // worth a note (backdate last_up here to get past that threshold).
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);
        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);
        state.record_sent(2);
        state.record_result(2, Err(()), 0, false); // now down, having been up before
        state.last_up = state.last_up.map(|t| t - Duration::from_secs(30));

        let out = render_single_state(100, 20, &[], state);
        assert!(
            out.contains("last success 30s ago"),
            "should say when it last replied once down long enough: {out:?}"
        );
        assert!(
            !out.contains("last seen") && !out.contains("last down"),
            "{out:?}"
        );
    }

    #[test]
    fn nominal_status_line_suppresses_fresh_down_note() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);
        state.record_sent(1);
        state.record_result(1, Err(()), 0, false); // just went down

        let out = render_single_state(100, 20, &[], state);
        // The verdict agrees with the badge at once; only its duration waits to settle.
        assert!(
            out.contains("down \u{00b7} "),
            "a fresh outage reads as a bare \"down\": {out:?}"
        );
        assert!(
            out.contains("last success just now"),
            "a drop that just happened shouldn't get an age yet: {out:?}"
        );
    }

    #[test]
    fn nominal_status_line_shows_down_word_not_the_xx_badge() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);
        state.record_sent(1);
        state.record_result(1, Err(()), 0, false); // now down

        let out = render_single_state(100, 20, &[], state);
        let status_line = out
            .lines()
            .find(|l| l.contains("last success"))
            .expect("status line present");
        assert!(
            status_line.contains("DOWN"),
            "should show the \"DOWN\" word, matching the pre-first-reply line: {status_line:?}"
        );
        assert!(
            !status_line.contains('\u{00d7}'),
            "should not also show the compact \u{00d7}\u{00d7} badge: {status_line:?}"
        );
    }

    #[test]
    fn nominal_status_line_omits_down_suffix_while_up() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);
        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);

        let out = render_single_state(100, 20, &[], state);
        assert!(
            !out.contains("last seen") && !out.contains("last down"),
            "no down suffix while currently up: {out:?}"
        );
    }

    #[test]
    fn quality_column_shows_its_word_in_the_single_view() {
        let jittery = || {
            let mut state = TargetState::new("127.0.0.1".to_string());
            state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
            for seq in 0..20usize {
                state.record_sent(seq);
                state.record_result(seq, Ok(if seq % 2 == 0 { 5.0 } else { 25.0 }), 0, false);
            }
            state
        };
        let out = render_single_state(120, 20, &["--columns", "default,quality"], jittery());
        assert!(
            out.contains("quality jittery"),
            "labelled word in the stats rows: {out:?}"
        );
        // Once only: the status text on the header line leaves the word to the column.
        assert_eq!(out.matches("jittery").count(), 1, "{out:?}");
        // With the column off, the status text carries it instead.
        let out = render_single_state(120, 20, &["--columns", "status,p95"], jittery());
        assert_eq!(out.matches("jittery").count(), 1, "{out:?}");
        assert!(out.contains("ok, jittery"), "{out:?}");

        // Too few replies to judge yet.
        let mut few = TargetState::new("127.0.0.1".to_string());
        few.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        for seq in 0..3usize {
            few.record_sent(seq);
            few.record_result(seq, Ok(10.0), 0, false);
        }
        let out = render_single_state(120, 20, &["--columns", "default,quality"], few);
        assert!(out.contains("quality ~"), "{out:?}");
    }

    #[test]
    fn status_text_is_on_by_default_and_follows_the_status_column() {
        let mut state = TargetState::new("127.0.0.1".to_string());
        state.current_ip = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
        state.record_sent(0);
        state.record_result(0, Ok(12.3), 0, false);
        state.record_sent(1);
        state.record_result(1, Ok(13.0), 0, false);

        // On by default in the single view (though `status` isn't a default list column),
        // drawn once on the header line.
        let out_default = render_single_state(100, 20, &[], state.clone());
        assert_eq!(
            out_default.matches("no loss for").count(),
            1,
            "status text should be on by default, once: {out_default:?}"
        );

        // Enabling the column explicitly doesn't add a second copy in the stats rows.
        let out_on = render_single_state(100, 20, &["--columns", "default,status"], state.clone());
        assert_eq!(
            out_on.matches("no loss for").count(),
            1,
            "status text must not be duplicated into the stats rows: {out_on:?}"
        );
        assert!(
            !out_on.contains("status "),
            "no stats-row \"status\" label: {out_on:?}"
        );

        // An explicit --columns without status turns it off.
        let out_off = render_single_state(100, 20, &["--columns", "default"], state);
        assert!(
            !out_off.contains("no loss"),
            "--columns without status should hide the status text: {out_off:?}"
        );
    }

    #[test]
    fn history_leads_status_then_stats_then_the_recent_bar_closes_it_out() {
        // --history-rows defaults to 0 now (adjustable via Up/Down), so this
        // test - specifically about history-row/status/stats/bar ordering -
        // asks for some history rows explicitly rather than relying on render_single.
        // The recent-trend bar is already in the default --columns set.
        let out = render_single_with_args(100, 20, &["--history-rows", "10"]);
        let lines: Vec<&str> = out.lines().collect();

        // First line is now a history row (no separate name/address row above it).
        assert!(
            is_history_row(lines[0]),
            "first line should be a history row: {:?}",
            lines[0]
        );

        let non_blank: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        // Bottom three rows are, in order: the combined name/address + status line,
        // the stats line, then the large recent-trend bar (swapped from the old
        // bar/stats/status order so the name/status line follows straight after
        // the history rows).
        let status = non_blank[non_blank.len() - 3];
        let stats = non_blank[non_blank.len() - 2];
        let bar = non_blank[non_blank.len() - 1];
        assert!(
            !status.contains("avg"),
            "third-to-last line should be the combined name/status line: {:?}",
            status
        );
        assert!(
            stats.contains("avg"),
            "second-to-last line should be the stats line: {:?}",
            stats
        );
        assert!(
            !bar.contains("avg"),
            "last line should be the recent-trend bar: {:?}",
            bar
        );
        assert!(
            status.contains("no loss"),
            "name/status line should be the probe-summary line: {:?}",
            status
        );
        assert!(
            status.contains("tcp"),
            "name/status line should also carry the name/address header (mode badge here): {:?}",
            status
        );
        let lead = |s: &str| s.chars().take_while(|c| *c == ' ').count();
        assert_eq!(lead(bar), 2, "recent bar indent: {:?}", bar);
        assert_eq!(lead(stats), 2, "stats line indent: {:?}", stats);
        assert_eq!(
            lead(status),
            2,
            "combined name/status line shares the 2-col sort-arrow/indent lead: {:?}",
            status
        );
    }

    #[test]
    fn many_columns_wrap_onto_additional_stats_rows() {
        let out = render_single_with_args(60, 20, &["--columns", "all"]);
        let lines: Vec<&str> = out.lines().collect();

        // A stats row is one containing any of the (word-form) stat labels. With
        // `--columns all` there are far more labels than fit on one 60-wide row, so
        // they must be spread across several rows rather than truncated onto one.
        let labels = [
            "avg ", "range ", "jitter ", "loss ", "mtr ", "std ", "p01 ", "p10 ", "p50 ", "p95 ",
            "p99 ", "cv ", "srtt ", "seen ", "lost ",
        ];
        // The header's status text ("ok · no loss for …", "N lost") isn't a stats row.
        let is_stats_row =
            |l: &&str| !l.contains("no loss") && labels.iter().any(|lbl| l.contains(lbl));
        let stats_lines: Vec<&str> = lines.iter().copied().filter(is_stats_row).collect();
        assert!(
            stats_lines.len() >= 2,
            "expected the enabled columns to wrap onto 2+ rows: {:?}",
            lines
        );

        // Every enabled stat must actually appear exactly once - none silently dropped.
        for lbl in labels {
            let count = stats_lines.iter().filter(|l| l.contains(lbl)).count();
            assert_eq!(
                count, 1,
                "label {:?} should appear exactly once across the wrapped rows: {:?}",
                lbl, lines
            );
        }

        // All wrapped stats rows keep the shared 2-space indent.
        let lead = |s: &str| s.chars().take_while(|c| *c == ' ').count();
        for l in &stats_lines {
            assert_eq!(
                lead(l),
                2,
                "wrapped stats row should keep the 2-space indent: {:?}",
                l
            );
        }

        // avg (first stat) must appear no later than lost (the last numeric extra stat) in reading order.
        let avg_idx = lines.iter().position(|l| l.contains("avg ")).unwrap();
        let lost_idx = lines.iter().position(|l| l.contains("lost ")).unwrap();
        assert!(
            avg_idx <= lost_idx,
            "stats should stay in display order across wrapped rows"
        );
    }

    #[test]
    fn single_history_avail_matches_what_actually_renders() {
        // With --history-rows set far past anything that could fit, every allocated
        // history row actually renders real content (not the "continue"-blanked
        // filler rows draw_single_ui uses when there isn't enough sample history
        // yet) as long as there are at least `avail` samples recorded. That lets us
        // count real rendered history lines and compare against what
        // `single_history_avail` reports - the same number the Up/Down key handler
        // uses to know when to stop growing `--history-rows` further.
        let (width, height) = (100u16, 20u16);

        let mut args = Args::parse_from(vec![
            "vlat",
            "127.0.0.1",
            "-v",
            "single",
            "--history-rows",
            "999",
        ]);
        args.theme = args.theme_name.to_theme();
        let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
        args.extra_stats = stats;
        args.column_vis = vis;
        let mut state = TargetState::new("127.0.0.1".to_string());
        for seq in 0..50usize {
            state.record_sent(seq);
            state.record_result(seq, Ok(12.3 + seq as f64), 0, false);
        }
        let states = vec![state];
        let col_widths = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let area = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let avail = single_history_avail(area, &states, &args, &col_widths);
        assert!(
            avail > 0 && (avail as u16) < height,
            "avail should be well within the terminal height: {avail}"
        );

        let mode_labels = vec!["tcp".to_string()];
        let sort_order = vec![0usize];
        let sort_arrows: Vec<Option<(Instant, bool)>> = vec![None];
        let dialog = crate::ui::DialogMode::None;
        let ctx = crate::ui::ViewCtx {
            args: &args,
            mode_labels: &mode_labels,
            col_widths: &col_widths,
            shared_scale: 50.0,
            log_fmt: "",
            tick: 0,
            dialog: &dialog,
            sort_order: &sort_order,
            sort_arrows: &sort_arrows,
            sort_mode: &args.sort,
            sort_mode_changed: None,
            frozen: false,
            show_headers: false,
            show_col_keys: false,
        };
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw_single_ui(f, &states, &ctx)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let rendered_history_rows = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .filter(|l| is_history_row(l))
            .count();

        assert_eq!(
            rendered_history_rows, avail,
            "avail should equal what actually rendered"
        );

        // Growing the terminal grows the reported max in lock-step.
        let taller = Rect {
            x: 0,
            y: 0,
            width,
            height: height + 5,
        };
        let avail_taller = single_history_avail(taller, &states, &args, &col_widths);
        assert_eq!(
            avail_taller,
            avail + 5,
            "avail should grow with the available terminal rows"
        );
    }
}
