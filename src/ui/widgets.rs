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

use super::{
    fmt_count, fmt_cv, fmt_jitpct, fmt_loss_col, fmt_rtt, fmt_rtt_nodec, fmt_since,
    probe_status_spans, ColWidths, Quality, QualityCell, RttColWidth, Theme,
};
use crate::cli::{Args, BaseStat, ExtraStat};
use crate::constants::{BAR_ANIM_SECS, GRAPH_ANIM_SECS, TIER_FAST_PCT, TIER_HIGH_PCT};
use crate::state::{GraphColCache, MtrTrend, SparklineColCache, TargetState};
use crate::time::Instant;
use crate::types::Sample;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::cell::RefCell;

pub fn trend_spark_span(trend: MtrTrend, ascii: bool, theme: &Theme) -> Span<'static> {
    let (ch, style) = if ascii {
        // ASCII: 3-level - both steep and gentle collapse to the same glyph.
        // Up = improving (lower MTR), down = degrading (higher MTR).
        match trend {
            MtrTrend::WarmingUp => (".", Style::default().add_modifier(Modifier::DIM)),
            MtrTrend::SteepUp => (
                "v",
                Style::default()
                    .fg(theme.rtt_warn)
                    .add_modifier(Modifier::BOLD),
            ),
            MtrTrend::GentleUp => ("v", Style::default().fg(theme.rtt_warn)),
            MtrTrend::Flat => ("-", Style::default().add_modifier(Modifier::DIM)),
            MtrTrend::GentleDown => ("^", Style::default().fg(theme.rtt_good)),
            MtrTrend::SteepDown => (
                "^",
                Style::default()
                    .fg(theme.rtt_good)
                    .add_modifier(Modifier::BOLD),
            ),
            MtrTrend::AllDrops => (
                "x",
                Style::default()
                    .fg(theme.drop_color)
                    .add_modifier(Modifier::BOLD),
            ),
        }
    } else {
        // Unicode: 5-level using diagonal arrows for gentle changes.
        // Up = improving (lower MTR), down = degrading (higher MTR).
        match trend {
            MtrTrend::WarmingUp => ("·", Style::default().add_modifier(Modifier::DIM)),
            MtrTrend::SteepUp => (
                "↓",
                Style::default()
                    .fg(theme.rtt_warn)
                    .add_modifier(Modifier::BOLD),
            ),
            MtrTrend::GentleUp => ("↘", Style::default().fg(theme.rtt_warn)),
            MtrTrend::Flat => ("→", Style::default().add_modifier(Modifier::DIM)),
            MtrTrend::GentleDown => ("↗", Style::default().fg(theme.rtt_good)),
            MtrTrend::SteepDown => (
                "↑",
                Style::default()
                    .fg(theme.rtt_good)
                    .add_modifier(Modifier::BOLD),
            ),
            MtrTrend::AllDrops => (
                "✕",
                Style::default()
                    .fg(theme.drop_color)
                    .add_modifier(Modifier::BOLD),
            ),
        }
    };
    Span::styled(ch, style)
}

/// Combine two samples into one taking the peak RTT - drops dominate, otherwise
/// the higher RTT wins.  Used when multiple source samples map to a single output
/// column so that brief spikes survive aggregation.
fn combine_peak(a: &Sample, b: &Sample) -> Sample {
    if a.is_drop() || b.is_drop() {
        return Sample::Drop;
    }
    let av = a.rtt().unwrap_or(0.0);
    let bv = b.rtt().unwrap_or(0.0);
    let peak = av.max(bv);
    if peak > 0.0 {
        Sample::Hit(peak)
    } else {
        Sample::Pending
    }
}

/// Peak-aggregate a chunk of source samples into a single output sample.
fn bucket_peak(chunk: &[Sample]) -> Sample {
    if chunk.is_empty() {
        return Sample::Pending;
    }
    if chunk.iter().any(|s| s.is_drop()) {
        return Sample::Drop;
    }
    let peak = chunk.iter().filter_map(|s| s.rtt()).fold(0.0_f64, f64::max);
    if peak > 0.0 {
        Sample::Hit(peak)
    } else {
        Sample::Pending
    }
}

/// Map `src` (up to `span_cols` most-recent samples) into exactly `out_cols` output columns.
///
/// **Stretch** (take ≤ out_cols): each source sample fans out across multiple columns using a
/// right-anchored mapping so the newest sample always occupies the rightmost column.
///
/// **Compression** (take > out_cols): bucket-aggregate by peak RTT - each output column
/// represents `take/out_cols` source samples and shows the peak (drops dominate) so brief
/// spikes survive the down-sampling.  Right-anchored: rightmost bucket holds the newest.
///
/// Returns the resampled vec and `data_end` - the number of columns with real data
/// (remaining columns to the right are `Sample::Pending` padding during fill-up).
fn resample_to_cols(hist: &[Sample], span_cols: usize, out_cols: usize) -> (Vec<Sample>, usize) {
    if out_cols == 0 || span_cols == 0 {
        return (vec![Sample::Pending; out_cols], 0);
    }
    let take = span_cols.min(hist.len());

    // ── Compression: bucket-aggregate take samples into out_cols cols, peak per bucket.
    // Only with a full span of history: less must not stretch over the whole
    // width, or it would be drawn (and labelled) as covering the full span.
    if take == span_cols && take > out_cols {
        let src = &hist[hist.len() - take..];
        let mut v = vec![Sample::Pending; out_cols];
        for (col, slot) in v.iter_mut().enumerate() {
            let lo = (col * take) / out_cols;
            let hi = ((col + 1) * take) / out_cols;
            *slot = bucket_peak(&src[lo..hi]);
        }
        return (v, out_cols);
    }

    // ── Stretch/fill-up: left-anchored, fixed horizontal scale ──────────────
    // Oldest sample is at column 0; newest at data_end-1.  Blank columns are
    // on the RIGHT and disappear as history accumulates.  The scale is fixed:
    // each column represents span_cols/out_cols source samples throughout.
    let src = &hist[hist.len() - take..];
    let data_end = (take * out_cols).div_ceil(span_cols).min(out_cols);
    let mut v = vec![Sample::Pending; out_cols];
    for (col, slot) in v.iter_mut().enumerate().take(data_end) {
        let rc = data_end - 1 - col;
        let src_hi = take - rc * take / data_end;
        let src_lo = (take - (rc + 1) * take / data_end).min(src_hi.saturating_sub(1));
        if src_lo >= src.len() {
            break;
        }
        let chunk = &src[src_lo..src_hi.min(src.len())];
        *slot = bucket_peak(chunk);
    }
    (v, data_end)
}

/// Incrementally update the column cache for one target.
///
/// Uses a fixed advance rate of `out_cols/span_cols` columns per sample
/// throughout both fill-up and steady-state, so the horizontal scale is
/// constant and columns are stable (no shimmer from variable rate).
///
/// Each new source sample is processed individually:
///  - If `frac` does not cross an integer boundary, the sample is folded into
///    the live (rightmost) bucket as a peak - drops dominate, otherwise the
///    higher RTT wins.  This means brief spikes that share a bucket with
///    faster samples still survive into the displayed graph.
///  - If `frac` crosses one or more boundaries, those columns are "frozen"
///    and the sample starts a fresh live bucket on the right.  In stretch
///    mode (advance > 1) a single sample may freeze multiple columns.
///
/// - Fill-up (data_end < out_cols): each column advance appends on the right;
///   the blank region on the right shrinks as history accumulates.
/// - Steady-state (data_end == out_cols): each column advance evicts the
///   leftmost column and appends a new one on the right (scrolls left).
///
/// Viewport/span changes invalidate the cache and trigger a full rebuild.
fn update_col_cache(
    cache: &mut GraphColCache,
    hist: &[Sample],
    push_count: usize, // monotonic total pushes - stays accurate when hist.len() is capped
    span_cols: usize,
    out_cols: usize,
) {
    // ── Cache invalidation ──────────────────────────────────────────────────
    if cache.out_cols != out_cols || cache.span_cols != span_cols || cache.cols.len() != out_cols {
        let drain_count = cache.drain_count;
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        *cache = GraphColCache {
            cols,
            data_end,
            frac: 0.0,
            push_count,
            out_cols,
            span_cols,
            drain_count,
        };
        return;
    }

    // Use push_count (not hist.len()) so that push+drain cycles at capacity
    // are detected as new samples - hist.len() stays constant when capped.
    let new_samples = push_count.saturating_sub(cache.push_count);
    cache.push_count = push_count;

    if new_samples == 0 {
        return;
    }

    // Catching up from a long pause / huge backlog: rebuild from scratch
    // rather than running a long per-sample loop.
    if new_samples > out_cols.saturating_mul(2) {
        let drain_count = cache.drain_count;
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        cache.cols = cols;
        cache.data_end = data_end;
        cache.frac = 0.0;
        cache.drain_count = drain_count;
        return;
    }

    let advance = out_cols as f64 / span_cols as f64;
    let recent_start = hist.len().saturating_sub(new_samples);

    for sample in hist[recent_start..].iter() {
        cache.frac += advance;
        let cols_for_sample = cache.frac.floor() as usize;

        if cols_for_sample == 0 {
            // Live bucket: combine into the rightmost column as peak so spikes
            // are preserved when multiple samples share a column.
            if cache.data_end == 0 {
                cache.cols[0] = sample.clone();
                cache.data_end = 1;
            } else {
                let live = &mut cache.cols[cache.data_end - 1];
                *live = combine_peak(live, sample);
            }
            continue;
        }

        cache.frac -= cols_for_sample as f64;
        for _ in 0..cols_for_sample {
            if cache.data_end < out_cols {
                cache.cols[cache.data_end] = sample.clone();
                cache.data_end += 1;
            } else {
                cache.drain_count += 1;
                cache.cols.drain(..1);
                cache.cols.push(sample.clone());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub fn build_header_line<'a>(
    s: &TargetState,
    args: &Args,
    is_multi: bool,
    mode_label: &str,
    log_fmt: &str,
    tick_count: u64,
    label_color: Option<Color>,
    show_mode_badge: bool,
    badge_pad_w: usize,
    max_width: u16,
    sort_arrow: Option<bool>,
    show_trailing_trend: bool,
) -> Line<'a> {
    let mut spans = Vec::new();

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

    match sort_arrow {
        Some(up) => {
            let sym = if up {
                if args.ascii {
                    "^"
                } else {
                    "▲"
                }
            } else {
                if args.ascii {
                    "v"
                } else {
                    "▼"
                }
            };
            let color = if up {
                args.theme.rtt_good
            } else {
                args.theme.drop_color
            };
            spans.push(Span::styled(
                sym,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }
        None => spans.push(Span::raw("  ")),
    }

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

    if !s.exec_cmd.is_empty() {
        let used = 1  // sort arrow
            + if show_mode_badge { badge_pad_w + 3 } else { 0 }
            + s.label.chars().count()
            + 2; // separator
        let avail = (max_width as usize).saturating_sub(used);
        let ell = if args.ascii { "..." } else { "\u{2026}" };
        let raw_chars: Vec<char> = s.exec_cmd.chars().collect();
        let displayed = if raw_chars.len() <= avail {
            s.exec_cmd.clone()
        } else {
            let ell_len = ell.chars().count();
            let take = avail.saturating_sub(ell_len);
            format!("{}{}", raw_chars[..take].iter().collect::<String>(), ell)
        };
        if let Some(ref n) = name {
            spans.push(Span::styled(n.clone(), label_style));
            spans.push(Span::raw("  "));
        }
        if show_addr {
            spans.push(Span::styled(
                displayed,
                Style::default().add_modifier(Modifier::DIM),
            ));
        }
    } else {
        let addr = if s.current_ip.is_none() {
            if args.ascii {
                "?.?.?.?".into()
            } else if args.ipv6 {
                "?:?:?:?:?:?:?:?".into()
            } else {
                "?.?.?.?".into()
            }
        } else {
            s.current_ip
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| s.host.clone())
        };
        match name {
            Some(ref n) => {
                spans.push(Span::styled(n.clone(), label_style));
                if show_addr {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(
                        addr,
                        Style::default().add_modifier(Modifier::DIM),
                    ));
                }
            }
            None => {
                if show_addr {
                    spans.push(Span::styled(addr, label_style));
                }
            }
        }
    }

    // Resolving spinner (shown while DNS lookup is in flight)
    if s.resolving {
        let spinner_frames = if args.ascii {
            ["|", "/", "-", "\\"]
        } else {
            ["\u{25d0}", "\u{25d3}", "\u{25d1}", "\u{25d2}"] // ◐◓◑◒
        };
        let frame = spinner_frames[(tick_count as usize / 2) % 4];
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            frame,
            Style::default()
                .fg(args.theme.resolving)
                .add_modifier(Modifier::BOLD),
        ));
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

    // Log indicator (first target only)
    if !log_fmt.is_empty() {
        let tag = if args.ascii {
            format!("  [{}]", log_fmt)
        } else {
            format!("  [{} \u{25cf}]", log_fmt)
        };
        spans.push(Span::styled(
            tag,
            Style::default()
                .fg(args.theme.log_badge)
                .add_modifier(Modifier::BOLD),
        ));
    }

    Line::from(spans)
}

/// Renders the 3-char UP/××/spinner status badge as a vec of spans (always 3 display chars wide).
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
        let cell = super::events_cell::events_cell(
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
    let lat_style = latency_style(s.current_pct, theme);
    let frac_style = lat_style.add_modifier(Modifier::DIM);
    let sv = fmt_rtt(s.last_rtt);
    let col = &cw.rtt;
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

/// Column-layout descriptor for `build_stats_keys_line`.
///
/// Each field maps to a visible or unlabeled column in the stats row:
/// ```text
/// [lead] [probe] [name] [addr] [trailer] [status] rtt [pings_gap] [pings] avg mtr …
/// ```
/// Zero-width fields are omitted.
pub struct KeysPrefix {
    /// Unlabeled leading chars (border, sort-arrow placeholder, etc.).
    pub lead: usize,
    /// Probe-type badge column total width (0 = absent). Label: "mode".
    pub probe: usize,
    /// Name column total width including separator (0 = absent). Label: "name".
    pub name: usize,
    /// Address/host column width. Label: "addr".
    pub addr: usize,
    /// Unlabeled gap before the resolve-counter slot (resolving-spinner spacing).
    pub trailer: usize,
    /// Resolve-counter (ip-changes) slot width (0 = absent). Label: "res".
    pub resolve: usize,
    /// UP/DN status badge width (0 = absent). Label: "up".
    pub status: usize,
    /// Gap between the rtt value and the pings area (0 if no circles).
    pub pings_gap: usize,
    /// Pings / trend-circles column width (0 = absent). Label: "pings".
    pub pings: usize,
    /// Width of the inline range-bar slot between rtt and the stats columns (0 = absent).
    /// Compact/spark view inserts a stripped 28-char bar body plus 1 leading space here.
    pub inline_range_w: usize,
    /// Scale label shown in the inline range-bar header slot, e.g. " 0 ────── 200".
    pub inline_range_label: String,
    /// When non-empty, rendered instead of `inline_range_label` (used for animated scale transitions).
    pub inline_range_spans: Vec<Span<'static>>,
}

/// Builds a dim column-name header line whose labels align with the live stats row.
#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub fn build_stats_keys_line(
    pfx: &KeysPrefix,
    cw: &ColWidths,
    gap: usize,
    show_rtt: bool,
    show_drp: bool,
    show_dup: bool,
    ascii: bool,
    theme: &Theme,
) -> Line<'static> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let _ = theme;
    let mut spans: Vec<Span<'static>> = Vec::new();
    // A label wider than its column (e.g. "jitter" over a 5-wide value) would
    // push every later label right and run the line past the rows. Carry the
    // overflow as debt and pay it back out of later padding and gaps (always
    // leaving one space), so labels realign with their columns right after.
    let debt = std::cell::Cell::new(0usize);
    let lab = |text: &str, w: usize| -> Span<'static> {
        let n = text.chars().count();
        if n >= w {
            debt.set(debt.get() + n - w);
            Span::styled(text.to_string(), dim)
        } else {
            let take = debt.get().min(w - n);
            debt.set(debt.get() - take);
            Span::styled(format!("{text}{}", " ".repeat(w - n - take)), dim)
        }
    };
    let sp = |g: usize| -> Span<'static> {
        let take = debt.get().min(g.saturating_sub(1));
        debt.set(debt.get() - take);
        Span::raw(" ".repeat(g - take))
    };

    if pfx.lead > 0 {
        spans.push(Span::raw(" ".repeat(pfx.lead)));
    }
    if pfx.probe > 0 {
        spans.push(lab("mode", pfx.probe));
    }
    if pfx.name > 0 {
        spans.push(lab("name", pfx.name));
    }
    if pfx.addr > 0 {
        spans.push(lab("addr", pfx.addr));
    }
    if pfx.trailer > 0 {
        spans.push(Span::raw(" ".repeat(pfx.trailer)));
    }
    if pfx.resolve > 0 {
        spans.push(lab("res", pfx.resolve));
    }
    if pfx.status > 0 {
        spans.push(lab("up", pfx.status));
    }

    let rtt_w = cw.rtt.active_w();
    let jit_w = cw.jitter.active_w();
    let rng_w = cw.range_compact;

    if show_rtt {
        if let Some(st_w) = cw.events {
            spans.push(lab(super::events_cell::events_header(ascii), st_w + 1));
        }
        spans.push(lab("rtt", rtt_w));
    }
    if pfx.pings_gap > 0 {
        spans.push(sp(pfx.pings_gap));
    }
    if pfx.pings > 0 {
        spans.push(lab("recent", pfx.pings));
    }
    if pfx.inline_range_w > 0 {
        if !pfx.inline_range_spans.is_empty() {
            spans.extend(pfx.inline_range_spans.iter().cloned());
        } else {
            spans.push(Span::styled(
                format!(
                    "{:<w$}",
                    pfx.inline_range_label.as_str(),
                    w = pfx.inline_range_w
                ),
                dim,
            ));
        }
    }

    let hide = |b: &BaseStat| cw.hidden_base_stats.contains(b);
    if !hide(&BaseStat::Avg) {
        spans.push(sp(gap));
        spans.push(lab("avg", 1 + rtt_w));
    }
    if !hide(&BaseStat::Range) {
        spans.push(sp(gap));
        spans.push(lab("range", 1 + rng_w + 1 + rng_w));
    }
    if !hide(&BaseStat::Jitter) {
        spans.push(sp(gap));
        spans.push(lab("jitter", 1 + jit_w));
    }

    if show_drp && !hide(&BaseStat::Drops) {
        spans.push(sp(gap));
        spans.push(lab("loss", 1 + cw.drp));
    }
    if show_dup {
        spans.push(sp(gap));
        spans.push(lab("dup", cw.dup + 6));
    }

    for stat in &cw.stat_order {
        match stat {
            ExtraStat::Mtr => {
                if let Some(ref col) = cw.mtr {
                    spans.push(sp(gap));
                    spans.push(lab("mtr", 1 + col.active_w()));
                }
            }
            ExtraStat::Std => {
                if let Some(ref col) = cw.std {
                    spans.push(sp(gap));
                    spans.push(lab("std", 1 + col.active_w()));
                }
            }
            ExtraStat::P01 => {
                if let Some(ref col) = cw.p01 {
                    spans.push(sp(gap));
                    spans.push(lab("p01", 1 + col.active_w()));
                }
            }
            ExtraStat::P10 => {
                if let Some(ref col) = cw.p10 {
                    spans.push(sp(gap));
                    spans.push(lab("p10", 1 + col.active_w()));
                }
            }
            ExtraStat::P50 => {
                if let Some(ref col) = cw.p50 {
                    spans.push(sp(gap));
                    spans.push(lab("p50", 1 + col.active_w()));
                }
            }
            ExtraStat::P95 => {
                if let Some(ref col) = cw.p95 {
                    spans.push(sp(gap));
                    spans.push(lab("p95", 1 + col.active_w()));
                }
            }
            ExtraStat::P99 => {
                if let Some(ref col) = cw.p99 {
                    spans.push(sp(gap));
                    spans.push(lab("p99", 1 + col.active_w()));
                }
            }
            ExtraStat::Cv => {
                if let Some(cv_w) = cw.cv {
                    spans.push(sp(gap));
                    spans.push(lab("cv", 1 + cv_w));
                }
            }
            ExtraStat::Srtt => {
                if let Some(ref col) = cw.srtt {
                    spans.push(sp(gap));
                    spans.push(lab("srtt", 1 + col.active_w()));
                }
            }
            ExtraStat::Seen => {
                if let Some(seen_w) = cw.seen {
                    spans.push(sp(gap));
                    spans.push(lab("seen", 1 + seen_w));
                }
            }
            ExtraStat::Lost => {
                if let Some(lost_w) = cw.lost {
                    spans.push(sp(gap));
                    spans.push(lab("lost", 1 + lost_w));
                }
            }
            ExtraStat::Status => {
                if let Some(status_w) = cw.status {
                    spans.push(sp(gap));
                    spans.push(lab("status", 1 + status_w));
                }
            }
            ExtraStat::Quality => {
                if let Some(q_w) = cw.quality {
                    spans.push(sp(gap));
                    spans.push(lab("quality", 1 + q_w));
                }
            }
            ExtraStat::Jitpct => {
                if let Some(jp_w) = cw.jitpct {
                    spans.push(sp(gap));
                    spans.push(lab("jit%", 1 + jp_w));
                }
            }
            ExtraStat::Loss => {
                if let Some(ls_w) = cw.loss {
                    spans.push(sp(gap));
                    spans.push(lab("loss%", 1 + ls_w));
                }
            }
            _ => {}
        }
    }

    Line::from(spans)
}

/// Render the column-key names line and its separator rule into their respective areas.
pub fn render_col_key_rule(
    frame: &mut Frame,
    hdr: Line<'_>,
    hdr_area: Rect,
    rule_area: Rect,
    ascii: bool,
    theme: &Theme,
) {
    let rule_w: usize = hdr.spans.iter().map(|s| s.content.chars().count()).sum();
    frame.render_widget(Paragraph::new(hdr), hdr_area);
    let rule_ch = if ascii { "-" } else { "\u{2500}" };
    let rule = Line::from(Span::styled(
        rule_ch.repeat(rule_w),
        Style::default().fg(theme.c(theme.col_key_rule)),
    ));
    frame.render_widget(Paragraph::new(rule), rule_area);
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub fn build_stats_line<'a>(
    s: &TargetState,
    ascii: bool,
    stats_window: bool,
    shared_scale: f64,
    cw: &ColWidths,
    show_range: bool,
    show_status_badge: bool,
    show_current_rtt: bool,
    theme: &Theme,
    show_drp: bool,
    show_dup: bool,
    tick: u64,
    gap: usize,
    verbose_labels: bool,
    interval_ms: u64,
    graph_interval_ms: u64,
) -> Line<'a> {
    let is_drop = s
        .history
        .iter()
        .rev()
        .find(|s| !s.is_pending())
        .map(|s| s.is_drop())
        .unwrap_or(false);
    let dim = Style::default().add_modifier(Modifier::DIM);
    let mid = Style::default().fg(Color::Gray);
    let bright = Style::default().fg(Color::White);
    // Symbol/word for a stat label: verbose_labels swaps the single-char glyph for the
    // full word (with a trailing space, since word labels don't glue to the value the
    // way glyphs do).
    let sym = |ascii_c: &'static str, uni_c: &'static str, word: &'static str| -> String {
        if verbose_labels {
            format!("{} ", word)
        } else if ascii {
            ascii_c.to_string()
        } else {
            uni_c.to_string()
        }
    };

    // Render a decimal-aligned or compact RTT value into `spans`.
    // When col.frac_w > 0: int part right-aligned in col.int_w, frac part left-aligned in col.frac_w.
    // When col.frac_w == 0: whole string right-aligned in col.compact (original behaviour).
    let push_rtt_val = |spans: &mut Vec<Span<'static>>,
                        val: f64,
                        col: &RttColWidth,
                        int_style: Style,
                        frac_style: Style| {
        let sv = fmt_rtt(val);
        if col.frac_w > 0 {
            if let Some(dot) = sv.find('.') {
                spans.push(Span::styled(
                    format!("{:>w$}", &sv[..dot], w = col.int_w),
                    int_style,
                ));
                spans.push(Span::styled(
                    format!("{:<w$}", &sv[dot..], w = col.frac_w),
                    frac_style,
                ));
            } else {
                spans.push(Span::styled(
                    format!("{:>w$}", sv, w = col.int_w),
                    int_style,
                ));
                spans.push(Span::styled(
                    format!("{:w$}", "", w = col.frac_w),
                    frac_style,
                ));
            }
        } else {
            let full = format!("{:>w$}", sv, w = col.compact);
            if let Some(dot) = full.find('.') {
                spans.push(Span::styled(full[..dot].to_string(), int_style));
                spans.push(Span::styled(full[dot..].to_string(), frac_style));
            } else {
                spans.push(Span::styled(full, int_style));
            }
        }
    };

    // Render ∞ or - for a slot that has no numeric value, filling the same column width.
    let push_mtr_placeholder =
        |spans: &mut Vec<Span<'static>>, sym: &'static str, sym_style: Style, col: &RttColWidth| {
            if col.frac_w > 0 {
                spans.push(Span::styled(
                    format!("{:>w$}", sym, w = col.int_w),
                    sym_style,
                ));
                spans.push(Span::styled(format!("{:w$}", "", w = col.frac_w), dim));
            } else {
                spans.push(Span::styled(
                    format!("{:>w$}", sym, w = col.compact),
                    sym_style,
                ));
            }
        };

    let mut spans = Vec::new();
    if show_status_badge {
        spans.extend(build_status_badge_spans(s, tick, theme, ascii));
    }
    // Compact rows draw `evt` ahead of the current RTT (see build_events_lead_spans);
    // only the verbose paged view keeps it among the extras.
    if show_current_rtt && !verbose_labels {
        spans.extend(build_events_lead_spans(
            s,
            cw,
            ascii,
            theme,
            graph_interval_ms,
        ));
    }
    if is_drop {
        if show_current_rtt {
            let drop_style = Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::DIM);
            let col = &cw.rtt;
            if col.frac_w > 0 {
                let n_int = 2.min(col.int_w);
                let n_frac = 3usize.saturating_sub(n_int).min(col.frac_w);
                spans.push(Span::styled(
                    format!("{:>w$}", "\u{2014}".repeat(n_int), w = col.int_w),
                    drop_style,
                ));
                spans.push(Span::styled(
                    format!("{:<w$}", "\u{2014}".repeat(n_frac), w = col.frac_w),
                    drop_style,
                ));
            } else {
                let n = 3.min(col.compact);
                spans.push(Span::styled(
                    format!("{:>w$}", "\u{2014}".repeat(n), w = col.compact),
                    drop_style,
                ));
            }
        }
    } else if s.waiting {
        let d = "\u{2014}"; // -
        let hide_b = |b: &BaseStat| cw.hidden_base_stats.contains(b);
        if show_current_rtt {
            push_mtr_placeholder(&mut spans, d, dim, &cw.rtt);
        }
        let sp = " ".repeat(gap);
        if !hide_b(&BaseStat::Avg) {
            spans.push(Span::raw(sp.clone()));
            spans.push(Span::styled(sym("~", "\u{2248}", "avg"), dim));
            push_mtr_placeholder(&mut spans, d, dim, &cw.rtt);
        }
        if !hide_b(&BaseStat::Range) {
            spans.push(Span::raw(sp.clone()));
            spans.push(Span::styled(sym("r", "\u{21D5}", "range"), dim));
            spans.push(Span::styled(
                format!("{:>w$}", d, w = cw.range_compact),
                dim,
            ));
            spans.push(Span::styled("-", dim));
            spans.push(Span::styled(
                format!("{:>w$}", d, w = cw.range_compact),
                dim,
            ));
        }
        if !hide_b(&BaseStat::Jitter) {
            spans.push(Span::raw(sp.clone()));
            spans.push(Span::styled(sym("j", "\u{03b4}", "jitter"), dim));
            push_mtr_placeholder(&mut spans, d, dim, &cw.jitter);
        }
        // Extra stat placeholders for waiting state - rendered in stat_order
        for stat in &cw.stat_order {
            match stat {
                ExtraStat::Mtr => {
                    if let Some(ref col) = cw.mtr {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("w", "\u{03a9}", "mtr"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::Std => {
                    if let Some(ref col) = cw.std {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("s", "\u{00b1}", "std"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::P01 => {
                    if let Some(ref col) = cw.p01 {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("0", "\u{2080}", "p01"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::P10 => {
                    if let Some(ref col) = cw.p10 {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("1", "\u{2081}", "p10"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::P50 => {
                    if let Some(ref col) = cw.p50 {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("p", "\u{00bd}", "p50"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::P95 => {
                    if let Some(ref col) = cw.p95 {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("5", "\u{2085}", "p95"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::P99 => {
                    if let Some(ref col) = cw.p99 {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("9", "\u{2089}", "p99"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::Cv => {
                    if let Some(cv_w) = cw.cv {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("%", "%", "cv"), dim));
                        spans.push(Span::styled(format!("{:>w$}", d, w = cv_w), dim));
                    }
                }
                ExtraStat::Srtt => {
                    if let Some(ref col) = cw.srtt {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("t", "\u{03c4}", "srtt"), dim));
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
                ExtraStat::Seen => {
                    if let Some(seen_w) = cw.seen {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("u", "\u{2191}", "seen"), dim));
                        spans.push(Span::styled(format!("{:>w$}", d, w = seen_w), dim));
                    }
                }
                ExtraStat::Lost => {
                    if let Some(lost_w) = cw.lost {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("d", "\u{2193}", "lost"), dim));
                        spans.push(Span::styled(format!("{:>w$}", d, w = lost_w), dim));
                    }
                }
                ExtraStat::Status => {
                    if let Some(status_w) = cw.status {
                        spans.push(Span::raw(sp.clone()));
                        if verbose_labels {
                            spans.push(Span::styled("status ", dim));
                        }
                        spans.push(Span::styled(format!("{:<w$}", d, w = status_w + 1), dim));
                    }
                }
                ExtraStat::Quality => {
                    if let Some(q_w) = cw.quality {
                        spans.push(Span::raw(sp.clone()));
                        if verbose_labels {
                            spans.push(Span::styled("quality ", dim));
                        }
                        spans.push(Span::styled(format!("{:<w$}", d, w = q_w + 1), dim));
                    }
                }
                ExtraStat::Jitpct => {
                    if let Some(jp_w) = cw.jitpct {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("J", "\u{0394}", "jit%"), dim));
                        spans.push(Span::styled(format!("{:>w$}", d, w = jp_w), dim));
                    }
                }
                ExtraStat::Loss => {
                    if let Some(ls_w) = cw.loss {
                        spans.push(Span::raw(sp.clone()));
                        spans.push(Span::styled(sym("L", "\u{2113}", "loss%"), dim));
                        spans.push(Span::styled(format!("{:>w$}", d, w = ls_w), dim));
                    }
                }
                ExtraStat::Events => {
                    if let Some(st_w) = cw.events.filter(|_| verbose_labels) {
                        spans.push(Span::raw(sp.clone()));
                        if verbose_labels {
                            spans.push(Span::styled("events ", dim));
                        }
                        spans.push(Span::styled(format!("{:<w$}", d, w = st_w + 1), dim));
                    }
                }
                _ => {}
            }
        }
        return Line::from(spans);
    } else if show_current_rtt {
        let lat_style = latency_style(s.current_pct, theme);
        push_rtt_val(
            &mut spans,
            s.last_rtt,
            &cw.rtt,
            lat_style,
            lat_style.add_modifier(Modifier::DIM),
        );
    }

    let (avg_val, min_val, max_val, jit_val) = if stats_window {
        (s.win_avg(), s.win_min(), s.win_max(), s.win_jitter_avg())
    } else {
        (s.avg_latency(), s.life_min(), s.life_max(), s.avg_jitter())
    };

    let hide_b = |b: &BaseStat| cw.hidden_base_stats.contains(b);

    if !hide_b(&BaseStat::Avg) {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(sym("~", "\u{2248}", "avg"), dim));
        push_rtt_val(&mut spans, avg_val, &cw.rtt, bright, mid);
    }
    if !hide_b(&BaseStat::Range) {
        let push_range_val = |spans: &mut Vec<Span<'static>>, val: f64| {
            let sv = fmt_rtt_nodec(val);
            spans.push(Span::styled(
                format!("{:>w$}", sv, w = cw.range_compact),
                bright,
            ));
        };
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(sym("r", "\u{21D5}", "range"), dim));
        push_range_val(&mut spans, min_val);
        spans.push(Span::styled("-", dim));
        push_range_val(&mut spans, max_val);
    }
    if !hide_b(&BaseStat::Jitter) {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(sym("j", "\u{03b4}", "jitter"), dim));
        if jit_val > 0.0 {
            push_rtt_val(&mut spans, jit_val, &cw.jitter, bright, mid);
        } else {
            push_mtr_placeholder(&mut spans, "\u{2014}", dim, &cw.jitter);
        }
    }

    if show_drp && !hide_b(&BaseStat::Drops) {
        let (drop_count, drop_denom) = if stats_window {
            let total = s.win_drops as usize + s.window.len();
            (s.win_drops as u64, total as u64)
        } else {
            (s.drops as u64, s.total_sent)
        };
        let num_style = if s.drop_flash > 0 {
            Style::default()
                .fg(Color::White)
                .bg(theme.drop_color)
                .add_modifier(Modifier::BOLD)
        } else if drop_count > 0 && drop_denom > 0 {
            let rate = drop_count as f64 / drop_denom as f64;
            Style::default()
                .fg(theme.drop_num_color(rate))
                .add_modifier(Modifier::BOLD)
        } else {
            dim
        };
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(sym("v", "\u{21e3}", "loss"), dim));
        if drop_denom == 0 {
            spans.push(Span::styled(format!("{:>w$}", "\u{2014}", w = cw.drp), dim));
        } else {
            let num_str = fmt_count(drop_count);
            let denom_str = fmt_count(drop_denom);
            let pad = cw.drp.saturating_sub(num_str.len() + 1 + denom_str.len());
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(num_str, num_style));
            spans.push(Span::styled(if ascii { "/" } else { "\u{00b7}" }, dim)); // · (ASCII "." would read as a decimal)
            spans.push(Span::styled(denom_str, dim));
        }
    }

    if show_dup {
        let (dup_count, dup_denom) = if stats_window {
            let total = s.win_drops as usize + s.window.len();
            (s.win_dups as u64, total as u64)
        } else {
            (s.dups as u64, s.total_sent)
        };
        let dup_pct = if dup_denom == 0 {
            0.0
        } else {
            dup_count as f64 / dup_denom as f64 * 100.0
        };
        let dup_style = if dup_count > 0 {
            Style::default()
                .fg(theme.rtt_warn)
                .add_modifier(Modifier::BOLD)
        } else {
            bright
        };
        let dup_pct_str = format!(
            "{:>4}",
            if dup_pct < 10.0 {
                format!("{:.1}%", dup_pct)
            } else {
                format!("{:.0}%", dup_pct)
            }
        );
        spans.push(Span::raw(" ".repeat(gap)));
        spans.push(Span::styled(sym("+", "\u{2295}", "dup"), dim));
        spans.push(Span::styled(
            format!("{:>w$}", fmt_count(dup_count), w = cw.dup),
            dup_style,
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(dup_pct_str, dup_style));
    }

    // Optional extra stat columns - rendered in stat_order
    let d = "\u{2014}"; // - placeholder for unavailable values
    let has_drops = if stats_window {
        s.win_drops > 0
    } else {
        s.drops > 0
    };
    for stat in &cw.stat_order {
        spans.push(Span::raw(" ".repeat(gap)));
        match stat {
            ExtraStat::Mtr => {
                if let Some(ref col) = cw.mtr {
                    spans.push(Span::styled(sym("w", "\u{03a9}", "mtr"), dim)); // Ω
                    let mtr_val = if stats_window {
                        s.win_mtr()
                    } else {
                        s.life_mtr()
                    };
                    if let Some(mtr) = mtr_val {
                        push_rtt_val(&mut spans, mtr, col, bright, mid);
                    } else {
                        push_mtr_placeholder(
                            &mut spans,
                            if has_drops { "\u{221e}" } else { "~" },
                            if has_drops { bright } else { dim },
                            col,
                        );
                    }
                }
            }
            ExtraStat::Std => {
                if let Some(ref col) = cw.std {
                    spans.push(Span::styled(sym("s", "\u{00b1}", "std"), dim)); // ±
                    let std_val = if stats_window {
                        s.win_stddev()
                    } else {
                        s.life_stddev()
                    };
                    push_rtt_val(&mut spans, std_val, col, bright, mid);
                }
            }
            ExtraStat::P01 => {
                if let Some(ref col) = cw.p01 {
                    spans.push(Span::styled(sym("0", "\u{2080}", "p01"), dim)); // ₀
                    if stats_window && !s.window.is_empty() {
                        push_rtt_val(&mut spans, s.win_p01(), col, bright, mid);
                    } else if !stats_window && s.has_life_rtts() {
                        push_rtt_val(&mut spans, s.life_p01(), col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::P10 => {
                if let Some(ref col) = cw.p10 {
                    spans.push(Span::styled(sym("1", "\u{2081}", "p10"), dim)); // ₁
                    if stats_window && !s.window.is_empty() {
                        push_rtt_val(&mut spans, s.win_p10(), col, bright, mid);
                    } else if !stats_window && s.has_life_rtts() {
                        push_rtt_val(&mut spans, s.life_p10(), col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::P50 => {
                if let Some(ref col) = cw.p50 {
                    spans.push(Span::styled(sym("p", "\u{00bd}", "p50"), dim)); // ½
                    if stats_window && !s.window.is_empty() {
                        push_rtt_val(&mut spans, s.win_median(), col, bright, mid);
                    } else if !stats_window && s.has_life_rtts() {
                        push_rtt_val(&mut spans, s.life_median(), col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::P95 => {
                if let Some(ref col) = cw.p95 {
                    spans.push(Span::styled(sym("5", "\u{2085}", "p95"), dim)); // ₅
                    if stats_window && !s.window.is_empty() {
                        push_rtt_val(&mut spans, s.win_p95(), col, bright, mid);
                    } else if !stats_window && s.has_life_rtts() {
                        push_rtt_val(&mut spans, s.life_p95(), col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::P99 => {
                if let Some(ref col) = cw.p99 {
                    spans.push(Span::styled(sym("9", "\u{2089}", "p99"), dim)); // ₉
                    if stats_window && !s.window.is_empty() {
                        push_rtt_val(&mut spans, s.win_p99(), col, bright, mid);
                    } else if !stats_window && s.has_life_rtts() {
                        push_rtt_val(&mut spans, s.life_p99(), col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::Cv => {
                if let Some(cv_w) = cw.cv {
                    spans.push(Span::styled(sym("%", "%", "cv"), dim));
                    let cv = if stats_window {
                        s.win_cv()
                    } else {
                        s.life_cv()
                    };
                    if cv > 0.0 {
                        spans.push(Span::styled(
                            format!("{:>w$}", fmt_cv(cv), w = cv_w),
                            bright,
                        ));
                    } else {
                        spans.push(Span::styled(format!("{:>w$}", d, w = cv_w), dim));
                    }
                }
            }
            ExtraStat::Srtt => {
                if let Some(ref col) = cw.srtt {
                    spans.push(Span::styled(sym("t", "\u{03c4}", "srtt"), dim)); // τ
                    if s.srtt > 0.0 {
                        push_rtt_val(&mut spans, s.srtt, col, bright, mid);
                    } else {
                        push_mtr_placeholder(&mut spans, d, dim, col);
                    }
                }
            }
            ExtraStat::Seen | ExtraStat::Lost => {
                // Time since the last reply (seen, ↑) or drop (lost, ↓). Both read in
                // the drop colour while the target is down; "~" (never) is dimmed.
                let (w_opt, at, glyph) = if *stat == ExtraStat::Seen {
                    (cw.seen, s.last_up, sym("u", "\u{2191}", "seen"))
                } else {
                    (cw.lost, s.last_drop_at, sym("d", "\u{2193}", "lost"))
                };
                if let Some(w) = w_opt {
                    let style = if at.is_none() {
                        dim
                    } else if s.cur_drop_streak > 0 {
                        Style::default()
                            .fg(theme.drop_color)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        bright
                    };
                    spans.push(Span::styled(glyph, dim));
                    spans.push(Span::styled(
                        format!("{:>w$}", fmt_since(at, Instant::now()), w = w),
                        style,
                    ));
                }
            }
            ExtraStat::Status => {
                if let Some(status_w) = cw.status {
                    // No compact glyph (self-explanatory text, e.g. "ok · no loss for 30s") -
                    // only the single-target verbose view gets a word label. Left-aligned,
                    // unlike the numeric columns, since it's free text.
                    if verbose_labels {
                        spans.push(Span::styled("status ", dim));
                    }
                    let parts = probe_status_spans(
                        s,
                        Instant::now(),
                        interval_ms,
                        stats_window,
                        ascii,
                        theme,
                        bright,
                    );
                    let text_w: usize = parts.iter().map(|p| p.content.chars().count()).sum();
                    spans.extend(parts);
                    // +1: glyph-less columns still take the 1-col glyph slot the header
                    // and width budget reserve, so later columns line up with their labels.
                    if text_w < status_w + 1 {
                        spans.push(Span::raw(" ".repeat(status_w + 1 - text_w)));
                    }
                }
            }
            ExtraStat::Quality => {
                if let Some(q_w) = cw.quality {
                    // Self-explanatory word, so no glyph (like status). Left-aligned free text.
                    if verbose_labels {
                        spans.push(Span::styled("quality ", dim));
                    }
                    let cell = super::probe_quality_cell(s);
                    let style = match cell {
                        QualityCell::NoData => dim,
                        QualityCell::NoReply => Style::default().fg(theme.drop_color),
                        QualityCell::Good => Style::default()
                            .fg(theme.rtt_good)
                            .add_modifier(Modifier::DIM),
                        QualityCell::Word(Quality::Slow | Quality::Degraded, _) => {
                            Style::default().fg(theme.rtt_warn)
                        }
                        QualityCell::Word(_, _) => Style::default().fg(theme.ip_change),
                    };
                    spans.push(Span::styled(
                        format!("{:<w$}", cell.text(ascii), w = q_w + 1),
                        style,
                    )); // +1: see status
                }
            }
            ExtraStat::Jitpct => {
                if let Some(jp_w) = cw.jitpct {
                    // Window or lifetime, like the other numeric columns. Coloured like
                    // the quality column's "jittery" when it's past that grade's
                    // thresholds (incl. the ms floor, so a high % on a sub-ms RTT stays
                    // plain). Checked against the value shown, not the grade: the
                    // grade judges only the last few minutes (with hysteresis), which
                    // can differ from the window or lifetime this column covers.
                    spans.push(Span::styled(sym("J", "\u{0394}", "jit%"), dim)); // Δ
                    let pct = s.jitter_pct(stats_window);
                    let hot = s.jitter_over_threshold(stats_window);
                    let style = if pct.is_none() {
                        dim
                    } else if hot {
                        Style::default().fg(theme.ip_change)
                    } else {
                        bright
                    };
                    spans.push(Span::styled(
                        format!("{:>w$}", fmt_jitpct(pct), w = jp_w),
                        style,
                    ));
                }
            }
            ExtraStat::Loss => {
                if let Some(ls_w) = cw.loss {
                    // Window or lifetime, like the drops column, and coloured the same way.
                    spans.push(Span::styled(sym("L", "\u{2113}", "loss%"), dim)); // ℓ
                    let pct = s.loss_pct(stats_window);
                    let style = match pct {
                        Some(p) if p > 0.0 => Style::default()
                            .fg(theme.drop_num_color(p / 100.0))
                            .add_modifier(Modifier::BOLD),
                        _ => dim,
                    };
                    spans.push(Span::styled(
                        format!("{:>w$}", fmt_loss_col(pct), w = ls_w),
                        style,
                    ));
                }
            }
            ExtraStat::Events if !verbose_labels => {
                spans.pop();
            } // drawn ahead of the rtt column instead
            ExtraStat::Events => {
                if let Some(st_w) = cw.events {
                    // No column glyph (like status/quality); left-aligned. Each event
                    // glyph is its own span so it fades on its own clock.
                    if verbose_labels {
                        spans.push(Span::styled("events ", dim));
                    }
                    let cell = super::events_cell::events_cell(
                        s,
                        Instant::now(),
                        s.mtr_trend(graph_interval_ms),
                        ascii,
                    );
                    let text_w = cell.parts.len(); // every glyph is one column
                    spans.extend(cell.spans(theme));
                    spans.push(Span::raw(" ".repeat((st_w + 1).saturating_sub(text_w))));
                    // +1: see status
                }
            }
            _ => {
                spans.pop();
            } // remove the gap we pushed for unrecognised/pseudo variants
        }
    }

    // Range bar (suppressed in fullscreen mode - shown separately)
    if show_range {
        for span in build_range_bar_spans(s, ascii, shared_scale, theme, 28, false) {
            spans.push(span);
        }
    }

    Line::from(spans)
}

/// One-row combined line for multi-target fullscreen (used when width >= 120):
///   [label padded]  [stats]  [mode  spinner/changes]
#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub fn build_combined_row_line<'a>(
    s: &TargetState,
    args: &Args,
    mode_label: &str,
    col_widths: &ColWidths,
    label_color: Color,
    shared_scale: f64,
    tick: u64,
    log_fmt: &str,
    global_mode: Option<&str>, // Some(m) when all targets share mode m → suppress badge if this target matches
    badge_pad_w: usize,
    ip_changes_slot_w: usize, // fixed width of ip-changes slot (0 = no target has changes > 1)
    sort_arrow: Option<bool>,
    show_drp: bool,
    show_dup: bool,
    show_inline_trend: bool,
    post_badge_spans: Vec<Span<'static>>,
    trailing_indicators: bool,
    skip_current_rtt: bool,
    gap: usize,
    addr_gap: usize,
) -> Line<'a> {
    let mut spans: Vec<Span<'static>> = Vec::new();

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
    match sort_arrow {
        Some(up) => {
            let sym = if up {
                if args.ascii {
                    "^ "
                } else {
                    "▲ "
                }
            } else {
                if args.ascii {
                    "v "
                } else {
                    "▼ "
                }
            };
            let color = if up {
                args.theme.rtt_good
            } else {
                args.theme.drop_color
            };
            spans.push(Span::styled(
                sym,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }
        None => spans.push(Span::raw("  ")),
    }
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
    } else if s.current_ip.is_none() {
        if args.ipv6 {
            "?:?:?:?:?:?:?:?".into()
        } else {
            "?.?.?.?".into()
        }
    } else {
        s.current_ip
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| s.host.clone())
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

    if !trailing_indicators {
        // Resolving spinner slot (addr_gap chars wide) so stats columns stay aligned.
        if s.resolving {
            let frames = if args.ascii {
                ["|", "/", "-", "\\"]
            } else {
                ["\u{25d0}", "\u{25d3}", "\u{25d1}", "\u{25d2}"]
            };
            let pad = addr_gap.saturating_sub(1);
            if pad > 0 {
                spans.push(Span::raw(" ".repeat(pad)));
            }
            spans.push(Span::styled(
                frames[(tick as usize / 2) % 4],
                Style::default()
                    .fg(args.theme.resolving)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::raw(" ".repeat(addr_gap)));
        }
        if ip_changes_slot_w > 0 {
            // Forced on shows the counter even at 0/1 changes; auto needs 2+.
            if args.column_vis.resolve.unwrap_or(s.ip_changes > 1) {
                let arrow = if args.ascii { "~" } else { "\u{21bb}" };
                let text = format!("{}{}", arrow, s.ip_changes);
                spans.push(Span::styled(
                    text.clone(),
                    Style::default().fg(args.theme.ip_change),
                ));
                let pad = ip_changes_slot_w.saturating_sub(text.chars().count());
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
            } else {
                spans.push(Span::raw(" ".repeat(ip_changes_slot_w)));
            }
        }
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
            args.ascii,
            args.is_window(),
            shared_scale,
            col_widths,
            false,
            false,
            !skip_current_rtt,
            &args.theme,
            show_drp,
            show_dup,
            tick,
            gap,
            false,
            args.interval,
            args.graph_interval,
        )
        .spans,
    );

    if !log_fmt.is_empty() {
        let tag = if args.ascii {
            format!("  [{}]", log_fmt)
        } else {
            format!("  [{} \u{25cf}]", log_fmt)
        };
        spans.push(Span::styled(
            tag,
            Style::default()
                .fg(args.theme.log_badge)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if trailing_indicators {
        if s.resolving {
            let frames = if args.ascii {
                ["|", "/", "-", "\\"]
            } else {
                ["\u{25d0}", "\u{25d3}", "\u{25d1}", "\u{25d2}"]
            };
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                frames[(tick as usize / 2) % 4],
                Style::default()
                    .fg(args.theme.resolving)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if s.ip_changes > 1 {
            let arrow = if args.ascii { "~" } else { "\u{21bb}" };
            spans.push(Span::styled(
                format!("  {}{}", arrow, s.ip_changes),
                Style::default().fg(args.theme.ip_change),
            ));
        }
    }

    Line::from(spans)
}

/// Color a latency value using pct deviation from the recent p95 baseline.
/// Three tiers, no background:  < −30% = green  |  −30–75% = white  |  > +75% = red
pub fn latency_style(pct: f64, theme: &Theme) -> Style {
    if pct > TIER_HIGH_PCT {
        Style::default().fg(theme.drop_color)
    } else if pct < TIER_FAST_PCT {
        Style::default().fg(theme.rtt_good)
    } else {
        Style::default().fg(theme.rtt_normal)
    }
}

#[expect(clippy::too_many_lines)]
pub fn build_range_bar_spans(
    s: &TargetState,
    ascii: bool,
    scale_max: f64,
    theme: &Theme,
    bar_width: usize,
    show_col_keys: bool,
) -> Vec<Span<'static>> {
    #[allow(non_snake_case)]
    let BAR_WIDTH = bar_width;
    let dim = Style::default().add_modifier(Modifier::DIM);
    let bright = Style::default().fg(Color::White);

    // "Never responded" and "sustained drop after alarm flash" show a blank dark-red bar.
    // last_rtt/bar_ema are only set on successful probes, so both <= 0 means no hit ever.
    // For the drop check we find the last *resolved* (non-pending) probe to avoid the
    // in-flight Pending entry masking the true current state.
    let never_responded = s.last_rtt <= 0.0 && s.bar_ema <= 0.0;
    let last_resolved_drop = s
        .history
        .iter()
        .rev()
        .find(|h| !matches!(*h, Sample::Pending))
        .map(|h| matches!(h, Sample::Drop))
        .unwrap_or(false);
    if never_responded || (last_resolved_drop && s.drop_flash == 0) {
        let dark_red = Color::Rgb(50, 10, 10);
        let style = Style::default().fg(dark_red);
        let ch = if ascii { "-" } else { "\u{2500}" };
        return vec![
            Span::styled("range", style),
            Span::styled("  ", style),
            Span::styled("0", style),
            Span::styled("ms [", style),
            Span::styled(ch.repeat(BAR_WIDTH), style),
            Span::styled("] ", style),
            Span::styled(format!("{}", scale_max as u64), style),
            Span::styled("ms", style),
        ];
    }

    let mut spans = vec![
        Span::styled("range", dim),
        Span::styled("  ", dim),
        Span::styled("0", bright),
    ];
    spans.push(Span::styled("ms [", dim));

    if s.scale_anim.is_some() && !show_col_keys {
        // scale_anim counts DOWN: 5 → 4 → 3 → 2 → 1 → 0 (then None)
        // Scale-up  (anim_up=true)  sweeps LEFT→RIGHT: wavefront travels 0..BAR_WIDTH
        // Scale-down (anim_up=false) sweeps RIGHT→LEFT: wavefront travels BAR_WIDTH..0
        //
        // A travelling label rides the wavefront, e.g. "→200→" or "←100←".
        // Positions inside the label slot render label chars; all others render
        // live data under whichever scale governs that side of the boundary.
        // When show_col_keys is true the col-key header already shows this animation,
        // so the bar renders statically with the new scale.

        // Wall-clock based progress: smooth at any render rate.
        const BAR_ANIM_STEPS: usize = 40;
        let elapsed = s
            .bar_anim_start
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let steps_done =
            ((elapsed / BAR_ANIM_SECS * BAR_ANIM_STEPS as f64) as usize).min(BAR_ANIM_STEPS);
        let old_scale = if s.bar_anim_old > 0.0 {
            s.bar_anim_old
        } else {
            scale_max
        };

        // Build the travelling label string (arrows on both sides + new scale value)
        let label_str: String = if ascii {
            if s.bar_anim_up {
                format!("->{}->", scale_max as u64)
            } else {
                format!("<-{}<-", scale_max as u64)
            }
        } else if s.bar_anim_up {
            format!("\u{2192}{}\u{2192}", scale_max as u64)
        } else {
            format!("\u{2190}{}\u{2190}", scale_max as u64)
        };
        let label_chars: Vec<char> = label_str.chars().collect();
        let label_len = label_chars.len();

        // Wavefront position: left edge of the label.
        // Scale-up:   travels from -(label_len-1) to BAR_WIDTH-1 over 8 steps
        //             so at step 5/5 the label's right edge is at BAR_WIDTH-1
        // Scale-down: travels from BAR_WIDTH to 0 (right→left), label trails left
        let wavefront: isize = if s.bar_anim_up {
            // label right-edge reaches BAR_WIDTH-1 at step 5
            let right_edge = ((steps_done * BAR_WIDTH) / 40) as isize - 1;
            right_edge - label_len as isize + 1
        } else {
            // label left-edge starts at BAR_WIDTH, ends at 0

            BAR_WIDTH as isize - ((steps_done * BAR_WIDTH) / 40) as isize
        };

        // boundary: the column just past the label where old/new scale split
        // Everything behind the wavefront (already swept) = new scale.
        // Everything ahead = old scale.
        let boundary: usize = if s.bar_anim_up {
            // new region is to the LEFT of wavefront
            wavefront.max(0) as usize
        } else {
            // new region is to the RIGHT of wavefront+label
            (wavefront + label_len as isize).clamp(0, BAR_WIDTH as isize) as usize
        };

        let scale_for = |pos: usize| -> f64 {
            let in_new = if s.bar_anim_up {
                pos < boundary
            } else {
                pos >= boundary
            };
            if in_new {
                scale_max
            } else {
                old_scale
            }
        };

        let is_drop = matches!(s.history.last(), Some(Sample::Drop));
        let band_lo = s.win_p10();
        let band_hi = s.win_p90();
        let win_avg = s.win_avg();
        let win_p95 = s.win_p95();
        let prev_rtt = s
            .history
            .iter()
            .rev()
            .filter_map(|s| s.rtt())
            .nth(1)
            .unwrap_or(s.last_rtt);
        let trail_brightness = theme.range_trail;

        // Compute positions using each column's governing scale (old vs new during transition).
        let approx_pos_for = |v: f64| -> usize {
            if scale_max > 0.0 {
                ((v / scale_max) * (BAR_WIDTH - 1) as f64) as usize
            } else {
                0
            }
            .min(BAR_WIDTH - 1)
        };
        let governed_pos = |v: f64| -> Option<usize> {
            if v <= 0.0 || v >= f64::MAX {
                return None;
            }
            let ap = approx_pos_for(v);
            let g = scale_for(ap);
            if g > 0.0 {
                Some((((v / g) * (BAR_WIDTH - 1) as f64) as usize).min(BAR_WIDTH - 1))
            } else {
                None
            }
        };
        let cur_rtt = if s.bar_ema > 0.0 {
            s.bar_ema
        } else {
            s.last_rtt
        };
        let cur_pos = governed_pos(cur_rtt).unwrap_or(0);
        let avg_pos = if win_avg > 0.0 {
            governed_pos(win_avg)
        } else {
            None
        };
        let p95_pos = if win_p95 > 0.0 {
            governed_pos(win_p95)
        } else {
            None
        };
        let band: Option<(usize, usize)> = if band_hi > 0.0 && band_hi > band_lo {
            match (governed_pos(band_lo), governed_pos(band_hi)) {
                (Some(lo), Some(hi)) if hi > lo => Some((lo, hi)),
                _ => None,
            }
        } else {
            None
        };

        let cur_style = latency_style(s.current_pct, theme).add_modifier(Modifier::BOLD);
        let avg_style = Style::default()
            .fg(theme.rtt_normal)
            .add_modifier(Modifier::BOLD);
        let p95_style = Style::default()
            .fg(theme.rtt_warn)
            .add_modifier(Modifier::BOLD);
        let band_style_for = |pos: usize| -> Style {
            if avg_pos.is_some_and(|a| pos < a) {
                Style::default()
                    .fg(theme.rtt_good)
                    .add_modifier(Modifier::DIM)
            } else if p95_pos.is_some_and(|p| pos >= p) {
                Style::default()
                    .fg(theme.rtt_warn)
                    .add_modifier(Modifier::DIM)
            } else {
                Style::default().fg(Color::DarkGray)
            }
        };

        let label_style = Style::default()
            .fg(Color::Black)
            .bg(theme.c(theme.range_scale))
            .add_modifier(Modifier::BOLD);

        let mut pos = 0usize;
        while pos < BAR_WIDTH {
            let wf = wavefront;
            // Is this column inside the travelling label?
            if (pos as isize) >= wf && (pos as isize) < wf + label_len as isize {
                let ch_idx = (pos as isize - wf) as usize;
                // Emit as many label chars as fit in one span (all same style)
                let chars_left = label_len - ch_idx;
                let cols_left = BAR_WIDTH - pos;
                let emit = chars_left.min(cols_left);
                let slice: String = label_chars[ch_idx..ch_idx + emit].iter().collect();
                spans.push(Span::styled(slice, label_style));
                pos += emit;
                continue;
            }

            if is_drop {
                if pos.is_multiple_of(2) {
                    spans.push(Span::styled(
                        if ascii { "." } else { "\u{00b7}" },
                        Style::default().fg(Color::Rgb(110, 22, 22)),
                    ));
                } else {
                    spans.push(Span::raw(" "));
                }
                pos += 1;
                continue;
            }
            if pos == cur_pos {
                let marker = if s.last_rtt > prev_rtt * 1.10 {
                    if ascii {
                        "^"
                    } else {
                        "\u{2197}"
                    }
                } else if s.last_rtt < prev_rtt * 0.90 {
                    if ascii {
                        "v"
                    } else {
                        "\u{2198}"
                    }
                } else {
                    if ascii {
                        "."
                    } else {
                        "\u{25cf}"
                    }
                };
                spans.push(Span::styled(marker, cur_style));
                pos += 1;
                continue;
            }
            if avg_pos == Some(pos) {
                spans.push(Span::styled(
                    if ascii { "*" } else { "\u{25c6}" },
                    avg_style,
                ));
                pos += 1;
                continue;
            }
            if p95_pos == Some(pos) {
                spans.push(Span::styled(
                    if ascii { ">" } else { "\u{25b8}" },
                    p95_style,
                ));
                pos += 1;
                continue;
            }
            if !ascii {
                let mut is_trail = false;
                for (age, &trail_frac) in s.trail.iter().enumerate().skip(1) {
                    let trail_pos =
                        (trail_frac as f64 * (BAR_WIDTH.saturating_sub(1)) as f64).round() as usize;
                    if trail_pos == pos {
                        let br = trail_brightness[(age - 1).min(3)];
                        spans.push(Span::styled(
                            "\u{2022}",
                            Style::default().fg(Color::Rgb(br, br, br)),
                        ));
                        is_trail = true;
                        break;
                    }
                }
                if is_trail {
                    pos += 1;
                    continue;
                }
            }
            let in_band = band.is_some_and(|(lo, hi)| pos >= lo && pos <= hi);
            spans.push(Span::styled(
                if ascii {
                    if in_band {
                        "="
                    } else {
                        "-"
                    }
                } else {
                    "\u{2500}"
                },
                if in_band { band_style_for(pos) } else { dim },
            ));
            pos += 1;
        }

        // Right label: interpolate scale number from old→new proportional to animation progress.
        let frac = steps_done as f64 / BAR_ANIM_STEPS as f64;
        let displayed_scale = (old_scale + (scale_max - old_scale) * frac).round() as u64;
        let scale_label_style = Style::default()
            .fg(theme.c(theme.range_scale))
            .add_modifier(Modifier::BOLD);
        spans.push(Span::styled("] ", dim));
        spans.push(Span::styled(
            format!("{}", displayed_scale),
            scale_label_style,
        ));
        spans.push(Span::styled("ms", dim));
        return spans;
    }

    let is_drop = matches!(s.history.last(), Some(Sample::Drop));
    let band_lo = s.win_p10();
    let band_hi = s.win_p90();
    let win_avg = s.win_avg();
    let win_p95 = s.win_p95();

    let value_to_pos = |v: f64| -> usize {
        if scale_max > 0.0 {
            ((v / scale_max) * (BAR_WIDTH - 1) as f64) as usize
        } else {
            0
        }
        .min(BAR_WIDTH - 1)
    };

    let cur_rtt = if s.bar_ema > 0.0 {
        s.bar_ema
    } else {
        s.last_rtt
    };
    let cur_pos = value_to_pos(cur_rtt);
    let avg_pos: Option<usize> = if win_avg > 0.0 {
        Some(value_to_pos(win_avg))
    } else {
        None
    };
    let p95_pos: Option<usize> = if win_p95 > 0.0 {
        Some(value_to_pos(win_p95))
    } else {
        None
    };
    let band: Option<(usize, usize)> = if band_hi > 0.0 && band_hi > band_lo {
        let (lo, hi) = (value_to_pos(band_lo), value_to_pos(band_hi));
        if hi > lo {
            Some((lo, hi))
        } else {
            None
        }
    } else {
        None
    };

    let prev_rtt = s
        .history
        .iter()
        .rev()
        .filter_map(|s| s.rtt())
        .nth(1)
        .unwrap_or(s.last_rtt);
    let trail_brightness = theme.range_trail;
    let cur_style = latency_style(s.current_pct, theme).add_modifier(Modifier::BOLD);
    let avg_style = Style::default()
        .fg(theme.rtt_normal)
        .add_modifier(Modifier::BOLD);
    let p95_style = Style::default()
        .fg(theme.rtt_warn)
        .add_modifier(Modifier::BOLD);
    let band_style_for = |pos: usize| -> Style {
        if avg_pos.is_some_and(|a| pos < a) {
            Style::default()
                .fg(theme.rtt_good)
                .add_modifier(Modifier::DIM)
        } else if p95_pos.is_some_and(|p| pos >= p) {
            Style::default()
                .fg(theme.rtt_warn)
                .add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(Color::DarkGray)
        }
    };

    for pos in 0..BAR_WIDTH {
        if is_drop {
            if pos % 2 == 0 {
                spans.push(Span::styled(
                    if ascii { "." } else { "\u{00b7}" },
                    Style::default().fg(Color::Rgb(110, 22, 22)),
                ));
            } else {
                spans.push(Span::raw(" "));
            }
            continue;
        }
        if pos == cur_pos {
            let marker = if s.last_rtt > prev_rtt * 1.10 {
                if ascii {
                    "^"
                } else {
                    "\u{2197}"
                }
            } else if s.last_rtt < prev_rtt * 0.90 {
                if ascii {
                    "v"
                } else {
                    "\u{2198}"
                }
            } else {
                if ascii {
                    "."
                } else {
                    "\u{25cf}"
                }
            };
            spans.push(Span::styled(marker, cur_style));
            continue;
        }
        if avg_pos == Some(pos) {
            spans.push(Span::styled(
                if ascii { "*" } else { "\u{25c6}" },
                avg_style,
            ));
            continue;
        }
        if p95_pos == Some(pos) {
            spans.push(Span::styled(
                if ascii { ">" } else { "\u{25b8}" },
                p95_style,
            ));
            continue;
        }
        if !ascii {
            let mut is_trail = false;
            for (age, &trail_frac) in s.trail.iter().enumerate().skip(1) {
                let trail_pos =
                    (trail_frac as f64 * (BAR_WIDTH.saturating_sub(1)) as f64).round() as usize;
                if trail_pos == pos {
                    let br = trail_brightness[(age - 1).min(3)];
                    spans.push(Span::styled(
                        "\u{2022}",
                        Style::default().fg(Color::Rgb(br, br, br)),
                    ));
                    is_trail = true;
                    break;
                }
            }
            if is_trail {
                continue;
            }
        }
        let in_band = band.is_some_and(|(lo, hi)| pos >= lo && pos <= hi);
        spans.push(Span::styled(
            if ascii {
                if in_band {
                    "="
                } else {
                    "-"
                }
            } else {
                "\u{2500}"
            },
            if in_band { band_style_for(pos) } else { dim },
        ));
    }

    spans.push(Span::styled("] ", dim));
    spans.push(Span::styled(format!("{}", scale_max as u64), bright));
    spans.push(Span::styled("ms", dim));
    spans
}

pub const TARGET_SPARK_W: usize = 10;
pub const TARGET_SPARK_MIN: usize = 5;

/// Cap on the single-target view's large recent-trend bar. Unlike
/// `TARGET_SPARK_W` (the compact per-row sparkline column), this row gets a
/// full row to itself, but a very wide terminal would otherwise stretch it
/// out to dozens of probes that are mostly at the same fully-faded age
/// brightness (see `brightness_for` below) - stretching it wider stops
/// adding useful signal past this point.
pub const SINGLE_RECENT_MAX_W: usize = 60;

/// Animated spans for the inline range-bar column-key slot during a scale transition.
pub fn build_key_scale_anim_spans(
    s: &crate::state::TargetState,
    _anim_tick: u8,
    scale_max: f64,
    bar_w: usize,
    ascii: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let label_style = Style::default()
        .fg(Color::Black)
        .bg(theme.c(theme.range_scale))
        .add_modifier(Modifier::BOLD);
    let dash_ch = if ascii { "-" } else { "\u{2500}" };
    const BAR_ANIM_STEPS: usize = 40;
    let elapsed = s
        .bar_anim_start
        .map(|t| t.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let steps_done =
        ((elapsed / BAR_ANIM_SECS * BAR_ANIM_STEPS as f64) as usize).min(BAR_ANIM_STEPS);
    let label_str: String = if ascii {
        if s.bar_anim_up {
            format!("->{}->", scale_max as u64)
        } else {
            format!("<-{}<-", scale_max as u64)
        }
    } else if s.bar_anim_up {
        format!("\u{2192}{}\u{2192}", scale_max as u64)
    } else {
        format!("\u{2190}{}\u{2190}", scale_max as u64)
    };
    let label_chars: Vec<char> = label_str.chars().collect();
    let label_len = label_chars.len();
    // Background scale = old value (before this transition); sweep paints over it as needed.
    // Only reverts to scale_max after animation ends (static path in inline_range_key).
    let bg_scale = if s.bar_anim_old > 0.0 {
        s.bar_anim_old
    } else {
        scale_max
    };
    let scale_str = format!("{}", bg_scale as u64);
    let scale_chars: Vec<char> = scale_str.chars().collect();
    let scale_start = bar_w.saturating_sub(scale_chars.len()); // first pos covered by scale number
    let wavefront: isize = if s.bar_anim_up {
        let right_edge = ((steps_done * bar_w) / 40) as isize - 1;
        right_edge - label_len as isize + 1
    } else {
        bar_w as isize - ((steps_done * bar_w) / 40) as isize
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    spans.push(Span::styled(" ", dim));
    spans.push(Span::styled("0", dim));
    let mut pos = 1usize;
    while pos < bar_w {
        if (pos as isize) >= wavefront && (pos as isize) < wavefront + label_len as isize {
            let ch_idx = (pos as isize - wavefront) as usize;
            let emit = (label_len - ch_idx).min(bar_w - pos);
            let slice: String = label_chars[ch_idx..ch_idx + emit].iter().collect();
            spans.push(Span::styled(slice, label_style));
            pos += emit;
        } else if pos >= scale_start {
            // Show the scale number char at this position.
            let sc_idx = pos - scale_start;
            let ch: String = scale_chars[sc_idx].to_string();
            spans.push(Span::styled(ch, dim));
            pos += 1;
        } else {
            spans.push(Span::styled(dash_ch, dim));
            pos += 1;
        }
    }
    spans
}

/// Compute the column-key label/spans for the inline range-bar header slot.
pub fn inline_range_key(
    anim_state: Option<&crate::state::TargetState>,
    shared_scale: f64,
    bar_w: usize,
    ascii: bool,
    theme: &Theme,
) -> (String, Vec<Span<'static>>) {
    let slot = 1 + bar_w;
    if let (true, Some(s)) = (shared_scale > 0.0, anim_state) {
        if let Some(tick) = s.scale_anim {
            return (
                String::new(),
                build_key_scale_anim_spans(s, tick, shared_scale, bar_w, ascii, theme),
            );
        }
    }
    if shared_scale > 0.0 {
        let scale_str = format!("{}", shared_scale as u64);
        let prefix = " 0";
        let dash_ch = if ascii { "-" } else { "\u{2500}" };
        let dashes = slot.saturating_sub(prefix.len() + scale_str.len());
        (
            format!("{}{}{}", prefix, dash_ch.repeat(dashes), scale_str),
            vec![],
        )
    } else {
        (" ".repeat(slot), vec![])
    }
}

fn render_target_sparkline_with_scale(
    slice: &[Sample],
    scale: f64,
    width: usize,
    args: &Args,
) -> Vec<Span<'static>> {
    let pending_style = Style::default();
    let (gr, gg, gb) = args.theme.grad_low;
    let (dr, dg, db) = args.theme.drop_color_rgb();
    let bars_u = [
        "\u{2581}", "\u{2582}", "\u{2583}", "\u{2584}", "\u{2585}", "\u{2586}", "\u{2587}",
        "\u{2588}",
    ];
    let bars_a = ["_", ".", "-", "v", "^", "+", "#", "M"];

    let brightness_for = |age: usize| -> f64 {
        match age {
            0 => 1.00,
            1 => 0.60,
            2 => 0.38,
            3 => 0.24,
            _ => 0.15,
        }
    };
    let level_for = |v: f64| -> usize { ((v / scale).clamp(0.0, 1.0) * 7.0).round() as usize };

    let mut spans: Vec<Span<'static>> = Vec::with_capacity(width);
    let data_len = slice.len();
    for (age, sample) in slice.iter().rev().enumerate() {
        let br = brightness_for(age);
        match sample {
            Sample::Pending => spans.push(Span::styled(" ", pending_style)),
            Sample::Drop => {
                let color = Color::Rgb(
                    (dr as f64 * br).round() as u8,
                    (dg as f64 * br).round() as u8,
                    (db as f64 * br).round() as u8,
                );
                let drop_ch = if args.ascii { "x" } else { "\u{2717}" };
                spans.push(Span::styled(
                    drop_ch,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ));
            }
            Sample::Hit(v) => {
                let ch = if args.ascii {
                    bars_a[7 - level_for(*v)]
                } else {
                    bars_u[7 - level_for(*v)]
                };
                let color = Color::Rgb(
                    (gr as f64 * br).round() as u8,
                    (gg as f64 * br).round() as u8,
                    (gb as f64 * br).round() as u8,
                );
                spans.push(Span::styled(ch, Style::default().fg(color)));
            }
        }
    }
    for _ in 0..width.saturating_sub(data_len) {
        spans.push(Span::styled(" ", pending_style));
    }
    spans
}

/// Build a trailing-fade RTT pulse indicator for the target row.
/// Each column = one raw probe; newest is leftmost and fully bright, older probes fade
/// steeply so the just-arrived probe always pops visually ("phosphor decay").
/// Height = RTT on the shared scale, enabling direct cross-target comparison.
/// Drops render as a fading "x" in the drop color; pending/unpainted slots are blank.
pub fn build_target_sparkline_spans(
    s: &TargetState,
    args: &Args,
    width: usize,
    shared_scale: f64,
) -> Vec<Span<'static>> {
    let pending_style = Style::default();

    if width == 0 {
        return vec![];
    }

    let history = &s.history;
    if history.is_empty() || s.waiting {
        return (0..width)
            .map(|_| Span::styled(" ", pending_style))
            .collect();
    }
    let n = history.len();
    let Some(newest) = history[..n].iter().rposition(|h| !h.is_pending()) else {
        return (0..width)
            .map(|_| Span::styled(" ", pending_style))
            .collect();
    };
    let end = newest + 1;
    let start = end.saturating_sub(width);
    let slice = &history[start..end];

    let scale = if shared_scale > 0.0 {
        shared_scale
    } else {
        slice
            .iter()
            .filter_map(|h| h.rtt())
            .fold(0.0_f64, f64::max)
            .max(1.0)
    };

    render_target_sparkline_with_scale(slice, scale, width, args)
}

#[cfg(test)]
mod recent_sparkline_tests {
    use super::*;
    use crate::cli::Args;
    use clap::Parser;
    use std::time::Duration;

    fn test_args() -> Args {
        let mut args = Args::parse_from(["vlat", "127.0.0.1"]);
        args.theme = args.theme_name.to_theme();
        args
    }

    #[test]
    fn unpainted_columns_are_blank_not_underlined() {
        let args = test_args();
        let s = TargetState::new("127.0.0.1".to_string());
        // No history at all - every column is unpainted.
        let spans = build_target_sparkline_spans(&s, &args, 10, 50.0);
        assert_eq!(spans.len(), 10);
        for span in &spans {
            assert_eq!(
                span.content.as_ref(),
                " ",
                "unpainted column should be blank, not an underline glyph: {span:?}"
            );
        }
    }

    #[test]
    fn unfilled_padding_past_the_data_is_blank() {
        let args = test_args();
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.record_sent(0);
        s.record_result(0, Ok(10.0), 0, false);
        // Ask for a wider sparkline than there is data for - the padding columns
        // (not just a fully-empty sparkline) must also be blank. Data renders
        // newest-first, so the one real sample is spans[0] and padding trails it.
        let spans = build_target_sparkline_spans(&s, &args, 5, 50.0);
        assert_eq!(spans.len(), 5);
        for span in &spans[1..] {
            assert_eq!(
                span.content.as_ref(),
                " ",
                "padding past the one real sample should be blank: {spans:?}"
            );
        }
    }

    #[test]
    fn no_rescale_animation_arrow_is_injected() {
        let args = test_args();
        let mut s = TargetState::new("127.0.0.1".to_string());
        for i in 0..8usize {
            s.record_sent(i);
            s.record_result(i, Ok(10.0 + i as f64), 0, false);
        }
        // Simulate an in-flight range-bar sweep exactly as start_scale_anim would.
        s.bar_anim_start = Some(crate::time::Instant::now() - Duration::from_millis(50));
        s.bar_anim_old = 20.0;
        s.bar_anim_up = true;
        s.scale_anim_old = 20.0;
        s.scale_anim_new = 50.0;
        s.scale_anim_up = true;

        let spans = build_target_sparkline_spans(&s, &args, 8, 50.0);
        for span in &spans {
            let c = span.content.as_ref();
            assert!(
                c != "\u{25BC}" && c != "\u{25B2}",
                "no sweep-animation arrow should appear: {spans:?}"
            );
        }
    }
}

#[allow(dead_code)]
pub fn build_timeline_line<'a>(
    s: &TargetState,
    args: &Args,
    term_width: usize,
    scale: f64,
) -> Line<'a> {
    let tl_label = "latency  ";
    let now_tag = "now ";
    let dim = Style::default().add_modifier(Modifier::DIM);

    let span_ms = args.span.unwrap_or(args.window) * 1000;
    let samples_in_window = ((span_ms as f64) / args.graph_interval as f64).ceil() as usize;
    let samples_in_window = samples_in_window.max(1);
    let age_secs = (s.graph_history.len().min(samples_in_window) as f64
        * args.graph_interval as f64
        / 1000.0) as u64;
    let age_tag = if age_secs >= 3600 {
        format!("  {}h{}m", age_secs / 3600, (age_secs % 3600) / 60)
    } else if age_secs >= 60 {
        format!("  {}m{}s", age_secs / 60, age_secs % 60)
    } else {
        format!("  {}s", age_secs)
    };
    let overhead = tl_label.len() + now_tag.len() + age_tag.len();
    let spark_width = term_width.saturating_sub(overhead);

    // Slot count: braille packs 2 sub-columns per character, ASCII is 1:1.
    let out_slots = if args.ascii {
        spark_width
    } else {
        spark_width * 2
    };

    // Update the incremental column cache (same stable-advancement logic as the
    // fullscreen graph - only the live-edge slot changes between column advances).
    {
        let mut cache = s.sparkline_col_cache.borrow_mut();
        update_sparkline_col_cache(
            &mut cache,
            &s.graph_history,
            s.graph_push_count,
            samples_in_window,
            out_slots,
        );
    }

    // Build display-order slots from the cache.
    // Cache is oldest-first (col 0 = oldest, data_end-1 = newest live edge).
    // Display is newest-left (adjacent to "now"), so reverse the filled portion.
    let display_slots = {
        let cache = s.sparkline_col_cache.borrow();
        let data_end = cache.data_end.min(out_slots);
        let mut slots = Vec::with_capacity(out_slots);
        slots.extend(cache.cols[..data_end].iter().rev().cloned());
        slots.resize(out_slots, Sample::Pending);
        slots
    };

    let mut spark_spans = if args.ascii {
        build_ascii_sparkline_spans(&display_slots, 0.0, scale, &args.theme)
    } else {
        build_braille_sparkline_spans(&display_slots, 0.0, scale, &args.theme)
    };

    if let Some(start) = s.graph_anim_start {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed < GRAPH_ANIM_SECS && s.scale_anim_old > 0.0 {
            apply_sparkline_scale_anim(
                &mut spark_spans,
                &display_slots,
                s.scale_anim_up,
                s.scale_anim_old,
                elapsed,
                args.ascii,
                &args.theme,
            );
        }
    }

    let mut spans = Vec::new();
    spans.push(Span::styled(tl_label, dim));
    spans.push(Span::styled(now_tag, dim));
    spans.extend(spark_spans);
    spans.push(Span::styled(age_tag, dim));

    Line::from(spans)
}

/// Compute the (val_min, val_max) range from a slice of cached slots.
/// Returns (0.0, 1.0) when there are no Hit samples so the scale is always valid.
/// Always uses 0.0 as the minimum so the sparkline is zero-anchored, matching
/// the graph's absolute scale (not relative min-to-max).
#[allow(dead_code)]
fn sparkline_val_range(cols: &[Sample]) -> (f64, f64) {
    let mut hi = 0.0_f64;
    for s in cols {
        if let Sample::Hit(v) = s {
            hi = hi.max(*v);
        }
    }
    if hi < 0.001 {
        return (0.0, 1.0);
    }
    (0.0, hi)
}

/// Apply the sparkline rescale sweep animation to an already-built span list.
///
/// Mirrors the range-bar scale animation using the same TargetState fields:
///   scale_up = true  (graph scale grew → bars shrink):  ▼ sweeps LEFT → RIGHT
///     swept left side shows new (shorter) bars; unswept right side shows old (taller) bars
///   scale_up = false (graph scale shrank → bars grow):  ▲ sweeps RIGHT → LEFT
///     swept right side shows new (taller) bars; unswept left side shows old (shorter) bars
///
/// `spans` must already be rendered with the new `scale`; this function overwrites the
/// unswept half in-place by re-rendering with `old_scale`.
fn apply_sparkline_scale_anim(
    spans: &mut [Span<'static>],
    display_slots: &[Sample],
    scale_up: bool,
    old_scale: f64,
    elapsed_secs: f64,
    ascii: bool,
    theme: &Theme,
) {
    let chars = spans.len();
    if chars == 0 {
        return;
    }

    let frac = (elapsed_secs / GRAPH_ANIM_SECS).clamp(0.0, 1.0);
    let pos: usize = if scale_up {
        ((frac * chars as f64) as usize).min(chars - 1) // ▼ left → right
    } else {
        chars.saturating_sub(1 + (frac * chars as f64) as usize) // ▲ right → left
    };

    // Re-render with the old scale to fill the unswept side.
    let old_spans = if ascii {
        build_ascii_sparkline_spans(display_slots, 0.0, old_scale, theme)
    } else {
        build_braille_sparkline_spans(display_slots, 0.0, old_scale, theme)
    };

    if scale_up {
        // left[0..pos] = new (already in spans); right[pos+1..] = old
        for (dst, s) in spans.iter_mut().zip(&old_spans).take(chars).skip(pos + 1) {
            *dst = s.clone();
        }
    } else {
        // right[pos+1..] = new (already in spans); left[0..pos] = old
        for (dst, s) in spans.iter_mut().zip(&old_spans).take(pos) {
            *dst = s.clone();
        }
    }

    // Arrow at the boundary - direction matches bar movement.
    let arrow = if scale_up {
        if ascii {
            "v"
        } else {
            "\u{25BC}"
        } // ▼ bars shrinking
    } else {
        if ascii {
            "^"
        } else {
            "\u{25B2}"
        } // ▲ bars growing
    };
    spans[pos] = Span::styled(
        arrow,
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    );
}

/// Incrementally update the sparkline column cache for one target.
///
/// Mirrors update_col_cache (same per-sample peak-bucketing) but also manages a
/// locked vertical scale (val_min/val_max).  The scale is recomputed only when
/// columns actually advance, so historical column heights are frozen between
/// advances.  The live-edge (rightmost) column tracks the in-progress bucket
/// peak, so brief spikes appear immediately even before a column advance.
#[allow(dead_code)]
fn update_sparkline_col_cache(
    cache: &mut SparklineColCache,
    hist: &[Sample],
    push_count: usize,
    span_cols: usize,
    out_cols: usize,
) {
    if cache.out_cols != out_cols || cache.span_cols != span_cols || cache.cols.len() != out_cols {
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        let (val_min, val_max) = sparkline_val_range(&cols[..data_end]);
        *cache = SparklineColCache {
            cols,
            data_end,
            frac: 0.0,
            push_count,
            out_cols,
            span_cols,
            val_min,
            val_max,
        };
        return;
    }

    let new_samples = push_count.saturating_sub(cache.push_count);
    cache.push_count = push_count;

    if new_samples == 0 {
        return;
    }

    // Catching up from a long pause / huge backlog.
    if new_samples > out_cols.saturating_mul(2) {
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        let (val_min, val_max) = sparkline_val_range(&cols[..data_end]);
        cache.cols = cols;
        cache.data_end = data_end;
        cache.frac = 0.0;
        cache.val_min = val_min;
        cache.val_max = val_max;
        return;
    }

    let advance = out_cols as f64 / span_cols as f64;
    let recent_start = hist.len().saturating_sub(new_samples);
    let mut advanced = false;

    for sample in hist[recent_start..].iter() {
        cache.frac += advance;
        let cols_for_sample = cache.frac.floor() as usize;

        if cols_for_sample == 0 {
            if cache.data_end == 0 {
                cache.cols[0] = sample.clone();
                cache.data_end = 1;
            } else {
                let live = &mut cache.cols[cache.data_end - 1];
                *live = combine_peak(live, sample);
            }
            continue;
        }

        cache.frac -= cols_for_sample as f64;
        advanced = true;
        for _ in 0..cols_for_sample {
            if cache.data_end < out_cols {
                cache.cols[cache.data_end] = sample.clone();
                cache.data_end += 1;
            } else {
                cache.cols.drain(..1);
                cache.cols.push(sample.clone());
            }
        }
    }

    // Recompute locked scale only when columns actually advanced.
    if advanced {
        let (val_min, val_max) = sparkline_val_range(&cache.cols[..cache.data_end]);
        cache.val_min = val_min;
        cache.val_max = val_max;
    }
}

/// Render pre-ordered display slots as braille spans.
/// `slots` is indexed left-to-right in display order; `slots.len()` must be even.
/// `val_min`/`val_max` come from the locked cache scale.
#[allow(dead_code)]
fn build_braille_sparkline_spans(
    slots: &[Sample],
    val_min: f64,
    val_max: f64,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let width = slots.len() / 2;
    if width == 0 {
        return vec![];
    }

    let dot_rows_for = |v: f64| -> usize {
        let n = ((v - val_min) / (val_max - val_min)).clamp(0.0, 1.0);
        ((n * 3.0).round() as usize).clamp(0, 3) + 1
    };

    let left_bits: [u32; 4] = [0x01, 0x02, 0x04, 0x40];
    let right_bits: [u32; 4] = [0x08, 0x10, 0x20, 0x80];
    let pending_style = Style::default().fg(theme.c(theme.grad_pending));

    let mut spans = Vec::new();
    for char_idx in 0..width {
        let left_sample = &slots[char_idx * 2];
        let right_sample = &slots[char_idx * 2 + 1];

        if left_sample.is_pending() && right_sample.is_pending() {
            let ch = if char_idx % 2 == 0 { "." } else { " " };
            spans.push(Span::styled(ch, pending_style));
            continue;
        }

        let has_drop = left_sample.is_drop() || right_sample.is_drop();

        let mut bits: u32 = 0x2800;
        if let Sample::Hit(v) = left_sample {
            bits += left_bits[4 - dot_rows_for(*v)..].iter().sum::<u32>();
        }
        if let Sample::Hit(v) = right_sample {
            bits += right_bits[4 - dot_rows_for(*v)..].iter().sum::<u32>();
        }
        let ch = char::from_u32(bits).unwrap_or('\u{28FF}').to_string();

        let peak = match (left_sample.rtt(), right_sample.rtt()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            _ => None,
        };

        let style = if has_drop {
            Style::default()
                .fg(theme.c(theme.drop_sparkline))
                .add_modifier(Modifier::BOLD)
        } else {
            match peak {
                None => pending_style,
                Some(v) => {
                    let norm = ((v - val_min) / (val_max - val_min)).clamp(0.0, 1.0);
                    let (r, g, b) = theme.gradient_color(norm);
                    Style::default().fg(Color::Rgb(r, g, b))
                }
            }
        };
        spans.push(Span::styled(ch, style));
    }
    spans
}

/// Render pre-ordered display slots as ASCII spans.
/// `val_min`/`val_max` come from the locked cache scale.
#[allow(dead_code)]
fn build_ascii_sparkline_spans(
    slots: &[Sample],
    val_min: f64,
    val_max: f64,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let levels = ["_", ".", "-", "v", "x", "X", "#", "M"];
    let pending_style = Style::default().fg(theme.c(theme.grad_pending));

    slots
        .iter()
        .enumerate()
        .map(|(i, s)| match s {
            Sample::Pending => Span::styled(if i % 2 == 0 { "." } else { " " }, pending_style),
            Sample::Drop => Span::styled(
                "!",
                Style::default()
                    .fg(theme.c(theme.drop_sparkline))
                    .add_modifier(Modifier::BOLD),
            ),
            Sample::Hit(v) => {
                let level = if (val_max - val_min).abs() < 0.001 {
                    0
                } else {
                    (((v - val_min) / (val_max - val_min)) * 7.0) as usize
                };
                let norm = ((v - val_min) / (val_max - val_min)).clamp(0.0, 1.0);
                let (r, g, b) = theme.gradient_color(norm);
                Span::styled(
                    levels[level.min(7)],
                    Style::default().fg(Color::Rgb(r, g, b)),
                )
            }
        })
        .collect()
}

/// Shared layout and animation state for both single and multi-target graphs.
struct GraphLayout {
    graph_h: usize,
    blank_top_rows: usize,
    sub_rows: usize,
    bg_start: usize,
    bg_end: usize,
    bg_opacity: f64,
    grid_lines: Vec<(usize, usize, u64)>, // (sub_row, cell_row, ms_value)
    grid_sub_rows: Vec<usize>,
    effective_scale: f64,
    /// The scale actually on screen this frame: eased blend from
    /// `anim_old_scale` to `effective_scale` while animating, else `effective_scale`.
    /// Everything plotted against the y axis must use this, or it jumps.
    lerped_scale: f64,
    anim_lerp_t: f64,
    anim_lerp_eased: f64,
    anim_old_scale: f64,
    anim_is_up: bool,
}

#[expect(clippy::too_many_lines)]
fn compute_graph_layout(area: Rect, states: &[TargetState], scale: f64) -> GraphLayout {
    let effective_scale = if scale > 0.0 { scale } else { 1.0 };

    // Find a state that has an active animation to use as the baseline for shared layout.
    // Animations are started on every state at once (waiting ones included, so a
    // waiting single target's axis still animates), so any one will do.
    let anim_s = states.iter().find(|s| s.graph_anim_start.is_some());

    let (anim_old_scale, anim_lerp_t, anim_is_up) = if let Some(s) = anim_s {
        let lerp_t =
            (s.graph_anim_start.unwrap().elapsed().as_secs_f64() / GRAPH_ANIM_SECS).min(1.0);
        let old_sc = if s.scale_anim_old > 0.0 {
            s.scale_anim_old
        } else {
            effective_scale
        };
        (old_sc, lerp_t, s.scale_anim_up)
    } else {
        (effective_scale, 1.0, true)
    };
    // Smoothstep easing: slow start, fast middle, slow end - used for all position-driven values.
    let anim_lerp_eased = {
        let t = anim_lerp_t;
        t * t * (3.0 - 2.0 * t)
    };
    let lerped_scale = anim_old_scale + (effective_scale - anim_old_scale) * anim_lerp_eased;

    // The graph always fills the full area; lerped_scale drives line movement.
    // Animating graph_h independently caused lines to jump at animation start/end.
    let graph_h = area.height as usize;
    let blank_top_rows = 0usize;
    let sub_rows = graph_h * 4;

    let sub_to_cell = |sr: usize| -> usize {
        if sr >= sub_rows {
            0
        } else {
            graph_h - 1 - sr / 4
        }
    };

    // Y-axis background: 3-phase animation (shade area contracts/fades during scale change).
    let (bg_start, bg_end, bg_opacity): (usize, usize, f64) =
        if anim_lerp_t < 1.0 && anim_old_scale > 0.0 {
            let final_frac = if anim_is_up {
                anim_old_scale / effective_scale
            } else {
                1.0 - effective_scale / anim_old_scale
            };
            let (covered, opacity): (usize, f64) = if anim_lerp_t < 0.10 {
                (graph_h, 1.0)
            } else if anim_lerp_t < 0.80 {
                let p = (anim_lerp_t - 0.10) / 0.70;
                let phase2_t = p * p * (3.0 - 2.0 * p); // smoothstep within contraction
                let frac = 1.0 + (final_frac - 1.0) * phase2_t;
                ((graph_h as f64 * frac).round() as usize, 1.0)
            } else {
                let p = (anim_lerp_t - 0.80) / 0.20;
                ((graph_h as f64 * final_frac).round() as usize, 1.0 - p)
            };
            if covered == 0 || opacity < 0.05 {
                (0, 0, 0.0)
            } else if anim_is_up {
                (graph_h.saturating_sub(covered), graph_h, opacity)
            } else {
                (0, covered, opacity)
            }
        } else {
            (0, 0, 0.0)
        };

    // Y-axis gridlines: fixed ms values that animate to new positions on scale change.
    let grid_ms_new = [
        (effective_scale * 0.25) as u64,
        (effective_scale * 0.50) as u64,
        (effective_scale * 0.75) as u64,
    ];
    let grid_ms_old = [
        (anim_old_scale * 0.25) as u64,
        (anim_old_scale * 0.50) as u64,
        (anim_old_scale * 0.75) as u64,
    ];
    let mut all_grid_ms: Vec<u64> = grid_ms_new.to_vec();
    for &ms in &grid_ms_old {
        if !all_grid_ms.contains(&ms) {
            all_grid_ms.push(ms);
        }
    }
    let grid_lines: Vec<(usize, usize, u64)> = {
        let mut result: Vec<(usize, usize, u64)> = Vec::new();
        let mut used_cells: Vec<usize> = Vec::new();
        for &ms in &all_grid_ms {
            if ms == 0 {
                continue;
            }
            let old_sub = (ms as f64 / anim_old_scale) * sub_rows as f64;
            let new_sub = (ms as f64 / effective_scale) * sub_rows as f64;
            let lerped =
                (old_sub * (1.0 - anim_lerp_eased) + new_sub * anim_lerp_eased).round() as usize;
            if lerped == 0 || lerped >= sub_rows {
                continue;
            }
            let cell_row = sub_to_cell(lerped);
            if used_cells.contains(&cell_row) {
                continue;
            }
            used_cells.push(cell_row);
            result.push((lerped, cell_row, ms));
        }
        result
    };
    let grid_sub_rows: Vec<usize> = grid_lines.iter().map(|&(sr, _, _)| sr).collect();

    GraphLayout {
        graph_h,
        blank_top_rows,
        sub_rows,
        bg_start,
        bg_end,
        bg_opacity,
        grid_lines,
        grid_sub_rows,
        effective_scale,
        lerped_scale,
        anim_lerp_t,
        anim_lerp_eased,
        anim_old_scale,
        anim_is_up,
    }
}

/// Helper to render a consistent Y-axis label with optional animation background.
fn render_y_axis_label(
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

    let lerp_ylabel_ms =
        |old: f64, new: f64| -> u64 { (old + (new - old) * layout.anim_lerp_eased).round() as u64 };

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
            fmt_ylabel(&format!("{:>4}ms", disp_ms)),
            Style::default().fg(args.theme.xaxis_now),
        )
    } else if is_avg_row {
        (
            fmt_ylabel(&format!("avg {:>3}ms", avg_ms.unwrap() as u64)),
            Style::default().fg(args.theme.c(args.theme.graph_avg)),
        )
    } else if is_p95_row {
        (
            fmt_ylabel(&format!("p95 {:>3}ms", p95_ms.unwrap() as u64)),
            Style::default().fg(args.theme.c(args.theme.graph_p95)),
        )
    } else if let Some(&(_, _, ms_val)) = grid_label {
        (
            fmt_ylabel(&format!("{:>4}ms", ms_val)),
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
fn render_scale_annotation(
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
    let text = format!(" {} {}ms ", arrow, layout.effective_scale as u64);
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
#[expect(clippy::too_many_lines)]
pub fn render_area_graph(f: &mut Frame, area: Rect, s: &TargetState, args: &Args, scale: f64) {
    if area.height < 2 || area.width < 4 {
        return;
    }

    let y_label_w: u16 = 9;
    let layout = compute_graph_layout(area, std::slice::from_ref(s), scale);
    let graph_w = area.width.saturating_sub(y_label_w) as usize;
    let total_cols = graph_w;
    let span_cols = args.graph_span_cols();

    // Update the per-target column cache (incremental scroll, stable columns).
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
    let samples = col_cache.cols.as_slice();
    let data_end = col_cache.data_end;

    // Build column heights for a given vertical scale.
    let build_heights = |sc: f64| -> (Vec<Option<usize>>, Vec<bool>) {
        let mut heights = Vec::with_capacity(total_cols);
        let mut flags = Vec::with_capacity(total_cols);
        let mut last_h: Option<usize> = None;
        for (col, smp) in samples.iter().enumerate() {
            let h = smp.rtt().map(|ms| {
                let norm = (ms / sc).clamp(0.0, 0.95);
                ((norm * layout.sub_rows as f64).round() as usize).min(layout.sub_rows)
            });
            if h.is_some() {
                last_h = h;
            }
            if smp.is_pending() && col < data_end {
                heights.push(last_h); // hold last known; None if no prior hit yet
                flags.push(true);
            } else {
                heights.push(h);
                flags.push(false);
            }
        }
        (heights, flags)
    };

    // Heights use the eased lerped scale so the step-line moves with the animation.
    let (col_heights, col_is_pending) = build_heights(layout.lerped_scale);
    let zone_heights: &[Option<usize>] = &col_heights;

    // For each column, the cell_row of the most recent hit (used to place ✕ on drop columns)
    let last_known_cell: Vec<Option<usize>> = {
        let mut result = Vec::with_capacity(total_cols);
        let mut last: Option<usize> = None;
        for h in col_heights.iter().take(total_cols) {
            if let Some(h) = h.filter(|&h| h > 0) {
                let sr = h - 1;
                last = Some(if sr >= layout.sub_rows {
                    0
                } else {
                    layout.graph_h - 1 - sr / 4
                });
            }
            result.push(last);
        }
        result
    };

    // For each column, the height of the most recent prior column with data -
    // used by the step-line renderer.  Precomputed in O(N) so the inner loop
    // doesn't re-scan back through earlier columns for every cell.
    let prev_heights: Vec<Option<usize>> = {
        let mut result = Vec::with_capacity(total_cols);
        let mut last: Option<usize> = None;
        for h in col_heights.iter().take(total_cols) {
            result.push(last);
            if h.is_some() {
                last = *h;
            }
        }
        result
    };

    // Build output: blank_top_rows spacer (height animation) + graph_h rows of content.
    let mut lines: Vec<Line> = Vec::with_capacity(area.height as usize + 1);
    for _ in 0..layout.blank_top_rows {
        lines.push(Line::from(""));
    }

    let sub_to_cell = |sr: usize| -> usize {
        if sr >= layout.sub_rows {
            0
        } else {
            layout.graph_h - 1 - sr / 4
        }
    };

    // Reference lines for avg and p95
    let avg_ms = s.win_avg();
    let p95_ms = s.win_p95();
    let has_ref = avg_ms > 0.0;

    let ms_to_sub = |ms: f64| -> usize {
        ((ms / layout.lerped_scale).clamp(0.0, 1.0) * layout.sub_rows as f64).round() as usize
    };
    let avg_sub = if has_ref {
        ms_to_sub(avg_ms)
    } else {
        usize::MAX
    };
    let p95_sub = if has_ref {
        ms_to_sub(p95_ms)
    } else {
        usize::MAX
    };
    let avg_cell = if has_ref {
        sub_to_cell(avg_sub)
    } else {
        usize::MAX
    };
    let p95_cell = if has_ref {
        sub_to_cell(p95_sub)
    } else {
        usize::MAX
    };

    // Braille dot-bit for a single sub-row within a cell (left column only = dashed look)
    let ref_left_bit: [u32; 4] = [0x40, 0x04, 0x02, 0x01];

    let claimed = |row: usize| -> bool {
        row <= 1
            || row == layout.graph_h - 1
            || (has_ref && row == avg_cell)
            || (has_ref && row == p95_cell && p95_cell != avg_cell)
    };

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

        let base_sub = (layout.graph_h - 1 - cell_row) * 4;
        let avg_dot = if avg_sub >= base_sub && avg_sub < base_sub + 4 {
            Some(avg_sub - base_sub)
        } else {
            None
        };
        let p95_dot = if p95_sub >= base_sub && p95_sub < base_sub + 4 {
            Some(p95_sub - base_sub)
        } else {
            None
        };
        for col in 0..total_cols {
            let filled_sub = zone_heights[col];

            // Real drop - subtle column shading with ✕ marker at last known line position
            if samples[col].is_drop() && col < data_end {
                let marker_row = last_known_cell[col].unwrap_or(layout.graph_h - 1);
                let at_marker = cell_row == marker_row;
                let show_x = (col_cache.drain_count + col).is_multiple_of(2);
                let x_color = args.theme.c(args.theme.drop_marker);
                let span = if args.ascii {
                    if at_marker && show_x {
                        Span::styled(
                            "X",
                            Style::default().fg(x_color).add_modifier(Modifier::BOLD),
                        )
                    } else {
                        let c = if cell_row % 2 == 0 { "." } else { " " };
                        Span::styled(
                            c,
                            Style::default().fg(args.theme.c(args.theme.drop_bg_ascii)),
                        )
                    }
                } else if at_marker && show_x {
                    Span::styled(
                        "\u{2715}",
                        Style::default().fg(x_color).add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(
                        "\u{2591}",
                        Style::default().fg(args.theme.c(args.theme.drop_bg_unicode)),
                    )
                };
                spans.push(span);
                continue;
            }

            let filled = match filled_sub {
                None => {
                    spans.push(Span::raw(" "));
                    continue;
                }
                Some(h) => h,
            };

            // Step-line chart: determine box-drawing character for this (cell_row, col)
            let curr_cell_pos = if filled > 0 {
                sub_to_cell(filled - 1)
            } else {
                layout.graph_h - 1
            };
            let prev_cell_pos = prev_heights[col].map(|h| {
                if h > 0 {
                    sub_to_cell(h - 1)
                } else {
                    layout.graph_h - 1
                }
            });

            let data_char: Option<char> = if col >= data_end {
                None
            } else if cell_row == curr_cell_pos {
                Some(match prev_cell_pos {
                    None => '─',
                    Some(p) if p == curr_cell_pos => '─',
                    Some(p) if p > curr_cell_pos => '╭',
                    _ => '╰',
                })
            } else if let Some(pc) = prev_cell_pos {
                let (top_row, bot_row) = (curr_cell_pos.min(pc), curr_cell_pos.max(pc));
                if cell_row > top_row && cell_row < bot_row {
                    Some('│')
                } else if cell_row == pc {
                    if pc > curr_cell_pos {
                        Some('╯')
                    } else {
                        Some('╮')
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let (ref_bits, ref_color) = if col < data_end {
                let mut rb = 0u32;
                let mut rc: Option<(u8, u8, u8)> = None;
                if let Some(dot) = avg_dot {
                    rb |= ref_left_bit[dot];
                    rc = Some(args.theme.graph_avg);
                }
                if let Some(dot) = p95_dot {
                    rb |= ref_left_bit[dot];
                    rc = Some(args.theme.graph_p95);
                }
                (rb, rc)
            } else {
                (0, None)
            };

            let line_color = if col_is_pending[col] {
                args.theme.c(args.theme.graph_pending)
            } else {
                args.theme.c(args.theme.targets[0])
            };

            let ch = if args.ascii {
                let is_ref = col < data_end && (avg_dot.is_some() || p95_dot.is_some());
                let ref_color_ascii = if p95_dot.is_some() {
                    args.theme.graph_p95
                } else {
                    args.theme.graph_avg
                };
                if is_ref && data_char.is_some() {
                    Span::styled(
                        "-",
                        Style::default().fg(Color::Rgb(
                            ref_color_ascii.0,
                            ref_color_ascii.1,
                            ref_color_ascii.2,
                        )),
                    )
                } else if let Some(dc) = data_char {
                    let s = match dc {
                        '│' => "|",
                        _ => "-",
                    };
                    Span::styled(s, Style::default().fg(line_color))
                } else {
                    let is_grid = col < data_end
                        && layout
                            .grid_sub_rows
                            .iter()
                            .any(|&gs| gs >= base_sub && gs < base_sub + 4);
                    if is_grid {
                        Span::styled(
                            "-",
                            Style::default().fg(args.theme.c(args.theme.graph_grid)),
                        )
                    } else {
                        Span::styled(" ", Style::default())
                    }
                }
            } else if let Some(dc) = data_char {
                Span::styled(dc.to_string(), Style::default().fg(line_color))
            } else if ref_bits > 0 {
                let bits_with_ref = 0x2800 + ref_bits;
                let color = ref_color.unwrap_or(args.theme.graph_avg);
                let ch = char::from_u32(bits_with_ref)
                    .unwrap_or('\u{2508}')
                    .to_string();
                Span::styled(
                    ch,
                    Style::default().fg(Color::Rgb(color.0, color.1, color.2)),
                )
            } else {
                let is_grid = col < data_end
                    && layout
                        .grid_sub_rows
                        .iter()
                        .any(|&gs| gs >= base_sub && gs < base_sub + 4);
                if is_grid {
                    Span::styled(
                        "\u{2508}",
                        Style::default().fg(args.theme.c(args.theme.graph_grid)),
                    )
                } else {
                    Span::styled(" ", Style::default())
                }
            };
            spans.push(ch);
        }
        lines.push(Line::from(spans));
    }

    f.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x, area.y, area.width, area.height),
    );
    render_scale_annotation(f, area, &layout, args, std::slice::from_ref(s), y_label_w);
}

struct MultiGraphColCache {
    area: Rect,
    effective_scale: u64,
    span_cols: usize,
    num_targets: usize,
    drain_counts: Vec<usize>,
    push_counts: Vec<usize>,
    data_ends: Vec<usize>,
    graph_h: usize,
    sub_rows: usize,
    blank_top_rows: usize,
    paint_order: Vec<usize>, // global back-to-front z-order
    col_spans: Vec<Vec<Option<Span<'static>>>>, // [col][row]
    col_heights: Vec<Vec<Option<usize>>>, // [col][target]
    theme_name: &'static str,
}

thread_local! {
    static MULTI_GRAPH_CACHE: RefCell<Option<MultiGraphColCache>> = const { RefCell::new(None) };
}

struct MultiTargetInfo {
    state_idx: usize,
    samples: Vec<Sample>,
    data_end: usize,
    drain_count: usize,
    push_count: usize,
    cr: u8,
    cg: u8,
    cb: u8,
    line_color: Color,
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn render_multi_column(
    col: usize,
    targets: &[MultiTargetInfo],
    paint_order: &[usize],
    prev_col_heights: &[Vec<Option<usize>>],
    graph_h: usize,
    sub_rows: usize,
    render_scale: f64,
    ascii: bool,
) -> (Vec<Option<Span<'static>>>, Vec<Option<usize>>) {
    let sub_to_cell = |sr: usize| -> usize {
        if sr >= sub_rows {
            0
        } else {
            graph_h - 1 - sr / 4
        }
    };
    let nt = targets.len();

    let mut heights: Vec<Option<usize>> = Vec::with_capacity(nt);
    let mut drops: Vec<bool> = Vec::with_capacity(nt);
    let mut pending: Vec<bool> = Vec::with_capacity(nt);
    let mut prev_h: Vec<Option<usize>> = Vec::with_capacity(nt);

    for (ti, t) in targets.iter().enumerate() {
        let smp = &t.samples[col];
        let in_range = col < t.data_end;
        drops.push(smp.is_drop() && in_range);
        let rtt = smp.rtt();

        let h = rtt.map(|ms| {
            let norm = (ms / render_scale).clamp(0.0, 0.95);
            ((norm * sub_rows as f64).round() as usize).min(sub_rows)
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

    // Paint order is uniform for the whole graph (back-to-front): the caller
    // ranks targets once per frame so the z-layering is identical in every
    // column.  Positions come from `heights` (data only), so the layering never
    // moves a line - it only decides which line wins a shared cell and which
    // crossover glyph is drawn.
    // Several targets dropping in one column share the single ▾ cell, so the
    // marker cycles through them by absolute sample column: each dead target
    // gets an equal share of the ▾ row, and a cell keeps its color as the
    // graph scrolls (drain counts advance in lockstep across targets).
    let droppers: Vec<usize> = paint_order
        .iter()
        .copied()
        .filter(|&ti| drops[ti])
        .collect();
    let drop_owner = (!droppers.is_empty()).then(|| {
        let abs_col = targets.first().map_or(0, |t| t.drain_count) + col;
        droppers[abs_col % droppers.len()]
    });

    let mut spans: Vec<Option<Span<'static>>> = vec![None; graph_h];
    for &ti in paint_order {
        let t = &targets[ti];
        if drops[ti] {
            if drop_owner != Some(ti) {
                continue;
            }
            let span = if ascii {
                Span::styled(
                    "v",
                    Style::default()
                        .fg(t.line_color)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    "\u{25be}",
                    Style::default()
                        .fg(t.line_color)
                        .add_modifier(Modifier::BOLD),
                )
            };
            spans[graph_h - 1] = Some(span);
            continue;
        }
        let filled = match heights[ti] {
            None => continue,
            Some(h) => h,
        };
        if col >= t.data_end {
            continue;
        }

        let curr_cell = if filled > 0 {
            sub_to_cell(filled - 1)
        } else {
            graph_h - 1
        };
        let prev_cell = prev_h[ti].map(|h| {
            if h > 0 {
                sub_to_cell(h - 1)
            } else {
                graph_h - 1
            }
        });
        let color = if pending[ti] {
            Color::Rgb(t.cr / 4, t.cg / 4, t.cb / 4)
        } else {
            t.line_color
        };

        for (cell_row, span_slot) in spans.iter_mut().enumerate().take(graph_h) {
            let data_char: Option<&'static str> = if cell_row == curr_cell {
                Some(match prev_cell {
                    None => {
                        if ascii {
                            "-"
                        } else {
                            "─"
                        }
                    }
                    Some(p) if p == curr_cell => {
                        if ascii {
                            "-"
                        } else {
                            "─"
                        }
                    }
                    Some(p) if p > curr_cell => {
                        if ascii {
                            "-"
                        } else {
                            "╭"
                        }
                    }
                    _ => {
                        if ascii {
                            "-"
                        } else {
                            "╰"
                        }
                    }
                })
            } else if let Some(pc) = prev_cell {
                let (top, bot) = (curr_cell.min(pc), curr_cell.max(pc));
                if cell_row > top && cell_row < bot {
                    Some(if ascii { "|" } else { "│" })
                } else if cell_row == pc {
                    if pc > curr_cell {
                        Some(if ascii { "-" } else { "╯" })
                    } else {
                        Some(if ascii { "-" } else { "╮" })
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(ch) = data_char {
                *span_slot = Some(Span::styled(ch, Style::default().fg(color)));
            }
        }
    }

    (spans, heights)
}

/// Render an overlaid step-line graph for multiple targets.
#[expect(clippy::too_many_lines)]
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

    let mut targets: Vec<MultiTargetInfo> = Vec::new();
    for (ti, s) in states.iter().enumerate() {
        // Waiting and no-data targets aren't plotted (see `no_data`).
        if super::no_data::hidden_from_plot(s) {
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

    // Global z-order (back-to-front), uniform across every column.  Ranked by
    // the active sort order: the target at sort_order[0] (top of the list -
    // lowest MTR when sorted by mtr) is painted LAST so it sits in front.  When
    // the sort order changes the layering changes with it; positions are
    // unaffected because they derive solely from each target's cached samples.
    let paint_order: Vec<usize> = {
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
    };

    MULTI_GRAPH_CACHE.with(|cell| {
        let mut borrow = cell.borrow_mut();

        let needs_rebuild = match borrow.as_ref() {
            None => true,
            Some(c) => {
                c.area != area
                    || c.effective_scale != cache_key_scale
                    || c.span_cols != span_cols
                    || c.num_targets != targets.len()
                    || c.graph_h != layout.graph_h
                    || c.sub_rows != layout.sub_rows
                    || c.paint_order != paint_order
                    || c.theme_name != args.theme.name
            }
        };

        if needs_rebuild {
            let mut col_spans = Vec::with_capacity(total_cols);
            let mut col_heights: Vec<Vec<Option<usize>>> = Vec::with_capacity(total_cols);
            for col in 0..total_cols {
                let (sp, ht) = render_multi_column(
                    col,
                    &targets,
                    &paint_order,
                    &col_heights,
                    layout.graph_h,
                    layout.sub_rows,
                    render_scale,
                    args.ascii,
                );
                col_spans.push(sp);
                col_heights.push(ht);
            }
            *borrow = Some(MultiGraphColCache {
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
                paint_order: paint_order.clone(),
                col_spans,
                col_heights,
                theme_name: args.theme.name,
            });
        } else {
            let c = borrow.as_mut().unwrap();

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
            if !ok || scroll_n > total_cols {
                let mut col_spans = Vec::with_capacity(total_cols);
                let mut col_heights: Vec<Vec<Option<usize>>> = Vec::with_capacity(total_cols);
                for col in 0..total_cols {
                    let (sp, ht) = render_multi_column(
                        col,
                        &targets,
                        &paint_order,
                        &col_heights,
                        c.graph_h,
                        c.sub_rows,
                        render_scale,
                        args.ascii,
                    );
                    col_spans.push(sp);
                    col_heights.push(ht);
                }
                c.col_spans = col_spans;
                c.col_heights = col_heights;
            } else if scroll_n > 0 {
                c.col_spans.drain(..scroll_n);
                c.col_heights.drain(..scroll_n);
                for _ in 0..scroll_n {
                    let col = c.col_spans.len();
                    let (sp, ht) = render_multi_column(
                        col,
                        &targets,
                        &paint_order,
                        &c.col_heights,
                        c.graph_h,
                        c.sub_rows,
                        render_scale,
                        args.ascii,
                    );
                    c.col_spans.push(sp);
                    c.col_heights.push(ht);
                }
            } else {
                let data_end_changed = targets
                    .iter()
                    .enumerate()
                    .any(|(i, t)| t.data_end != c.data_ends[i]);
                let push_changed = targets
                    .iter()
                    .enumerate()
                    .any(|(i, t)| t.push_count != c.push_counts[i]);
                if data_end_changed {
                    let mut col_spans = Vec::with_capacity(total_cols);
                    let mut col_heights: Vec<Vec<Option<usize>>> = Vec::with_capacity(total_cols);
                    for col in 0..total_cols {
                        let (sp, ht) = render_multi_column(
                            col,
                            &targets,
                            &paint_order,
                            &col_heights,
                            c.graph_h,
                            c.sub_rows,
                            render_scale,
                            args.ascii,
                        );
                        col_spans.push(sp);
                        col_heights.push(ht);
                    }
                    c.col_spans = col_spans;
                    c.col_heights = col_heights;
                } else if push_changed && !c.col_spans.is_empty() {
                    let last = c.col_spans.len() - 1;
                    c.col_heights.truncate(last);
                    let (sp, ht) = render_multi_column(
                        last,
                        &targets,
                        &paint_order,
                        &c.col_heights,
                        c.graph_h,
                        c.sub_rows,
                        render_scale,
                        args.ascii,
                    );
                    c.col_spans[last] = sp;
                    c.col_heights.push(ht);
                }
            }

            c.drain_counts = targets.iter().map(|t| t.drain_count).collect();
            c.push_counts = targets.iter().map(|t| t.push_count).collect();
            c.data_ends = targets.iter().map(|t| t.data_end).collect();
            c.blank_top_rows = layout.blank_top_rows;
        }

        let c = borrow.as_ref().unwrap();
        let mut lines: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
        for _ in 0..c.blank_top_rows {
            lines.push(Line::from(""));
        }

        for cell_row in 0..c.graph_h {
            let mut spans: Vec<Span<'static>> = Vec::new();
            spans.push(render_y_axis_label(
                cell_row,
                &layout,
                args,
                None,
                None,
                y_label_w,
                |r| r <= 1 || r == c.graph_h - 1,
            ));

            let base_sub = (c.graph_h - 1 - cell_row) * 4;
            let is_grid_row = layout
                .grid_sub_rows
                .iter()
                .any(|&gs| gs >= base_sub && gs < base_sub + 4);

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

        f.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, area.y, area.width, area.height),
        );

        if captions {
            let origin = (area.x + y_label_w, area.y + c.blank_top_rows as u16);
            let geometry = (area, c.graph_h, cache_key_scale);
            render_left_captions(
                f,
                origin,
                states,
                &targets,
                &paint_order,
                &c.col_heights,
                c.graph_h,
                c.sub_rows,
                total_cols,
                geometry,
                label_col,
                args,
            );
            if label_col {
                render_line_end_labels(
                    f,
                    origin,
                    &targets,
                    &paint_order,
                    &c.col_heights,
                    c.graph_h,
                    c.sub_rows,
                    args,
                );
            }
        }
    });

    render_scale_annotation(f, area, &layout, args, states, y_label_w);
}

/// Writes each target's tag letter one column right of its newest point, on
/// that point's row (`origin` is the top-left graph cell, right of the y-axis).
/// A drop at the newest column labels the bottom row, where its marker sits.
/// Colliding labels are spread out by `place_line_labels`, front-most first.
#[allow(clippy::too_many_arguments)]
fn render_line_end_labels(
    f: &mut Frame,
    origin: (u16, u16),
    targets: &[MultiTargetInfo],
    paint_order: &[usize],
    col_heights: &[Vec<Option<usize>>],
    graph_h: usize,
    sub_rows: usize,
    args: &Args,
) {
    if graph_h == 0 {
        return;
    }
    let sub_to_cell = |sr: usize| -> usize {
        if sr >= sub_rows {
            0
        } else {
            graph_h - 1 - sr / 4
        }
    };
    // Front-most (painted last) gets first pick of its row.
    let mut ends: Vec<(usize, usize)> = Vec::new(); // (target index, desired row)
    for &ti in paint_order.iter().rev() {
        let t = &targets[ti];
        if t.data_end == 0 || is_dead(t) {
            continue;
        }
        let col = t.data_end - 1;
        let row = match col_heights
            .get(col)
            .and_then(|h| h.get(ti))
            .copied()
            .flatten()
        {
            Some(h) if h > 0 => sub_to_cell(h - 1),
            Some(_) => graph_h - 1,
            None => continue,
        };
        ends.push((ti, row));
    }
    let dead = dead_targets(targets, paint_order);
    let group_row = drop_label_row(graph_h);
    let reserved: Vec<usize> = if dead.is_empty() {
        Vec::new()
    } else {
        vec![group_row]
    };
    let desired: Vec<usize> = ends.iter().map(|&(_, r)| r).collect();
    let placed = place_line_labels(&desired, graph_h, &reserved);
    let buf = f.buffer_mut();
    let mut put_tag = |ti: usize, x: usize, row: usize| {
        let t = &targets[ti];
        let (cr, cg, cb) = args.theme.target_color(t.state_idx);
        let style = Style::default()
            .fg(Color::Rgb(cr, cg, cb))
            .add_modifier(Modifier::BOLD);
        put_cell(
            buf,
            origin,
            x,
            row,
            &super::slot_tag(t.state_idx).to_string(),
            style,
        );
    };
    for (&(ti, _), row) in ends.iter().zip(placed) {
        let Some(row) = row else { continue };
        put_tag(ti, targets[ti].data_end, row);
    }
    // Dead targets' tags share one row, side by side, ending in the label column.
    if let Some((x0, x1)) = dead_tag_span(targets, &dead) {
        for (x, &ti) in (x0..x1).zip(&dead) {
            put_tag(ti, x, group_row);
        }
    }
}

/// Writes `symbol` into the buffer cell at (`x`, `row`) relative to `origin`, if on screen.
fn put_cell(
    buf: &mut ratatui::buffer::Buffer,
    origin: (u16, u16),
    x: usize,
    row: usize,
    symbol: &str,
    style: Style,
) {
    let pos = ratatui::layout::Position::new(origin.0 + x as u16, origin.1 + row as u16);
    if !buf.area.contains(pos) {
        return;
    }
    let cell = &mut buf[pos];
    cell.set_symbol(symbol);
    cell.set_style(style);
}

/// A target whose newest sample is a drop (its line has ended on the ▾ row).
fn is_dead(t: &MultiTargetInfo) -> bool {
    t.data_end > 0 && t.samples.get(t.data_end - 1).is_some_and(|s| s.is_drop())
}

/// Dead targets, front-most first.
fn dead_targets(targets: &[MultiTargetInfo], paint_order: &[usize]) -> Vec<usize> {
    paint_order
        .iter()
        .rev()
        .copied()
        .filter(|&ti| is_dead(&targets[ti]))
        .collect()
}

/// Graph rows needed before dead targets' labels move from the ▾ row up to
/// the row above it, so they don't cover the ▾ markers.
const DROP_LABELS_ABOVE_MIN_ROWS: usize = 6;

/// Row shared by all dead targets' labels (tags and captions).
fn drop_label_row(graph_h: usize) -> usize {
    if graph_h >= DROP_LABELS_ABOVE_MIN_ROWS {
        graph_h - 2
    } else {
        graph_h.saturating_sub(1)
    }
}

/// Half-open column span of the dead targets' tags: one letter each, side by
/// side, the last one in the label column right of the newest dead point.
/// Tags that would run off the left edge are dropped from the back.
fn dead_tag_span(targets: &[MultiTargetInfo], dead: &[usize]) -> Option<(usize, usize)> {
    let right = dead.iter().map(|&ti| targets[ti].data_end).max()?;
    let n = dead.len().min(right + 1);
    Some((right + 1 - n, right + 1))
}

/// Widest a left-edge caption gets before names are shortened (see `labels::condense_each`).
const CAPTION_MAX_W: usize = 8;
/// How long a line's left-edge row must hold before its caption follows it,
/// so scrolling data doesn't make the caption hop on every new sample.
const CAPTION_SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Row a caption is anchored to (its line's row), with a pending move.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CaptionAnchor {
    shown: usize,
    pending: Option<(usize, Instant)>,
}

/// Caption anchors by target slot, carried between frames for `settle_anchor`.
/// `geometry` is (graph area, graph rows, scale bits): when any of it changes,
/// every line's rows legitimately move at once, so the anchors start over.
#[derive(Default)]
struct CaptionAnchors {
    geometry: Option<(Rect, usize, u64)>,
    by_slot: std::collections::HashMap<usize, CaptionAnchor>,
}

thread_local! {
    static CAPTION_ANCHORS: RefCell<CaptionAnchors> = RefCell::new(CaptionAnchors::default());
}

/// Moves the anchor to `want` only once `want` has held for `CAPTION_SETTLE`.
/// The first sighting (no previous anchor) is taken immediately.
fn settle_anchor(prev: Option<CaptionAnchor>, want: usize, now: Instant) -> CaptionAnchor {
    match prev {
        None => CaptionAnchor {
            shown: want,
            pending: None,
        },
        Some(a) if a.shown == want => CaptionAnchor {
            shown: want,
            pending: None,
        },
        Some(a) => match a.pending {
            Some((row, since)) if row == want => {
                if now.duration_since(since) >= CAPTION_SETTLE {
                    CaptionAnchor {
                        shown: want,
                        pending: None,
                    }
                } else {
                    a
                }
            }
            _ => CaptionAnchor {
                shown: a.shown,
                pending: Some((want, now)),
            },
        },
    }
}

/// Places captions of the given widths, in priority order (index 0 first),
/// each anchored to a line row: in the row above the line (below it on the top
/// row), else the other side, else shifted right past captions already on
/// either row. `reserved` spans (row, x0, x1 half-open) are already taken.
/// `None` when nothing fits. Returns (row, x).
fn place_captions(
    anchors: &[(usize, usize)],
    rows: usize,
    cols: usize,
    reserved: &[(usize, usize, usize)],
) -> Vec<Option<(usize, usize)>> {
    let mut used: Vec<Vec<(usize, usize)>> = vec![Vec::new(); rows]; // (x0, x1) half-open
    for &(r, a, b) in reserved {
        if r < rows {
            used[r].push((a, b));
        }
    }
    let free = |used: &Vec<Vec<(usize, usize)>>, r: usize, x: usize, w: usize| {
        x + w <= cols && used[r].iter().all(|&(a, b)| x + w <= a || x >= b)
    };
    anchors
        .iter()
        .map(|&(line_row, w)| {
            if rows < 2 || w == 0 || w > cols {
                return None;
            }
            let above = line_row.checked_sub(1);
            let below = (line_row + 1 < rows).then_some(line_row + 1);
            let sides: Vec<usize> = [above, below].into_iter().flatten().collect();
            let mut pick = sides
                .iter()
                .find(|&&r| free(&used, r, 0, w))
                .map(|&r| (r, 0));
            if pick.is_none() {
                // First gap (one column clear of the caption before it) that fits.
                pick = sides.iter().find_map(|&r| {
                    let mut xs: Vec<usize> = used[r].iter().map(|&(_, b)| b + 1).collect();
                    xs.sort_unstable();
                    xs.into_iter()
                        .find(|&x| free(&used, r, x, w))
                        .map(|x| (r, x))
                });
            }
            if let Some((r, x)) = pick {
                used[r].push((x, x + w));
            }
            pick
        })
        .collect()
}

/// Writes each target's (shortened) name at the left edge of the graph as a
/// caption just above its line. The line row is the median of the line's rows
/// under the caption, settled over time so the caption doesn't hop as data
/// scrolls. Front-most targets are placed first.
#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn render_left_captions(
    f: &mut Frame,
    origin: (u16, u16),
    states: &[TargetState],
    targets: &[MultiTargetInfo],
    paint_order: &[usize],
    col_heights: &[Vec<Option<usize>>],
    graph_h: usize,
    sub_rows: usize,
    total_cols: usize,
    geometry: (Rect, usize, u64),
    show_tags: bool,
    args: &Args,
) {
    if graph_h < 2 {
        return;
    }
    let sub_to_cell = |sr: usize| -> usize {
        if sr >= sub_rows {
            0
        } else {
            graph_h - 1 - sr / 4
        }
    };
    let order: Vec<usize> = paint_order.iter().rev().copied().collect(); // front-most first
    let raw: Vec<&str> = order
        .iter()
        .map(|&ti| super::labels::display_label(&states[targets[ti].state_idx].label))
        .collect();
    let names = if args.no_condense_labels {
        raw.iter().map(|s| s.to_string()).collect()
    } else {
        super::labels::condense_each(&raw, CAPTION_MAX_W)
    };
    let now = Instant::now();

    let mut items: Vec<(usize, String, usize)> = Vec::new(); // (target index, name, line row)
    let mut grouped: Vec<(usize, String)> = Vec::new(); // dead targets, front-most first
    CAPTION_ANCHORS.with(|cell| {
        let mut store = cell.borrow_mut();
        if store.geometry != Some(geometry) {
            store.geometry = Some(geometry);
            store.by_slot.clear();
        }
        let anchors = &mut store.by_slot;
        for (&ti, name) in order.iter().zip(names) {
            let t = &targets[ti];
            let w = name.chars().count();
            let mut line_rows: Vec<usize> = (0..w.min(t.data_end))
                .filter_map(|col| {
                    col_heights
                        .get(col)
                        .and_then(|h| h.get(ti))
                        .copied()
                        .flatten()
                })
                .map(|h| {
                    if h > 0 {
                        sub_to_cell(h - 1)
                    } else {
                        graph_h - 1
                    }
                })
                .collect();
            // A dead target's caption joins the drop group; the move goes
            // through the same settle delay so a flapping target doesn't hop.
            let want = if is_dead(t) {
                CAPTION_GROUPED
            } else {
                if line_rows.is_empty() {
                    continue;
                }
                line_rows.sort_unstable();
                line_rows[line_rows.len() / 2]
            };
            let a = settle_anchor(anchors.get(&t.state_idx).copied(), want, now);
            anchors.insert(t.state_idx, a);
            if a.shown == CAPTION_GROUPED {
                grouped.push((ti, name));
            } else {
                items.push((ti, name, a.shown.min(graph_h - 1)));
            }
        }
    });

    // Dead targets' captions go side by side on the drop label row, left of
    // their tags; live captions are then placed around them.
    let group_row = drop_label_row(graph_h);
    let mut reserved: Vec<(usize, usize, usize)> = Vec::new();
    let tag_span = if show_tags {
        dead_tag_span(targets, &dead_targets(targets, paint_order))
    } else {
        None
    };
    if let Some((x0, x1)) = tag_span {
        reserved.push((group_row, x0, x1));
    }
    let limit = tag_span
        .map_or(total_cols, |(x0, _)| x0.saturating_sub(1))
        .min(total_cols);
    let mut spots: Vec<(usize, &str, usize, usize)> = Vec::new(); // (target index, name, row, x)
    let mut x = 0;
    for (ti, name) in &grouped {
        let w = name.chars().count();
        if x + w > limit {
            continue;
        }
        spots.push((*ti, name, group_row, x));
        reserved.push((group_row, x, x + w));
        x += w + 1;
    }
    let live = place_captions(
        &items
            .iter()
            .map(|(_, n, r)| (*r, n.chars().count()))
            .collect::<Vec<_>>(),
        graph_h,
        total_cols,
        &reserved,
    );
    for ((ti, name, _), spot) in items.iter().zip(live) {
        if let Some((row, x)) = spot {
            spots.push((*ti, name, row, x));
        }
    }

    let buf = f.buffer_mut();
    for (ti, name, row, x) in spots {
        let (cr, cg, cb) = args.theme.target_color(targets[ti].state_idx);
        let style = Style::default()
            .fg(Color::Rgb(cr, cg, cb))
            .add_modifier(Modifier::BOLD);
        for (i, ch) in name.chars().enumerate() {
            put_cell(buf, origin, x + i, row, &ch.to_string(), style);
        }
    }
}

/// Caption anchor value for a dead target: shown in the drop group, not on a line row.
const CAPTION_GROUPED: usize = usize::MAX;

/// Assigns each label a distinct row in `0..rows`, in priority order (index 0
/// first). A label keeps its desired row if free, otherwise takes the nearest
/// free row, trying first the side away from the mean of all desired rows so
/// a tight cluster fans out instead of stacking one way. `reserved` rows are
/// never assigned. `None` when no row is left (more labels than rows).
fn place_line_labels(desired: &[usize], rows: usize, reserved: &[usize]) -> Vec<Option<usize>> {
    if desired.is_empty() || rows == 0 {
        return vec![None; desired.len()];
    }
    let mut taken = vec![false; rows];
    for &r in reserved {
        if r < rows {
            taken[r] = true;
        }
    }
    let mean = desired.iter().sum::<usize>() as f64 / desired.len() as f64;
    desired
        .iter()
        .map(|&want| {
            let want = want.min(rows - 1);
            let up_first = (want as f64) <= mean; // row 0 is the top
            for d in 0..rows {
                let up = want.checked_sub(d);
                let down = (want + d < rows).then_some(want + d);
                let order = if up_first { [up, down] } else { [down, up] };
                if let Some(r) = order.into_iter().flatten().find(|&r| !taken[r]) {
                    taken[r] = true;
                    return Some(r);
                }
            }
            None
        })
        .collect()
}

#[cfg(test)]
mod quality_column_tests {
    use super::*;
    use crate::cli::ExtraStat;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn quality_header_lines_up_with_its_value_after_status() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        for seq in 0..20usize {
            s.record_sent(seq);
            s.record_result(seq, Ok(if seq % 2 == 0 { 5.0 } else { 25.0 }), 0, false);
        }
        let states = vec![s];
        let extras = vec![ExtraStat::Status, ExtraStat::Quality];
        let cw = super::super::compute_col_widths(
            &states,
            false,
            &extras,
            &[],
            false,
            &crate::cli::ColumnVis::default(),
            1_000,
        );
        let theme = crate::cli::ThemeName::Default.to_theme();
        let pfx = KeysPrefix {
            lead: 0,
            probe: 0,
            name: 0,
            addr: 0,
            trailer: 0,
            resolve: 0,
            status: 0,
            pings_gap: 0,
            pings: 0,
            inline_range_w: 0,
            inline_range_label: String::new(),
            inline_range_spans: vec![],
        };
        let hdr = text(&build_stats_keys_line(
            &pfx, &cw, 2, false, false, false, false, &theme,
        ));
        let row = text(&build_stats_line(
            &states[0], false, false, 50.0, &cw, false, false, false, &theme, false, false, 0, 2,
            false, 1_000, 1_000,
        ));
        // Last match: the status text before it may contain the same word.
        let col = |s: &str, needle: &str| {
            s.chars()
                .collect::<Vec<_>>()
                .windows(needle.len())
                .rposition(|w| w.iter().collect::<String>() == needle)
        };
        // Compare offsets from the status column, so a label wider than its value
        // earlier in the line (e.g. "jitter" over a 5-char value) doesn't matter.
        let h = col(&hdr, "quality")
            .zip(col(&hdr, "status"))
            .map(|(q, st)| q - st);
        let r = col(&row, "jittery")
            .zip(col(&row, "ok,"))
            .map(|(q, st)| q - st);
        assert!(
            h.is_some() && h == r,
            "header {h:?} vs value {r:?}\n{hdr:?}\n{row:?}"
        );
    }

    #[test]
    fn jitpct_header_lines_up_with_its_value() {
        let mut s = TargetState::new("127.0.0.1".to_string());
        for seq in 0..20usize {
            s.record_sent(seq);
            s.record_result(seq, Ok(if seq % 2 == 0 { 5.0 } else { 25.0 }), 0, false);
        }
        let states = vec![s];
        let extras = vec![ExtraStat::Cv, ExtraStat::Jitpct];
        let cw = super::super::compute_col_widths(
            &states,
            false,
            &extras,
            &[],
            false,
            &crate::cli::ColumnVis::default(),
            1_000,
        );
        let theme = crate::cli::ThemeName::Default.to_theme();
        let pfx = KeysPrefix {
            lead: 0,
            probe: 0,
            name: 0,
            addr: 0,
            trailer: 0,
            resolve: 0,
            status: 0,
            pings_gap: 0,
            pings: 0,
            inline_range_w: 0,
            inline_range_label: String::new(),
            inline_range_spans: vec![],
        };
        let hdr = text(&build_stats_keys_line(
            &pfx, &cw, 2, false, false, false, false, &theme,
        ));
        let row = text(&build_stats_line(
            &states[0], false, false, 50.0, &cw, false, false, false, &theme, false, false, 0, 2,
            false, 1_000, 1_000,
        ));
        let col = |s: &str, needle: &str| {
            s.chars()
                .collect::<Vec<_>>()
                .windows(needle.chars().count())
                .position(|w| w.iter().collect::<String>() == needle)
        };
        // Offsets from the cv column, so a label wider than its value earlier in
        // the line (e.g. "jitter" over a 5-char value) doesn't matter.
        let h = col(&hdr, "jit%").zip(col(&hdr, "cv")).map(|(j, c)| j - c);
        let r = col(&row, "\u{0394}")
            .zip(col(&row, "%"))
            .map(|(j, c)| j - c);
        assert!(
            h.is_some() && h == r,
            "header {h:?} vs value {r:?}\n{hdr:?}\n{row:?}"
        );
        assert!(row.contains("\u{0394}133%"), "{row:?}");
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::state::GraphColCache;
    use crate::types::Sample;

    fn hit(v: f64) -> Sample {
        Sample::Hit(v)
    }

    // ── combine_peak ────────────────────────────────────────────────────

    #[test]
    fn combine_peak_takes_max_rtt() {
        assert_eq!(combine_peak(&hit(10.0), &hit(20.0)), Sample::Hit(20.0));
        assert_eq!(combine_peak(&hit(20.0), &hit(10.0)), Sample::Hit(20.0));
    }

    #[test]
    fn combine_peak_drop_dominates() {
        assert_eq!(combine_peak(&Sample::Drop, &hit(10.0)), Sample::Drop);
        assert_eq!(combine_peak(&hit(10.0), &Sample::Drop), Sample::Drop);
    }

    #[test]
    fn combine_peak_pending_with_hit_returns_hit() {
        assert_eq!(
            combine_peak(&Sample::Pending, &hit(15.0)),
            Sample::Hit(15.0)
        );
        assert_eq!(
            combine_peak(&hit(15.0), &Sample::Pending),
            Sample::Hit(15.0)
        );
    }

    #[test]
    fn combine_peak_pending_with_pending_stays_pending() {
        assert_eq!(
            combine_peak(&Sample::Pending, &Sample::Pending),
            Sample::Pending
        );
    }

    // ── bucket_peak ─────────────────────────────────────────────────────

    #[test]
    fn bucket_peak_empty_is_pending() {
        assert_eq!(bucket_peak(&[]), Sample::Pending);
    }

    #[test]
    fn bucket_peak_picks_max_rtt() {
        let chunk = vec![hit(10.0), hit(50.0), hit(20.0), hit(100.0), hit(30.0)];
        assert_eq!(bucket_peak(&chunk), Sample::Hit(100.0));
    }

    #[test]
    fn bucket_peak_drop_dominates_over_hits() {
        let chunk = vec![hit(10.0), hit(200.0), Sample::Drop, hit(50.0)];
        assert_eq!(bucket_peak(&chunk), Sample::Drop);
    }

    #[test]
    fn bucket_peak_all_pending_is_pending() {
        let chunk = vec![Sample::Pending, Sample::Pending];
        assert_eq!(bucket_peak(&chunk), Sample::Pending);
    }

    // ── resample_to_cols compression ────────────────────────────────────

    #[test]
    fn resample_compression_preserves_spike_peak() {
        // 10 samples → 5 cols (compression 2:1).  A single spike anywhere should
        // surface as the peak of its bucket rather than be averaged or dropped.
        let mut hist = vec![hit(10.0); 10];
        hist[3] = hit(500.0); // spike in bucket [2,4)
        let (cols, data_end) = resample_to_cols(&hist, 10, 5);
        assert_eq!(data_end, 5);
        assert_eq!(cols.len(), 5);
        assert_eq!(
            cols[1],
            hit(500.0),
            "bucket containing index 3 must show 500"
        );
        assert!(
            cols.iter().any(|s| s == &hit(500.0)),
            "spike must survive compression"
        );
    }

    #[test]
    fn resample_compression_drop_overrides_bucket() {
        let mut hist = vec![hit(10.0); 10];
        hist[5] = Sample::Drop;
        let (cols, _) = resample_to_cols(&hist, 10, 5);
        assert_eq!(cols[2], Sample::Drop, "drop in bucket [4,6) must dominate");
    }

    #[test]
    fn resample_compression_right_anchored() {
        // newest sample (index 9) must occupy the rightmost bucket
        let mut hist = vec![hit(10.0); 10];
        hist[9] = hit(999.0);
        let (cols, _) = resample_to_cols(&hist, 10, 5);
        assert_eq!(cols[4], hit(999.0));
    }

    // ── resample_to_cols stretch ────────────────────────────────────────

    #[test]
    fn resample_stretch_left_anchored_fillup() {
        // 3 samples, span_cols=10, out_cols=5 - partial fill, oldest at col 0.
        let hist = vec![hit(10.0), hit(20.0), hit(30.0)];
        let (cols, data_end) = resample_to_cols(&hist, 10, 5);
        assert!(data_end <= 5, "should not exceed out_cols");
        assert!(data_end >= 1, "should fill at least 1 col");
        // the rightmost real column should reflect the newest sample
        let last = cols[..data_end].last().unwrap();
        assert_eq!(*last, hit(30.0));
        // padding to the right is Pending
        for c in cols.iter().skip(data_end) {
            assert_eq!(*c, Sample::Pending);
        }
    }

    // ── update_col_cache spike preservation ─────────────────────────────

    fn fill_cache(
        cache: &mut GraphColCache,
        hist: &mut Vec<Sample>,
        push_count: &mut usize,
        span_cols: usize,
        out_cols: usize,
        samples: &[Sample],
    ) {
        for s in samples {
            hist.push(s.clone());
            *push_count += 1;
            update_col_cache(cache, hist, *push_count, span_cols, out_cols);
        }
    }

    #[test]
    fn resample_keeps_the_time_scale_when_history_is_shorter_than_the_span() {
        // 600 samples of a 3600-sample span fill 1/6 of the width, even though
        // there are more samples than columns (zooming out with 'x').
        let hist = vec![hit(10.0); 600];
        let (cols, data_end) = resample_to_cols(&hist, 3600, 120);
        assert_eq!(data_end, 20);
        assert!(cols[..20].iter().all(|c| c == &hit(10.0)));
        assert!(cols[20..].iter().all(Sample::is_pending));
        // Every sample still lands in some bucket, so no spike is lost.
        for i in 0..hist.len() {
            let mut spiky = hist.clone();
            spiky[i] = hit(500.0);
            let (cols, _) = resample_to_cols(&spiky, 3600, 120);
            assert!(cols.contains(&hit(500.0)), "spike at {i} lost");
        }
    }

    #[test]
    fn update_col_cache_preserves_spike_within_bucket() {
        // span_cols=10, out_cols=5 → advance=0.5, 2 samples per col.
        // A spike at sample 1 (within bucket containing samples 0,1) must NOT
        // be discarded when sample 2 (lower RTT) advances the column.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 5];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            10,
            5,
            &[hit(10.0), hit(500.0), hit(20.0)],
        );
        // After 3 samples (frac 0.5, 1.0, 1.5): bucket 0 = peak(s0, s1) = 500,
        // bucket 1 = s2 = 20 (live, possibly fed forward).
        // The spike must be visible somewhere in the cached cols.
        assert!(
            cache.cols[..cache.data_end]
                .iter()
                .any(|s| s == &hit(500.0)),
            "spike must be visible in cached cols: got {:?}",
            &cache.cols[..cache.data_end]
        );
    }

    #[test]
    fn update_col_cache_live_edge_updates_between_advances() {
        // advance=0.25 (1 col per 4 samples).  Successive non-advancing samples
        // must update the live edge as a peak so spikes appear immediately.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 4];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(10.0)]);
        assert_eq!(cache.cols[0], hit(10.0));
        // Spike arrives BEFORE the bucket completes - it must show on the live edge.
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(200.0)]);
        assert_eq!(
            cache.cols[cache.data_end - 1],
            hit(200.0),
            "live edge must reflect in-progress peak"
        );
        // A subsequent lower sample within the same bucket must NOT erase the peak.
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(15.0)]);
        assert_eq!(
            cache.cols[cache.data_end - 1],
            hit(200.0),
            "peak must survive a lower follow-up sample within the bucket"
        );
    }

    #[test]
    fn update_col_cache_steady_state_scrolls_left() {
        // span_cols=4, out_cols=4 → advance=1, every sample shifts the cache by 1.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 4];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            4,
            4,
            &[hit(1.0), hit(2.0), hit(3.0), hit(4.0)],
        );
        assert_eq!(cache.data_end, 4);
        assert_eq!(&cache.cols, &[hit(1.0), hit(2.0), hit(3.0), hit(4.0)]);
        // One more sample should drop the leftmost and append on the right.
        fill_cache(&mut cache, &mut hist, &mut pc, 4, 4, &[hit(5.0)]);
        assert_eq!(&cache.cols, &[hit(2.0), hit(3.0), hit(4.0), hit(5.0)]);
    }

    #[test]
    fn update_col_cache_drop_propagates_into_bucket() {
        // 2 samples per col (advance=0.5).  A Drop within the bucket dominates.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 5];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            10,
            5,
            &[hit(10.0), Sample::Drop, hit(20.0)],
        );
        assert!(
            cache.cols[..cache.data_end].iter().any(|s| s.is_drop()),
            "drop must surface in cached cols"
        );
    }
}

#[cfg(test)]
mod line_label_tests {
    use super::*;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn free_rows_are_kept() {
        assert_eq!(
            place_line_labels(&[2, 5, 9], 10, &[]),
            vec![Some(2), Some(5), Some(9)]
        );
    }

    #[test]
    fn a_tie_fans_out_around_the_front_most() {
        // All want row 4: the first keeps it, the rest take the rows beside it.
        assert_eq!(
            place_line_labels(&[4, 4, 4], 10, &[]),
            vec![Some(4), Some(3), Some(5)]
        );
    }

    #[test]
    fn a_cluster_spreads_away_from_its_mean() {
        // Row 6 sits below the mean, so its displaced label goes further down.
        assert_eq!(
            place_line_labels(&[6, 6, 2], 10, &[]),
            vec![Some(6), Some(7), Some(2)]
        );
    }

    #[test]
    fn edges_push_inward() {
        assert_eq!(place_line_labels(&[0, 0], 5, &[]), vec![Some(0), Some(1)]);
        assert_eq!(place_line_labels(&[4, 4], 5, &[]), vec![Some(4), Some(3)]);
    }

    #[test]
    fn more_labels_than_rows_drops_the_back_most() {
        assert_eq!(
            place_line_labels(&[1, 1, 1], 2, &[]),
            vec![Some(1), Some(0), None]
        );
    }

    /// Renders the multi-target graph for targets with constant RTTs and
    /// `n_samples` graph samples each, returning the text grid.
    fn render(rtts: &[f64], n_samples: usize, sort_order: &[usize]) -> Vec<Vec<String>> {
        render_named(rtts, n_samples, sort_order, &[])
    }

    /// Like `render`, with optional target labels (defaults to 10.0.0.N).
    fn render_named(
        rtts: &[f64],
        n_samples: usize,
        sort_order: &[usize],
        names: &[&str],
    ) -> Vec<Vec<String>> {
        let series: Vec<Vec<Sample>> = rtts
            .iter()
            .map(|&rtt| vec![Sample::Hit(rtt); n_samples])
            .collect();
        grid_of(&draw_series(&series, sort_order, names))
    }

    /// Renders the multi-target graph for the given per-target graph samples.
    fn draw_series(
        series: &[Vec<Sample>],
        sort_order: &[usize],
        names: &[&str],
    ) -> ratatui::buffer::Buffer {
        let mut argv = vec!["vlat".to_string()];
        argv.extend((0..series.len()).map(|i| format!("10.0.0.{}", i + 1)));
        let mut args = Args::parse_from(argv);
        args.theme = args.theme_name.to_theme();
        let states: Vec<TargetState> = series
            .iter()
            .enumerate()
            .map(|(i, samples)| {
                let mut s = TargetState::new(format!("10.0.0.{}", i + 1));
                if let Some(n) = names.get(i) {
                    s.label = n.to_string();
                }
                s.waiting = false;
                s.graph_history.extend(samples.iter().cloned());
                s.graph_push_count = samples.len();
                s
            })
            .collect();
        let mut terminal = Terminal::new(TestBackend::new(60, 14)).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                render_area_graph_multi(f, area, &states, &args, 50.0, sort_order, true);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn grid_of(buf: &ratatui::buffer::Buffer) -> Vec<Vec<String>> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    fn find(grid: &[Vec<String>], ch: &str) -> (usize, usize) {
        for (y, row) in grid.iter().enumerate() {
            if let Some(x) = row.iter().position(|c| c == ch) {
                return (x, y);
            }
        }
        panic!(
            "{ch} not found in {:#?}",
            grid.iter().map(|r| r.concat()).collect::<Vec<_>>()
        );
    }

    fn dump(grid: &[Vec<String>]) -> Vec<String> {
        grid.iter().map(|r| r.concat()).collect()
    }

    /// Column where the plot starts (right of the 9-col y-axis).
    const PLOT_X: usize = 9;

    fn find_str(grid: &[Vec<String>], text: &str) -> (usize, usize) {
        for (y, row) in grid.iter().enumerate() {
            let line = row.concat();
            if let Some(byte) = line.find(text) {
                return (line[..byte].chars().count(), y);
            }
        }
        panic!("{text:?} not found in {:#?}", dump(grid));
    }

    #[test]
    fn captions_sit_at_the_left_edge_just_above_their_lines() {
        let grid = render_named(
            &[10.0, 25.0, 40.0],
            5000,
            &[0, 1, 2],
            &["home-router", "office-router", "1.1.1.1"],
        );
        for (name, tag) in [("home", "A"), ("office", "B"), ("1.1.1.1", "C")] {
            let (x, y) = find_str(&grid, name);
            let (_, line_y) = find(&grid, tag);
            assert_eq!(
                (x, y),
                (PLOT_X, line_y - 1),
                "{name} caption: {:#?}",
                dump(&grid)
            );
        }
        assert!(
            !dump(&grid).iter().any(|l| l.contains("router")),
            "shared word cut at a word boundary: {:#?}",
            dump(&grid)
        );
    }

    #[test]
    fn overlapping_captions_shift_right_then_go_below() {
        // dns (B) is front-most and takes the spot above; cloud's line is in the
        // same cell row, so it shifts right on that row; gw goes below.
        let grid = render_named(
            &[20.0, 20.0, 21.0],
            5000,
            &[1, 0, 2],
            &["gw", "dns", "cloud"],
        );
        let (_, line_y) = find(&grid, "B");
        assert_eq!(
            find_str(&grid, "dns"),
            (PLOT_X, line_y - 1),
            "{:#?}",
            dump(&grid)
        );
        assert_eq!(
            find_str(&grid, "cloud"),
            (PLOT_X + 4, line_y - 1),
            "{:#?}",
            dump(&grid)
        );
        assert_eq!(
            find_str(&grid, "gw"),
            (PLOT_X, line_y + 1),
            "{:#?}",
            dump(&grid)
        );
    }

    #[test]
    fn caption_on_the_top_row_goes_below_its_line() {
        assert_eq!(place_captions(&[(0, 3)], 10, 50, &[]), vec![Some((1, 0))]);
    }

    #[test]
    fn caption_that_cannot_fit_is_skipped() {
        assert_eq!(
            place_captions(&[(5, 4), (5, 4), (5, 4)], 10, 9, &[]),
            vec![Some((4, 0)), Some((6, 0)), Some((4, 5))]
        );
        assert_eq!(
            place_captions(&[(5, 4), (5, 4), (5, 4), (5, 4), (5, 4)], 10, 9, &[])[4],
            None
        );
        assert_eq!(place_captions(&[(3, 4)], 1, 50, &[]), vec![None]);
    }

    #[test]
    fn anchor_waits_for_a_move_to_hold() {
        let t0 = Instant::now();
        let a = settle_anchor(None, 5, t0);
        assert_eq!(a.shown, 5, "first sighting is taken immediately");
        let a = settle_anchor(Some(a), 6, t0);
        assert_eq!(
            (a.shown, a.pending.map(|p| p.0)),
            (5, Some(6)),
            "a move starts pending"
        );
        let a = settle_anchor(Some(a), 6, t0 + CAPTION_SETTLE / 2);
        assert_eq!(a.shown, 5, "not yet held long enough");
        let a = settle_anchor(Some(a), 6, t0 + CAPTION_SETTLE);
        assert_eq!((a.shown, a.pending), (6, None), "held long enough: moves");
    }

    #[test]
    fn anchor_jitter_restarts_the_wait() {
        let t0 = Instant::now();
        let a = settle_anchor(None, 5, t0);
        let a = settle_anchor(Some(a), 6, t0);
        let a = settle_anchor(Some(a), 7, t0 + CAPTION_SETTLE);
        assert_eq!(
            (a.shown, a.pending.map(|p| p.0)),
            (5, Some(7)),
            "a different row restarts the pending move"
        );
        let a = settle_anchor(Some(a), 5, t0 + CAPTION_SETTLE * 2);
        assert_eq!(
            (a.shown, a.pending),
            (5, None),
            "returning to the shown row cancels it"
        );
    }

    #[test]
    fn full_graph_labels_sit_in_the_reserved_column_beside_each_line_end() {
        let grid = render(&[10.0, 25.0, 40.0], 5000, &[0, 1, 2]);
        let width = grid[0].len();
        let mut rows = Vec::new();
        for tag in ["A", "B", "C"] {
            let (x, y) = find(&grid, tag);
            assert_eq!(
                x,
                width - 1,
                "{tag} should be in the label column: {:#?}",
                dump(&grid)
            );
            assert_eq!(
                grid[y][x - 1],
                "─",
                "{tag} should sit right after its line's newest point: {:#?}",
                dump(&grid)
            );
            rows.push(y);
        }
        assert!(
            rows[0] > rows[1] && rows[1] > rows[2],
            "higher RTT labels sit higher: {rows:?}"
        );
    }

    #[test]
    fn filling_graph_labels_follow_the_line_end() {
        let grid = render(&[10.0, 40.0], 20, &[0, 1]);
        let width = grid[0].len();
        for tag in ["A", "B"] {
            let (x, y) = find(&grid, tag);
            assert!(
                x < width - 1,
                "{tag} should be mid-graph while filling: {:#?}",
                dump(&grid)
            );
            assert_eq!(
                grid[y][x - 1],
                "─",
                "{tag} should follow its line end: {:#?}",
                dump(&grid)
            );
            assert!(
                grid[y][x + 1..].iter().all(|c| c == " " || c == "┈"),
                "nothing right of {tag}: {:#?}",
                dump(&grid)
            );
        }
    }

    #[test]
    fn overlapping_lines_keep_the_front_most_label_on_the_line() {
        // Same RTT: B is first in the sort order, so it's drawn in front and keeps the row.
        let grid = render(&[20.0, 20.0, 20.0], 5000, &[1, 0, 2]);
        let (bx, by) = find(&grid, "B");
        assert_eq!(grid[by][bx - 1], "─", "{:#?}", dump(&grid));
        let (_, ay) = find(&grid, "A");
        let (_, cy) = find(&grid, "C");
        let mut ys = [ay, by, cy];
        ys.sort();
        assert_eq!(
            ys,
            [ys[0], ys[0] + 1, ys[0] + 2],
            "labels should take adjacent rows: {:#?}",
            dump(&grid)
        );
    }

    /// Targets live for most of the graph, then dead for the last `dead_tail` samples.
    fn dying(rtt: f64, n: usize, dead_tail: usize) -> Vec<Sample> {
        (0..n)
            .map(|i| {
                if i + dead_tail >= n {
                    Sample::Drop
                } else {
                    Sample::Hit(rtt)
                }
            })
            .collect()
    }

    #[test]
    fn drop_markers_share_the_row_equally_between_dead_targets() {
        let series = vec![
            dying(10.0, 5000, 5000),
            dying(20.0, 5000, 5000),
            dying(30.0, 5000, 5000),
        ];
        let buf = draw_series(&series, &[0, 1, 2], &[]);
        let grid = grid_of(&buf);
        let (_, y) = find(&grid, "\u{25be}");
        let mut counts = std::collections::HashMap::new();
        for x in 0..buf.area.width {
            if buf[(x, y as u16)].symbol() == "\u{25be}" {
                *counts.entry(buf[(x, y as u16)].fg).or_insert(0usize) += 1;
            }
        }
        assert_eq!(
            counts.len(),
            3,
            "every dead target shows on the drop row: {counts:?}"
        );
        let (lo, hi) = (
            counts.values().min().unwrap(),
            counts.values().max().unwrap(),
        );
        assert!(hi - lo <= 1, "roughly equal shares: {counts:?}");
    }

    #[test]
    fn dead_targets_labels_share_the_row_above_the_drop_markers() {
        let series = vec![
            dying(10.0, 5000, 20),
            dying(25.0, 5000, 30),
            dying(40.0, 5000, 5000),
        ];
        let grid = grid_of(&draw_series(&series, &[0, 1, 2], &["gw", "dns", "cloud"]));
        let width = grid[0].len();
        let drop_row = (0..grid.len())
            .max_by_key(|&y| grid[y].iter().filter(|c| *c == "\u{25be}").count())
            .unwrap();
        let tags = find_str(&grid, "ABC");
        assert_eq!(
            tags,
            (width - 3, drop_row - 1),
            "tags side by side ending in the label column: {:#?}",
            dump(&grid)
        );
        assert_eq!(
            find_str(&grid, "gw dns cloud"),
            (PLOT_X, drop_row - 1),
            "{:#?}",
            dump(&grid)
        );
    }

    #[test]
    fn live_labels_stay_on_their_lines_beside_a_dead_group() {
        let series = vec![dying(10.0, 5000, 0), dying(40.0, 5000, 10)];
        let grid = grid_of(&draw_series(&series, &[0, 1], &["gw", "cloud"]));
        let width = grid[0].len();
        let (ax, ay) = find(&grid, "A");
        assert_eq!(
            (ax, grid[ay][ax - 1].as_str()),
            (width - 1, "─"),
            "{:#?}",
            dump(&grid)
        );
        assert_eq!(
            find_str(&grid, "gw"),
            (PLOT_X, ay - 1),
            "{:#?}",
            dump(&grid)
        );
        let (bx, by) = find(&grid, "B");
        assert_eq!(bx, width - 1);
        assert_eq!(find_str(&grid, "cloud").1, by, "{:#?}", dump(&grid));
    }

    #[test]
    fn reserved_rows_are_skipped() {
        assert_eq!(place_line_labels(&[8, 8], 10, &[8]), vec![Some(7), Some(9)]);
    }
}
