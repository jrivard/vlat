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

//! Sparklines: the trend glyph, per-target recent sparklines, the timeline and the column-key scale animation.

use super::*;
use crate::cli::Args;
use crate::constants::{BAR_ANIM_SECS, GRAPH_ANIM_SECS};
use crate::state::{MtrTrend, SparklineColCache, TargetState};
use crate::types::Sample;
use crate::ui::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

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

pub const TARGET_SPARK_W: usize = 10;
pub const TARGET_SPARK_MIN: usize = 5;

/// Cap on the single-target view's large recent-trend bar. Unlike
/// `TARGET_SPARK_W` (the compact per-row sparkline column), this row gets a
/// full row to itself, but a very wide terminal would otherwise stretch it
/// out to more probes than read as "recent" - stretching it wider stops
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
            format!("->{}->", crate::ui::fmt_scale(scale_max))
        } else {
            format!("<-{}<-", crate::ui::fmt_scale(scale_max))
        }
    } else if s.bar_anim_up {
        format!("\u{2192}{}\u{2192}", crate::ui::fmt_scale(scale_max))
    } else {
        format!("\u{2190}{}\u{2190}", crate::ui::fmt_scale(scale_max))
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
    let scale_str = crate::ui::fmt_scale(bg_scale);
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

/// The key over the `gauge` column: its scale, like the range bar's. Empty when
/// the column is off.
pub fn gauge_key(
    anim_state: Option<&crate::state::TargetState>,
    shared_scale: f64,
    gauge_w: usize,
    ascii: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    if gauge_w == 0 {
        return vec![];
    }
    let (label, spans) = inline_range_key(anim_state, shared_scale, gauge_w, ascii, theme);
    if !spans.is_empty() {
        return spans;
    }
    let dim = Style::default().add_modifier(Modifier::DIM);
    vec![Span::styled(label, dim)]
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
        let scale_str = crate::ui::fmt_scale(shared_scale);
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

/// Brightness of the newest few samples in a recent-RTT sparkline, newest
/// first, so the latest probe pops; every older sample is at
/// `RECENT_SETTLED_BRIGHTNESS`, so the rest of the line stays readable rather
/// than fading toward black.
const RECENT_FADE: [f64; 3] = [1.0, 0.8, 0.65];
const RECENT_SETTLED_BRIGHTNESS: f64 = 0.55;

/// A sparkline sample's brightness by `age` (0 = newest).
fn recent_brightness(age: usize) -> f64 {
    RECENT_FADE
        .get(age)
        .copied()
        .unwrap_or(RECENT_SETTLED_BRIGHTNESS)
}

/// The recent column's drawing of `slice` (oldest first), `width` wide.
pub(crate) fn recent_sparkline_spans(
    slice: &[Sample],
    scale: f64,
    width: usize,
    ascii: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let pending_style = Style::default();
    let (gr, gg, gb) = theme.grad_low;
    let (dr, dg, db) = theme.drop_color_rgb();
    let bars_u = [
        "\u{2581}", "\u{2582}", "\u{2583}", "\u{2584}", "\u{2585}", "\u{2586}", "\u{2587}",
        "\u{2588}",
    ];
    let bars_a = ["_", ".", "-", "v", "^", "+", "#", "M"];

    let level_for = |v: f64| -> usize { ((v / scale).clamp(0.0, 1.0) * 7.0).round() as usize };

    let mut spans: Vec<Span<'static>> = Vec::with_capacity(width);
    let data_len = slice.len();
    let shade = |(r, g, b): (u8, u8, u8), br: f64| {
        Color::Rgb(
            (r as f64 * br).round() as u8,
            (g as f64 * br).round() as u8,
            (b as f64 * br).round() as u8,
        )
    };
    for (age, sample) in slice.iter().rev().enumerate() {
        let br = recent_brightness(age);
        match sample {
            Sample::Pending => spans.push(Span::styled(" ", pending_style)),
            Sample::Drop => {
                let drop_ch = if ascii { "x" } else { "\u{2717}" };
                spans.push(Span::styled(
                    drop_ch,
                    Style::default()
                        .fg(shade((dr, dg, db), br))
                        .add_modifier(Modifier::BOLD),
                ));
            }
            Sample::Hit(v) => {
                let ch = if ascii {
                    bars_a[7 - level_for(*v)]
                } else {
                    bars_u[7 - level_for(*v)]
                };
                spans.push(Span::styled(
                    ch,
                    Style::default().fg(shade((gr, gg, gb), br)),
                ));
            }
        }
    }
    for _ in 0..width.saturating_sub(data_len) {
        spans.push(Span::styled(" ", pending_style));
    }
    spans
}

/// Build the recent-RTT sparkline for the target row.
/// Each column = one raw probe, newest leftmost. The newest few step down in
/// brightness so the latest probe pops; the rest hold one steady brightness
/// (see `recent_brightness`).
/// Height = RTT on the shared scale, enabling direct cross-target comparison.
/// Drops render as an "x" in the drop color, shaded the same way;
/// pending/unpainted slots are blank.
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

    recent_sparkline_spans(slice, scale, width, args.ascii, &args.theme)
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

#[cfg(test)]
mod recent_sparkline_tests {

    #[test]
    fn only_the_newest_few_fade_then_brightness_holds() {
        use super::{recent_brightness, RECENT_FADE, RECENT_SETTLED_BRIGHTNESS};
        assert_eq!(recent_brightness(0), 1.0);
        assert!(RECENT_FADE.windows(2).all(|w| w[0] > w[1]));
        assert!(RECENT_FADE[RECENT_FADE.len() - 1] > RECENT_SETTLED_BRIGHTNESS);
        for age in RECENT_FADE.len()..60 {
            assert_eq!(recent_brightness(age), RECENT_SETTLED_BRIGHTNESS);
        }
    }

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
