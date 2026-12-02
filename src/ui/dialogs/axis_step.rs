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

//! Arrow keys that step the chart scale and time axis.

use super::*;
use crate::cli::ViewMode;

// ── Arrow keys in the chart views ──────────────────────────────────────────────

/// The nearest preset strictly above (or below) `cur`, if any.
fn next_preset<T: Copy + PartialOrd>(presets: &[T], cur: T, up: bool) -> Option<T> {
    if up {
        presets.iter().copied().find(|&p| p > cur)
    } else {
        presets.iter().rev().copied().find(|&p| p < cur)
    }
}

/// What the notice shows after an arrow key steps an axis.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisNotice {
    pub(super) title: &'static str,
    pub(super) name: &'static str,
    pub(super) value: String,
    /// Set when the axis can't go any further that way.
    pub(super) limit: &'static str,
    /// Hotkey of the axis's full dialog.
    pub(super) key: &'static str,
}

/// Move the chart scale one preset up or down. Auto starts from `drawn`, the
/// scale on screen. Returns whether it changed (not at the end), and the notice.
pub fn step_scale(args: &mut crate::cli::Args, drawn: f64, up: bool) -> (bool, AxisNotice) {
    let next = next_preset(SCALE_PRESETS, args.max_range.unwrap_or(drawn), up);
    if next.is_some() {
        args.max_range = next;
    }
    let at_end = next_preset(SCALE_PRESETS, args.max_range.unwrap_or(drawn), up).is_none();
    let limit = match (at_end, up) {
        (false, _) => "",
        (_, true) => "(max)",
        (_, false) => "(min)",
    };
    let value = scale_setting_str(args.max_range);
    (
        next.is_some(),
        AxisNotice {
            title: " y \u{2014} chart scale ",
            name: "scale",
            value,
            limit,
            key: "y",
        },
    )
}

/// Same as `step_scale` for the time axis, up to the stats window. Auto starts
/// from what it covers in `view`.
pub fn step_span(
    args: &mut crate::cli::Args,
    view: ViewMode,
    term_w: u16,
    longer: bool,
) -> AxisNotice {
    let presets = span_presets(args.max_span_secs());
    let auto = AutoSpan::new(view, args, term_w).secs();
    let next = next_preset(&presets, args.span.unwrap_or(auto), longer);
    if next.is_some() {
        args.span = next;
    }
    let at_end = next_preset(&presets, args.span.unwrap_or(auto), longer).is_none();
    let limit = match (at_end, longer) {
        (false, _) => "",
        // A startup --span (or auto in the ekg view) can be longer than the window.
        (_, true) if args.window > 0 && args.span.unwrap_or(auto) > args.max_span_secs() => {
            "(longer than the current window)"
        }
        (_, true) if args.window > 0 => "(max: the current window setting)",
        (_, true) => "(max)",
        (_, false) => "(min)",
    };
    AxisNotice {
        title: " x \u{2014} time axis ",
        name: "span",
        value: span_setting_str(args.span),
        limit,
        key: "x",
    }
}

#[cfg(test)]
mod axis_step_tests {
    use super::*;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn scale_steps_from_what_is_shown_to_the_next_preset() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1"]);
        let (changed, n) = step_scale(&mut a, 100.0, true);
        assert_eq!(
            (changed, a.max_range, n.value.as_str(), n.limit),
            (true, Some(150.0), "150ms", "")
        );
        // From a custom value, neither direction skips a preset.
        a.max_range = Some(250.0);
        step_scale(&mut a, 100.0, true);
        assert_eq!(a.max_range, Some(300.0));
        a.max_range = Some(250.0);
        step_scale(&mut a, 100.0, false);
        assert_eq!(a.max_range, Some(200.0));
        // Nothing below the smallest preset: auto stays auto.
        a.max_range = None;
        let (changed, n) = step_scale(&mut a, 10.0, false);
        assert_eq!(
            (changed, a.max_range, n.value.as_str(), n.limit),
            (false, None, "auto", "(min)")
        );
    }

    #[test]
    fn views_that_step_the_scale_also_have_its_dialog() {
        let steps: Vec<ViewMode> = [
            ViewMode::List,
            ViewMode::Single,
            ViewMode::Graph,
            ViewMode::Ekg,
            ViewMode::Bars,
            ViewMode::Cards,
            ViewMode::Scatter,
            ViewMode::Radar,
            ViewMode::Worm,
            ViewMode::Bubble,
            ViewMode::Pong,
        ]
        .into_iter()
        .filter(|&v| view_steps_scale(v))
        .collect();
        assert_eq!(steps, [ViewMode::Graph, ViewMode::Ekg, ViewMode::Bars]);
        assert!(view_auto_scale_only(ViewMode::Cards) && !view_uses_scale(ViewMode::Cards));
        assert!(steps.iter().all(|&v| view_uses_scale(v)));
    }

    #[test]
    fn span_steps_up_to_the_window() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1", "-w", "12m"]);
        let n = step_span(&mut a, ViewMode::Graph, 80, true);
        assert_eq!((a.span, n.value.as_str(), n.limit), (Some(600), "10m", ""));
        for _ in 0..2 {
            let n = step_span(&mut a, ViewMode::Graph, 80, true);
            assert_eq!(
                (a.span, n.value.as_str(), n.limit),
                (Some(720), "12m", "(max: the current window setting)")
            );
        }
        // A startup span above the window isn't shortened by asking for more.
        a.span = Some(7200);
        let n = step_span(&mut a, ViewMode::Graph, 80, true);
        assert_eq!(
            (a.span, n.limit),
            (Some(7200), "(longer than the current window)")
        );
        step_span(&mut a, ViewMode::Graph, 80, false);
        assert_eq!(a.span, Some(720));
    }

    #[test]
    fn ekg_auto_starts_from_what_is_on_screen() {
        let ekg = |argv: &[&str], longer: bool| {
            let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1"].iter().chain(argv));
            let n = step_span(&mut a, ViewMode::Ekg, 80, longer);
            (a.span, n.limit)
        };
        // 160 points, 1s apart: 2m40s (80 points in ASCII: 1m20s).
        assert_eq!(ekg(&[], true), (Some(300), ""));
        assert_eq!(ekg(&[], false), (Some(120), ""));
        assert_eq!(ekg(&["--ascii"], true), (Some(120), ""));
        // Slow probing can put more on screen than the window covers.
        assert_eq!(
            ekg(&["-i", "10s", "-w", "10m"], true),
            (None, "(longer than the current window)")
        );
        assert_eq!(ekg(&["-i", "10s", "-w", "10m"], false), (Some(600), ""));
        // Fast probing: less than the shortest preset.
        assert_eq!(ekg(&["-i", "20ms"], false), (None, "(min)"));
        assert_eq!(ekg(&["-i", "20ms"], true), (Some(10), ""));
    }

    #[test]
    fn notice_is_centered_and_shows_the_limit() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1", "-w", "10m"]);
        let n = step_span(&mut a, ViewMode::Graph, 80, true);
        let mut term = Terminal::new(TestBackend::new(80, 22)).unwrap();
        term.draw(|f| draw_axis_notice_dialog(f, f.area(), &Theme::default(), &n, 4))
            .unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(
            row(8).contains("x \u{2014} time axis") && row(8).contains("4s"),
            "{}",
            row(8)
        );
        assert!(
            row(10).contains("span: 10m  (max: the current window setting)"),
            "{}",
            row(10)
        );
        assert!(row(11).contains("press x for full settings"), "{}", row(11));
        assert_eq!(step_scale(&mut a, 100.0, true).1.key, "y");
    }
}
