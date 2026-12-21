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

pub mod bars;
pub mod bubble;
pub mod cards;
pub mod dialogs;
pub mod ekg;
pub mod events_cell;
pub mod exit_summary;
pub mod labels;
pub mod layout;
pub mod logo;
pub mod no_data;
pub mod output_colors;
pub mod pong;
pub mod radar;
pub mod scatter;
pub mod status_text;
pub mod theme;

/// The mark on a row that's moving in the sort, for a while after too: an arrow,
/// and a highlight across the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SortArrow {
    pub since: crate::time::Instant,
    pub until: crate::time::Instant,
    pub up: bool,
}

/// State of the sort indicator after the window label (`⇅ø`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SortIndicator {
    /// The mode was just picked, or rows are moving or still marked.
    pub highlighted: bool,
    /// Its arrows have swapped sides, as they keep doing while rows move.
    pub flipped: bool,
}

impl SortArrow {
    pub fn showing(&self, now: crate::time::Instant) -> bool {
        now < self.until
    }

    /// Which of its two alternating frames the arrow is in.
    fn solid(&self, now: crate::time::Instant) -> bool {
        let age = now.saturating_duration_since(self.since).as_millis() as u64;
        (age / crate::constants::SORT_ARROW_FRAME_MS).is_multiple_of(2)
    }

    /// Alternates between solid and dashed, so the dashes seem to travel along
    /// the arrow.  `None` once it's done.
    fn glyph(&self, now: crate::time::Instant, ascii: bool) -> Option<char> {
        if !self.showing(now) {
            return None;
        }
        Some(match (ascii, self.up, self.solid(now)) {
            (true, true, _) => '^',
            (true, false, _) => 'v',
            (false, true, true) => '\u{2191}',   // ↑
            (false, true, false) => '\u{21e1}',  // ⇡
            (false, false, true) => '\u{2193}',  // ↓
            (false, false, false) => '\u{21e3}', // ⇣
        })
    }
}

#[cfg(test)]
mod view_snapshots;
pub mod widgets;
pub mod worm;

pub use crate::state::scale_bucket;
pub use bars::{draw_bars, BarsState};
pub use bubble::{draw_bubble, BubbleState};
pub use cards::{draw_cards, CardsState};
pub use dialogs::{
    explain_max_scroll, help_dialog_ideal_height, help_menu_items, AxisField, DialogMode, HelpItem,
    HELP_SORTS, HELP_THEMES, HELP_VIEWS, VIEW_DISPLAY_ORDER, VIEW_PICKER_ORDER,
};
pub use ekg::{draw_ekg, EkgState};
pub use layout::{
    draw_fullscreen_multi_ui, draw_fullscreen_ui, draw_list_ui, draw_single_ui,
    single_history_avail, truncate_line,
};
pub use logo::LogoAnim;
pub use pong::{draw_pong, pong_left_margin, PongState};
pub use radar::{draw_radar, RadarState};
pub use scatter::{draw_scatter, AxisMetric, ScatterState};
pub use status_text::{
    probe_latency_trend, probe_loss_trend, probe_quality, probe_quality_cell, probe_status_spans,
    probe_status_text, quality_cell, run_quality_cell, Quality, QualityCell, StatusSummary, Trend,
};
pub use theme::Theme;
pub use worm::{draw_worm, WormState};

/// Fixed character width of the UP/DOWN status badge prepended to every stats line.
pub const STATUS_BADGE_W: usize = 3;

use crate::cli::{Args, BaseStat, ExtraStat, SortMode, ViewMode};
use crate::state::TargetState;
use crate::time::Instant;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::time::Duration;

/// Per-frame context shared by every full-frame view: CLI args, per-target
/// labels, column geometry, and UI chrome state.  Built once per frame in the
/// main loop; each draw function destructures just the fields it uses.
pub struct ViewCtx<'a> {
    pub args: &'a Args,
    pub mode_labels: &'a [String],
    pub col_widths: &'a ColWidths,
    pub shared_scale: f64,
    pub log_fmt: &'a str,
    pub tick: u64,
    pub dialog: &'a DialogMode,
    pub sort_order: &'a [usize],
    /// Per slot: its arrow from last moving in the sort.
    pub sort_arrows: &'a [Option<SortArrow>],
    pub sort_mode: &'a SortMode,
    pub sort_mode_changed: Option<crate::time::Instant>,
    /// Whether targets are still moving to their places in the sort.
    pub sort_gliding: bool,
    pub frozen: bool,
    pub show_headers: bool,
    pub show_col_keys: bool,
    /// Show the single view's Up/Down history hint (briefly, see `HISTORY_HINT_SECS`).
    pub history_hint: bool,
}

impl ViewCtx<'_> {
    fn sort_arrow(&self, slot: usize) -> Option<SortArrow> {
        self.sort_arrows.get(slot).copied().flatten()
    }

    /// How the footer's sort indicator looks right now.
    pub fn sort_indicator(&self) -> SortIndicator {
        use crate::constants::SORT_NOTICE_SECS;
        let now = crate::time::Instant::now();
        let arrows = || self.sort_arrows.iter().flatten();
        let picked = self
            .sort_mode_changed
            .is_some_and(|t| now.saturating_duration_since(t).as_secs() < SORT_NOTICE_SECS);
        // In step with the arrow of the row that's moving.
        let moving = self.sort_gliding && !self.frozen;
        let latest = arrows().max_by_key(|a| a.since).filter(|_| moving);
        SortIndicator {
            highlighted: picked || self.sort_gliding || arrows().any(|a| a.showing(now)),
            flipped: latest.is_some_and(|a| !a.solid(now)),
        }
    }
}

pub fn has_drops(state: &TargetState, args: &Args) -> bool {
    if args.is_window() {
        state.win_drops > 0
    } else {
        state.drops > 0
    }
}

pub fn show_dups_any(states: &[TargetState], args: &Args) -> bool {
    if args.is_window() {
        states.iter().any(|s| s.win_dups > 0)
    } else {
        states.iter().any(|s| s.dups > 0)
    }
}

pub fn accent_color(state: &TargetState, args: &Args, default: Color) -> Color {
    if state.waiting || state.resolve_error.is_some() {
        Color::DarkGray
    } else if has_drops(state, args) {
        args.theme.drop_color
    } else if state.warning_streak >= 3 || state.color_score > 2.0 || state.color_score > 1.0 {
        args.theme.rtt_warn
    } else if state.color_score < -1.0 {
        args.theme.rtt_good
    } else {
        default
    }
}

/// Stable per-target tag letter, keyed by slot (not display position) so a
/// target keeps its letter across re-sorts, the same way it keeps its colour.
/// A-Z, then a-z, then `?` past 52 targets.
pub fn slot_tag(slot: usize) -> char {
    match slot {
        0..=25 => (b'A' + slot as u8) as char,
        26..=51 => (b'a' + (slot - 26) as u8) as char,
        _ => '?',
    }
}

/// Whether the column-key lines (names + rule) are drawn in `view`: they're
/// on with `k`, but views whose columns live in the per-target rows drop them
/// while `i` hides those rows, since they'd label nothing.
pub fn col_keys_visible(view: ViewMode, show_col_keys: bool, show_headers: bool) -> bool {
    show_col_keys && !dialogs::columns_hidden_by_headers(view, show_headers)
}

/// Columns before the mode and name in a target row: the sort arrow's and a
/// space, with the tag letter between them where rows have one.
pub const PLAIN_LEAD_W: usize = 2;
pub const TAGGED_LEAD_W: usize = 3;

/// Width of the mode column (a space follows it), at least its key's, so that
/// names start in the same column on every row.
pub fn mode_pad_w(mode_labels: &[String]) -> usize {
    let widest = mode_labels.iter().map(|m| m.len()).max().unwrap_or(0);
    widest.max("mode".len())
}

/// Replaces the blank lead of one of several targets' rows: its sort arrow, if
/// it has one at the moment, then its tag letter if `tagged`.
pub fn lead_row_spans(
    mut spans: Vec<Span<'static>>,
    slot: usize,
    ctx: &ViewCtx,
    tagged: bool,
) -> Vec<Span<'static>> {
    if spans.is_empty() {
        return spans;
    }
    let arrow = ctx
        .sort_arrow(slot)
        .and_then(|a| a.glyph(crate::time::Instant::now(), ctx.args.ascii));
    let (r, g, b) = ctx.args.theme.target_color(slot);
    let style = Style::default()
        .fg(Color::Rgb(r, g, b))
        .add_modifier(Modifier::BOLD);
    let mut lead = arrow.unwrap_or(' ').to_string();
    if tagged {
        lead.push(slot_tag(slot));
    }
    spans.splice(0..1, [Span::styled(lead, style), Span::raw(" ")]);
    spans
}

/// The base style of a target's row: a faint background in its color while it
/// has a sort arrow.
pub fn target_row_style(slot: usize, ctx: &ViewCtx) -> Style {
    let now = crate::time::Instant::now();
    if !ctx.sort_arrow(slot).is_some_and(|a| a.showing(now)) {
        return Style::default();
    }
    let (r, g, b) = ctx.args.theme.target_color(slot);
    // Fitting a tint to a light background makes it stand out more.
    let strength = if output_colors::shows_light(&ctx.args.theme) {
        0.14
    } else {
        0.3
    };
    let faint = |c: u8| (c as f64 * strength) as u8;
    Style::default().bg(Color::Rgb(faint(r), faint(g), faint(b)))
}

pub fn trim_range_bar(spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    let mut v: Vec<_> = spans.into_iter().skip(4).collect();
    v.truncate(v.len().saturating_sub(3));
    v
}

/// Overlay the ambient cycling logo in the top-right corner of a screensaver/fullscreen
/// view when there are enough header rows (≥ 3) and terminal width to spare.
/// Call this after any screensaver draw function - it is a no-op when conditions aren't met.
pub fn render_ambient_logo(
    f: &mut Frame,
    states_len: usize,
    show_headers: bool,
    logo: &LogoAnim,
    args: &Args,
) {
    if args.ascii {
        return;
    }
    let area = f.area();
    let rows_per_target: u16 = if !show_headers { 0 } else { 1 };
    let header_rows = states_len as u16 * rows_per_target;
    if header_rows < LogoAnim::HEIGHT || area.width < LogoAnim::WIDTH + 30 {
        return;
    }
    let logo_x = area.x + area.width - LogoAnim::WIDTH;
    let logo_area = Rect::new(logo_x, area.y, LogoAnim::WIDTH, LogoAnim::HEIGHT);
    logo.render(f, logo_area, &args.theme);
}

/// Choose the best (addr_gap, col_gap) pair given a combined budget for both.
/// addr_gap is the space between the address column and the first stat (avg);
/// col_gap is the space between stat columns.
/// Tries ideal (3,2) first, falls back in priority order to (1,1) minimum.
fn pick_gaps(total: usize, cw: &ColWidths, show_drp: bool, show_dup: bool) -> (usize, usize) {
    for addr_gap in [3usize, 2, 1] {
        for col_gap in [2usize, 1] {
            if addr_gap + cw.stats_width_with_gap(col_gap, show_drp, show_dup) <= total {
                return (addr_gap, col_gap);
            }
        }
    }
    (1, 1)
}

/// Render the per-target header rows that appear at the top of every screensaver
/// mode (worm, radar, rain, …).
///
/// `chunks` is the full layout slice returned by `Layout::split`; header rows
/// are always the first `n * rows_per_target` entries.  `one_row` controls
/// whether each target gets one combined row or two separate rows.
///
/// Returns the column dialog's space-hidden mask (see `compute_space_hidden`):
/// the enabled columns the header rows had no room for. 0 while the rows are
/// hidden ('i'), since the dialog then says so for every column at once.
pub fn render_screensaver_headers(
    frame: &mut Frame,
    states: &[TargetState],
    ctx: &ViewCtx,
    chunks: &[Rect],
    one_row: bool,
    col_keys: Option<(Rect, Rect)>,
) -> u32 {
    let &ViewCtx {
        args,
        mode_labels,
        col_widths,
        shared_scale,
        log_fmt,
        sort_order,
        show_headers,
        ..
    } = ctx;
    // Single-target: match draw_fullscreen_ui - one combined row with circles and inline sparkline.
    if states.len() == 1 {
        let slot = sort_order[0];
        let state = std::slice::from_ref(&states[slot]);
        let mode_label = std::slice::from_ref(&mode_labels[slot]);
        let avail_w = if show_headers && !chunks.is_empty() {
            chunks[0].width as usize
        } else {
            col_keys.map(|(a, _)| a.width as usize).unwrap_or(80)
        };
        let fit = layout::ListFit::new(
            state,
            args,
            mode_label,
            col_widths,
            avail_w,
            col_keys.is_some(),
            PLAIN_LEAD_W,
        );
        if let Some(areas) = col_keys {
            layout::render_list_keys(frame, areas, state, args, col_widths, &fit, shared_scale);
        }
        if show_headers && !chunks.is_empty() {
            let hostname = args.theme.hostname;
            let line =
                layout::fit_row_line(&state[0], &mode_label[0], hostname, ctx, &fit, log_fmt);
            let line = truncate_line(line, chunks[0].width as usize);
            frame.render_widget(Paragraph::new(line), chunks[0]);
        }
        return if show_headers { fit.space_hidden } else { 0 };
    }

    let terminal_w = col_keys
        .map(|(a, _)| a.width as usize)
        .or_else(|| chunks.first().map(|c| c.width as usize))
        .unwrap_or(80);
    if !one_row {
        return render_two_row_headers(frame, states, ctx, chunks, terminal_w, col_keys);
    }
    let fit = layout::ListFit::new(
        states,
        args,
        mode_labels,
        col_widths,
        terminal_w,
        col_keys.is_some(),
        TAGGED_LEAD_W,
    );
    if let Some(areas) = col_keys {
        layout::render_list_keys(frame, areas, states, args, col_widths, &fit, shared_scale);
    }
    if !show_headers {
        return 0;
    }
    layout::render_multi_header_rows(frame, chunks, states, ctx, &fit);
    fit.space_hidden
}

/// Screensaver headers with two rows per target: the name/address line, then
/// the status badge and stats under it, using the full width. Returns the
/// space-hidden mask, as `render_screensaver_headers` does.
fn render_two_row_headers(
    frame: &mut Frame,
    states: &[TargetState],
    ctx: &ViewCtx,
    chunks: &[Rect],
    terminal_w: usize,
    col_keys: Option<(Rect, Rect)>,
) -> u32 {
    let &ViewCtx {
        args,
        col_widths,
        shared_scale,
        sort_order,
        show_headers,
        ..
    } = ctx;
    let show_drp = true;
    let show_dup = show_dups_any(states, args);
    let shows = |stat| args.extra_stats.contains(&stat);
    let RowFit {
        circles_w,
        gauge_w,
        bar_w,
        stats_avail,
        cw: effective_cw,
    } = fit_row(
        col_widths,
        terminal_w,
        shows(ExtraStat::Recent),
        shows(ExtraStat::Gauge),
        shows(ExtraStat::Bar),
        show_drp,
        show_dup,
    );
    let gap = if effective_cw.stats_width_with_gap(2, show_drp, show_dup) <= stats_avail {
        2
    } else {
        1
    };

    if let Some(areas) = col_keys {
        let widths = (circles_w, gauge_w, bar_w, gap);
        render_two_row_keys(
            frame,
            areas,
            states,
            ctx,
            &effective_cw,
            widths,
            (show_drp, show_dup),
        );
    }

    if !show_headers {
        return 0;
    }

    for (row, &slot) in sort_order.iter().enumerate() {
        let state = &states[slot];
        let post_badge = layout::row_post_badge(
            state,
            args,
            &effective_cw,
            (circles_w, gauge_w, bar_w),
            shared_scale,
            col_keys.is_some(),
        );
        // ── Header row ────────────────────────────────────────────────────────
        let header = two_row_header_line(state, slot, row, chunks[row * 2].width, ctx);
        let row_style = target_row_style(slot, ctx);
        frame.render_widget(Paragraph::new(header).style(row_style), chunks[row * 2]);

        // ── Stats row ─────────────────────────────────────────────────────────
        let stats_line = two_row_stats_line(
            state,
            post_badge,
            &effective_cw,
            gap,
            (show_drp, show_dup),
            ctx,
        );
        frame.render_widget(
            Paragraph::new(truncate_line(
                stats_line,
                chunks[row * 2 + 1].width as usize,
            ))
            .style(row_style),
            chunks[row * 2 + 1],
        );
    }
    compute_space_hidden(
        &effective_cw,
        shows(ExtraStat::Recent),
        circles_w,
        stats_avail,
        gap,
        show_drp,
        show_dup,
    )
}

/// The first row of a two-row screensaver header, for the target in `slot`
/// drawn at display row `row`: mode badge, name and address, `w` wide.
fn two_row_header_line(
    state: &TargetState,
    slot: usize,
    row: usize,
    w: u16,
    ctx: &ViewCtx,
) -> Line<'static> {
    let &ViewCtx {
        args,
        mode_labels,
        log_fmt,
        tick,
        ..
    } = ctx;
    let (cr, cg, cb) = args.theme.target_color(slot);
    let opts = widgets::HeaderLineOpts {
        is_multi: true,
        mode_label: &mode_labels[slot],
        log_fmt: if row == 0 { log_fmt } else { "" },
        tick_count: tick,
        label_color: Some(Color::Rgb(cr, cg, cb)),
        show_mode_badge: mode_badge_visible(&args.column_vis, mode_labels),
        badge_pad_w: mode_pad_w(mode_labels),
        max_width: w,
        show_trailing_trend: false,
        show_ip_changes: args.column_vis.show_resolve(),
    };
    let header = widgets::build_header_line(state, args, &opts);
    let header = Line::from(lead_row_spans(header.spans, slot, ctx, true));
    truncate_line(header, w as usize)
}

/// The second row of a two-row screensaver header: status badge, then
/// `post_badge`, then the stats.
fn two_row_stats_line(
    state: &TargetState,
    post_badge: Vec<Span<'static>>,
    effective_cw: &ColWidths,
    gap: usize,
    (show_drp, show_dup): (bool, bool),
    ctx: &ViewCtx,
) -> Line<'static> {
    let &ViewCtx {
        args,
        shared_scale,
        tick,
        ..
    } = ctx;
    let mut spans: Vec<Span<'static>> = Vec::new();
    spans.extend(widgets::build_status_badge_spans(
        state,
        tick,
        &args.theme,
        args.ascii,
    ));
    spans.extend(post_badge);
    let opts = widgets::StatsLineOpts {
        ascii: args.ascii,
        stats_window: args.is_window(),
        shared_scale,
        cw: effective_cw,
        show_range: false,
        show_status_badge: false,
        show_current_rtt: false,
        theme: &args.theme,
        show_drp,
        show_dup,
        tick,
        gap,
        verbose_labels: false,
        interval_ms: args.interval,
        graph_interval_ms: args.graph_interval,
    };
    let tail = widgets::build_stats_line(state, &opts);
    spans.extend(tail.spans);
    Line::from(spans)
}

/// Column keys over a two-row screensaver header's stats rows, which start at
/// the status badge.
fn render_two_row_keys(
    frame: &mut Frame,
    (hdr_area, rule_area): (Rect, Rect),
    states: &[TargetState],
    ctx: &ViewCtx,
    effective_cw: &ColWidths,
    (circles_w, gauge_w, bar_w, gap): (usize, usize, usize, usize),
    (show_drp, show_dup): (bool, bool),
) {
    let &ViewCtx {
        args, shared_scale, ..
    } = ctx;
    let anim_state = states.iter().find(|s| s.scale_anim.is_some());
    let (inline_range_label, inline_range_spans) =
        widgets::inline_range_key(anim_state, shared_scale, bar_w, args.ascii, &args.theme);
    let pfx = widgets::KeysPrefix {
        lead: 0,
        probe: 0,
        name: 0,
        addr: 0,
        trailer: 0,
        resolve: 0,
        status: STATUS_BADGE_W,
        pings_gap: if circles_w > 0 { 1 } else { 0 },
        pings: circles_w,
        gauge_spans: widgets::gauge_key(anim_state, shared_scale, gauge_w, args.ascii, &args.theme),
        inline_range_w: if bar_w > 0 { 1 + bar_w } else { 0 },
        inline_range_label,
        inline_range_spans,
    };
    let hdr = widgets::build_stats_keys_line(
        &pfx,
        effective_cw,
        gap,
        true,
        show_drp,
        show_dup,
        args.ascii,
    );
    widgets::render_col_key_rule(frame, hdr, hdr_area, rule_area, args.ascii, &args.theme);
}

/// Decimals shown in the RTT-scale stat columns, chosen once for the whole table
/// so that a column never mixes precisions and one probe can't change them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatPrecision {
    /// rtt, avg, mtr, srtt and the percentiles.
    pub rtt: usize,
}

impl StatPrecision {
    /// Whole numbers, unless most targets are fast: 1 decimal when the typical
    /// target is under 10 ms, 2 when it's under 1 ms. `prev` is the precision
    /// on screen: decimals are only given up 50% above those limits, so a target
    /// sitting at one doesn't switch them on and off.
    ///
    /// Judged by each target's median RTT, which a lone spike doesn't move.
    pub fn choose(states: &[TargetState], stats_window: bool, prev: Option<Self>) -> Self {
        let mut typical: Vec<f64> = states
            .iter()
            .filter(|s| !s.waiting)
            .map(|s| {
                if stats_window {
                    s.win_median()
                } else {
                    s.life_median()
                }
            })
            .filter(|&ms| ms > 0.0)
            .collect();
        if typical.is_empty() {
            return prev.unwrap_or_default();
        }
        typical.sort_by(f64::total_cmp);
        // The upper median, so that a tie between fast and slow isn't "most".
        let ms = typical[typical.len() / 2];
        let shown = prev.map_or(0, |p| p.rtt);
        let limit = |decimals: usize, ms: f64| if shown >= decimals { ms * 1.5 } else { ms };
        let rtt = if ms < limit(2, 1.0) {
            2
        } else if ms < limit(1, 10.0) {
            1
        } else {
            0
        };
        StatPrecision { rtt }
    }

    /// Decimals for jitter and std, which are small enough to always need one.
    pub fn spread(self) -> usize {
        self.rtt.max(1)
    }

    /// Decimals for an extra RTT-scale column.
    fn decimals(self, stat: &ExtraStat) -> usize {
        match stat {
            ExtraStat::Std => self.spread(),
            _ => self.rtt,
        }
    }
}

/// Per-column width info for an RTT-scale stat, supporting optional decimal alignment.
/// When `frac_w > 0` the column is rendered with the decimal point pinned at a fixed
/// column (integer part right-aligned in `int_w`, fractional part left-aligned in
/// `frac_w`).  When `frac_w == 0` the value is right-aligned compactly in `compact`.
#[derive(Clone, Debug, PartialEq)]
pub struct RttColWidth {
    pub decimals: usize, // precision of every value in the column
    pub compact: usize,  // max fmt_rtt_dec().len() across all targets
    pub int_w: usize,    // max integer-part character count
    pub frac_w: usize,   // max fractional-part width (includes '.'); 0 = compact mode
}

impl RttColWidth {
    /// An empty column `compact` wide, one integer digit, no fraction, for
    /// values shown with `decimals`.
    fn at_least(compact: usize, decimals: usize) -> Self {
        RttColWidth {
            decimals,
            compact,
            int_w: 1,
            frac_w: 0,
        }
    }

    /// Widens the column to fit the value `ms`.
    fn fit(&mut self, ms: f64) {
        let sv = fmt_rtt_dec(ms, self.decimals);
        self.compact = self.compact.max(sv.len());
        let (i, f) = rtt_split(&sv);
        self.int_w = self.int_w.max(i);
        self.frac_w = self.frac_w.max(f);
    }

    /// Total rendered width under the current alignment mode.
    pub fn active_w(&self) -> usize {
        if self.frac_w > 0 {
            self.int_w + self.frac_w
        } else {
            self.compact
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ColWidths {
    pub precision: StatPrecision,
    pub name_w: usize, // max custom label width; 0 = no targets have custom labels (column hidden)
    pub label: usize,  // address/host column width
    pub rtt: RttColWidth,
    pub jitter: RttColWidth,  // default column: mean jitter
    pub drp: usize,           // width of "N/D" drop ratio string
    pub dup: usize,           // width of formatted dup count
    pub range_compact: usize, // max fmt_rtt_nodec() width for min/max values
    // Optional extra stat columns (None = not requested via --columns)
    pub mtr: Option<RttColWidth>,
    pub std: Option<RttColWidth>,
    pub p01: Option<RttColWidth>,
    pub p10: Option<RttColWidth>,
    pub p50: Option<RttColWidth>,
    pub p95: Option<RttColWidth>,
    pub p99: Option<RttColWidth>,
    pub cv: Option<usize>, // max width of fmt_cv() string, e.g. "12.3%"
    pub srtt: Option<RttColWidth>,
    pub seen: Option<usize>,    // max width of fmt_since(last_up), e.g. "12m"
    pub lost: Option<usize>,    // max width of fmt_since(last_drop_at), e.g. "3h"
    pub status: Option<usize>,  // max width of probe_status_text(), e.g. "ok · no loss for 30s"
    pub lately: Option<usize>,  // max width of probe_quality_cell() text, e.g. "degraded↗"
    pub quality: Option<usize>, // max width of quality_cell() text, e.g. "struggling"
    pub jitpct: Option<usize>,  // max width of fmt_jitpct() string, e.g. "61%"
    pub loss: Option<usize>,    // max width of fmt_loss_col() string, e.g. "0.25%"
    pub events: Option<usize>,  // fixed: max(header, EVENTS_CELL_W)
    pub stat_order: Vec<ExtraStat>, // display order of active extra stat columns
    pub hidden_base_stats: Vec<BaseStat>, // base stats the user has hidden at runtime
    /// Extra columns removed by `fit_row`/`fit_budget` because the row was too
    /// narrow - reported as space-hidden in the 'c' dialog.
    pub space_dropped: Vec<ExtraStat>,
}

impl ColWidths {
    /// Total character width of the stats section with a given inter-item gap size.
    /// gap=1 → single space between items; gap=2 → double space.
    /// Each item is: gap + sym(1) + value.  Range is: gap + sym(1) + min + "-"(1) + max.
    /// drp: always shown; gap + sym(1) + ratio(drp).
    /// dup: conditional; gap + sym(1) + count + " "(1) + pct(4).
    pub fn stats_width_with_gap(&self, gap: usize, show_drp: bool, show_dup: bool) -> usize {
        let r = self.rtt.active_w();
        let j = self.jitter.active_w();
        let rng = self.range_compact;
        let hide = |b: BaseStat| self.hidden_base_stats.contains(&b);
        let base = STATUS_BADGE_W
            + r
            + if hide(BaseStat::Avg) { 0 } else { r + gap + 1 }
            + if hide(BaseStat::Range) {
                0
            } else {
                2 * rng + gap + 2
            }
            + if hide(BaseStat::Jitter) {
                0
            } else {
                j + gap + 1
            };
        let extras = self.mtr.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.std.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.p01.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.p10.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.p50.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.p95.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.p99.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.cv.map_or(0, |w| w + gap + 1)
            + self.srtt.as_ref().map_or(0, |c| c.active_w() + gap + 1)
            + self.seen.map_or(0, |w| w + gap + 1)
            + self.lost.map_or(0, |w| w + gap + 1)
            + self.status.map_or(0, |w| w + gap + 1)
            + self.lately.map_or(0, |w| w + gap + 1)
            + self.quality.map_or(0, |w| w + gap + 1)
            + self.jitpct.map_or(0, |w| w + gap + 1)
            + self.loss.map_or(0, |w| w + gap + 1)
            + self.events.map_or(0, |w| w + 1); // lead cell before rtt, no gap
        let show_drops = show_drp && !hide(BaseStat::Drops);
        base + extras
            + if show_drops { self.drp + gap + 1 } else { 0 }
            + if show_dup { self.dup + gap + 6 } else { 0 }
    }

    /// Stats width with single-space gaps (used for decimal-alignment budget trimming).
    pub fn stats_width(&self, show_drp: bool, show_dup: bool) -> usize {
        self.stats_width_with_gap(1, show_drp, show_dup)
    }

    /// Return a clone with decimal alignment dropped on rightmost columns first
    /// until the stats section fits within `budget` characters.
    /// Strips extra stat columns in reverse display order, then jitter, then rtt.
    pub fn with_budget(&self, budget: usize, show_drp: bool, show_dup: bool) -> ColWidths {
        let mut cw = self.clone();
        loop {
            if cw.stats_width(show_drp, show_dup) <= budget {
                break;
            }
            // Strip optional extras right-to-left (reverse of display order), then base cols.
            let order = cw.stat_order.clone();
            let mut stripped = false;
            for stat in order.iter().rev() {
                match stat {
                    ExtraStat::Mtr => {
                        if let Some(ref mut c) = cw.mtr {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::Std => {
                        if let Some(ref mut c) = cw.std {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::P01 => {
                        if let Some(ref mut c) = cw.p01 {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::P10 => {
                        if let Some(ref mut c) = cw.p10 {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::P50 => {
                        if let Some(ref mut c) = cw.p50 {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::P95 => {
                        if let Some(ref mut c) = cw.p95 {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::P99 => {
                        if let Some(ref mut c) = cw.p99 {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    ExtraStat::Srtt => {
                        if let Some(ref mut c) = cw.srtt {
                            if c.frac_w > 0 {
                                c.frac_w = 0;
                                stripped = true;
                                break;
                            }
                        }
                    }
                    _ => {} // Cv/Jitpct/Loss/Seen/Lost/Status have no frac_w; All/Default/None never appear
                }
            }
            if stripped {
                continue;
            }
            if cw.jitter.frac_w > 0 {
                cw.jitter.frac_w = 0;
                continue;
            }
            if cw.rtt.frac_w > 0 {
                cw.rtt.frac_w = 0;
                continue;
            }
            break;
        }
        cw
    }

    /// Removes one extra column (sets its width to None) and records it in
    /// `space_dropped`. Returns false if it wasn't shown or can't be dropped
    /// (events has a fixed lead slot; recent/bar are sized by `fit_row`).
    pub fn drop_extra(&mut self, stat: &ExtraStat) -> bool {
        let dropped = match stat {
            ExtraStat::Mtr => self.mtr.take().is_some(),
            ExtraStat::Std => self.std.take().is_some(),
            ExtraStat::P01 => self.p01.take().is_some(),
            ExtraStat::P10 => self.p10.take().is_some(),
            ExtraStat::P50 => self.p50.take().is_some(),
            ExtraStat::P95 => self.p95.take().is_some(),
            ExtraStat::P99 => self.p99.take().is_some(),
            ExtraStat::Cv => self.cv.take().is_some(),
            ExtraStat::Srtt => self.srtt.take().is_some(),
            ExtraStat::Seen => self.seen.take().is_some(),
            ExtraStat::Lost => self.lost.take().is_some(),
            ExtraStat::Status => self.status.take().is_some(),
            ExtraStat::Lately => self.lately.take().is_some(),
            ExtraStat::Quality => self.quality.take().is_some(),
            ExtraStat::Jitpct => self.jitpct.take().is_some(),
            ExtraStat::Loss => self.loss.take().is_some(),
            _ => false,
        };
        if dropped {
            self.space_dropped.push(stat.clone());
        }
        dropped
    }

    /// Like `with_budget`, but for single-line rows: once decimal alignment is
    /// gone, whole extra columns are dropped so a column is either shown complete
    /// or not at all (never clipped mid-word). Extras are kept greedily in display
    /// order: an earlier column wins when it fits, and when it doesn't, a narrower
    /// later column may still take the space instead of leaving it empty.
    pub fn fit_budget(&self, budget: usize, show_drp: bool, show_dup: bool) -> ColWidths {
        let full = self.with_budget(budget, show_drp, show_dup);
        if full.stats_width(show_drp, show_dup) <= budget {
            return full;
        }
        let order = full.stat_order.clone();
        let mut rejected: Vec<&ExtraStat> = Vec::new();
        for (i, stat) in order.iter().enumerate() {
            // Keep everything accepted so far plus `stat`; drop rejected and undecided.
            let mut trial = full.clone();
            for s in rejected.iter().copied().chain(order[i + 1..].iter()) {
                trial.drop_extra(s);
            }
            if trial.stats_width(show_drp, show_dup) > budget {
                rejected.push(stat);
            }
        }
        let mut cw = full;
        for s in rejected {
            cw.drop_extra(s);
        }
        cw
    }
}

/// Widths for one single-line target row: sparkline, gauge, range bar, and the stats budget.
pub struct RowFit {
    pub circles_w: usize,   // recent sparkline cells (0 = hidden)
    pub gauge_w: usize,     // gauge cells (0 = hidden)
    pub bar_w: usize,       // range bar cells (0 = hidden)
    pub stats_avail: usize, // width left for the stats section
    pub cw: ColWidths,      // effective widths, fitted to `stats_avail`
}

const ROW_BAR_MIN: usize = 15;
const ROW_BAR_MAX: usize = 25;
const ROW_GAUGE_MIN: usize = 10;
const ROW_GAUGE_MAX: usize = 20;

fn row_split(
    cw: &ColWidths,
    extra: usize,
    show_recent: bool,
    show_bar: bool,
    show_drp: bool,
    show_dup: bool,
) -> (usize, usize, usize) {
    let ideal_stats_w = cw.stats_width_with_gap(2, show_drp, show_dup);
    let bar_reserve = if show_bar { 1 + ROW_BAR_MIN } else { 0 };
    let space_for_spark = extra.saturating_sub(ideal_stats_w + bar_reserve);
    let circles_w = if show_recent {
        let b = space_for_spark.saturating_sub(1);
        if b >= widgets::TARGET_SPARK_MIN {
            b.min(widgets::TARGET_SPARK_W)
        } else {
            0
        }
    } else {
        0
    };
    let after_spark = extra.saturating_sub(if circles_w > 0 { 1 + circles_w } else { 0 });
    let bar_w = if !show_bar {
        0
    } else if after_spark > ideal_stats_w {
        (after_spark - ideal_stats_w).clamp(ROW_BAR_MIN, ROW_BAR_MAX)
    } else {
        ROW_BAR_MIN
    };
    let stats_avail = after_spark.saturating_sub(if bar_w > 0 { 1 + bar_w } else { 0 });
    (circles_w, bar_w, stats_avail)
}

/// Lays out a single-line target row within `extra` columns, as `fit_row_bar`
/// does, with the gauge where there's room for it: it takes precedence over the
/// extra stat columns, but not over the sparkline, range bar or base stats.
/// Left out for lack of room, it's listed in the widths' `space_dropped`.
pub fn fit_row(
    col_widths: &ColWidths,
    extra: usize,
    show_recent: bool,
    show_gauge: bool,
    show_bar: bool,
    show_drp: bool,
    show_dup: bool,
) -> RowFit {
    let fit = |w| fit_row_bar(col_widths, w, show_recent, show_bar, show_drp, show_dup);
    let mut without = fit(extra);
    if !show_gauge {
        return without;
    }
    let mut with = fit(extra.saturating_sub(1 + ROW_GAUGE_MIN));
    if with.cw.stats_width(show_drp, show_dup) > with.stats_avail
        || (with.circles_w == 0 && without.circles_w > 0)
    {
        without.cw.space_dropped.push(ExtraStat::Gauge);
        return without;
    }
    // Widen it into whatever the stats leave blank at their 2-space gaps.
    let stats_w = with.cw.stats_width_with_gap(2, show_drp, show_dup);
    let grow = with
        .stats_avail
        .saturating_sub(stats_w)
        .min(ROW_GAUGE_MAX - ROW_GAUGE_MIN);
    with.gauge_w = ROW_GAUGE_MIN + grow;
    with.stats_avail -= grow;
    with
}

/// Lays out a single-line target row within `extra` columns (after the identity
/// prefix). Priority: base stats and evt, then the range bar (min width), then
/// the recent sparkline, then extra stat columns. Trailing extras give way when
/// that lets the sparkline appear; any that still don't fit are dropped whole.
fn fit_row_bar(
    col_widths: &ColWidths,
    extra: usize,
    show_recent: bool,
    show_bar: bool,
    show_drp: bool,
    show_dup: bool,
) -> RowFit {
    let mut cw = col_widths.clone();
    let (mut circles_w, mut bar_w, mut stats_avail) =
        row_split(&cw, extra, show_recent, show_bar, show_drp, show_dup);
    if show_recent && circles_w == 0 {
        let mut trial = cw.clone();
        for stat in col_widths.stat_order.iter().rev() {
            if !trial.drop_extra(stat) {
                continue;
            }
            let (c, b, a) = row_split(&trial, extra, show_recent, show_bar, show_drp, show_dup);
            if c > 0 {
                cw = trial;
                (circles_w, bar_w, stats_avail) = (c, b, a);
                break;
            }
        }
    }
    let cw = cw.fit_budget(stats_avail, show_drp, show_dup);
    // The columns were packed at 1-space gaps. If 2-space gaps come up only a
    // little short, take the difference from the range bar and then the
    // sparkline (never below their minimums) rather than leave the slack blank.
    let w2 = cw.stats_width_with_gap(2, show_drp, show_dup);
    if w2 > stats_avail && cw.stats_width(show_drp, show_dup) <= stats_avail {
        let need = w2 - stats_avail;
        let from_bar = if bar_w > 0 {
            bar_w - ROW_BAR_MIN.min(bar_w)
        } else {
            0
        };
        let from_spark = if circles_w > 0 {
            circles_w - widgets::TARGET_SPARK_MIN.min(circles_w)
        } else {
            0
        };
        if from_bar + from_spark >= need {
            let take_bar = from_bar.min(need);
            bar_w -= take_bar;
            circles_w -= need - take_bar;
            stats_avail += need;
        }
    }
    RowFit {
        circles_w,
        gauge_w: 0,
        bar_w,
        stats_avail,
        cw,
    }
}

impl ColWidths {}

fn rtt_split(s: &str) -> (usize, usize) {
    if let Some(dot) = s.find('.') {
        (dot, s.len() - dot)
    } else {
        (s.len(), 0)
    }
}

/// Width of the ip-changes (resolve counter) slot: glyph, number and a trailing
/// space. 0 = column absent. Two digits at least, which keeps the "res"
/// column-key label from colliding with "up".
pub fn ip_changes_slot_width(show: bool, max_chg: u32) -> usize {
    if show {
        2 + max_chg.to_string().len().max(2)
    } else {
        0
    }
}

/// Whether the mode badge column shows: as forced, else only if it tells
/// targets apart. A lone target's shows unless it's plain icmp, and a port the
/// user asked for keeps it, as that's where ports go.
pub fn mode_badge_visible(vis: &crate::cli::ColumnVis, mode_labels: &[String]) -> bool {
    vis.mode.unwrap_or_else(|| match mode_labels {
        [] => false,
        [only] => only != "icmp",
        [first, rest @ ..] => {
            rest.iter().any(|m| m != first) || (vis.port == Some(true) && first.contains(':'))
        }
    })
}

/// Returns a bitmask (one bit per dialog row index 0–22) where a set bit means
/// the column is enabled but not currently rendered because the terminal is too narrow.
/// Bits 0–4 (identity) are always 0 after the min_size check.
/// Bits 5–8 = base stats; 9–19 = extra numerical stats (18 = seen, 19 = lost).
/// Bit 20 = recent sparkline (set when `show_recent && circles_w == 0`).
/// Bit 21 = bar (always 0; bar gets its own allocation before `stats_avail`).
/// Bit 22 = status (the probe/uptime summary text column - appended last in
/// `EXTRA_STAT_ALL` so it doesn't renumber 20/21 above).
/// Bit 28 = gauge (set when `fit_row` left it out).
///
/// Pass `effective_cw` (after `with_budget`) and the same `gap` and `show_*` flags
/// used when rendering, so the simulation matches the actual render path.
pub fn compute_space_hidden(
    cw: &ColWidths,
    show_recent: bool,
    circles_w: usize,
    stats_avail: usize,
    gap: usize,
    show_drp: bool,
    show_dup: bool,
) -> u32 {
    let mut mask = 0u32;
    let hide_b = |b: &BaseStat| cw.hidden_base_stats.contains(b);
    // Simulate left-to-right accumulation in actual rendering order:
    // status_badge + evt + current_rtt → avg → range → jitter → drops → dup → extras.
    let mut used = STATUS_BADGE_W + cw.rtt.active_w();
    macro_rules! check {
        ($bit:expr, $w:expr) => {{
            let w = $w;
            if used + w > stats_avail {
                mask |= 1 << $bit;
            }
            used += w;
        }};
    }
    // evt sits between the status badge and the current rtt.
    if let Some(w) = cw.events {
        check!(26u32, 1 + w);
    }
    if !hide_b(&BaseStat::Avg) {
        check!(5u32, gap + 1 + cw.rtt.active_w());
    }
    if !hide_b(&BaseStat::Range) {
        check!(6u32, gap + 2 + 2 * cw.range_compact);
    }
    if !hide_b(&BaseStat::Jitter) {
        check!(7u32, gap + 1 + cw.jitter.active_w());
    }
    if show_drp && !hide_b(&BaseStat::Drops) {
        check!(8u32, gap + 1 + cw.drp);
    }
    if show_dup {
        used += gap + 6 + cw.dup;
    } // dup has no dialog row but consumes space
    for stat in &cw.stat_order {
        let (bit, w_opt): (u32, Option<usize>) = match stat {
            ExtraStat::Mtr => (9, cw.mtr.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::Std => (10, cw.std.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::P01 => (11, cw.p01.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::P10 => (12, cw.p10.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::P50 => (13, cw.p50.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::P95 => (14, cw.p95.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::P99 => (15, cw.p99.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::Cv => (16, cw.cv.map(|w| gap + 1 + w)),
            ExtraStat::Srtt => (17, cw.srtt.as_ref().map(|c| gap + 1 + c.active_w())),
            ExtraStat::Seen => (18, cw.seen.map(|w| gap + 1 + w)),
            ExtraStat::Lost => (19, cw.lost.map(|w| gap + 1 + w)),
            ExtraStat::Status => (22, cw.status.map(|w| gap + 1 + w)),
            ExtraStat::Lately => (27, cw.lately.map(|w| gap + 1 + w)),
            ExtraStat::Quality => (23, cw.quality.map(|w| gap + 1 + w)),
            ExtraStat::Jitpct => (24, cw.jitpct.map(|w| gap + 1 + w)),
            ExtraStat::Loss => (25, cw.loss.map(|w| gap + 1 + w)),
            _ => continue,
        };
        if let Some(w) = w_opt {
            check!(bit, w);
        }
    }
    for stat in &cw.space_dropped {
        if let Some(bit) = extra_stat_bit(stat) {
            mask |= 1 << bit;
        }
    }
    if show_recent && circles_w == 0 {
        mask |= 1 << 20;
    }
    mask
}

/// Dialog row bit for an extra stat column (see `compute_space_hidden`).
pub(crate) fn extra_stat_bit(stat: &ExtraStat) -> Option<u32> {
    Some(match stat {
        ExtraStat::Mtr => 9,
        ExtraStat::Std => 10,
        ExtraStat::P01 => 11,
        ExtraStat::P10 => 12,
        ExtraStat::P50 => 13,
        ExtraStat::P95 => 14,
        ExtraStat::P99 => 15,
        ExtraStat::Cv => 16,
        ExtraStat::Srtt => 17,
        ExtraStat::Seen => 18,
        ExtraStat::Lost => 19,
        ExtraStat::Recent => 20,
        ExtraStat::Bar => 21,
        ExtraStat::Status => 22,
        ExtraStat::Quality => 23,
        ExtraStat::Jitpct => 24,
        ExtraStat::Loss => 25,
        ExtraStat::Events => 26,
        ExtraStat::Lately => 27,
        ExtraStat::Gauge => 28,
        _ => return None,
    })
}

/// Returns a bitmask (one bit per dialog row index 0–20) where a set bit means
/// the column is enabled but currently has no data to display across all targets.
/// Bit 4 (resolve): set when no target's address has changed.
/// Bits 5–7 = avg/range/jitter (set when the window is empty).
/// Bit 8 = drops (set when no drops have occurred in the rolling window).
/// Bits 9–19 = extra numerical stats (stat-specific checks; 19 = last).
/// Bits 20–21 = recent/bar (set when no target has any history).
pub fn compute_no_data(
    states: &[TargetState],
    extras: &[ExtraStat],
    hidden_base: &[BaseStat],
) -> u32 {
    if states.is_empty() {
        return 0;
    }
    let mut mask = 0u32;
    let want = |e: &ExtraStat| extras.contains(e);
    let hide_b = |b: &BaseStat| hidden_base.contains(b);

    let any_window = states.iter().any(|s| !s.window.is_empty());
    let any_window2 = states.iter().any(|s| s.window.len() >= 2);
    let any_history = states.iter().any(|s| !s.history.is_empty());
    let any_mtr = states.iter().any(|s| s.win_mtr().is_some());
    let any_srtt = states.iter().any(|s| s.srtt > 0.0);
    let any_cv = states.iter().any(|s| s.win_cv() > 0.0);
    let any_seen = states.iter().any(|s| s.last_up.is_some());
    let any_lost = states.iter().any(|s| s.last_drop_at.is_some());
    let any_resolve = states.iter().any(|s| s.ip_changes > 0);
    let any_drops = states.iter().any(|s| s.win_drops > 0);

    if !any_resolve {
        mask |= 1 << 4;
    }

    if !hide_b(&BaseStat::Avg) && !any_window {
        mask |= 1 << 5;
    }
    if !hide_b(&BaseStat::Range) && !any_window {
        mask |= 1 << 6;
    }
    if !hide_b(&BaseStat::Jitter) && !any_window {
        mask |= 1 << 7;
    }
    // Drops: "no data" means no drops in the rolling window, not just window-empty.
    if !hide_b(&BaseStat::Drops) && !any_drops {
        mask |= 1 << 8;
    }

    if want(&ExtraStat::Mtr) && !any_mtr {
        mask |= 1 << 9;
    }
    if want(&ExtraStat::Std) && !any_window2 {
        mask |= 1 << 10;
    }
    let any_life_rtts = states.iter().any(|s| s.has_life_rtts());
    if want(&ExtraStat::P01) && !any_window && !any_life_rtts {
        mask |= 1 << 11;
    }
    if want(&ExtraStat::P10) && !any_window && !any_life_rtts {
        mask |= 1 << 12;
    }
    if want(&ExtraStat::P50) && !any_window && !any_life_rtts {
        mask |= 1 << 13;
    }
    if want(&ExtraStat::P95) && !any_window && !any_life_rtts {
        mask |= 1 << 14;
    }
    if want(&ExtraStat::P99) && !any_window && !any_life_rtts {
        mask |= 1 << 15;
    }
    if want(&ExtraStat::Cv) && !any_cv {
        mask |= 1 << 16;
    }
    if want(&ExtraStat::Srtt) && !any_srtt {
        mask |= 1 << 17;
    }
    if want(&ExtraStat::Seen) && !any_seen {
        mask |= 1 << 18;
    }
    if want(&ExtraStat::Lost) && !any_lost {
        mask |= 1 << 19;
    }

    if want(&ExtraStat::Recent) && !any_history {
        mask |= 1 << 20;
    }
    if want(&ExtraStat::Bar) && !any_history {
        mask |= 1 << 21;
    }
    if want(&ExtraStat::Gauge) && !any_history {
        mask |= 1 << 28;
    }
    let any_graded = states
        .iter()
        .any(|s| probe_quality_cell(s) != QualityCell::NoData);
    if want(&ExtraStat::Lately) && !any_graded {
        mask |= 1 << 27;
    }
    let any_quality = states
        .iter()
        .any(|s| [true, false].map(|w| quality_cell(s, w)) != [QualityCell::NoData; 2]);
    if want(&ExtraStat::Quality) && !any_quality {
        mask |= 1 << 23;
    }
    let any_jitpct = states
        .iter()
        .any(|s| s.win_jitter_pct().is_some() || s.life_jitter_pct().is_some());
    if want(&ExtraStat::Jitpct) && !any_jitpct {
        mask |= 1 << 24;
    }
    let any_sent = states.iter().any(|s| s.total_sent > 0);
    if want(&ExtraStat::Loss) && !any_sent {
        mask |= 1 << 25;
    }
    if want(&ExtraStat::Events) && !any_history {
        mask |= 1 << 26;
    }

    mask
}

/// `compute_col_widths_at` the precision `states` call for, whatever is on
/// screen now.
pub fn compute_col_widths(
    states: &[TargetState],
    stats_window: bool,
    extras: &[ExtraStat],
    hidden_base: &[BaseStat],
    prefer_v6: bool,
    vis: &crate::cli::ColumnVis,
    interval_ms: u64,
) -> ColWidths {
    compute_col_widths_at(
        StatPrecision::choose(states, stats_window, None),
        states,
        stats_window,
        extras,
        hidden_base,
        prefer_v6,
        vis,
        interval_ms,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compute_col_widths_at(
    precision: StatPrecision,
    states: &[TargetState],
    stats_window: bool,
    extras: &[ExtraStat],
    hidden_base: &[BaseStat],
    prefer_v6: bool,
    vis: &crate::cli::ColumnVis,
    interval_ms: u64,
) -> ColWidths {
    let want = |e: &ExtraStat| extras.contains(e);
    let w = stats_window;
    let (name_w, label) = identity_col_widths(states, prefer_v6, vis);
    // Waiting targets have no stats yet, so they don't widen the stat columns.
    let live: Vec<&TargetState> = states.iter().filter(|s| !s.waiting).collect();

    let (rtt, jitter, drp, dup, range_compact) = base_col_widths(&live, w, precision);

    // An RTT-scale extra column: the widest of its values, when it's enabled.
    let rtt_extra = |stat: ExtraStat, value: &dyn Fn(&TargetState) -> Option<f64>| {
        want(&stat).then(|| {
            let mut col = RttColWidth::at_least(3, precision.decimals(&stat));
            for v in live.iter().filter_map(|s| value(s)) {
                col.fit(v);
            }
            col
        })
    };
    // A percentile only has a value once there are samples to take it from.
    let pct = |s: &TargetState, win: fn(&TargetState) -> f64, life: fn(&TargetState) -> f64| {
        if w && !s.window.is_empty() {
            Some(win(s))
        } else if !w && s.has_life_rtts() {
            Some(life(s))
        } else {
            None
        }
    };
    // A text extra column: at least `min`, else its widest cell.
    let text_extra = |stat: ExtraStat, min: usize, cell_w: &dyn Fn(&TargetState) -> usize| {
        want(&stat).then(|| live.iter().map(|s| cell_w(s)).fold(min, usize::max))
    };
    let now = Instant::now();
    ColWidths {
        precision,
        name_w,
        label,
        rtt,
        jitter,
        drp,
        dup,
        range_compact,
        mtr: rtt_extra(ExtraStat::Mtr, &|s| {
            if w {
                s.win_mtr()
            } else {
                s.life_mtr()
            }
        }),
        std: rtt_extra(ExtraStat::Std, &|s| {
            Some(if w { s.win_stddev() } else { s.life_stddev() })
        }),
        p01: rtt_extra(ExtraStat::P01, &|s| {
            pct(s, TargetState::win_p01, TargetState::life_p01)
        }),
        p10: rtt_extra(ExtraStat::P10, &|s| {
            pct(s, TargetState::win_p10, TargetState::life_p10)
        }),
        p50: rtt_extra(ExtraStat::P50, &|s| {
            pct(s, TargetState::win_median, TargetState::life_median)
        }),
        p95: rtt_extra(ExtraStat::P95, &|s| {
            pct(s, TargetState::win_p95, TargetState::life_p95)
        }),
        p99: rtt_extra(ExtraStat::P99, &|s| {
            pct(s, TargetState::win_p99, TargetState::life_p99)
        }),
        cv: text_extra(ExtraStat::Cv, 4, &|s| {
            fmt_cv(if w { s.win_cv() } else { s.life_cv() }).len()
        }), // min: "0.0%"
        srtt: rtt_extra(ExtraStat::Srtt, &|s| (s.srtt > 0.0).then_some(s.srtt)),
        // min: "~" placeholder
        seen: text_extra(ExtraStat::Seen, 1, &|s| fmt_since(s.last_up, now).len()),
        lost: text_extra(ExtraStat::Lost, 1, &|s| {
            fmt_since(s.last_drop_at, now).len()
        }),
        // separator width is the same in --ascii
        status: text_extra(ExtraStat::Status, 1, &|s| {
            probe_status_text(s, now, interval_ms, w, false, !want(&ExtraStat::Lately))
                .chars()
                .count()
        }),
        // at least the header label; arrows are 1 col in --ascii too
        lately: text_extra(ExtraStat::Lately, "lately".len(), &|s| {
            probe_quality_cell(s).text(false).chars().count()
        }),
        quality: text_extra(ExtraStat::Quality, "quality".len(), &|s| {
            quality_cell(s, w).text(false).chars().count()
        }),
        // min: header "jit%" = glyph slot + 3
        jitpct: text_extra(ExtraStat::Jitpct, 3, &|s| fmt_jitpct(s.jitter_pct(w)).len()),
        // min: header "loss%" = glyph slot + 4
        loss: text_extra(ExtraStat::Loss, 4, &|s| fmt_loss_col(s.loss_pct(w)).len()),
        // fixed: the cell never changes width (headers Δ / ev fit inside it)
        events: want(&ExtraStat::Events).then(|| {
            events_cell::EVENTS_CELL_W.max(events_cell::events_header(false).chars().count())
        }),
        stat_order: extras.to_vec(),
        hidden_base_stats: hidden_base.to_vec(),
        space_dropped: Vec::new(),
    }
}

/// Widths of the always-on stat columns: rtt, jitter, loss, dup and range.
fn base_col_widths(
    live: &[&TargetState],
    w: bool,
    precision: StatPrecision,
) -> (RttColWidth, RttColWidth, usize, usize, usize) {
    let mut rtt = RttColWidth::at_least(3, precision.rtt); // fits the drop dashes
                                                           // "99.9", so it holds still around 10, and the "jitter" key's overhang fits
                                                           // in the gap after it.
    let mut jitter = RttColWidth::at_least(4, precision.spread());
    jitter.int_w = 2;
    let mut drp = 3usize; // minimum: "0/0"
    let mut dup = 1usize;
    let mut range_compact = 1usize; // min/max shown without decimals
    for s in live {
        // rtt column: current RTT and avg only (range uses range_compact)
        rtt.fit(s.last_rtt);
        rtt.fit(if w { s.win_avg() } else { s.avg_latency() });
        jitter.fit(if w {
            s.win_jitter_avg()
        } else {
            s.avg_jitter()
        });
        let (min_v, max_v) = if w {
            (s.win_min(), s.win_max())
        } else {
            (s.life_min(), s.life_max())
        };
        range_compact = range_compact
            .max(fmt_rtt_nodec(min_v).len())
            .max(fmt_rtt_nodec(max_v).len());
        let (drop_n, drop_d) = if w {
            (
                s.win_drops as u64,
                (s.win_drops as usize + s.window.len()) as u64,
            )
        } else {
            (s.drops as u64, s.total_sent)
        };
        drp = drp.max(fmt_count(drop_n).len() + 1 + fmt_count(drop_d).len());
        dup = dup.max(fmt_count(if w { s.win_dups as u64 } else { s.dups as u64 }).len());
    }
    (rtt, jitter, drp, dup, range_compact)
}

/// Widths of the name and address columns, waiting targets included.
fn identity_col_widths(
    states: &[TargetState],
    prefer_v6: bool,
    vis: &crate::cli::ColumnVis,
) -> (usize, usize) {
    let show_name = vis.name != Some(false);
    let show_addr = vis.addr != Some(false);
    let mut name_w = 0usize;
    let mut label_w = 0usize;
    for s in states {
        // name column: custom label, or hostname (non-IP host string), or blank for pure IP targets
        let name_len = if !show_name {
            0 // column hidden via --columns / 'c' dialog
        } else if s.custom_label {
            s.label.len()
        } else if s.host.parse::<std::net::IpAddr>().is_err() {
            s.host.len() // it's a hostname, not a raw IP
        } else {
            0 // pure IP literal - no separate name
        };
        name_w = name_w.max(name_len);
        // address column: resolved IP; while resolving, reserve space for the placeholder
        if show_addr {
            let addr_len = s
                .current_ip
                .map(|ip| ip.to_string().len())
                .unwrap_or_else(|| {
                    let ph_w = if s.resolving {
                        if prefer_v6 {
                            "?:?:?:?:?:?:?:?".len()
                        } else {
                            "?.?.?.?".len()
                        }
                    } else {
                        0
                    };
                    s.host.len().max(ph_w)
                });
            label_w = label_w.max(addr_len);
        }
    }
    (name_w, label_w)
}

/// Returns the minimum terminal (width, height) needed to usefully render a given view.
/// Width: enough to show lead + badge + name + addr + spinner + UP/DN badge + RTT.
/// Height: enough for all headers/col-keys plus a useful screensaver/graph area.
pub fn min_size(
    view: ViewMode,
    n: usize,
    show_col_keys: bool,
    show_headers: bool,
    cw: &ColWidths,
    mode_labels: &[String],
    column_vis: &crate::cli::ColumnVis,
) -> (u16, u16) {
    let n16 = n as u16;
    let col_keys_h: u16 = if col_keys_visible(view, show_col_keys, show_headers) {
        2
    } else {
        0
    };
    // graph view always uses 1 row per target in its header; screensavers use 2 rows on narrow terminals
    let graph_rpt: u16 = if show_headers { 1 } else { 0 };
    let saver_rpt: u16 = if !show_headers {
        0
    } else if n <= 1 {
        1
    } else {
        2
    };

    let min_h: u16 = match view {
        ViewMode::List => n16 + col_keys_h,
        ViewMode::Single => 3, // blank spacer + combined name/address+status line + stats line (history rows self-adjust)
        ViewMode::Graph => col_keys_h + n16 * graph_rpt + 5,
        ViewMode::Worm | ViewMode::Radar | ViewMode::Pong => col_keys_h + n16 * saver_rpt + 4,
        ViewMode::Ekg => col_keys_h + n16 * saver_rpt + n16.max(2),
        ViewMode::Bars => col_keys_h + n16 * saver_rpt + 6, // 4 chart rows + 2 footer rows
        ViewMode::Cards => cards::MIN_PANEL_H,              // grid clips; one panel tall is enough
        ViewMode::Scatter => col_keys_h + n16 * saver_rpt + 6, // 2 axis rows + 4 data rows minimum
        ViewMode::Bubble => 4,
    };

    let badge_w = if !mode_badge_visible(column_vis, mode_labels) {
        0
    } else {
        mode_pad_w(mode_labels) + 1
    };
    let name_part_w = if cw.name_w > 0 { cw.name_w + 2 } else { 0 };
    let lead_w = if n > 1 && view != ViewMode::List {
        TAGGED_LEAD_W
    } else {
        PLAIN_LEAD_W
    };
    let base_min_w =
        (lead_w + badge_w + name_part_w + cw.label + 3 + STATUS_BADGE_W + cw.rtt.active_w()) as u16;
    // Bars needs at least SCALE_W + N*MIN_COL_W columns to be useful.
    let min_w = if view == ViewMode::Bars {
        base_min_w.max(5 + n16 * 6)
    } else if view == ViewMode::Cards {
        base_min_w.max(cards::MIN_PANEL_W)
    } else if view == ViewMode::Single {
        // Name/address header and the up/down badge now share one bottom line
        // (arrow-slot + name + addr + gap + badge); the probe/uptime
        // text past that just truncates, so it isn't part of this floor.
        (2 + name_part_w + cw.label + 2 + STATUS_BADGE_W) as u16
    } else {
        base_min_w
    };

    (min_w, min_h)
}

/// `fresh`, with each column at least as wide as in `held`. What is shown, and in
/// what order, is always `fresh`'s: a column just hidden gives up its space.
fn col_widths_max(held: &ColWidths, fresh: &ColWidths) -> ColWidths {
    fn rmax(a: &RttColWidth, b: &RttColWidth) -> RttColWidth {
        RttColWidth {
            decimals: b.decimals,
            compact: a.compact.max(b.compact),
            int_w: a.int_w.max(b.int_w),
            frac_w: a.frac_w.max(b.frac_w),
        }
    }
    fn ormax(a: &Option<RttColWidth>, b: &Option<RttColWidth>) -> Option<RttColWidth> {
        let b = b.as_ref()?;
        Some(a.as_ref().map_or_else(|| b.clone(), |a| rmax(a, b)))
    }
    fn omax(a: Option<usize>, b: Option<usize>) -> Option<usize> {
        b.map(|b| b.max(a.unwrap_or(0)))
    }
    // The name and address columns are 0 wide when hidden.
    fn shown_max(a: usize, b: usize) -> usize {
        if b == 0 {
            0
        } else {
            a.max(b)
        }
    }
    let (a, b) = (held, fresh);
    ColWidths {
        precision: b.precision,
        name_w: shown_max(a.name_w, b.name_w),
        label: shown_max(a.label, b.label),
        rtt: rmax(&a.rtt, &b.rtt),
        jitter: rmax(&a.jitter, &b.jitter),
        drp: a.drp.max(b.drp),
        dup: a.dup.max(b.dup),
        range_compact: a.range_compact.max(b.range_compact),
        mtr: ormax(&a.mtr, &b.mtr),
        std: ormax(&a.std, &b.std),
        p01: ormax(&a.p01, &b.p01),
        p10: ormax(&a.p10, &b.p10),
        p50: ormax(&a.p50, &b.p50),
        p95: ormax(&a.p95, &b.p95),
        p99: ormax(&a.p99, &b.p99),
        cv: omax(a.cv, b.cv),
        srtt: ormax(&a.srtt, &b.srtt),
        seen: omax(a.seen, b.seen),
        lost: omax(a.lost, b.lost),
        status: omax(a.status, b.status),
        lately: omax(a.lately, b.lately),
        quality: omax(a.quality, b.quality),
        jitpct: omax(a.jitpct, b.jitpct),
        loss: omax(a.loss, b.loss),
        events: omax(a.events, b.events),
        stat_order: b.stat_order.clone(),
        hidden_base_stats: b.hidden_base_stats.clone(),
        space_dropped: Vec::new(),
    }
}

/// How long a column keeps space it no longer needs (up to twice this).
const SHRINK_AFTER: Duration = Duration::from_secs(10);

/// Keeps the stat columns still from frame to frame. A column widens as soon as
/// a value needs it, but only narrows, to the widest it has needed lately, after
/// `SHRINK_AFTER` without using the space. A change of precision reformats every
/// value, so it starts over.
#[derive(Default)]
pub struct ColWidthsStabilizer {
    held: Option<HeldWidths>,
}

struct HeldWidths {
    stable: ColWidths,
    /// The widest each column has needed since `since`.
    needed: ColWidths,
    since: Instant,
}

impl ColWidthsStabilizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The precision on screen.
    pub fn precision(&self) -> Option<StatPrecision> {
        self.held.as_ref().map(|h| h.stable.precision)
    }

    pub fn apply(&mut self, fresh: ColWidths, now: Instant) -> ColWidths {
        let held = match self.held.take() {
            Some(h) if h.stable.precision == fresh.precision => {
                let needed = col_widths_max(&h.needed, &fresh);
                if now.saturating_duration_since(h.since) >= SHRINK_AFTER {
                    HeldWidths {
                        stable: needed,
                        needed: fresh,
                        since: now,
                    }
                } else {
                    HeldWidths {
                        stable: col_widths_max(&h.stable, &fresh),
                        needed,
                        since: h.since,
                    }
                }
            }
            _ => HeldWidths {
                stable: fresh.clone(),
                needed: fresh,
                since: now,
            },
        };
        self.held.insert(held).stable.clone()
    }
}

pub fn fmt_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{}g", n / 1_000_000_000)
    } else if n >= 1_000_000 {
        format!("{}m", n / 1_000_000)
    } else if n >= 1_000 {
        format!("{}k", n / 1_000)
    } else {
        n.to_string()
    }
}

pub fn fmt_rtt(ms: f64) -> String {
    if ms <= 0.0 || ms == f64::MAX || ms == f64::MIN {
        "~".into()
    } else if ms < 10.0 {
        format!("{:.2}", ms)
    } else if ms < 100.0 {
        format!("{:.1}", ms)
    } else {
        format!("{:.0}", ms)
    }
}

/// An RTT at the precision its column shows (see `StatPrecision`). Among whole
/// numbers, one that would round to "0" is "<1".
pub fn fmt_rtt_dec(ms: f64, decimals: usize) -> String {
    if ms <= 0.0 || ms == f64::MAX || ms == f64::MIN {
        "~".into()
    } else if decimals == 0 && ms < 0.5 {
        "<1".into()
    } else {
        format!("{ms:.decimals$}")
    }
}

pub fn fmt_cv(cv: f64) -> String {
    if cv < 100.0 {
        format!("{:.1}%", cv)
    } else {
        format!("{:.0}%", cv)
    }
}

/// Relative jitter (`TargetState::win_jitter_pct`) as a whole percent, e.g.
/// "61%"; "~" until there are enough replies to judge.
pub fn fmt_jitpct(pct: Option<f64>) -> String {
    pct.map_or_else(|| "~".to_string(), |p| format!("{:.0}%", p))
}

/// Packet-loss percentage for the loss column: finer than `fmt_loss` (the
/// status text's), so small but real loss doesn't round away - two decimals
/// under 10%, one under 100%. `None` (nothing sent yet) is "~"; exact zero is
/// "0%", so any nonzero loss reads differently from none at all.
pub fn fmt_loss_col(pct: Option<f64>) -> String {
    match pct {
        None => "~".to_string(),
        Some(p) if p <= 0.0 => "0%".to_string(),
        Some(p) if p < 10.0 => format!("{:.2}%", p),
        Some(p) if p < 100.0 => format!("{:.1}%", p.min(99.9)), // never rounds up to a false "100.0%"
        Some(_) => "100%".to_string(),
    }
}

/// Compact "time since" string, e.g. "now", "5s", "12m", "3h", "2d" - used for the
/// seen (last reply) and lost (last drop) columns. None (no such event yet) formats
/// as "~", matching the other stat columns' placeholder.
pub fn fmt_since(last: Option<Instant>, now: Instant) -> String {
    match last {
        None => "~".into(),
        Some(t) => {
            let secs = now.saturating_duration_since(t).as_secs();
            if secs < 1 {
                "now".into()
            } else if secs < 60 {
                format!("{}s", secs)
            } else if secs < 3_600 {
                format!("{}m", secs / 60)
            } else if secs < 86_400 {
                format!("{}h", secs / 3_600)
            } else {
                format!("{}d", secs / 86_400)
            }
        }
    }
}

/// Format a packet-loss percentage compactly: one decimal under 10%, whole above.
pub fn fmt_loss(pct: f64) -> String {
    if pct <= 0.0 {
        "0%".to_string()
    } else if pct < 10.0 {
        format!("{:.1}%", pct)
    } else {
        format!("{:.0}%", pct)
    }
}

pub fn fmt_rtt_nodec(ms: f64) -> String {
    if ms <= 0.0 || ms == f64::MAX || ms == f64::MIN {
        "~".into()
    } else {
        format!("{:.0}", ms)
    }
}

/// A chart scale or gridline value (ms): whole from 10 up, else with the
/// decimals it needs ("0.5", "0.125", "2").
pub fn fmt_scale(ms: f64) -> String {
    if ms >= 10.0 {
        return format!("{}", ms as u64);
    }
    let s = format!("{ms:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Returns the display scale to use for all charts.
/// A `fixed` scale is used directly; otherwise see `auto_scale`.
pub fn compute_scale(fixed: Option<f64>, global_max: f64) -> f64 {
    if let Some(fixed) = fixed {
        fixed.max(crate::constants::MIN_SCALE_MS)
    } else {
        auto_scale(global_max)
    }
}

/// The scale auto picks for `global_max`, or `INITIAL_SCALE_MS` while no
/// target has replied yet (`f64::MIN`).
pub fn auto_scale(global_max: f64) -> f64 {
    if global_max == f64::MIN {
        crate::constants::INITIAL_SCALE_MS
    } else {
        scale_bucket(global_max)
    }
}

pub fn lerp_rgb(r0: u8, g0: u8, b0: u8, r1: u8, g1: u8, b1: u8, t: f64) -> (u8, u8, u8) {
    let l = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
    (l(r0, r1), l(g0, g1), l(b0, b1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_scale_starts_at_the_initial_scale_then_follows_the_data() {
        assert_eq!(auto_scale(f64::MIN), 10.0);
        assert_eq!(auto_scale(0.2), 0.5);
        assert_eq!(auto_scale(7.0), 10.0);
        assert_eq!(auto_scale(250.0), 300.0);
        assert_eq!(compute_scale(Some(0.5), 250.0), 0.5);
    }

    #[test]
    fn scale_labels_have_only_the_decimals_they_need() {
        for (ms, want) in [
            (0.125, "0.125"),
            (0.5, "0.5"),
            (2.0, "2"),
            (10.0, "10"),
            (37.29, "37"),
            (300.0, "300"),
        ] {
            assert_eq!(fmt_scale(ms), want);
        }
    }

    // --- fmt_loss_col ---

    #[test]
    fn loss_col_precision() {
        assert_eq!(fmt_loss_col(None), "~");
        assert_eq!(fmt_loss_col(Some(0.0)), "0%");
        assert_eq!(fmt_loss_col(Some(0.003)), "0.00%"); // nonzero still differs from "0%"
        assert_eq!(fmt_loss_col(Some(0.25)), "0.25%");
        assert_eq!(fmt_loss_col(Some(6.666)), "6.67%");
        assert_eq!(fmt_loss_col(Some(33.33)), "33.3%");
        assert_eq!(fmt_loss_col(Some(99.97)), "99.9%"); // no false "100.0%"
        assert_eq!(fmt_loss_col(Some(100.0)), "100%");
    }

    // --- fmt_count ---

    #[test]
    fn count_zero() {
        assert_eq!(fmt_count(0), "0");
    }

    #[test]
    fn count_below_kilo() {
        assert_eq!(fmt_count(999), "999");
    }

    #[test]
    fn count_exactly_kilo() {
        assert_eq!(fmt_count(1_000), "1k");
    }

    #[test]
    fn count_kilo_truncates_remainder() {
        assert_eq!(fmt_count(1_999), "1k");
    }

    #[test]
    fn count_exactly_mega() {
        assert_eq!(fmt_count(1_000_000), "1m");
    }

    #[test]
    fn count_mega_truncates() {
        assert_eq!(fmt_count(5_500_000), "5m");
    }

    #[test]
    fn count_exactly_giga() {
        assert_eq!(fmt_count(1_000_000_000), "1g");
    }

    #[test]
    fn count_large_giga() {
        assert_eq!(fmt_count(999_000_000_000), "999g");
    }

    // --- fmt_rtt ---

    #[test]
    fn rtt_zero_is_placeholder() {
        assert_eq!(fmt_rtt(0.0), "~");
    }

    #[test]
    fn rtt_negative_is_placeholder() {
        assert_eq!(fmt_rtt(-1.0), "~");
    }

    #[test]
    fn rtt_f64_max_is_placeholder() {
        assert_eq!(fmt_rtt(f64::MAX), "~");
    }

    #[test]
    fn rtt_f64_min_is_placeholder() {
        assert_eq!(fmt_rtt(f64::MIN), "~");
    }

    #[test]
    fn rtt_below_ten_two_decimals() {
        assert_eq!(fmt_rtt(1.5), "1.50");
    }

    #[test]
    fn rtt_small_two_decimals() {
        assert_eq!(fmt_rtt(9.99), "9.99");
    }

    #[test]
    fn rtt_exactly_ten_one_decimal() {
        assert_eq!(fmt_rtt(10.0), "10.0");
    }

    #[test]
    fn rtt_below_hundred_one_decimal() {
        assert_eq!(fmt_rtt(55.5), "55.5");
    }

    #[test]
    fn rtt_exactly_hundred_no_decimal() {
        assert_eq!(fmt_rtt(100.0), "100");
    }

    #[test]
    fn rtt_above_hundred_no_decimal() {
        assert_eq!(fmt_rtt(123.456), "123");
    }

    #[test]
    fn rtt_large_no_decimal() {
        assert_eq!(fmt_rtt(1000.0), "1000");
    }

    // --- stat precision and column widths ---

    fn target(rtts: &[f64]) -> TargetState {
        let mut s = TargetState::new("192.0.2.1".to_string());
        for (seq, &ms) in rtts.iter().enumerate() {
            s.record_sent(seq);
            s.record_result(seq, Ok(ms), 0, false);
        }
        s
    }

    fn decimals(rtts: &[f64], prev: Option<usize>) -> usize {
        let states: Vec<_> = rtts.iter().map(|&ms| target(&[ms; 5])).collect();
        StatPrecision::choose(&states, false, prev.map(|rtt| StatPrecision { rtt })).rtt
    }

    #[test]
    fn rtt_at_column_precision() {
        assert_eq!(fmt_rtt_dec(0.0, 0), "~");
        assert_eq!(fmt_rtt_dec(0.4, 0), "<1");
        assert_eq!(fmt_rtt_dec(0.7, 0), "1");
        assert_eq!(fmt_rtt_dec(99.9, 0), "100");
        assert_eq!(fmt_rtt_dec(155.0, 1), "155.0");
        assert_eq!(fmt_rtt_dec(0.034, 2), "0.03");
    }

    #[test]
    fn decimals_only_when_most_targets_are_fast() {
        assert_eq!(decimals(&[], None), 0);
        assert_eq!(decimals(&[78.5, 43.5, 40.8, 155.0], None), 0);
        assert_eq!(decimals(&[0.4, 78.5, 43.5], None), 0);
        assert_eq!(decimals(&[0.4, 40.0], None), 0);
        assert_eq!(decimals(&[4.0, 5.0, 155.0], None), 1);
        assert_eq!(decimals(&[0.1, 0.4, 155.0], None), 2);
    }

    #[test]
    fn decimals_stick_near_the_limits() {
        assert_eq!(decimals(&[12.0], None), 0);
        assert_eq!(decimals(&[12.0], Some(0)), 0);
        assert_eq!(decimals(&[12.0], Some(1)), 1);
        assert_eq!(decimals(&[16.0], Some(1)), 0);
        assert_eq!(decimals(&[1.2], Some(1)), 1);
        assert_eq!(decimals(&[1.2], Some(2)), 2);
        assert_eq!(decimals(&[2.0], Some(2)), 1);
        assert_eq!(decimals(&[], Some(2)), 2);
    }

    #[test]
    fn one_spike_does_not_change_the_decimals() {
        let s = [target(&[5.0, 5.0, 5.0, 5.0, 900.0])];
        assert_eq!(StatPrecision::choose(&s, false, None).rtt, 1);
    }

    fn widths(rtt: f64, extras: &[ExtraStat], precision: StatPrecision) -> ColWidths {
        let vis = crate::cli::ColumnVis::default();
        let states = [target(&[rtt])];
        compute_col_widths_at(precision, &states, false, extras, &[], false, &vis, 1_000)
    }

    #[test]
    fn columns_narrow_only_after_the_space_goes_unused() {
        let mut st = ColWidthsStabilizer::new();
        let t0 = Instant::now();
        let mut at = |secs: u64, rtt: f64| {
            let fresh = widths(rtt, &[], StatPrecision::default());
            st.apply(fresh, t0 + Duration::from_secs(secs)).rtt.compact
        };
        assert_eq!(at(0, 20.0), 3);
        assert_eq!(at(1, 12345.0), 5); // widens at once
        for secs in 2..=10 {
            assert_eq!(at(secs, 20.0), 5); // last needed within this period
        }
        for secs in 11..20 {
            assert_eq!(at(secs, 20.0), 5);
        }
        assert_eq!(at(20, 20.0), 3);
        // In use every other second: never narrows.
        for secs in 21..80 {
            let rtt = if secs % 2 == 1 { 12345.0 } else { 20.0 };
            assert_eq!(at(secs, rtt), 5);
        }
    }

    #[test]
    fn hiding_a_column_or_changing_precision_takes_effect_at_once() {
        let mut st = ColWidthsStabilizer::new();
        let now = Instant::now();
        let fine = StatPrecision { rtt: 2 };
        st.apply(widths(12.0, &[ExtraStat::P95], fine), now);
        assert_eq!(st.precision(), Some(fine));
        assert!(st.apply(widths(12.0, &[], fine), now).p95.is_none());
        let whole = st.apply(widths(12.0, &[], StatPrecision::default()), now);
        assert_eq!((whole.rtt.active_w(), whole.rtt.frac_w), (3, 0));
    }

    // --- lerp_rgb ---

    #[test]
    fn mode_badges_show_only_when_they_tell_targets_apart() {
        let shows = |mode, port, labels: &[&str]| {
            let vis = crate::cli::ColumnVis {
                mode,
                port,
                ..Default::default()
            };
            let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
            mode_badge_visible(&vis, &labels)
        };
        assert!(shows(None, None, &["icmp", "tcp"]));
        assert!(shows(None, None, &["tcp:80", "tcp:81"]));
        for same in ["icmp", "tcp", "tcp:8443"] {
            assert!(!shows(None, None, &[same, same]), "{same}");
            assert!(shows(Some(true), None, &[same, same]), "{same} forced on");
        }
        assert!(!shows(Some(false), None, &["icmp", "tcp"]), "forced off");
        assert!(shows(None, Some(true), &["tcp:443", "tcp:443"]), "its port");
        assert!(!shows(None, Some(true), &["icmp", "icmp"]), "no port");
        assert!(shows(None, None, &["tcp"]) && !shows(None, None, &["icmp"]));
    }

    #[test]
    fn sort_arrow_alternates_then_goes_away() {
        let since = Instant::now();
        let ms = |ms| since + Duration::from_millis(ms);
        let at = |t, up, ascii| {
            let until = ms(1_000);
            let arrow = SortArrow { since, until, up };
            arrow.glyph(ms(t), ascii)
        };
        let frames = [0, 399, 400, 800].map(|t| at(t, true, false).unwrap());
        assert_eq!(frames, ['↑', '↑', '⇡', '↑']);
        let frames = [0, 400].map(|t| at(t, false, false).unwrap());
        assert_eq!(frames, ['↓', '⇣']);
        assert_eq!(at(0, true, true), Some('^'));
        assert_eq!(at(400, false, true), Some('v'));
        assert_eq!(at(1_000, true, false), None);
    }

    #[test]
    fn lerp_at_zero_returns_start_color() {
        assert_eq!(lerp_rgb(0, 0, 0, 255, 255, 255, 0.0), (0, 0, 0));
    }

    #[test]
    fn lerp_at_one_returns_end_color() {
        assert_eq!(lerp_rgb(0, 0, 0, 255, 255, 255, 1.0), (255, 255, 255));
    }

    #[test]
    fn lerp_at_half() {
        assert_eq!(lerp_rgb(0, 0, 0, 100, 100, 100, 0.5), (50, 50, 50));
    }

    #[test]
    fn lerp_mixed_channels() {
        // t=0 returns start
        assert_eq!(lerp_rgb(0, 210, 70, 210, 190, 0, 0.0), (0, 210, 70));
    }

    #[test]
    fn lerp_mixed_channels_at_one() {
        assert_eq!(lerp_rgb(0, 210, 70, 210, 190, 0, 1.0), (210, 190, 0));
    }

    // --- gradient_color (via Theme::colorful()) ---

    #[test]
    fn gradient_at_zero_is_green() {
        assert_eq!(Theme::colorful().gradient_color(0.0), (0, 210, 70));
    }

    #[test]
    fn gradient_at_half_is_yellow() {
        assert_eq!(Theme::colorful().gradient_color(0.5), (210, 190, 0));
    }

    #[test]
    fn gradient_at_one_is_red() {
        assert_eq!(Theme::colorful().gradient_color(1.0), (210, 40, 0));
    }

    #[test]
    fn gradient_at_quarter() {
        // norm=0.25 → first lerp at t=0.5
        // r = 0 + 210*0.5 = 105, g = 210 - 20*0.5 = 200, b = 70 - 70*0.5 = 35
        assert_eq!(Theme::colorful().gradient_color(0.25), (105, 200, 35));
    }

    #[test]
    fn gradient_at_three_quarters() {
        // norm=0.75 > 0.5 → second lerp at t=0.5
        // r = 210 + 0*0.5 = 210, g = 190 - 150*0.5 = 115, b = 0
        assert_eq!(Theme::colorful().gradient_color(0.75), (210, 115, 0));
    }
}

#[cfg(test)]
mod slot_tag_tests {
    use super::*;

    #[test]
    fn letters_by_slot() {
        assert_eq!(slot_tag(0), 'A');
        assert_eq!(slot_tag(25), 'Z');
        assert_eq!(slot_tag(26), 'a');
        assert_eq!(slot_tag(51), 'z');
        assert_eq!(slot_tag(52), '?');
    }

    #[test]
    fn column_keys_hide_with_target_rows_in_plot_views() {
        assert!(col_keys_visible(ViewMode::Worm, true, true));
        assert!(!col_keys_visible(ViewMode::Worm, true, false));
        assert!(!col_keys_visible(ViewMode::Graph, true, false));
        assert!(!col_keys_visible(ViewMode::Graph, false, true));
        // List keeps its keys: its rows can't be hidden.
        assert!(col_keys_visible(ViewMode::List, true, false));
    }
}
