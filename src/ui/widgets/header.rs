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

//! The per-target header line: identity, indicators, status badge and current RTT.

use super::*;
use crate::cli::Args;
use crate::state::{MtrTrend, TargetState};
use crate::time::Instant;
use crate::ui::{fmt_rtt_dec, ColWidths, Theme};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

/// How `build_header_line` draws a target's header.
pub struct HeaderLineOpts<'a> {
    /// One of several targets' headers: without `label_color`, the name is
    /// bold but not colored.
    pub is_multi: bool,
    pub mode_label: &'a str,
    pub log_fmt: &'a str,
    pub tick_count: u64,
    pub label_color: Option<Color>,
    pub show_mode_badge: bool,
    pub badge_pad_w: usize,
    pub max_width: u16,
    pub sort_arrow: Option<bool>,
    pub show_trailing_trend: bool,
}

pub fn build_header_line<'a>(s: &TargetState, args: &Args, opts: &HeaderLineOpts) -> Line<'a> {
    let &HeaderLineOpts {
        is_multi,
        mode_label,
        log_fmt,
        tick_count,
        label_color,
        show_mode_badge,
        badge_pad_w,
        max_width,
        sort_arrow,
        show_trailing_trend,
    } = opts;
    let label_style = if s.threshold_flash > 0 && s.threshold_flash % 2 == 1 {
        Style::default()
            .fg(args.theme.hostname_flash_fg)
            .bg(args.theme.hostname_flash_bg)
            .add_modifier(Modifier::BOLD)
    } else if let Some(c) = label_color {
        Style::default().fg(c).add_modifier(Modifier::BOLD)
    } else if is_multi {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(args.theme.hostname)
            .add_modifier(Modifier::BOLD)
    };

    let mut spans = vec![sort_arrow_span(sort_arrow, args, "")];
    // Mode badge - before the hostname, only when targets have mixed modes.
    // Padded to badge_pad_w so all hostnames start in the same column.
    if show_mode_badge {
        let mode_style = Style::default()
            .fg(args.theme.mode_color(mode_label))
            .add_modifier(Modifier::DIM);
        let sep = if args.ascii { ">" } else { "\u{203a}" }; // ›
        spans.push(Span::styled(
            format!("{:<w$} {} ", mode_label, sep, w = badge_pad_w),
            mode_style,
        ));
    }
    // Room left for an exec command after the arrow, badge, label and separator.
    let exec_avail = {
        let used = 1  // sort arrow
            + if show_mode_badge { badge_pad_w + 3 } else { 0 }
            + s.label.chars().count()
            + 2; // separator
        (max_width as usize).saturating_sub(used)
    };
    push_header_identity(&mut spans, s, args, label_style, exec_avail);
    push_header_indicators(&mut spans, s, args, tick_count, show_trailing_trend);

    // Log indicator (first target only)
    if !log_fmt.is_empty() {
        spans.push(log_badge_span(log_fmt, args));
    }

    Line::from(spans)
}

/// The target's name and address - or, for exec targets, its command, cut to
/// `exec_avail` columns.
fn push_header_identity(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    args: &Args,
    label_style: Style,
    exec_avail: usize,
) {
    let show_addr = args.column_vis.addr != Some(false);
    let name = if args.column_vis.name == Some(false) {
        None
    } else if s.custom_label {
        Some(s.label.clone())
    } else if s.host.parse::<std::net::IpAddr>().is_err() {
        Some(s.host.clone())
    } else {
        None
    };
    let dim = Style::default().add_modifier(Modifier::DIM);

    if !s.exec_cmd.is_empty() {
        let ell = if args.ascii { "..." } else { "\u{2026}" };
        let raw_chars: Vec<char> = s.exec_cmd.chars().collect();
        let displayed = if raw_chars.len() <= exec_avail {
            s.exec_cmd.clone()
        } else {
            let ell_len = ell.chars().count();
            let take = exec_avail.saturating_sub(ell_len);
            format!("{}{}", raw_chars[..take].iter().collect::<String>(), ell)
        };
        if let Some(n) = name {
            spans.push(Span::styled(n, label_style));
            spans.push(Span::raw("  "));
        }
        if show_addr {
            spans.push(Span::styled(displayed, dim));
        }
        return;
    }
    let addr = match s.current_ip {
        None if args.ipv6 && !args.ascii => "?:?:?:?:?:?:?:?".into(),
        None => "?.?.?.?".into(),
        Some(ip) => ip.to_string(),
    };
    match name {
        Some(n) => {
            spans.push(Span::styled(n, label_style));
            if show_addr {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(addr, dim));
            }
        }
        None if show_addr => spans.push(Span::styled(addr, label_style)),
        None => {}
    }
}

/// Resolving spinner, IP change counter and trailing MTR trend spark.
fn push_header_indicators(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    args: &Args,
    tick_count: u64,
    show_trailing_trend: bool,
) {
    // Resolving spinner (shown while DNS lookup is in flight)
    if s.resolving {
        spans.push(Span::raw("  "));
        spans.push(resolving_span(tick_count, args));
    }

    // IP change counter - auto: only shown when > 1 (single re-resolve is unremarkable);
    // forced on/off via --columns resolve / the 'c' dialog.
    if args.column_vis.resolve.unwrap_or(s.ip_changes > 1) {
        let arrow = if args.ascii { "~" } else { "\u{21bb}" };
        spans.push(Span::styled(
            format!("  {}{}", arrow, s.ip_changes),
            Style::default().fg(args.theme.ip_change),
        ));
    }

    // MTR trend spark (trailing - suppressed when compact mode puts it at the front)
    if show_trailing_trend {
        let trend = s.mtr_trend(args.graph_interval);
        let spinner_showing =
            s.current_ip.is_none() || s.history.iter().rev().find(|s| !s.is_pending()).is_none();
        if !spinner_showing && trend != MtrTrend::AllDrops {
            spans.push(Span::raw("  "));
            spans.push(trend_spark_span(trend, args.ascii, &args.theme));
        }
    }
}

/// Renders the 3-char UP/??/××/spinner status badge as a vec of spans (always 3 display chars wide).
/// Returns empty vec if the target is in an error or resolving-wait state (caller should
/// skip the badge and let build_stats_line render the status text instead).
pub fn build_status_badge_spans(
    s: &TargetState,
    tick: u64,
    theme: &Theme,
    ascii: bool,
) -> Vec<Span<'static>> {
    let spin_tick = crate::time::SystemTime::now()
        .duration_since(crate::time::UNIX_EPOCH)
        .map(|d| (d.as_millis() / 100) as usize)
        .unwrap_or(tick as usize);
    if s.current_ip.is_none() {
        let (frame_str, pad): (String, &'static str) = if ascii {
            let frames = &["\\", "-", "/", "|"];
            (frames[spin_tick % frames.len()].to_string(), "  ")
        } else {
            // 3-dot blob tracing the 12-position perimeter of the 4×4 braille grid CCW.
            let frames: &[&str] = &[
                "\u{280b}\u{2800}",
                "\u{2807}\u{2800}",
                "\u{2846}\u{2800}",
                "\u{28c4}\u{2800}",
                "\u{28c0}\u{2840}",
                "\u{2880}\u{28c0}",
                "\u{2800}\u{28e0}",
                "\u{2800}\u{28b0}",
                "\u{2800}\u{2838}",
                "\u{2800}\u{2819}",
                "\u{2808}\u{2809}",
                "\u{2809}\u{2801}",
            ];
            (frames[spin_tick % frames.len()].to_string(), " ")
        };
        return vec![
            Span::styled(
                frame_str,
                Style::default()
                    .fg(theme.resolving)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(pad),
        ];
    }
    // Binary up/down from the latest settled probe alone - recent drops are
    // the evt column's job, so a lossy target simply flips between the two.
    let latest = s.history.iter().rev().find(|s| !s.is_pending());
    match latest {
        Some(l) if l.is_drop() => {
            let bright = Style::default()
                .fg(theme.drop_color)
                .add_modifier(Modifier::BOLD);
            let x = if ascii { "xx" } else { "\u{00d7}\u{00d7}" }; // ××
            vec![Span::styled(x, bright), Span::raw(" ")]
        }
        // Up at last word, but overdue: not confirmed down until a probe times out.
        Some(_) if s.overdue => vec![
            Span::styled(
                "??",
                Style::default()
                    .fg(theme.rtt_warn)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ],
        Some(_) => {
            let now = Instant::now();
            let secs_since_drop = s
                .win_drop_times
                .iter()
                .map(|t| now.duration_since(*t).as_secs())
                .min();
            let up_color = match secs_since_drop {
                Some(e) if e < 5 => theme.rtt_warn, // just recovered: warn color (orange/red per theme)
                Some(e) if e < 30 => theme.ip_change, // recently had drops: yellow per theme
                _ => theme.rtt_good,                // all clear: green
            };
            vec![Span::styled(
                "UP ",
                Style::default().fg(up_color).add_modifier(Modifier::BOLD),
            )]
        }
        None => {
            // Waiting for first probe result - clockwise spinner, warm color
            let (frame_str, pad): (String, &'static str) = if ascii {
                let frames = &["|", "/", "-", "\\"];
                (frames[spin_tick % frames.len()].to_string(), "  ")
            } else {
                // 3-dot blob tracing the 12-position perimeter of the 4×4 braille grid CW.
                let frames: &[&str] = &[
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
                (frames[spin_tick % frames.len()].to_string(), " ")
            };
            vec![
                Span::styled(frame_str, Style::default().fg(Color::Gray)),
                Span::raw(pad),
            ]
        }
    }
}

/// The `evt` column, which sits between the UP/DN badge and the current RTT
/// (rather than among the extra stats).  Empty when the column is off.
/// Width: events + 1 (one-space separator before the rtt column).
pub fn build_events_lead_spans(
    s: &TargetState,
    cw: &ColWidths,
    ascii: bool,
    theme: &Theme,
    graph_interval_ms: u64,
) -> Vec<Span<'static>> {
    let Some(st_w) = cw.events else { return vec![] };
    let mut spans = Vec::new();
    if s.resolve_error.is_some() || (s.waiting && s.resolving) {
        spans.push(Span::raw(" ".repeat(st_w + 1)));
    } else if s.waiting {
        spans.push(Span::styled(
            format!("{:<w$}", "\u{2014}", w = st_w + 1),
            Style::default().add_modifier(Modifier::DIM),
        ));
    } else {
        // Each event glyph is its own span so it fades on its own clock.
        let cell = crate::ui::events_cell::events_cell(
            s,
            Instant::now(),
            s.mtr_trend(graph_interval_ms),
            ascii,
        );
        let text_w = cell.parts.len(); // every glyph is one column
        spans.extend(cell.spans(theme));
        spans.push(Span::raw(" ".repeat((st_w + 1).saturating_sub(text_w))));
    }
    spans
}

/// Events lead cell followed by the current-RTT value (what every row view
/// draws right after the status badge).
pub fn build_current_rtt_spans(
    s: &TargetState,
    cw: &ColWidths,
    ascii: bool,
    theme: &Theme,
    graph_interval_ms: u64,
) -> Vec<Span<'static>> {
    let mut spans = build_events_lead_spans(s, cw, ascii, theme, graph_interval_ms);
    spans.extend(current_rtt_value_spans(s, cw, theme));
    spans
}

fn current_rtt_value_spans(s: &TargetState, cw: &ColWidths, theme: &Theme) -> Vec<Span<'static>> {
    if s.resolve_error.is_some() || (s.waiting && s.resolving) {
        return vec![Span::raw(" ".repeat(cw.rtt.active_w()))];
    }
    let dim = Style::default().add_modifier(Modifier::DIM);
    let is_drop = s
        .history
        .iter()
        .rev()
        .find(|ss| !ss.is_pending())
        .map(|ss| ss.is_drop())
        .unwrap_or(false);
    if is_drop {
        let drop_style = Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::DIM);
        let col = &cw.rtt;
        return if col.frac_w > 0 {
            let n_int = 2.min(col.int_w);
            let n_frac = 3usize.saturating_sub(n_int).min(col.frac_w);
            vec![
                Span::styled(
                    format!("{:>w$}", "\u{2014}".repeat(n_int), w = col.int_w),
                    drop_style,
                ),
                Span::styled(
                    format!("{:<w$}", "\u{2014}".repeat(n_frac), w = col.frac_w),
                    drop_style,
                ),
            ]
        } else {
            let n = 3.min(col.compact);
            vec![Span::styled(
                format!("{:>w$}", "\u{2014}".repeat(n), w = col.compact),
                drop_style,
            )]
        };
    }
    if s.waiting {
        let d = "\u{2014}"; // -
        let col = &cw.rtt;
        return if col.frac_w > 0 {
            vec![
                Span::styled(format!("{:>w$}", d, w = col.int_w), dim),
                Span::styled(" ".repeat(col.frac_w), dim),
            ]
        } else {
            vec![Span::styled(format!("{:>w$}", d, w = col.compact), dim)]
        };
    }
    let lat_style = current_rtt_style(s, theme);
    let frac_style = lat_style.add_modifier(Modifier::DIM);
    let col = &cw.rtt;
    let sv = fmt_rtt_dec(s.last_rtt, col.decimals);
    if col.frac_w > 0 {
        if let Some(dot) = sv.find('.') {
            vec![
                Span::styled(format!("{:>w$}", &sv[..dot], w = col.int_w), lat_style),
                Span::styled(format!("{:<w$}", &sv[dot..], w = col.frac_w), frac_style),
            ]
        } else {
            vec![
                Span::styled(format!("{:>w$}", sv, w = col.int_w), lat_style),
                Span::styled(" ".repeat(col.frac_w), frac_style),
            ]
        }
    } else {
        let full = format!("{:>w$}", sv, w = col.compact);
        if let Some(dot) = full.find('.') {
            vec![
                Span::styled(full[..dot].to_string(), lat_style),
                Span::styled(full[dot..].to_string(), frac_style),
            ]
        } else {
            vec![Span::styled(full, lat_style)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overdue_badge_and_greyed_rtt_until_confirmed_down() {
        let theme = Theme::default();
        let badge = |s: &TargetState| -> String {
            build_status_badge_spans(s, 0, &theme, true)
                .iter()
                .map(|sp| sp.content.as_ref())
                .collect()
        };
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.current_ip = Some("127.0.0.1".parse().unwrap());
        for seq in 0..5 {
            s.record_sent(seq);
            s.record_result(seq, Ok(10.0), 0, false);
        }
        assert_eq!(badge(&s), "UP ");
        let grey = Some(Color::DarkGray);
        assert_ne!(current_rtt_style(&s, &theme).fg, grey);

        s.overdue = true;
        assert_eq!(badge(&s), "?? ");
        assert_eq!(current_rtt_style(&s, &theme).fg, grey);

        s.record_sent(5);
        s.record_result(5, Err(()), 0, false);
        assert_eq!(badge(&s), "xx ");
    }
}
