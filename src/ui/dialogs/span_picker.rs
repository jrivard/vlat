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

//! The graph time-axis picker ('x').

use super::*;
use crate::cli::ViewMode;
use crate::ui::Theme;
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    Frame,
};

// ── Graph time-axis picker ('x') ──────────────────────────────────────────────

/// Rows the time-axis picker needs (inline mode grows the viewport to fit).
pub const SPAN_PICKER_H: u16 = 13;
/// Preset graph spans and stats windows (seconds), up to the 24h limit both
/// share. The span dial stops at the picker's `max` (see `SpanPicker::new`).
pub(super) const DURATION_PRESETS: &[u64] = &[
    10, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 21_600, 43_200, 86_400,
];

/// The presets below `max`, then `max` itself.
pub(super) fn span_presets(max: u64) -> Vec<u64> {
    DURATION_PRESETS
        .iter()
        .copied()
        .filter(|&p| p < max)
        .chain([max])
        .collect()
}

/// Text for a `--span` setting: "auto" or e.g. "15m".
pub fn span_setting_str(span: Option<u64>) -> String {
    span.map_or_else(|| "auto".to_string(), crate::cli::format_window_hms)
}

/// What an unset span means in a view, with the seconds it covers there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AutoSpan {
    /// Graph: 5m, or the window if shorter.
    Window(u64),
    /// EKG: one point per probe, so it depends on the width and the interval.
    PerProbe(u64),
}

impl AutoSpan {
    pub fn new(view: ViewMode, args: &crate::cli::Args, term_w: u16) -> Self {
        if view == ViewMode::Ekg {
            let points = term_w as u64 * if args.ascii { 1 } else { 2 };
            AutoSpan::PerProbe((points * args.interval / 1000).max(1))
        } else {
            AutoSpan::Window(args.auto_span_secs())
        }
    }

    pub(super) fn secs(self) -> u64 {
        match self {
            AutoSpan::Window(s) | AutoSpan::PerProbe(s) => s,
        }
    }
}

/// State of the time-axis dialog. Works like `ScalePicker` turned on its side
/// to match the axis (see `DurationDial`). The mode and dial apply live, a
/// typed span applies on Enter, Esc restores `prev`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpanPicker {
    /// Presets up to `max`, ending with `max` itself.
    pub(super) dial: DurationDial,
    /// `--span` when the dialog opened (restored on Esc). May be above `max`
    /// when set on the command line; it stays valid until changed.
    pub(super) prev: Option<u64>,
    /// What auto mode means in the view the dialog opened over.
    pub(super) auto: AutoSpan,
    /// Longest span that can be picked: the stats window, or the `--span`
    /// limit when the window is lifetime.
    pub(super) max: u64,
    /// The stats window is lifetime, so `max` isn't the window.
    pub(super) lifetime: bool,
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl SpanPicker {
    pub fn new(current: Option<u64>, auto: AutoSpan, max: u64, lifetime: bool) -> Self {
        let dial = DurationDial::new(span_presets(max), current, auto.secs());
        SpanPicker {
            dial,
            prev: current,
            auto,
            max,
            lifetime,
        }
    }

    /// Same meaning as `ScalePicker::value`.
    pub(super) fn value(&self) -> Option<Option<u64>> {
        self.dial.choice().filter(|v| {
            v.is_none_or(|secs| {
                (crate::constants::WINDOW_MIN_SECS..=self.max).contains(&secs) || *v == self.prev
            })
        })
    }

    #[cfg(feature = "native")]
    pub fn handle_key(&mut self, code: crossterm::event::KeyCode) -> PickerOutcome<u64> {
        match self.dial.handle_key(code, 'x') {
            DialKey::Cancel => PickerOutcome {
                set: Some(self.prev),
                close: true,
            },
            DialKey::Accept => {
                let set = self.value();
                self.dial.invalid = set.is_none();
                PickerOutcome {
                    set,
                    close: set.is_some(),
                }
            }
            DialKey::Moved => PickerOutcome {
                set: self.value(),
                close: false,
            },
            DialKey::Stay => PickerOutcome {
                set: None,
                close: false,
            },
        }
    }
}

pub fn draw_span_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    p: &SpanPicker,
) {
    let hms = crate::cli::format_window_hms;
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let d = &p.dial;

    let mut body: Vec<Line> = vec![Line::raw("")];
    body.extend(dial_mode_lines(
        theme,
        d.mode,
        [
            (
                "auto",
                match p.auto {
                    AutoSpan::Window(s) => format!("{} (5m, or the window if shorter)", hms(s)),
                    AutoSpan::PerProbe(s) => format!("one point per probe ({} here)", hms(s)),
                },
            ),
            ("preset", hms(d.preset())),
            ("custom", "type a span".to_string()),
        ],
    ));
    body.push(Line::raw(""));

    // Dial with its end stop captioned, or the custom field in its place: two
    // rows either way.
    if d.mode == ScaleMode::Custom {
        let error = d.invalid.then(|| {
            let why = if p.lifetime {
                ""
            } else {
                " (the current window)"
            };
            format!(
                "enter {} to {}{}",
                hms(crate::constants::WINDOW_MIN_SECS),
                hms(p.max),
                why
            )
        });
        body.extend(custom_field_lines(
            theme,
            "span",
            &d.input,
            "",
            d.input_fresh,
            error,
            "type e.g. 90s or 1h30m, Enter to apply",
        ));
    } else {
        let end_tag = if p.lifetime { "limit" } else { "window" };
        body.extend(dial_lines(theme, ascii, d, |i| {
            if i == d.presets.len() - 1 {
                end_tag
            } else {
                ""
            }
        }));
    }

    // Short of room, scroll as far as it takes to show the dial whole.
    let focus = body.len() as u16 - 1;
    body.push(Line::raw(""));
    let limit = if p.lifetime {
        format!("   max: {} (the window setting is lifetime)", hms(p.max))
    } else {
        format!("   max: {} (the current window setting)", hms(p.max))
    };
    body.push(Line::from(Span::styled(limit, label)));
    body.push(Line::raw(""));
    body.push(dial_nav_line(theme, ascii));

    draw_picker_frame(f, area, theme, " x \u{2014} time axis ", body, focus);
}

#[cfg(all(test, feature = "native"))]
mod span_picker_tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    fn type_str(p: &mut SpanPicker, s: &str) {
        for c in s.chars() {
            assert_eq!(p.handle_key(KeyCode::Char(c)).set, None, "{c}");
        }
    }

    #[test]
    fn opens_on_the_current_setting() {
        let p = SpanPicker::new(None, AutoSpan::Window(300), 3600, false);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Auto, 300));
        let p = SpanPicker::new(Some(900), AutoSpan::Window(300), 3600, false);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Preset, 900));
        let p = SpanPicker::new(Some(450), AutoSpan::Window(300), 3600, false);
        assert_eq!(
            (p.dial.mode, p.dial.input.as_str()),
            (ScaleMode::Custom, "7m30s")
        );
    }

    #[test]
    fn wheel_applies_live_and_stops_at_the_window() {
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 2700, false);
        assert_eq!(
            p.handle_key(KeyCode::Right),
            PickerOutcome {
                set: Some(Some(600)),
                close: false
            }
        );
        // 45m isn't a preset, but the full window is always the last step.
        assert_eq!(p.handle_key(KeyCode::End).set, Some(Some(2700)));
        assert_eq!(p.handle_key(KeyCode::Right).set, Some(Some(2700)));
        assert_eq!(p.handle_key(KeyCode::Left).set, Some(Some(1800)));
        // Up/Down moves through the modes instead.
        assert_eq!(p.handle_key(KeyCode::Up).set, Some(None));
        assert_eq!(p.handle_key(KeyCode::Down).set, Some(Some(1800)));
        assert_eq!(p.handle_key(KeyCode::Home).set, Some(Some(10)));
        assert_eq!(p.handle_key(KeyCode::Char('a')).set, Some(None));
        // The smallest window leaves exactly one step.
        assert_eq!(
            SpanPicker::new(None, AutoSpan::Window(10), 10, false)
                .dial
                .presets,
            [10]
        );
    }

    #[test]
    fn typed_span_takes_units_and_is_limited_to_the_window() {
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 7200, false);
        type_str(&mut p, "1h30m");
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: Some(Some(5400)),
                close: true
            }
        );
        for bad in ["2h1s", "9", "1m1h"] {
            let mut p = SpanPicker::new(None, AutoSpan::Window(300), 7200, false);
            type_str(&mut p, bad);
            assert_eq!(
                p.handle_key(KeyCode::Enter),
                PickerOutcome {
                    set: None,
                    close: false
                },
                "{bad}"
            );
            assert!(p.dial.invalid);
        }
        // Before anything is typed, 'h' still turns the dial.
        let mut p = SpanPicker::new(Some(450), AutoSpan::Window(300), 3600, false);
        p.handle_key(KeyCode::Char('h'));
        assert_eq!(p.dial.mode, ScaleMode::Preset);
    }

    #[test]
    fn a_startup_span_above_the_window_is_kept_until_changed() {
        let mut p = SpanPicker::new(Some(7200), AutoSpan::Window(300), 3600, false);
        assert_eq!(
            (p.dial.mode, p.value()),
            (ScaleMode::Custom, Some(Some(7200)))
        );
        assert_eq!(p.handle_key(KeyCode::End).set, Some(Some(3600)));
        assert_eq!(
            p.handle_key(KeyCode::Esc),
            PickerOutcome {
                set: Some(Some(7200)),
                close: true
            }
        );
    }

    fn render(p: &SpanPicker, w: u16, ascii: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
        term.draw(|f| draw_span_picker_dialog(f, f.area(), ascii, &Theme::default(), p))
            .unwrap();
        let buf = term.backend().buffer();
        (0..20)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn modes_are_stacked_and_the_dial_is_one_row() {
        for ascii in [true, false] {
            let p = SpanPicker::new(Some(900), AutoSpan::Window(300), 3600, false);
            let out = render(&p, 80, ascii);
            let row = |needle: &str| {
                out.lines()
                    .position(|l| l.contains(needle))
                    .unwrap_or_else(|| panic!("{needle:?} missing:\n{out}"))
            };
            assert_eq!(
                (row(" preset "), row(" custom ")),
                (row(" auto ") + 1, row(" auto ") + 2),
                "{out}"
            );
            let dial = out.lines().nth(row("30m")).unwrap();
            let at = |v: &str| {
                dial.find(v)
                    .unwrap_or_else(|| panic!("{v:?} not on the dial: {dial}"))
            };
            assert!(
                at(" 5m") < at("10m")
                    && at("10m") < at("15m")
                    && at("15m") < at("30m")
                    && at("30m") < at("1h"),
                "{dial}"
            );
            assert!(
                out.contains("max: 1h (the current window setting)"),
                "{out}"
            );
            assert!(out.contains("Esc cancel"), "{out}");
            // The dial's end stop is tagged as the window, under its value.
            let tag = out.lines().nth(row("30m") + 1).unwrap();
            assert!(tag.contains("window"), "{out}");
            assert_eq!(
                out.lines().filter(|l| l.contains('\u{2502}')).count() as u16 + 2,
                SPAN_PICKER_H
            );
        }
    }

    #[test]
    fn says_what_auto_means_in_each_view() {
        let out = render(
            &SpanPicker::new(None, AutoSpan::Window(300), 3600, false),
            80,
            false,
        );
        assert!(out.contains("5m (5m, or the window if shorter)"), "{out}");
        let out = render(
            &SpanPicker::new(None, AutoSpan::PerProbe(86_399), 3600, false),
            80,
            false,
        );
        assert!(
            out.contains("one point per probe (23h59m59s here)"),
            "{out}"
        );
    }

    #[test]
    fn keeps_one_height_and_explains_the_limit_in_every_mode() {
        let rows = |s: &str| s.lines().filter(|l| l.contains('\u{2502}')).count();
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 3600, false);
        let auto = render(&p, 80, false);
        type_str(&mut p, "2h");
        p.handle_key(KeyCode::Enter);
        let custom = render(&p, 80, false);
        assert!(
            custom.contains("span: 2h_") && custom.contains("enter 10s to 1h (the current window)"),
            "{custom}"
        );
        assert!(
            custom.contains("max: 1h (the current window setting)"),
            "{custom}"
        );
        assert_eq!(
            rows(&auto),
            rows(&custom),
            "dialog height must not jump between modes"
        );

        // A lifetime window has no length to be the limit.
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 86_400, true);
        p.handle_key(KeyCode::End);
        let out = render(&p, 80, false);
        assert!(
            out.contains("max: 24h (the window setting is lifetime)") && out.contains(" limit "),
            "{out}"
        );
        assert!(!out.contains("current window"), "{out}");

        // The longest labels still fit, and narrow terminals don't panic.
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 86_399, false);
        p.handle_key(KeyCode::End);
        assert!(render(&p, 80, false).contains("\u{25b8} 23h59m59s \u{25c2}"));
        render(&p, 10, false);
    }
}
