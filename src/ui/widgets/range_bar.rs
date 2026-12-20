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

//! The inline range bar.

use crate::constants::{BAR_ANIM_SECS, TIER_FAST_PCT, TIER_HIGH_PCT};
use crate::state::TargetState;
use crate::types::Sample;
use crate::ui::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::Span,
};

/// Style of the current RTT: greyed out while the target is overdue, since
/// it's the last value heard rather than how the target is doing now.
pub fn current_rtt_style(s: &TargetState, theme: &Theme) -> Style {
    if s.overdue {
        Style::default().fg(Color::DarkGray)
    } else {
        latency_style(s.current_pct, theme)
    }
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

pub fn build_range_bar_spans(
    s: &TargetState,
    ascii: bool,
    scale_max: f64,
    theme: &Theme,
    bar_width: usize,
    show_col_keys: bool,
) -> Vec<Span<'static>> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let bright = Style::default().fg(Color::White);

    // "Never responded" and "sustained drop after alarm flash" show a blank, dark bar.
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
        return dead_range_bar(ascii, scale_max, theme, bar_width);
    }

    let mut spans = vec![
        Span::styled("range", dim),
        Span::styled("  ", dim),
        Span::styled("0", bright),
    ];
    spans.push(Span::styled("ms [", dim));

    if s.scale_anim.is_some() && !show_col_keys {
        push_animated_range_bar(&mut spans, s, ascii, scale_max, theme, bar_width);
        return spans;
    }

    let value_to_pos = |v: f64| -> usize {
        if scale_max > 0.0 {
            ((v / scale_max) * (bar_width - 1) as f64) as usize
        } else {
            0
        }
        .min(bar_width - 1)
    };
    let (band_lo, band_hi) = (s.win_p10(), s.win_p90());
    let (win_avg, win_p95) = (s.win_avg(), s.win_p95());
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
    let marks = RangeMarks {
        cur: value_to_pos(range_bar_rtt(s)),
        avg: (win_avg > 0.0).then(|| value_to_pos(win_avg)),
        p95: (win_p95 > 0.0).then(|| value_to_pos(win_p95)),
        band,
    };
    let cells = RangeBarCells::new(s, ascii, bar_width, theme, marks);
    for pos in 0..bar_width {
        spans.push(cells.cell(pos));
    }

    spans.push(Span::styled("] ", dim));
    spans.push(Span::styled(crate::ui::fmt_scale(scale_max), bright));
    spans.push(Span::styled("ms", dim));
    spans
}

/// The blank bar, in a dark shade of the drop color, of a target that never responded, or is down after
/// its drop flash.
fn dead_range_bar(
    ascii: bool,
    scale_max: f64,
    theme: &Theme,
    bar_width: usize,
) -> Vec<Span<'static>> {
    let style = dead_style(theme);
    vec![
        Span::styled("range", style),
        Span::styled("  ", style),
        Span::styled("0", style),
        Span::styled("ms [", style),
        dead_track(ascii, theme, bar_width),
        Span::styled("] ", style),
        Span::styled(crate::ui::fmt_scale(scale_max), style),
        Span::styled("ms", style),
    ]
}

/// The `gauge` column: a bar filled from zero to the current (smoothed) RTT,
/// `width` cells standing for 0..`scale_max`. Every target shares the scale, so
/// lengths compare across rows, while the color compares the target with its
/// own usual RTT. `max` is marked with a tick unless the fill already covers it.
pub fn build_gauge_spans(
    s: &TargetState,
    ascii: bool,
    scale_max: f64,
    theme: &Theme,
    width: usize,
    max: f64,
) -> Vec<Span<'static>> {
    const PARTIAL: [&str; 7] = [
        "\u{258f}", "\u{258e}", "\u{258d}", "\u{258c}", "\u{258b}", "\u{258a}", "\u{2589}",
    ];
    if width == 0 {
        return vec![];
    }
    let rtt = range_bar_rtt(s);
    let last_settled = s.history.iter().rev().find(|h| !h.is_pending());
    // Down, or never up: no fill, so it can't pass for a very fast target.
    if rtt <= 0.0 || scale_max <= 0.0 || last_settled.is_some_and(|h| h.is_drop()) {
        return vec![dead_track(ascii, theme, width)];
    }
    // Lengths in steps (eighths of a cell, whole cells in ASCII), never none.
    let per_cell = if ascii { 1 } else { PARTIAL.len() + 1 };
    let steps = |v: f64| {
        let n = width * per_cell;
        ((v / scale_max * n as f64).round() as usize).clamp(1, n)
    };
    let fill = steps(rtt);
    let mut bar = if ascii { "#" } else { "\u{2588}" }.repeat(fill / per_cell);
    if !fill.is_multiple_of(per_cell) {
        bar.push_str(PARTIAL[fill % per_cell - 1]);
    }
    let filled = fill.div_ceil(per_cell);
    let mut spans = vec![Span::styled(bar, current_rtt_style(s, theme))];
    let tick = (max > 0.0).then(|| (steps(max) - 1) / per_cell);
    match tick.filter(|&t| t >= filled) {
        Some(t) => {
            spans.push(Span::raw(" ".repeat(t - filled)));
            spans.push(Span::styled(
                "|",
                Style::default().add_modifier(Modifier::DIM),
            ));
            spans.push(Span::raw(" ".repeat(width - t - 1)));
        }
        None => spans.push(Span::raw(" ".repeat(width - filled))),
    }
    spans
}

/// The empty, dark track of a target that is down.
fn dead_track(ascii: bool, theme: &Theme, width: usize) -> Span<'static> {
    let ch = if ascii { "-" } else { "\u{2500}" };
    Span::styled(ch.repeat(width), dead_style(theme))
}

fn dead_style(theme: &Theme) -> Style {
    let (r, g, b) = theme.drop_bar_dim;
    Style::default().fg(Color::Rgb(r / 2, g / 2, b / 2))
}

/// The RTT the range bar's current-position marker shows: the smoothed value
/// once there is one.
fn range_bar_rtt(s: &TargetState) -> f64 {
    if s.bar_ema > 0.0 {
        s.bar_ema
    } else {
        s.last_rtt
    }
}

/// Bar positions of the markers on a range bar.
struct RangeMarks {
    cur: usize,
    pub(super) avg: Option<usize>,
    pub(super) p95: Option<usize>,
    /// p10..p90 band.
    band: Option<(usize, usize)>,
}

/// What every cell of one range bar shares.
struct RangeBarCells<'a> {
    pub(super) s: &'a TargetState,
    pub(super) ascii: bool,
    pub(super) width: usize,
    pub(super) theme: &'a Theme,
    marks: RangeMarks,
    pub(super) is_drop: bool,
    prev_rtt: f64,
    cur_style: Style,
}

impl<'a> RangeBarCells<'a> {
    pub(super) fn new(
        s: &'a TargetState,
        ascii: bool,
        width: usize,
        theme: &'a Theme,
        marks: RangeMarks,
    ) -> Self {
        RangeBarCells {
            s,
            ascii,
            width,
            theme,
            marks,
            is_drop: matches!(s.history.last(), Some(Sample::Drop)),
            prev_rtt: s
                .history
                .iter()
                .rev()
                .filter_map(|s| s.rtt())
                .nth(1)
                .unwrap_or(s.last_rtt),
            cur_style: latency_style(s.current_pct, theme).add_modifier(Modifier::BOLD),
        }
    }

    /// The cell at `pos`: drop dots, the current / avg / p95 markers, the
    /// fading trail, the p10-p90 band, or the plain rule.
    pub(super) fn cell(&self, pos: usize) -> Span<'static> {
        let (ascii, theme, marks) = (self.ascii, self.theme, &self.marks);
        if self.is_drop {
            return if pos.is_multiple_of(2) {
                Span::styled(
                    if ascii { "." } else { "\u{00b7}" },
                    Style::default().fg(theme.c(theme.drop_bar_dim)),
                )
            } else {
                Span::raw(" ")
            };
        }
        if pos == marks.cur {
            let marker = match (self.s.last_rtt, ascii) {
                (r, true) if r > self.prev_rtt * 1.10 => "^",
                (r, false) if r > self.prev_rtt * 1.10 => "\u{2197}",
                (r, true) if r < self.prev_rtt * 0.90 => "v",
                (r, false) if r < self.prev_rtt * 0.90 => "\u{2198}",
                (_, true) => ".",
                (_, false) => "\u{25cf}",
            };
            return Span::styled(marker, self.cur_style);
        }
        if marks.avg == Some(pos) {
            let avg_style = Style::default()
                .fg(theme.rtt_normal)
                .add_modifier(Modifier::BOLD);
            return Span::styled(if ascii { "*" } else { "\u{25c6}" }, avg_style);
        }
        if marks.p95 == Some(pos) {
            let p95_style = Style::default()
                .fg(theme.rtt_warn)
                .add_modifier(Modifier::BOLD);
            return Span::styled(if ascii { ">" } else { "\u{25b8}" }, p95_style);
        }
        if !ascii {
            for (age, &trail_frac) in self.s.trail.iter().enumerate().skip(1) {
                let trail_pos =
                    (trail_frac as f64 * (self.width.saturating_sub(1)) as f64).round() as usize;
                if trail_pos == pos {
                    let br = theme.range_trail[(age - 1).min(3)];
                    return Span::styled("\u{2022}", Style::default().fg(Color::Rgb(br, br, br)));
                }
            }
        }
        let in_band = marks.band.is_some_and(|(lo, hi)| pos >= lo && pos <= hi);
        let ch = match (ascii, in_band) {
            (true, true) => "=",
            (true, false) => "-",
            (false, _) => "\u{2500}",
        };
        Span::styled(
            ch,
            if in_band {
                self.band_style(pos)
            } else {
                Style::default().add_modifier(Modifier::DIM)
            },
        )
    }

    /// Band cells: green below the average, warning colour from p95 up.
    fn band_style(&self, pos: usize) -> Style {
        if self.marks.avg.is_some_and(|a| pos < a) {
            Style::default()
                .fg(self.theme.rtt_good)
                .add_modifier(Modifier::DIM)
        } else if self.marks.p95.is_some_and(|p| pos >= p) {
            Style::default()
                .fg(self.theme.rtt_warn)
                .add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(Color::DarkGray)
        }
    }
}

/// The range bar mid-way through a scale change, and its right-hand label.
///
/// scale_anim counts DOWN: 5 → 4 → 3 → 2 → 1 → 0 (then None)
/// Scale-up  (anim_up=true)  sweeps LEFT→RIGHT: wavefront travels 0..BAR_WIDTH
/// Scale-down (anim_up=false) sweeps RIGHT→LEFT: wavefront travels BAR_WIDTH..0
///
/// A travelling label rides the wavefront, e.g. "→200→" or "←100←".
/// Positions inside the label slot render label chars; all others render
/// live data under whichever scale governs that side of the boundary.
/// When show_col_keys is true the col-key header already shows this animation,
/// so the bar renders statically with the new scale.
fn push_animated_range_bar(
    spans: &mut Vec<Span<'static>>,
    s: &TargetState,
    ascii: bool,
    scale_max: f64,
    theme: &Theme,
    bar_width: usize,
) {
    #[allow(non_snake_case)]
    let BAR_WIDTH = bar_width;
    let dim = Style::default().add_modifier(Modifier::DIM);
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
    let arrow = match (ascii, s.bar_anim_up) {
        (true, true) => "->",
        (true, false) => "<-",
        (false, true) => "\u{2192}",
        (false, false) => "\u{2190}",
    };
    let label_chars: Vec<char> = format!("{arrow}{}{arrow}", crate::ui::fmt_scale(scale_max))
        .chars()
        .collect();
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

    let cells = RangeBarCells::new(
        s,
        ascii,
        bar_width,
        theme,
        animated_range_marks(s, scale_max, bar_width, scale_for),
    );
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
        spans.push(cells.cell(pos));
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
}

/// Marker positions during a scale animation: each value is placed using the
/// scale (old or new) that governs its side of the sweep.
fn animated_range_marks(
    s: &TargetState,
    scale_max: f64,
    bar_width: usize,
    scale_for: impl Fn(usize) -> f64,
) -> RangeMarks {
    let approx_pos_for = |v: f64| -> usize {
        if scale_max > 0.0 {
            ((v / scale_max) * (bar_width - 1) as f64) as usize
        } else {
            0
        }
        .min(bar_width - 1)
    };
    let governed_pos = |v: f64| -> Option<usize> {
        if v <= 0.0 || v >= f64::MAX {
            return None;
        }
        let g = scale_for(approx_pos_for(v));
        if g > 0.0 {
            Some((((v / g) * (bar_width - 1) as f64) as usize).min(bar_width - 1))
        } else {
            None
        }
    };
    let (band_lo, band_hi) = (s.win_p10(), s.win_p90());
    let (win_avg, win_p95) = (s.win_avg(), s.win_p95());
    let band = if band_hi > 0.0 && band_hi > band_lo {
        match (governed_pos(band_lo), governed_pos(band_hi)) {
            (Some(lo), Some(hi)) if hi > lo => Some((lo, hi)),
            _ => None,
        }
    } else {
        None
    };
    RangeMarks {
        cur: governed_pos(range_bar_rtt(s)).unwrap_or(0),
        avg: if win_avg > 0.0 {
            governed_pos(win_avg)
        } else {
            None
        },
        p95: if win_p95 > 0.0 {
            governed_pos(win_p95)
        } else {
            None
        },
        band,
    }
}

#[cfg(test)]
mod gauge_tests {
    use super::*;

    fn target(rtts: &[Option<f64>]) -> TargetState {
        let mut s = TargetState::new("127.0.0.1".to_string());
        for (seq, rtt) in rtts.iter().enumerate() {
            s.record_sent(seq);
            s.record_result(seq, rtt.ok_or(()), 0, false);
        }
        s
    }

    fn gauge(s: &TargetState, ascii: bool, max: f64) -> String {
        let spans = build_gauge_spans(s, ascii, 100.0, &Theme::default(), 20, max);
        spans.iter().map(|sp| sp.content.as_ref()).collect()
    }

    #[test]
    fn length_follows_the_rtt_and_always_fills_the_slot() {
        for (rtt, want) in [
            (0.01, "\u{258f}".to_string()),
            (50.0, "\u{2588}".repeat(10)),
            (52.0, "\u{2588}".repeat(10) + "\u{258d}"),
            (100.0, "\u{2588}".repeat(20)),
            (250.0, "\u{2588}".repeat(20)),
        ] {
            let got = gauge(&target(&[Some(rtt)]), false, rtt);
            assert_eq!(got, format!("{want:<20}"), "{rtt}");
        }
        let s = target(&[Some(52.0)]);
        assert_eq!(gauge(&s, true, 0.0), format!("{:<20}", "#".repeat(10)));
    }

    #[test]
    fn max_tick_shows_only_past_the_fill() {
        let s = target(&[Some(50.0)]);
        let want = format!("{}    |     ", "\u{2588}".repeat(10));
        assert_eq!(gauge(&s, false, 75.0), want);
        let want = format!("{}    |     ", "#".repeat(10));
        assert_eq!(gauge(&s, true, 75.0), want);
        assert!(!gauge(&s, false, 50.0).contains('|'));
        // Off the scale: held at the end.
        assert!(gauge(&s, false, 900.0).ends_with('|'));
        // No window yet.
        assert!(!gauge(&s, false, f64::MIN).contains('|'));
    }

    #[test]
    fn down_is_an_empty_track_and_overdue_is_grey() {
        let track = "\u{2500}".repeat(20);
        assert_eq!(gauge(&target(&[Some(50.0), None]), false, 50.0), track);
        assert_eq!(gauge(&target(&[]), false, f64::MIN), track);

        let mut s = target(&[Some(50.0)]);
        s.overdue = true;
        let spans = build_gauge_spans(&s, false, 100.0, &Theme::default(), 20, 50.0);
        assert_eq!(spans[0].style.fg, Some(Color::DarkGray));
        assert!(spans[0].content.starts_with('\u{2588}'));
    }
}
