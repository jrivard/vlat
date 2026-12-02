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

//! The duration dial shared by the 'x' and 'w' pickers.

use super::*;
use crate::ui::Theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

// ── Duration dial shared by the 'x' and 'w' pickers ───────────────────────────

/// Dial steps shown to the left and right of the selected preset.
const DIAL_REACH: isize = 2;

/// What a key did to a `DurationDial`.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub(super) enum DialKey {
    Cancel,
    Accept,
    /** A different mode or preset is selected. */
    Moved,
    Stay,
}

/// Mode, horizontal preset dial and typed duration. Up/Down picks the mode,
/// Left/Right turns the dial. The first mode (`ScaleMode::Auto`) is whatever
/// the picker makes of it: auto for the span, lifetime for the window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DurationDial {
    pub(super) mode: ScaleMode,
    pub(super) presets: Vec<u64>,
    /// Index into `presets`.
    pub(super) wheel: usize,
    /// Custom text field: seconds, or a duration like "1h30m".
    pub(super) input: String,
    /// The field still holds its prefilled text: the first digit typed replaces it.
    pub(super) input_fresh: bool,
    /// The last Enter on the custom field was rejected.
    pub(super) invalid: bool,
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl DurationDial {
    /// `current` is the setting (`None` = the first mode); the dial then opens
    /// on `fallback`.
    pub(super) fn new(presets: Vec<u64>, current: Option<u64>, fallback: u64) -> Self {
        let shown = current.unwrap_or(fallback);
        let wheel = presets
            .iter()
            .position(|&p| p >= shown)
            .unwrap_or(presets.len() - 1);
        let mode = match current {
            None => ScaleMode::Auto,
            Some(v) if presets[wheel] == v => ScaleMode::Preset,
            Some(_) => ScaleMode::Custom,
        };
        let input = current
            .map(crate::cli::format_window_hms)
            .unwrap_or_default();
        DurationDial {
            mode,
            presets,
            wheel,
            input,
            input_fresh: true,
            invalid: false,
        }
    }

    pub(super) fn preset(&self) -> u64 {
        self.presets[self.wheel]
    }

    /// The selected value (`Some(None)` = the first mode; `None` = the custom
    /// field doesn't parse). The picker checks its own limits.
    pub(super) fn choice(&self) -> Option<Option<u64>> {
        match self.mode {
            ScaleMode::Auto => Some(None),
            ScaleMode::Preset => Some(Some(self.preset())),
            ScaleMode::Custom => crate::cli::parse_window_input_secs(&self.input).map(Some),
        }
    }

    pub(super) fn set_mode(&mut self, mode: ScaleMode) -> DialKey {
        self.mode = mode;
        self.invalid = false;
        if mode == ScaleMode::Custom && self.input.is_empty() {
            self.input = crate::cli::format_window_hms(self.preset());
            self.input_fresh = true;
        }
        DialKey::Moved
    }

    /// Turn the wheel by `delta` steps (positive = longer). Turning from any
    /// mode switches to preset.
    pub(super) fn turn(&mut self, delta: isize) -> DialKey {
        let last = self.presets.len() as isize - 1;
        self.wheel = (self.wheel as isize + delta).clamp(0, last) as usize;
        self.set_mode(ScaleMode::Preset)
    }

    /// `hotkey` (the key that opens the dialog) accepts, like Enter.
    #[cfg(feature = "native")]
    pub(super) fn handle_key(&mut self, code: crossterm::event::KeyCode, hotkey: char) -> DialKey {
        use crossterm::event::KeyCode;
        let typing = self.mode == ScaleMode::Custom && !self.input_fresh && !self.input.is_empty();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => DialKey::Cancel,
            KeyCode::Enter => DialKey::Accept,
            KeyCode::Char(c) if c == hotkey => DialKey::Accept,
            // Unit letters, once a number is being typed ('h' otherwise turns the dial).
            KeyCode::Char(c @ ('h' | 'm' | 's')) if typing => {
                self.invalid = false;
                if self.input.len() < 9 {
                    self.input.push(c);
                }
                DialKey::Stay
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.set_mode(ScaleMode::ALL[self.mode.idx().saturating_sub(1)])
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.set_mode(ScaleMode::ALL[(self.mode.idx() + 1).min(ScaleMode::ALL.len() - 1)])
            }
            KeyCode::Char('a') => self.set_mode(ScaleMode::Auto),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') => self.turn(1),
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => self.turn(-1),
            KeyCode::PageUp => self.turn(3),
            KeyCode::PageDown => self.turn(-3),
            KeyCode::Home => self.turn(-(self.presets.len() as isize)),
            KeyCode::End => self.turn(self.presets.len() as isize),
            KeyCode::Char(c) if c.is_ascii_digit() => {
                if self.mode != ScaleMode::Custom || self.input_fresh {
                    self.input.clear();
                }
                self.mode = ScaleMode::Custom;
                self.input_fresh = false;
                self.invalid = false;
                if self.input.len() < 9 {
                    self.input.push(c);
                }
                DialKey::Stay // applies on Enter, like the scale picker
            }
            KeyCode::Backspace if self.mode == ScaleMode::Custom => {
                if self.input_fresh {
                    self.input.clear();
                } else {
                    self.input.pop();
                }
                self.input_fresh = false;
                self.invalid = false;
                DialKey::Stay
            }
            _ => DialKey::Stay,
        }
    }
}

/// The three modes, one per row: (label, what it stands for).
pub(super) fn dial_mode_lines(
    theme: &Theme,
    mode: ScaleMode,
    rows: [(&'static str, String); 3],
) -> Vec<Line<'static>> {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let sel = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = label.add_modifier(Modifier::DIM);
    let w = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    ScaleMode::ALL
        .into_iter()
        .zip(rows)
        .map(|(m, (name, desc))| {
            let on = m == mode;
            Line::from(vec![
                Span::raw("   "),
                Span::styled(format!(" {name:<w$} "), if on { sel } else { key }),
                Span::styled(format!("  {desc}"), if on { label } else { hint }),
            ])
        })
        .collect()
}

/// The dial (longer to the right) and the caption row under it. `tag` gives
/// the caption for a preset, by index.
pub(super) fn dial_lines(
    theme: &Theme,
    ascii: bool,
    d: &DurationDial,
    tag: impl Fn(usize) -> &'static str,
) -> [Line<'static>; 2] {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = label.add_modifier(Modifier::DIM);
    let live = d.mode == ScaleMode::Preset;
    let (l_mark, r_mark) = if ascii {
        (">", "<")
    } else {
        ("\u{25b8}", "\u{25c2}")
    };
    let mut dial = vec![Span::raw("   ")];
    let mut caption = vec![Span::raw("   ")];
    for off in -DIAL_REACH..=DIAL_REACH {
        let i = usize::try_from(d.wheel as isize + off)
            .ok()
            .filter(|&i| i < d.presets.len());
        let text = i.map_or_else(String::new, |i| crate::cli::format_window_hms(d.presets[i]));
        let tag = i.map_or("", &tag);
        if off == 0 {
            let (marks, style) = if live { (label, key) } else { (hint, hint) };
            dial.extend([
                Span::styled(format!("{l_mark} "), marks),
                Span::styled(format!("{text:^9}"), style),
                Span::styled(format!(" {r_mark}"), marks),
            ]);
            caption.push(Span::styled(format!("{tag:^13}"), label));
        } else {
            // Fade with distance from the selection, like a drum turning away.
            let style = if off.abs() == 1 && live { label } else { hint };
            dial.push(Span::styled(format!("{text:^10}"), style));
            caption.push(Span::styled(format!("{tag:^10}"), hint));
        }
    }
    [Line::from(dial), Line::from(caption)]
}

pub(super) fn dial_nav_line(theme: &Theme, ascii: bool) -> Line<'static> {
    let nav = if ascii {
        "  Up/Down mode  </> turn  0-9 type  Enter ok  Esc cancel"
    } else {
        "  \u{2191}\u{2193} mode  \u{2190}\u{2192} turn  0-9 type  \u{23ce} ok  Esc cancel"
    };
    Line::from(Span::styled(
        nav,
        Style::default()
            .fg(theme.c(theme.dlg_help_label))
            .add_modifier(Modifier::DIM),
    ))
}
