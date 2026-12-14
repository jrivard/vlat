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

//! The stats-window picker ('w').

use super::*;
use crate::ui::Theme;
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    Frame,
};

// ── Stats-window picker ('w') ─────────────────────────────────────────────────

/// Rows the window picker needs (inline mode grows the viewport to fit).
pub const WINDOW_PICKER_H: u16 = 15;

/// State of the stats-window dialog. Same controls as `SpanPicker`, but nothing
/// applies until Enter: a shorter window (or lifetime) throws samples away, so
/// previewing one live couldn't be undone with Esc. The dialog says what Enter
/// will do instead.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowPicker {
    pub(super) dial: DurationDial,
    /// `--window` when the dialog opened (0 = lifetime).
    pub(super) current: u64,
    /// `--span` when the dialog opened; a shorter window shortens it too.
    pub(super) span: Option<u64>,
    /// Seconds of results a lifetime window keeps (the shortest grading span).
    kept: u64,
}

impl WindowPicker {
    pub fn new(current: u64, span: Option<u64>) -> Self {
        let set = (current > 0).then_some(current);
        let dial = DurationDial::new(
            DURATION_PRESETS.to_vec(),
            set,
            crate::constants::DEFAULT_WINDOW_SECS,
        );
        WindowPicker {
            dial,
            current,
            span,
            kept: crate::constants::GRADE_SPAN_SECS,
        }
    }

    /// Sets how much a lifetime window keeps, if not `GRADE_SPAN_SECS`.
    pub fn kept(self, kept: u64) -> Self {
        WindowPicker { kept, ..self }
    }

    /// The selected window in seconds (0 = lifetime, which can also be typed),
    /// or `None` if the custom field isn't valid. Same limits as `--window`.
    pub(super) fn value(&self) -> Option<u64> {
        use crate::constants::{WINDOW_MAX_SECS, WINDOW_MIN_SECS};
        self.dial
            .choice()
            .map(Option::unwrap_or_default)
            .filter(|s| *s == 0 || (WINDOW_MIN_SECS..=WINDOW_MAX_SECS).contains(s))
    }

    /// What Enter will do: to the stats, and to the graph span ("" = nothing).
    fn effects(&self) -> [String; 2] {
        let hms = crate::cli::format_window_hms;
        let Some(new) = self.value().filter(|&v| v != self.current) else {
            return Default::default();
        };
        // A lifetime window only keeps this much to start a new window from.
        let kept = self.kept;
        let stats = match (self.current, new) {
            (cur, 0) if cur > kept => format!(
                "covers the whole run; going back starts from only {}",
                hms(kept)
            ),
            (_, 0) => "covers the whole run".to_string(),
            (0, n) if n > kept => format!(
                "starts from the last {}, then fills up to {}",
                hms(kept),
                hms(n)
            ),
            (0, n) => format!("stats will cover the last {}", hms(n)),
            (cur, n) if n < cur => format!("drops results older than {} (can't be undone)", hms(n)),
            (_, n) => format!("fills up to {} as results arrive", hms(n)),
        };
        let span = match self.span {
            Some(s) if new > 0 && s > new => {
                format!("shortens the graph span from {} to {}", hms(s), hms(new))
            }
            _ => String::new(),
        };
        [stats, span]
    }

    /// `set` is only ever filled in when a different window is accepted
    /// (`None` inside = lifetime).
    #[cfg(feature = "native")]
    pub fn handle_key(&mut self, code: crossterm::event::KeyCode) -> PickerOutcome<u64> {
        match self.dial.handle_key(code, 'w') {
            DialKey::Cancel => PickerOutcome {
                set: None,
                close: true,
            },
            DialKey::Accept => {
                let value = self.value();
                self.dial.invalid = value.is_none();
                let set = value
                    .filter(|&v| v != self.current)
                    .map(|v| (v > 0).then_some(v));
                PickerOutcome {
                    set,
                    close: value.is_some(),
                }
            }
            DialKey::Moved | DialKey::Stay => PickerOutcome {
                set: None,
                close: false,
            },
        }
    }
}

pub fn draw_window_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    p: &WindowPicker,
) {
    use crate::constants::{DEFAULT_WINDOW_SECS, WINDOW_MAX_SECS, WINDOW_MIN_SECS};
    let hms = crate::cli::format_window_hms;
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let d = &p.dial;

    let mut body: Vec<Line> = vec![Line::raw("")];
    body.extend(dial_mode_lines(
        theme,
        d.mode,
        [
            ("lifetime", "the whole run, nothing expires".to_string()),
            ("preset", hms(d.preset())),
            ("custom", "type a window".to_string()),
        ],
    ));
    body.push(Line::raw(""));

    // Two rows either way, like the time-axis picker.
    if d.mode == ScaleMode::Custom {
        let error = d.invalid.then(|| {
            format!(
                "enter {} to {}, or 0 for lifetime",
                hms(WINDOW_MIN_SECS),
                hms(WINDOW_MAX_SECS)
            )
        });
        body.extend(custom_field_lines(
            theme,
            "window",
            &d.input,
            "",
            d.input_fresh,
            error,
            "type e.g. 90s or 1h30m, Enter to apply",
        ));
    } else {
        body.extend(dial_lines(theme, ascii, d, |i| match d.presets[i] {
            v if v == p.current => "current",
            DEFAULT_WINDOW_SECS => "default",
            WINDOW_MAX_SECS => "limit",
            _ => "",
        }));
    }

    // Short of room, scroll as far as it takes to show the dial whole.
    let focus = body.len() as u16 - 1;
    body.push(Line::raw(""));
    let current = if p.current == 0 {
        "lifetime".to_string()
    } else {
        hms(p.current)
    };
    body.push(Line::from(Span::styled(
        format!("   current: {current}"),
        label,
    )));
    for effect in p.effects() {
        body.push(Line::from(Span::styled(format!("   {effect}"), label)));
    }
    body.push(Line::raw(""));
    body.push(dial_nav_line(theme, ascii));

    draw_picker_frame(f, area, theme, " w \u{2014} stats window ", body, focus);
}

#[cfg(all(test, feature = "native"))]
mod window_picker_tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    const STAY: PickerOutcome<u64> = PickerOutcome {
        set: None,
        close: false,
    };
    const CLOSE: PickerOutcome<u64> = PickerOutcome {
        set: None,
        close: true,
    };

    fn type_str(p: &mut WindowPicker, s: &str) {
        for c in s.chars() {
            assert_eq!(p.handle_key(KeyCode::Char(c)), STAY, "{c}");
        }
    }

    #[test]
    fn opens_on_the_current_setting() {
        let p = WindowPicker::new(0, None);
        assert_eq!(
            (p.dial.mode, p.dial.preset()),
            (ScaleMode::Auto, crate::constants::DEFAULT_WINDOW_SECS)
        );
        let p = WindowPicker::new(900, None);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Preset, 900));
        let p = WindowPicker::new(5400, None);
        assert_eq!(
            (p.dial.mode, p.dial.input.as_str()),
            (ScaleMode::Custom, "1h30m")
        );
    }

    #[test]
    fn nothing_applies_until_enter() {
        // Trying out short windows, or lifetime, would throw samples away.
        let keys = [
            KeyCode::Left,
            KeyCode::Home,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::End,
            KeyCode::Char('a'),
        ];
        let mut p = WindowPicker::new(3600, None);
        for k in keys {
            assert_eq!(p.handle_key(k), STAY, "{k:?}");
        }
        assert_eq!(p.handle_key(KeyCode::Esc), CLOSE);
        // Accepting the window already in use changes nothing either.
        assert_eq!(
            WindowPicker::new(3600, None).handle_key(KeyCode::Enter),
            CLOSE
        );
        assert_eq!(
            WindowPicker::new(0, None).handle_key(KeyCode::Char('w')),
            CLOSE
        );

        let mut p = WindowPicker::new(3600, None);
        p.handle_key(KeyCode::Left);
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: Some(Some(1800)),
                close: true
            }
        );
        let mut p = WindowPicker::new(3600, None);
        p.handle_key(KeyCode::Up);
        assert_eq!(
            p.handle_key(KeyCode::Char('w')),
            PickerOutcome {
                set: Some(None),
                close: true
            }
        );
    }

    #[test]
    fn typed_window_has_the_cli_limits_and_0_is_lifetime() {
        for (text, want) in [
            ("1h30m", Some(5400)),
            ("300", Some(300)),
            ("24h", Some(86_400)),
            ("0", None),
        ] {
            let mut p = WindowPicker::new(3600, None);
            type_str(&mut p, text);
            assert_eq!(
                p.handle_key(KeyCode::Enter),
                PickerOutcome {
                    set: Some(want),
                    close: true
                },
                "{text}"
            );
        }
        for bad in ["9", "24h1s", "1m1h"] {
            let mut p = WindowPicker::new(3600, None);
            type_str(&mut p, bad);
            assert_eq!(p.handle_key(KeyCode::Enter), STAY, "{bad}");
            assert!(p.dial.invalid);
        }
    }

    #[test]
    fn says_what_enter_will_do() {
        let effects = |current, span, typed: &str| {
            let mut p = WindowPicker::new(current, span);
            type_str(&mut p, typed);
            p.effects()
        };
        assert_eq!(
            effects(3600, Some(1800), "10m"),
            [
                "drops results older than 10m (can't be undone)",
                "shortens the graph span from 30m to 10m"
            ]
        );
        assert_eq!(
            effects(3600, Some(1800), "2h"),
            ["fills up to 2h as results arrive", ""]
        );
        assert_eq!(
            effects(3600, Some(1800), "0"),
            ["covers the whole run; going back starts from only 2m", ""]
        );
        assert_eq!(effects(120, None, "0"), ["covers the whole run", ""]);
        assert_eq!(
            effects(0, None, "1h"),
            ["starts from the last 2m, then fills up to 1h", ""]
        );
        let mut slow = WindowPicker::new(0, None).kept(1_500);
        type_str(&mut slow, "1h");
        assert_eq!(
            slow.effects()[0],
            "starts from the last 25m, then fills up to 1h"
        );
        assert_eq!(effects(0, None, "1m"), ["stats will cover the last 1m", ""]);
        // Unchanged or invalid: nothing to say.
        assert_eq!(effects(3600, Some(7200), "1h"), ["", ""]);
        assert_eq!(effects(3600, Some(1800), "9"), ["", ""]);
    }

    fn render(p: &WindowPicker, w: u16, ascii: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
        term.draw(|f| draw_window_picker_dialog(f, f.area(), ascii, &Theme::default(), p))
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
    fn keeps_one_height_and_fits_in_every_mode() {
        let rows = |s: &str| s.lines().filter(|l| l.contains('\u{2502}')).count() as u16 + 2;
        for ascii in [true, false] {
            let mut p = WindowPicker::new(7200, Some(86_399));
            let preset = render(&p, 80, ascii);
            for text in [
                " lifetime ",
                " preset ",
                " custom ",
                "current: 2h",
                "default",
                "Esc cancel",
            ] {
                assert!(preset.contains(text), "{text:?} missing:\n{preset}");
            }
            assert_eq!(rows(&preset), WINDOW_PICKER_H);
            p.handle_key(KeyCode::Up);
            let lifetime = render(&p, 80, ascii);
            assert!(
                lifetime.contains("going back starts from only 2m"),
                "{lifetime}"
            );
            assert_eq!(rows(&lifetime), WINDOW_PICKER_H);
            type_str(&mut p, "1h59m59s");
            let custom = render(&p, 80, ascii);
            assert!(custom.contains("window: 1h59m59s_"), "{custom}");
            assert!(
                custom.contains("older than 1h59m59s (can't be undone)"),
                "{custom}"
            );
            assert!(custom.contains("from 23h59m59s to 1h59m59s"), "{custom}");
            assert_eq!(rows(&custom), WINDOW_PICKER_H);
            let mut p = WindowPicker::new(7200, None);
            type_str(&mut p, "9");
            p.handle_key(KeyCode::Enter);
            assert!(render(&p, 80, ascii).contains("enter 10s to 24h, or 0 for lifetime"));
            render(&p, 10, ascii);
        }
    }
}
