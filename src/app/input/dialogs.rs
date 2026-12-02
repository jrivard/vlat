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

//! Keys for the dialogs that aren't pickers.

use crossterm::event::{KeyCode, KeyModifiers};

use super::{move_cursor, Action};
use crate::cli::OutputFormat;
use crate::ui::dialogs::{stat_toggle_id, STAT_TOGGLE_COUNT};
use crate::ui::DialogMode;

/// `max` is the furthest it can scroll.
pub fn explain_key(scroll: &mut u16, max: u16, code: KeyCode) -> Action {
    *scroll = match code {
        KeyCode::Esc | KeyCode::Char('e') | KeyCode::Char('q') => return Action::Close,
        KeyCode::Up | KeyCode::Char('k') => scroll.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => scroll.saturating_add(1).min(max),
        KeyCode::PageUp => scroll.saturating_sub(10),
        KeyCode::PageDown => scroll.saturating_add(10).min(max),
        KeyCode::Home => 0,
        KeyCode::End => max,
        _ => return Action::None,
    };
    Action::None
}

pub fn filename_key(
    format: &mut OutputFormat,
    input: &mut String,
    code: KeyCode,
    mods: KeyModifiers,
) -> Action {
    match code {
        // Not 'q', as in other dialogs: here it's just a letter.
        KeyCode::Esc => return Action::Close,
        KeyCode::Enter => {
            let mut path = input.trim().to_string();
            if path.is_empty() {
                return Action::Close;
            }
            if !path.contains('.') {
                path.push_str(match format {
                    OutputFormat::Csv => ".csv",
                    OutputFormat::Json => ".json",
                });
            }
            return Action::StartLogging {
                path,
                format: format.clone(),
            };
        }
        KeyCode::Tab => {
            *format = match format {
                OutputFormat::Csv => OutputFormat::Json,
                OutputFormat::Json => OutputFormat::Csv,
            };
        }
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(ch) if !mods.contains(KeyModifiers::CONTROL) => input.push(ch),
        _ => {}
    }
    Action::None
}

/// The column dialog.  `identity` is what it shows for the identity columns.
pub fn columns_key(cursor: &mut usize, identity: &mut [bool; 5], code: KeyCode) -> Action {
    if move_cursor(cursor, STAT_TOGGLE_COUNT, code) {
        return Action::None;
    }
    match code {
        KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('q') => Action::Close,
        KeyCode::Char(' ') | KeyCode::Enter => {
            let id = stat_toggle_id(*cursor);
            if let Some(shown) = identity.get_mut(id) {
                *shown = !*shown;
                Action::SetIdentityColumn(id, *shown)
            } else {
                Action::ToggleStatColumn(id - identity.len())
            }
        }
        _ => Action::None,
    }
}

/// `dialog` must be `SaveDefaults`.
pub fn save_defaults_key(dialog: &mut DialogMode, code: KeyCode) -> Action {
    const SAVE_ROW: usize = 8;
    let DialogMode::SaveDefaults {
        view_name,
        save_view,
        save_theme,
        save_sort,
        save_keys,
        save_window,
        save_scale,
        save_span,
        save_cols,
        cursor,
        ..
    } = dialog
    else {
        return Action::None;
    };
    // Without a view to save, its row (the first) is skipped.
    let first_row = usize::from(view_name.is_none());
    match code {
        KeyCode::Up | KeyCode::Char('k') => {
            *cursor = if *cursor <= first_row {
                SAVE_ROW
            } else {
                *cursor - 1
            };
        }
        KeyCode::Down | KeyCode::Char('j') => {
            *cursor = if *cursor >= SAVE_ROW {
                first_row
            } else {
                *cursor + 1
            };
        }
        KeyCode::Char(' ') | KeyCode::Enter => {
            let choice = match *cursor {
                0 if view_name.is_some() => save_view,
                1 => save_theme,
                2 => save_sort,
                3 => save_keys,
                4 => save_window,
                5 => save_scale,
                6 => save_span,
                7 => save_cols,
                SAVE_ROW => return Action::WriteDefaults,
                _ => return Action::None,
            };
            *choice = match *choice {
                None => Some(true),
                Some(true) => Some(false),
                Some(false) => None,
            };
        }
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('d') => return Action::Close,
        _ => {}
    }
    Action::None
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;

    fn filename(input: &str, code: KeyCode, mods: KeyModifiers) -> (Action, String) {
        let mut input = input.to_string();
        let action = filename_key(&mut OutputFormat::Json, &mut input, code, mods);
        (action, input)
    }

    #[test]
    fn explain_scrolls_within_limits() {
        for (from, code, to) in [
            (0, KeyCode::Up, 0),
            (5, KeyCode::PageUp, 0),
            (19, KeyCode::Down, 20),
            (20, KeyCode::Down, 20),
            (15, KeyCode::PageDown, 20),
            (5, KeyCode::Home, 0),
            (5, KeyCode::End, 20),
            (5, KeyCode::Char('z'), 5),
        ] {
            let mut scroll = from;
            assert_eq!(explain_key(&mut scroll, 20, code), Action::None);
            assert_eq!(scroll, to, "{from} {code:?}");
        }
    }

    #[test]
    fn filenames_get_an_extension_unless_they_have_one() {
        for (input, path) in [(" log ", "log.json"), ("log.txt", "log.txt")] {
            let start = Action::StartLogging {
                path: path.to_string(),
                format: OutputFormat::Json,
            };
            assert_eq!(filename(input, KeyCode::Enter, NONE).0, start);
        }
        assert_eq!(filename("  ", KeyCode::Enter, NONE).0, Action::Close);
    }

    #[test]
    fn q_is_typed_into_a_filename_and_only_esc_cancels() {
        assert_eq!(
            filename("se", KeyCode::Char('q'), NONE),
            (Action::None, "seq".to_string())
        );
        assert_eq!(filename("seq", KeyCode::Esc, NONE).0, Action::Close);
    }

    #[test]
    fn filename_editing_ignores_control_keys() {
        let typed = |code, mods| filename("ab", code, mods).1;
        assert_eq!(typed(KeyCode::Char('T'), NONE), "abT");
        assert_eq!(typed(KeyCode::Char('x'), KeyModifiers::CONTROL), "ab");
        assert_eq!(typed(KeyCode::Backspace, NONE), "a");
        let mut format = OutputFormat::Csv;
        for expected in [OutputFormat::Json, OutputFormat::Csv] {
            filename_key(&mut format, &mut String::new(), KeyCode::Tab, NONE);
            assert_eq!(format, expected);
        }
    }

    #[test]
    fn every_column_row_toggles_a_different_column() {
        let mut identity = [false; 5];
        let (mut pinned, mut stats) = (Vec::new(), Vec::new());
        for row in 0..STAT_TOGGLE_COUNT {
            match columns_key(&mut { row }, &mut identity, KeyCode::Enter) {
                Action::SetIdentityColumn(idx, on) => {
                    assert!(on && identity[idx]);
                    pinned.push(idx);
                }
                Action::ToggleStatColumn(idx) => stats.push(idx),
                other => panic!("row {row}: {other:?}"),
            }
        }
        pinned.sort();
        stats.sort();
        assert_eq!(pinned, [0, 1, 2, 3, 4]);
        let n_stats = 4 + crate::cli::EXTRA_STAT_ALL.len();
        assert_eq!(stats, (0..n_stats).collect::<Vec<_>>());
    }

    #[test]
    fn save_defaults_moves_and_cycles_choices() {
        for (view, first) in [(Some("list"), 0), (None, 1)] {
            let mut dialog = crate::app::defaults::make_save_defaults_dialog(
                view,
                "nord",
                "none",
                false,
                60,
                None,
                None,
                &[],
            );
            let row = |dialog: &DialogMode| match dialog {
                DialogMode::SaveDefaults { cursor, .. } => *cursor,
                _ => unreachable!(),
            };
            while row(&dialog) != first {
                save_defaults_key(&mut dialog, KeyCode::Down);
            }
            save_defaults_key(&mut dialog, KeyCode::Up);
            assert_eq!(row(&dialog), 8);
            let save = save_defaults_key(&mut dialog, KeyCode::Enter);
            assert_eq!(save, Action::WriteDefaults);
            save_defaults_key(&mut dialog, KeyCode::Down);
            save_defaults_key(&mut dialog, KeyCode::Up);
            save_defaults_key(&mut dialog, KeyCode::Up);
            assert_eq!(row(&dialog), 7, "columns");
            let choice = |dialog: &DialogMode| match dialog {
                DialogMode::SaveDefaults { save_cols, .. } => *save_cols,
                _ => unreachable!(),
            };
            let start = choice(&dialog);
            let mut seen = Vec::new();
            for _ in 0..3 {
                save_defaults_key(&mut dialog, KeyCode::Char(' '));
                seen.push(choice(&dialog));
            }
            assert_eq!(seen[2], start);
            assert!(seen[0] != seen[1] && seen[1] != seen[2]);
        }
    }
}
