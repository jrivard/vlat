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

//! The combined one-line target row used by the list and screensaver views.

use super::*;
use crate::cli::Args;
use crate::state::{MtrTrend, TargetState};
use crate::ui::ColWidths;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

/// One-row combined line for multi-target fullscreen (used when width >= 120):
///   [label padded]  [stats]  [mode  spinner/changes]
/// How list-style rows are laid out; the same for every row.
pub struct RowLayout<'a> {
    pub col_widths: &'a ColWidths,
    /// Some(m) when all targets share mode m → suppress badge if this target matches
    pub global_mode: Option<&'a str>,
    pub badge_pad_w: usize,
    /// fixed width of ip-changes slot (0 = no target has changes > 1)
    pub ip_changes_slot_w: usize,
    pub show_drp: bool,
    pub show_dup: bool,
    pub gap: usize,
    pub addr_gap: usize,
}

/// One list-style row's own parts.
pub struct CombinedRow<'a> {
    pub mode_label: &'a str,
    pub label_color: Color,
    pub sort_arrow: Option<bool>,
    pub show_inline_trend: bool,
    pub post_badge_spans: Vec<Span<'static>>,
    pub trailing_indicators: bool,
    pub skip_current_rtt: bool,
}

pub fn build_combined_row_line<'a>(
    s: &TargetState,
    args: &Args,
    row: CombinedRow,
    layout: &RowLayout,
    shared_scale: f64,
    tick: u64,
    log_fmt: &str,
) -> Line<'a> {
    let CombinedRow {
        mode_label,
        label_color,
        sort_arrow,
        show_inline_trend,
        post_badge_spans,
        trailing_indicators,
        skip_current_rtt,
    } = row;
    let &RowLayout {
        col_widths,
        global_mode,
        badge_pad_w,
        ip_changes_slot_w,
        show_drp,
        show_dup,
        gap,
        addr_gap,
    } = layout;
    // ── Label (with mode badge prefix when targets have mixed modes) ─────────
    let label_style = if s.threshold_flash > 0 && s.threshold_flash % 2 == 1 {
        Style::default()
            .fg(args.theme.hostname_flash_fg)
            .bg(args.theme.hostname_flash_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(label_color)
            .add_modifier(Modifier::BOLD)
    };
    let show_mode = args
        .column_vis
        .mode
        .unwrap_or(global_mode != Some(mode_label));
    let mut spans: Vec<Span<'static>> = vec![sort_arrow_span(sort_arrow, args, " ")];
    if show_mode {
        let badge_style = Style::default()
            .fg(args.theme.mode_color(mode_label))
            .add_modifier(Modifier::DIM);
        let sep = if args.ascii { ">" } else { "\u{203a}" }; // ›
        spans.push(Span::styled(
            format!("{:<w$} {} ", mode_label, sep, w = badge_pad_w),
            badge_style,
        ));
    }
    push_combined_identity(&mut spans, s, args, col_widths, label_style);
    if !trailing_indicators {
        push_combined_slots(&mut spans, s, args, tick, addr_gap, ip_changes_slot_w);
    }

    // ── MTR trend spark ───────────────────────────────────────────────────────
    if show_inline_trend {
        let trend = s.mtr_trend(args.graph_interval);
        let spinner_showing =
            s.current_ip.is_none() || s.history.iter().rev().find(|s| !s.is_pending()).is_none();
        if !spinner_showing && trend != MtrTrend::AllDrops {
            spans.push(Span::raw("  "));
            spans.push(trend_spark_span(trend, args.ascii, &args.theme));
        } else {
            spans.push(Span::raw("   ")); // 3 spaces - same width as "  " + spark char
        }
    }

    // ── Stats: status badge → post_badge_spans (circles in list view) → numerical stats ──
    if trailing_indicators {
        spans.push(Span::raw("  "));
    }
    spans.extend(build_status_badge_spans(s, tick, &args.theme, args.ascii));
    if !post_badge_spans.is_empty() {
        spans.extend(post_badge_spans);
    }
    spans.extend(
        build_stats_line(
            s,
            &StatsLineOpts {
                ascii: args.ascii,
                stats_window: args.is_window(),
                shared_scale,
                cw: col_widths,
                show_range: false,
                show_status_badge: false,
                show_current_rtt: !skip_current_rtt,
                theme: &args.theme,
                show_drp,
                show_dup,
                tick,
                gap,
                verbose_labels: false,
                interval_ms: args.interval,
                graph_interval_ms: args.graph_interval,
            },
        )
        .spans,
    );

    if !log_fmt.is_empty() {
        spans.push(log_badge_span(log_fmt, args));
    }
    if trailing_indicators {
        push_trailing_indicators(&mut spans, s, tick, args);
    }

    Line::from(spans)
}

/// The resolve spinner and IP-change count, when a combined row puts them at
/// its end instead of in their slots.
fn push_trailing_indicators(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    tick: u64,
    args: &Args,
) {
    if s.resolving {
        spans.push(Span::raw("  "));
        spans.push(resolving_span(tick, args));
    }
    if s.ip_changes > 1 {
        let arrow = if args.ascii { "~" } else { "\u{21bb}" };
        spans.push(Span::styled(
            format!("  {}{}", arrow, s.ip_changes),
            Style::default().fg(args.theme.ip_change),
        ));
    }
}

/// ▲/▼ (then `pad`) when the target just moved up or down in the sort, else
/// two spaces.
pub(super) fn sort_arrow_span(sort_arrow: Option<bool>, args: &Args, pad: &str) -> Span<'static> {
    let Some(up) = sort_arrow else {
        return Span::raw("  ");
    };
    let sym = match (up, args.ascii) {
        (true, true) => "^",
        (true, false) => "▲",
        (false, true) => "v",
        (false, false) => "▼",
    };
    let color = if up {
        args.theme.rtt_good
    } else {
        args.theme.drop_color
    };
    Span::styled(
        format!("{sym}{pad}"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// The spinner frame shown while a DNS lookup is in flight.
pub(super) fn resolving_span(tick: u64, args: &Args) -> Span<'static> {
    let frames = if args.ascii {
        ["|", "/", "-", "\\"]
    } else {
        ["\u{25d0}", "\u{25d3}", "\u{25d1}", "\u{25d2}"] // ◐◓◑◒
    };
    Span::styled(
        frames[(tick as usize / 2) % 4],
        Style::default()
            .fg(args.theme.resolving)
            .add_modifier(Modifier::BOLD),
    )
}

/// "[csv ●]" marking the target being logged.
pub(super) fn log_badge_span(log_fmt: &str, args: &Args) -> Span<'static> {
    let tag = if args.ascii {
        format!("  [{}]", log_fmt)
    } else {
        format!("  [{} \u{25cf}]", log_fmt)
    };
    Span::styled(
        tag,
        Style::default()
            .fg(args.theme.log_badge)
            .add_modifier(Modifier::BOLD),
    )
}

/// The padded name and address columns of a combined row.
fn push_combined_identity(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    args: &Args,
    col_widths: &ColWidths,
    label_style: Style,
) {
    // name: custom label, or hostname for DNS targets, blank for pure IP targets
    let name = if s.custom_label {
        s.label.clone()
    } else if s.host.parse::<std::net::IpAddr>().is_err() {
        s.host.clone()
    } else {
        String::new()
    };
    // address: exec command for exec probes; resolved IP otherwise
    let addr: String = if !s.exec_cmd.is_empty() {
        let ell = if args.ascii { "..." } else { "\u{2026}" };
        let w = col_widths.label;
        let chars: Vec<char> = s.exec_cmd.chars().collect();
        if chars.len() <= w {
            s.exec_cmd.clone()
        } else {
            let ell_len = ell.chars().count();
            let take = w.saturating_sub(ell_len);
            format!("{}{}", chars[..take].iter().collect::<String>(), ell)
        }
    } else {
        match s.current_ip {
            None if args.ipv6 => "?:?:?:?:?:?:?:?".into(),
            None => "?.?.?.?".into(),
            Some(ip) => ip.to_string(),
        }
    };
    if col_widths.name_w > 0 {
        spans.push(Span::styled(
            format!("{:<w$}", name, w = col_widths.name_w),
            label_style,
        ));
        spans.push(Span::raw("  "));
    }
    // label == 0 means the addr column is hidden (via --columns / 'c' dialog)
    if col_widths.label > 0 {
        let addr_style = if col_widths.name_w > 0 && !name.is_empty() {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            label_style
        };
        spans.push(Span::styled(
            format!("{:<w$}", addr, w = col_widths.label),
            addr_style,
        ));
    }
}

/// The fixed-width resolving-spinner and IP-change slots after the address,
/// so the stats columns stay aligned.
fn push_combined_slots(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    args: &Args,
    tick: u64,
    addr_gap: usize,
    ip_changes_slot_w: usize,
) {
    // Resolving spinner slot (addr_gap chars wide) so stats columns stay aligned.
    if s.resolving {
        let pad = addr_gap.saturating_sub(1);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        spans.push(resolving_span(tick, args));
    } else {
        spans.push(Span::raw(" ".repeat(addr_gap)));
    }
    if ip_changes_slot_w > 0 {
        // Forced on shows the counter even at 0/1 changes; auto needs 2+.
        if args.column_vis.resolve.unwrap_or(s.ip_changes > 1) {
            let arrow = if args.ascii { "~" } else { "\u{21bb}" };
            let text = format!("{}{}", arrow, s.ip_changes);
            let pad = ip_changes_slot_w.saturating_sub(text.chars().count());
            spans.push(Span::styled(
                text,
                Style::default().fg(args.theme.ip_change),
            ));
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
        } else {
            spans.push(Span::raw(" ".repeat(ip_changes_slot_w)));
        }
    }
}
