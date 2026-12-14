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

//! The window label and the theme label in the top-right corner.

use crate::cli::{Args, ExtraStat, SortMode};
use crate::constants::THEME_LABEL_SECS;
use crate::state::TargetState;
use crate::time::Instant;
use crate::ui::{SortIndicator, Theme};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

fn fmt_window_secs(secs: u64) -> String {
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        let m = secs / 60;
        let s = secs % 60;
        if s == 0 {
            format!("{}m", m)
        } else {
            format!("{}m{}s", m, s)
        }
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{}h", h)
        } else {
            format!("{}h{}m", h, m)
        }
    }
}

/// Seconds of data the stats window actually holds: how far back the oldest
/// sample (reply or drop) of any target goes. Short of the window size right
/// after start-up or after `w` widens it, until it fills.
fn window_coverage_secs(states: &[TargetState], now: Instant) -> u64 {
    states
        .iter()
        .flat_map(|s| {
            s.window
                .first()
                .map(|&(t, _)| t)
                .into_iter()
                .chain(s.win_drop_times.first().copied())
        })
        .map(|t| now.saturating_duration_since(t).as_secs())
        .max()
        .unwrap_or(0)
}

/// The bottom-border window label: "1h window", or "1h window (12m so far)"
/// while it fills; "lifetime", plus the span the status/quality text
/// columns use when one is shown (they stay recent in lifetime mode).
/// `stat_cols_shown` is false while the view's stat columns are hidden (`i`),
/// which drops the status/quality span note since it would describe nothing.
pub fn window_label_text(
    states: &[TargetState],
    args: &Args,
    now: Instant,
    stat_cols_shown: bool,
) -> String {
    let dot = if args.ascii { "-" } else { "\u{00b7}" };
    let base = if args.window == 0 {
        "lifetime".to_string()
    } else {
        let have = window_coverage_secs(states, now);
        // Allow a probe interval or so of slack before calling it full.
        if (have as f64) < args.window as f64 * 0.95 && !states.is_empty() {
            let have = if have >= 60 { have / 60 * 60 } else { have }; // whole minutes once past one
            format!(
                "{} window ({} so far)",
                fmt_window_secs(args.window),
                fmt_window_secs(have)
            )
        } else {
            format!("{} window", fmt_window_secs(args.window))
        }
    };
    // The text columns judge only the grading span: say so when that's
    // narrower than what the label names, and one of them is on screen.
    let (short, long) = grade_span_range(states, args);
    if !stat_cols_shown || (args.window != 0 && args.window <= short) {
        return base;
    }
    let which = match (
        args.extra_stats.contains(&ExtraStat::Status),
        args.extra_stats.contains(&ExtraStat::Quality),
    ) {
        (true, true) => "status/quality",
        (true, false) => "status",
        (false, true) => "quality",
        (false, false) => return base,
    };
    let mut span = fmt_window_secs(short);
    if long > short {
        span = format!("{span}-{}", fmt_window_secs(long));
    }
    format!("{base} {dot} {which} {span}")
}

/// The shortest and longest grading span among the targets (they can have their
/// own probe intervals), each limited to the stats window.
fn grade_span_range(states: &[TargetState], args: &Args) -> (u64, u64) {
    let span = |interval_ms| {
        let secs = crate::state::grade_span_secs(interval_ms);
        if args.window == 0 {
            secs
        } else {
            secs.min(args.window)
        }
    };
    let spans = || {
        states.iter().map(|s| match s.probe_interval_ms {
            0 => span(args.interval), // not probed yet
            ms => span(ms),
        })
    };
    let default = span(args.interval);
    (
        spans().min().unwrap_or(default),
        spans().max().unwrap_or(default),
    )
}

/// Where `render_window_label` draws: the bottom row of `area`, at the left
/// for lifetime stats, else right-aligned. Other footer content (the no-data
/// strip) uses this to stay clear of it.
pub fn window_label_rect(
    area: Rect,
    states: &[TargetState],
    args: &Args,
    sort_mode: &SortMode,
    stat_cols_shown: bool,
) -> Rect {
    let w = (window_label_text(states, args, Instant::now(), stat_cols_shown)
        .chars()
        .count()
        + sort_tag(sort_mode).chars().count()) as u16;
    let y = area.y + area.height.saturating_sub(1);
    let x = if args.window == 0 {
        area.x + 1
    } else {
        area.x + area.width.saturating_sub(w + 1)
    };
    Rect::new(x, y, w.min(area.width), 1)
}

/// Sort indicator after the window label: "  ⇅a" for name, "  ⇅▲" for mtr, empty for unsorted.
fn sort_tag(sort_mode: &SortMode) -> &'static str {
    match sort_mode {
        SortMode::None => "",
        SortMode::Name => "  \u{21c5}a",               // ⇅a
        SortMode::Mtr => "  \u{21c5}\u{25b2}",         // ⇅▲
        SortMode::Avg => "  \u{21c5}\u{00f8}",         // ⇅ø
        SortMode::Loss => "  \u{21c5}%",               // ⇅%
        SortMode::Std => "  \u{21c5}\u{03c3}",         // ⇅σ
        SortMode::Jitter => "  \u{21c5}j",             // ⇅j
        SortMode::P50 => "  \u{21c5}\u{00bd}",         // ⇅½
        SortMode::P95 => "  \u{21c5}\u{2089}\u{2085}", // ⇅₉₅
        SortMode::P99 => "  \u{21c5}\u{2089}\u{2089}", // ⇅₉₉
        SortMode::P01 => "  \u{21c5}\u{2080}\u{2081}", // ⇅₀₁
        SortMode::P10 => "  \u{21c5}\u{2081}\u{2080}", // ⇅₁₀
        SortMode::Cv => "  \u{21c5}cv",                // ⇅cv
        SortMode::Jitpct => "  \u{21c5}\u{0394}",      // ⇅Δ
        SortMode::Srtt => "  \u{21c5}\u{03c4}",        // ⇅τ
        SortMode::Seen => "  \u{21c5}\u{2191}",        // ⇅↑
        SortMode::Lost => "  \u{21c5}\u{2193}",        // ⇅↓
    }
}

pub fn render_window_label(
    f: &mut Frame,
    area: Rect,
    states: &[TargetState],
    args: &Args,
    sort_mode: &SortMode,
    sort_indicator: SortIndicator,
    stat_cols_shown: bool,
) {
    let theme = &args.theme;
    let label_text = window_label_text(states, args, Instant::now(), stat_cols_shown);
    let label_style = Style::default().fg(theme.c(theme.uptime));
    let mut sort_tag = sort_tag(sort_mode).to_string();
    if sort_indicator.flipped {
        sort_tag = sort_tag.replace('\u{21c5}', "\u{21f5}"); // ⇅ -> ⇵
    }

    // Otherwise the same grey as the window span.
    let sort_style = if sort_indicator.highlighted {
        Style::default()
            .fg(theme.xaxis_now)
            .add_modifier(Modifier::BOLD)
    } else {
        label_style
    };

    let tag_chars = sort_tag.chars().count();
    let rect = window_label_rect(area, states, args, sort_mode, stat_cols_shown);

    if tag_chars > 0 {
        let line = Line::from(vec![
            Span::styled(label_text, label_style),
            Span::styled(sort_tag, sort_style),
        ]);
        f.render_widget(Paragraph::new(line), rect);
    } else {
        f.render_widget(Paragraph::new(Span::styled(label_text, label_style)), rect);
    }
}

/// Briefly shows the active theme name in the fullscreen footer after a theme change.
pub(super) fn render_theme_label(
    f: &mut Frame,
    area: Rect,
    theme: &Theme,
    theme_changed: Option<Instant>,
) {
    let t = match theme_changed {
        Some(t) => t,
        None => return,
    };
    if t.elapsed().as_secs() >= THEME_LABEL_SECS {
        return;
    }
    let label = format!("theme: {}", theme.name);
    let w = label.len() as u16;
    // Position to the left of the typical window-label area (~14 chars from the right edge).
    let gap: u16 = 14;
    let x = area.x + area.width.saturating_sub(w + gap);
    let y = area.y + area.height.saturating_sub(1);
    let max_w = w.min(area.width.saturating_sub(gap));
    if max_w == 0 {
        return;
    }
    f.render_widget(
        Paragraph::new(Span::styled(
            label,
            Style::default()
                .fg(theme.xaxis_now)
                .add_modifier(Modifier::BOLD),
        )),
        Rect::new(x, y, max_w, 1),
    );
}

#[cfg(test)]
mod window_label_tests {
    use super::*;
    use clap::Parser;
    use std::time::Duration;

    fn args(extra: &[&str]) -> Args {
        let mut argv = vec!["vlat", "127.0.0.1"];
        argv.extend_from_slice(extra);
        let mut a = Args::parse_from(argv);
        a.extra_stats = crate::cli::resolve_columns(&a.extra_stats).unwrap().0;
        a
    }

    /// One target with a reply every second for `secs` seconds, ending at `now`.
    fn fed(secs: u64, window: u64, now: Instant) -> Vec<TargetState> {
        let mut s = TargetState::new("t".into());
        for i in 0..secs as usize {
            let t = now - Duration::from_secs(secs - 1 - i as u64);
            s.record_sent_at(t, i);
            s.record_result_at(t, i, Ok(10.0), window, false);
        }
        vec![s]
    }

    #[test]
    fn the_sort_indicator_lights_up_and_flips_in_place() {
        let a = args(&["-w", "1h"]);
        let area = Rect::new(0, 0, 60, 1);
        let draw = |highlighted, flipped| {
            let indicator = SortIndicator {
                highlighted,
                flipped,
            };
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 1)).unwrap();
            term.draw(|f| {
                render_window_label(f, area, &[], &a, &SortMode::Avg, indicator, true);
            })
            .unwrap();
            let buf = term.backend().buffer().clone();
            (buf[(57, 0)].symbol().to_string(), buf[(57, 0)].fg)
        };
        let grey = a.theme.c(a.theme.uptime);
        assert_eq!(draw(false, false), ("⇅".into(), grey));
        assert_eq!(draw(true, false), ("⇅".into(), a.theme.xaxis_now));
        assert_eq!(draw(true, true), ("⇵".into(), a.theme.xaxis_now));
    }

    #[test]
    fn a_window_says_how_much_it_holds_until_full() {
        let now = Instant::now() + Duration::from_secs(10_000);
        let a = args(&["-w", "1h", "--columns", "recent,bar"]); // no text columns
        assert_eq!(
            window_label_text(&fed(12 * 60 + 30, 3_600, now), &a, now, true),
            "1h window (12m so far)"
        );
        assert_eq!(
            window_label_text(&fed(40, 3_600, now), &a, now, true),
            "1h window (39s so far)"
        );
        assert_eq!(
            window_label_text(&fed(3_600, 3_600, now), &a, now, true),
            "1h window"
        );
        let q = args(&["-w", "1h", "--columns", "default,quality"]);
        assert_eq!(
            window_label_text(&fed(3_600, 3_600, now), &q, now, true),
            "1h window \u{00b7} quality 5m"
        );
        let short = args(&["-w", "2m", "--columns", "default,quality"]);
        assert_eq!(
            window_label_text(&fed(120, 120, now), &short, now, true),
            "2m window",
            "a short window is the span"
        );
    }

    #[test]
    fn slow_targets_show_their_longer_span() {
        let now = Instant::now();
        let label = |argv: &[&str], intervals: &[u64]| {
            let states: Vec<TargetState> = intervals
                .iter()
                .map(|&ms| {
                    let mut s = TargetState::new("t".into());
                    s.probe_interval_ms = ms;
                    s
                })
                .collect();
            window_label_text(&states, &args(argv), now, true)
        };
        let q = "lifetime \u{00b7} quality";
        assert_eq!(label(&["-w", "0", "-i", "60s"], &[]), format!("{q} 25m"));
        assert_eq!(label(&["-w", "0"], &[60_000]), format!("{q} 25m"));
        assert_eq!(label(&["-w", "0"], &[1_000, 60_000]), format!("{q} 5m-25m"));
        // The window is shorter than the span: nothing to add.
        assert!(!label(&["-w", "20m"], &[60_000]).contains("quality"));
    }

    #[test]
    fn lifetime_names_the_span_of_the_text_columns_when_shown() {
        let now = Instant::now();
        assert_eq!(
            window_label_text(
                &[],
                &args(&["-w", "0", "--columns", "recent,bar"]),
                now,
                true
            ),
            "lifetime"
        );
        assert_eq!(
            window_label_text(&[], &args(&["-w", "0"]), now, true),
            "lifetime \u{00b7} quality 5m",
            "quality is in the default set"
        );
        assert_eq!(
            window_label_text(
                &[],
                &args(&["-w", "0", "--columns", "default,quality"]),
                now,
                true
            ),
            "lifetime \u{00b7} quality 5m"
        );
        assert_eq!(
            window_label_text(
                &[],
                &args(&["-w", "0", "--columns", "status,quality", "--ascii"]),
                now,
                true
            ),
            "lifetime - status/quality 5m"
        );
        assert_eq!(
            window_label_text(&[], &args(&["-w", "0"]), now, false),
            "lifetime",
            "no span note while the stat columns are hidden"
        );
    }
}
