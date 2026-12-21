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

//! The list view: one row per target.

use super::*;
use crate::cli::{Args, ExtraStat, ViewMode};
use crate::state::TargetState;
use crate::ui::ViewCtx;
use crate::ui::{
    show_dups_any,
    widgets::{
        build_combined_row_line, build_stats_keys_line, gauge_key, inline_range_key,
        render_col_key_rule, CombinedRow, KeysPrefix, RowLayout,
    },
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Color,
    text::Line,
    widgets::Paragraph,
    Frame,
};

pub fn draw_list_ui(f: &mut Frame, states: &[TargetState], ctx: &ViewCtx) {
    let &ViewCtx {
        args,
        mode_labels,
        col_widths,
        shared_scale,
        log_fmt,
        sort_order,
        show_col_keys,
        ..
    } = ctx;
    let area = f.area();
    let n = states.len();
    if too_small_for(
        f,
        ViewMode::List,
        n,
        (show_col_keys, false),
        mode_labels,
        ctx,
    ) {
        return;
    }

    let col_keys_h: u16 = if show_col_keys { 2 } else { 0 };

    let mut constraints: Vec<Constraint> = Vec::new();
    if show_col_keys {
        constraints.push(Constraint::Length(1));
        constraints.push(Constraint::Length(1));
    }
    constraints.extend((0..n).map(|_| Constraint::Length(1)));
    constraints.push(Constraint::Min(0));
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let fit = ListFit::new(
        states,
        args,
        mode_labels,
        col_widths,
        area.width as usize,
        show_col_keys,
        crate::ui::PLAIN_LEAD_W,
    );
    if show_col_keys {
        render_list_keys(
            f,
            (chunks[0], chunks[1]),
            states,
            args,
            col_widths,
            &fit,
            shared_scale,
        );
    }

    for (display_i, &slot) in sort_order.iter().enumerate() {
        let log_fmt = if display_i == 0 { log_fmt } else { "" };
        let color = if n > 1 {
            let (cr, cg, cb) = args.theme.target_color(slot);
            Color::Rgb(cr, cg, cb)
        } else {
            args.theme.hostname
        };
        let mut line = fit_row_line(&states[slot], &mode_labels[slot], color, ctx, &fit, log_fmt);
        line.spans = crate::ui::lead_row_spans(line.spans, slot, ctx, false);
        let row_chunk = chunks[col_keys_h as usize + display_i];
        let content_area = row_chunk;
        let w = content_area.width as usize;

        // Layout: [lead][badge?][label][UP/××][recent×28][ ][rtt+...]  [spinner][↻n]
        let line = truncate_line(line, w);
        let row = Paragraph::new(line).style(crate::ui::target_row_style(slot, ctx));
        f.render_widget(row, content_area);
    }

    // The list view has no per-target statistics rows to hide.
    let dc = DialogCtx {
        show_headers: false,
        ..DialogCtx::for_view(ctx, states, ViewMode::List, fit.space_hidden)
    };
    render_dialogs(f, area, &dc);
}

/// One target's row as the list and graph views lay it out: `color` for its
/// name.
pub(in crate::ui) fn fit_row_line(
    state: &TargetState,
    mode_label: &str,
    color: Color,
    ctx: &ViewCtx,
    fit: &ListFit,
    log_fmt: &str,
) -> Line<'static> {
    let &ViewCtx {
        args,
        shared_scale,
        tick,
        ..
    } = ctx;
    let post_badge = row_post_badge(
        state,
        args,
        &fit.cw,
        (fit.circles_w, fit.gauge_w, fit.bar_w),
        shared_scale,
        fit.range_keys,
    );
    let row = CombinedRow {
        mode_label,
        label_color: color,
        show_inline_trend: false,
        post_badge_spans: post_badge,
        trailing_indicators: false,
        skip_current_rtt: true,
    };
    let layout = RowLayout {
        col_widths: &fit.cw,
        show_mode: fit.show_badges,
        badge_pad_w: fit.badge_pad_w,
        ip_changes_slot_w: fit.ip_changes_slot_w,
        show_drp: fit.show_drp,
        show_dup: fit.show_dup,
        gap: fit.gap,
        addr_gap: fit.addr_gap,
    };
    build_combined_row_line(state, args, row, &layout, shared_scale, tick, log_fmt)
}

/// Column fit shared by a list-style key header and the rows under it (the
/// list view, and the graph view's one header row).
pub(in crate::ui) struct ListFit {
    /// Columns before the mode and name: `PLAIN_LEAD_W` or `TAGGED_LEAD_W`.
    lead: usize,
    show_badges: bool,
    pub(super) badge_pad_w: usize,
    name_part: usize,
    ip_changes_slot_w: usize,
    pub(super) show_drp: bool,
    pub(super) show_dup: bool,
    pub(super) circles_w: usize,
    pub(super) gauge_w: usize,
    pub(super) bar_w: usize,
    pub(super) cw: crate::ui::ColWidths,
    addr_gap: usize,
    pub(super) gap: usize,
    pub(in crate::ui) space_hidden: u32,
    /// Whether the range bar's scale is labelled in a key header above.
    range_keys: bool,
}

impl ListFit {
    pub(in crate::ui) fn new(
        states: &[TargetState],
        args: &Args,
        mode_labels: &[String],
        col_widths: &crate::ui::ColWidths,
        content_w: usize,
        range_keys: bool,
        lead: usize,
    ) -> Self {
        let show_badges = crate::ui::mode_badge_visible(&args.column_vis, mode_labels);
        let badge_pad_w = crate::ui::mode_pad_w(mode_labels);
        let max_ip_chg = states.iter().map(|s| s.ip_changes).max().unwrap_or(0);
        let ip_changes_slot_w =
            crate::ui::ip_changes_slot_width(args.column_vis.show_resolve(), max_ip_chg);
        let show_drp = true;
        let show_dup = show_dups_any(states, args);
        let name_part = if col_widths.name_w > 0 {
            col_widths.name_w + 2
        } else {
            0
        };
        // Mirrors build_combined_row_line: lead, mode badge (only when shown),
        // name, addr, resolve slot, then the addr gap (up to 3, settled by pick_gaps).
        let badge_w = if show_badges { badge_pad_w + 1 } else { 0 };
        let base_overhead = lead + badge_w + name_part + col_widths.label + ip_changes_slot_w + 3;
        let show_recent = args.extra_stats.contains(&ExtraStat::Recent);
        let show_bar = args.extra_stats.contains(&ExtraStat::Bar);
        let show_gauge = args.extra_stats.contains(&ExtraStat::Gauge);
        let extra = content_w.saturating_sub(base_overhead);
        let crate::ui::RowFit {
            circles_w,
            gauge_w,
            bar_w,
            stats_avail,
            cw,
        } = crate::ui::fit_row(
            col_widths,
            extra,
            show_recent,
            show_gauge,
            show_bar,
            show_drp,
            show_dup,
        );
        let (addr_gap, gap) = crate::ui::pick_gaps(stats_avail + 3, &cw, show_drp, show_dup);
        let space_hidden = crate::ui::compute_space_hidden(
            &cw,
            show_recent,
            circles_w,
            stats_avail,
            gap,
            show_drp,
            show_dup,
        );
        ListFit {
            lead,
            show_badges,
            badge_pad_w,
            name_part,
            ip_changes_slot_w,
            show_drp,
            show_dup,
            circles_w,
            gauge_w,
            bar_w,
            cw,
            addr_gap,
            gap,
            space_hidden,
            range_keys,
        }
    }
}

/// The list view's column-key names line and the rule under it.
pub(in crate::ui) fn render_list_keys(
    f: &mut Frame,
    (hdr_area, rule_area): (Rect, Rect),
    states: &[TargetState],
    args: &Args,
    col_widths: &crate::ui::ColWidths,
    fit: &ListFit,
    shared_scale: f64,
) {
    let badge_part = if fit.show_badges {
        fit.badge_pad_w + 1
    } else {
        0
    };
    let anim_state = states.iter().find(|s| s.scale_anim.is_some());
    let (inline_range_label, inline_range_spans) = if fit.bar_w > 0 {
        inline_range_key(anim_state, shared_scale, fit.bar_w, args.ascii, &args.theme)
    } else {
        (String::new(), vec![])
    };
    let pfx = KeysPrefix {
        lead: fit.lead,
        probe: badge_part,
        name: fit.name_part,
        addr: col_widths.label,
        trailer: fit.addr_gap,
        resolve: fit.ip_changes_slot_w,
        status: crate::ui::STATUS_BADGE_W,
        pings_gap: if fit.circles_w > 0 { 1 } else { 0 },
        pings: fit.circles_w,
        gauge_spans: gauge_key(
            anim_state,
            shared_scale,
            fit.gauge_w,
            args.ascii,
            &args.theme,
        ),
        inline_range_w: if fit.bar_w > 0 { 1 + fit.bar_w } else { 0 },
        inline_range_label,
        inline_range_spans,
    };
    let hdr = build_stats_keys_line(
        &pfx,
        &fit.cw,
        fit.gap,
        true,
        fit.show_drp,
        fit.show_dup,
        args.ascii,
    );
    render_col_key_rule(f, hdr, hdr_area, rule_area, args.ascii, &args.theme);
}

#[cfg(test)]
mod row_fit_tests {
    use super::*;
    use crate::cli::Args;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    const HOSTS: [&str; 4] = ["1.1.1.1", "8.8.8.8", "9.9.9.9", "208.67.222.222"];

    fn setup(cols: &[&str]) -> (Args, Vec<TargetState>) {
        let mut argv = vec!["vlat"];
        argv.extend_from_slice(&HOSTS);
        argv.extend_from_slice(&["-v", "list"]);
        argv.extend_from_slice(cols);
        let mut args = Args::parse_from(argv);
        args.theme = args.theme_name.to_theme();
        let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
        args.extra_stats = stats;
        args.column_vis = vis;
        let mut states = Vec::new();
        for (i, h) in HOSTS.iter().enumerate() {
            let mut s = TargetState::new(h.to_string());
            for seq in 0..60usize {
                s.record_sent(seq);
                let drop = i == 2 && seq % 13 == 5;
                s.record_result(
                    seq,
                    if drop {
                        Err(())
                    } else {
                        Ok(9.0 + i as f64 * 7.3 + (seq % 7) as f64 * 1.7)
                    },
                    3600,
                    false,
                );
            }
            states.push(s);
        }
        (args, states)
    }

    /// Renders the list view with column keys and returns its text lines.
    fn render_list(width: u16, cols: &[&str]) -> Vec<String> {
        let (args, states) = setup(cols);
        lines_of(&draw(width, &args, &states))
    }

    fn lines_of(buf: &ratatui::buffer::Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn draw(width: u16, args: &Args, states: &[TargetState]) -> ratatui::buffer::Buffer {
        let col_widths = crate::ui::compute_col_widths(
            states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let mode_labels = vec!["icmp".to_string(); HOSTS.len()];
        let sort_order: Vec<usize> = (0..HOSTS.len()).collect();
        let sort_arrows: Vec<Option<crate::ui::SortArrow>> = vec![None; HOSTS.len()];
        let dialog = crate::ui::DialogMode::None;
        let ctx = crate::ui::ViewCtx {
            args,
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
            sort_gliding: false,
            frozen: false,
            show_headers: true,
            show_col_keys: true,
            history_hint: false,
        };
        let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
        terminal.draw(|f| draw_list_ui(f, states, &ctx)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn resolve_counter_is_opt_in_and_styled_like_the_stats() {
        use ratatui::style::{Color, Modifier};
        let (args, mut states) = setup(&[]);
        states[0].ip_changes = 3;
        assert!(!lines_of(&draw(120, &args, &states))[2].contains('\u{21bb}'));

        let (args, _) = setup(&["--columns", "default,resolve"]);
        let buf = draw(120, &args, &states);
        let glyph = (0..120).find(|&x| buf[(x, 2)].symbol() == "\u{21bb}");
        let x = glyph.expect("a counter");
        assert!(lines_of(&buf)[2].contains("\u{21bb} 3 "), "right-aligned");
        assert!(buf[(x, 2)].modifier.contains(Modifier::DIM));
        let value = &buf[(x + 2, 2)];
        assert_eq!(value.fg, Color::White);
        assert!(!value.modifier.contains(Modifier::DIM));
    }

    #[test]
    fn extras_are_shown_whole_or_not_at_all() {
        for w in [70u16, 80, 90, 100, 120] {
            let lines = render_list(w, &[]);
            let header = &lines[0];
            let shows_lately = header.contains("lately");
            assert!(
                shows_lately || !header.contains(" la"),
                "w={w}: clipped lately key: {header}"
            );
            for (i, row) in lines[2..6].iter().enumerate() {
                // The third target loses 5 of 60 (see `setup`).
                let word = if i == 2 { "lossy" } else { "good" };
                assert_eq!(
                    shows_lately,
                    row.contains(word),
                    "w={w}: lately cell clipped or orphaned: {row}"
                );
            }
        }
    }

    #[test]
    fn slack_goes_to_two_space_gaps_before_the_bar_and_sparkline() {
        // 82-112 cols: everything fits at 1-space gaps with a few columns to
        // spare, and the range bar / sparkline can give those few up.
        for w in [82u16, 88, 94, 100, 106, 112] {
            let lines = render_list(w, &[]);
            assert!(
                lines[2].contains("  \u{2248}") && lines[2].contains("  \u{21d5}"),
                "w={w}: gaps not widened: {}",
                lines[2]
            );
        }
    }

    #[test]
    fn header_labels_wider_than_their_column_realign_and_stay_on_screen() {
        // "jitter" overhangs its 5-wide value; with 2-space gaps the labels
        // after it must still sit over their own columns, and the last label
        // must never be clipped.
        for w in (70u16..=130).step_by(3) {
            let lines = render_list(w, &[]);
            let (hdr, row) = (&lines[0], &lines[2]);
            let col = |line: &str, pat: &str| line.find(pat).map(|b| line[..b].chars().count());
            // At 1-space gaps there is no spare padding to absorb an overhang.
            let wide_gaps = row.contains("  \u{2248}");
            if let (true, Some(h), Some(r)) = (wide_gaps, col(hdr, "loss"), col(row, "\u{21e3}")) {
                assert_eq!(h, r, "w={w}: loss label misaligned\n{hdr}\n{row}");
            }
            if hdr.contains("latel") {
                assert!(hdr.contains("lately"), "w={w}: clipped: {hdr}");
            }
            assert!(
                hdr.trim_end().chars().count() <= w as usize,
                "w={w}: header ran off screen: {hdr}"
            );
        }
    }

    #[test]
    fn a_narrower_later_extra_fills_space_the_earlier_one_cannot() {
        // At 76 cols lately (earlier, wider) doesn't fit but p95 does.
        let lines = render_list(76, &[]);
        assert!(
            !lines[0].contains("lately") && lines[0].contains("p95"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn lately_survives_longer_than_p95() {
        let (args, states) = setup(&[]);
        let cw = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let full = cw.stats_width(true, false);
        let p95_w = 1 + 1 + cw.p95.as_ref().unwrap().active_w();
        // Room for everything except p95: lately stays, p95 goes.
        let fitted = cw.fit_budget(full - p95_w, true, false);
        assert!(fitted.lately.is_some() && fitted.p95.is_none());
    }

    #[test]
    fn trailing_extras_yield_to_the_sparkline() {
        // At 96 cols the default set leaves room for a sparkline; adding `lost`
        // used to crowd it out entirely - now `lost` is dropped instead.
        let lines = render_list(96, &["--columns", "default,lost"]);
        assert!(
            lines[0].contains("recent"),
            "sparkline missing: {}",
            lines[0]
        );
        assert!(
            !lines[0].contains("lost"),
            "lost should have given way: {}",
            lines[0]
        );
    }

    #[test]
    fn dropped_extras_are_reported_as_space_hidden() {
        let (args, states) = setup(&[]);
        let cw = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let fit = crate::ui::fit_row(&cw, 40, true, false, true, true, false);
        assert!(fit.cw.lately.is_none() && fit.cw.space_dropped.contains(&ExtraStat::Lately));
        let mask = crate::ui::compute_space_hidden(
            &fit.cw,
            true,
            fit.circles_w,
            fit.stats_avail,
            1,
            true,
            false,
        );
        assert!(mask & (1 << 27) != 0, "lately not flagged as space-hidden");
    }

    #[test]
    fn gauge_is_opt_in_and_sits_under_its_scale() {
        assert!(!render_list(160, &[])[2].contains('\u{2588}'));
        for cols in ["default,gauge", "none,addr,gauge"] {
            let lines = render_list(160, &["--columns", cols]);
            let at = |line: &str, c: char| line.chars().position(|x| x == c);
            let zero = at(&lines[0], '0').expect("a scale");
            let fills: Vec<usize> = lines[2..6]
                .iter()
                .map(|l| {
                    assert_eq!(at(l, '\u{2588}'), Some(zero), "{cols}: {l:?}");
                    l.chars().filter(|&c| c == '\u{2588}').count()
                })
                .collect();
            // Each target is slower than the last.
            assert!(fills.windows(2).all(|w| w[0] < w[1]), "{cols}: {fills:?}");
        }
    }

    #[test]
    fn gauge_gives_way_to_the_sparkline_and_is_flagged() {
        let (args, states) = setup(&["--columns", "default,gauge"]);
        let cw = crate::ui::compute_col_widths(
            &states,
            args.is_window(),
            &args.extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let fit = |extra, gauge| crate::ui::fit_row(&cw, extra, true, gauge, true, true, false);
        let mut seen = [false; 2];
        for extra in 30..200 {
            let (with, without) = (fit(extra, true), fit(extra, false));
            assert_eq!(with.circles_w > 0, without.circles_w > 0, "{extra}");
            let hidden = with.cw.space_dropped.contains(&ExtraStat::Gauge);
            assert_eq!(hidden, with.gauge_w == 0, "{extra}");
            seen[hidden as usize] = true;
        }
        assert_eq!(seen, [true; 2]);
        assert_eq!(fit(199, true).gauge_w, 20);
    }

    #[test]
    #[ignore = "visual preview: cargo test --lib row_fit_tests::preview -- --ignored --nocapture"]
    fn preview() {
        for w in [80u16, 100, 120, 160] {
            println!("=== w={w}\n{}", render_list(w, &[]).join("\n"));
            let gauge = render_list(w, &["--columns", "default,gauge"]);
            println!("=== w={w}, gauge\n{}", gauge.join("\n"));
        }
    }
}
