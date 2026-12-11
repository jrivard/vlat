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

//! Keys for the pickers that are a list.  Moving the cursor applies the
//! selection at once, so closing one is all that's left to do.  (The scale,
//! span and window pickers have their own `handle_key`.)

use crossterm::event::KeyCode;

use super::{digit_view, move_cursor, Action};
use crate::app::screensaver::Screensaver;
use crate::app::sorting::sort_mode_at_idx;
use crate::ui::scatter::ScatterState;
use crate::ui::{AxisField, AxisMetric, HELP_SORTS, HELP_THEMES, VIEW_PICKER_ORDER};

/// Every list picker closes on these, or on the `hotkey` that opened it.
fn closes(code: KeyCode, hotkey: char) -> bool {
    matches!(code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q'))
        || code == KeyCode::Char(hotkey)
}

pub fn view_key(cursor: &mut usize, code: KeyCode) -> Action {
    if closes(code, 'v') {
        Action::Close
    } else if move_cursor(cursor, VIEW_PICKER_ORDER.len(), code) {
        Action::PreviewView(VIEW_PICKER_ORDER[*cursor])
    } else {
        digit_view(code).map_or(Action::None, Action::PickView)
    }
}

pub fn sort_key(cursor: &mut usize, code: KeyCode) -> Action {
    if closes(code, 's') {
        Action::Close
    } else if move_cursor(cursor, HELP_SORTS.len(), code) {
        Action::SetSort(sort_mode_at_idx(*cursor))
    } else if code == KeyCode::Char('r') {
        Action::ReverseSort
    } else {
        Action::None
    }
}

pub fn theme_key(cursor: &mut usize, code: KeyCode) -> Action {
    if closes(code, 't') {
        Action::Close
    } else if move_cursor(cursor, HELP_THEMES.len(), code) {
        Action::PreviewTheme(*cursor)
    } else {
        Action::None
    }
}

/// The scatter view's axis picker, with a list for each axis.
pub fn axis_key(
    cursor: &mut usize,
    field: &mut AxisField,
    scatter: &mut ScatterState,
    code: KeyCode,
) -> Action {
    if closes(code, 'a') {
        return Action::Close;
    }
    if move_cursor(cursor, AxisMetric::ALL.len(), code) {
        let metric = AxisMetric::ALL[*cursor];
        match field {
            AxisField::X => scatter.set_x_axis(metric),
            AxisField::Y => scatter.set_y_axis(metric),
        }
        return Action::None;
    }
    match code {
        KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
            let current;
            (*field, current) = match field {
                AxisField::X => (AxisField::Y, scatter.y_axis),
                AxisField::Y => (AxisField::X, scatter.x_axis),
            };
            *cursor = metric_idx(current);
        }
        KeyCode::Char('l') => scatter.toggle_log_x(),
        _ => {}
    }
    Action::None
}

/// The worm and radar views' metric picker.
pub fn metric_key(cursor: &mut usize, saver: &mut Screensaver, code: KeyCode) -> Action {
    if closes(code, 'a') {
        return Action::Close;
    }
    if move_cursor(cursor, AxisMetric::ALL.len(), code) {
        saver.set_metric(AxisMetric::ALL[*cursor]);
    }
    Action::None
}

/// A metric's row in the axis and metric pickers.
pub fn metric_idx(metric: AxisMetric) -> usize {
    AxisMetric::ALL
        .iter()
        .position(|&m| m == metric)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::SortMode;

    const DOWN: KeyCode = KeyCode::Down;
    const UP: KeyCode = KeyCode::Up;

    #[test]
    fn every_picker_closes_on_its_own_hotkey() {
        type Key = fn(KeyCode) -> Action;
        let keys: [(char, Key); 5] = [
            ('v', |k| view_key(&mut 0, k)),
            ('s', |k| sort_key(&mut 0, k)),
            ('t', |k| theme_key(&mut 0, k)),
            ('a', |k| {
                axis_key(&mut 0, &mut AxisField::X, &mut ScatterState::new(), k)
            }),
            ('a', |k| {
                let mut radar = Screensaver::Radar(crate::ui::radar::RadarState::new(1));
                metric_key(&mut 0, &mut radar, k)
            }),
        ];
        for (hotkey, key) in keys {
            for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Char('q')] {
                assert_eq!(key(code), Action::Close, "{hotkey}: {code:?}");
            }
            for other in ['v', 's', 't', 'a'] {
                let closed = key(KeyCode::Char(other)) == Action::Close;
                assert_eq!(closed, other == hotkey, "{hotkey}: {other}");
            }
        }
    }

    #[test]
    fn moving_stops_at_the_ends_and_applies_the_selection() {
        let mut cursor = 0;
        assert_eq!(sort_key(&mut cursor, UP), Action::SetSort(SortMode::None));
        assert_eq!(cursor, 0, "stops at the top");
        let mut cursor = HELP_SORTS.len() - 1;
        let last = Action::SetSort(SortMode::Lost);
        assert_eq!(sort_key(&mut cursor, KeyCode::Char('j')), last);
        assert_eq!(cursor, HELP_SORTS.len() - 1, "stops at the bottom");

        let up = theme_key(&mut 0, KeyCode::Char('k'));
        assert_eq!(up, Action::PreviewTheme(0));
        assert_eq!(
            view_key(&mut 0, DOWN),
            Action::PreviewView(VIEW_PICKER_ORDER[1])
        );
    }

    #[test]
    fn digits_match_the_view_pickers_rows() {
        // '0' is the first row (list/single), and so on.
        for (digit, &id) in ('0'..='8').zip(VIEW_PICKER_ORDER) {
            let action = view_key(&mut 0, KeyCode::Char(digit));
            assert_eq!(action, Action::PickView(id), "{digit}");
        }
        assert_eq!(view_key(&mut 0, KeyCode::Char('x')), Action::None);
    }

    #[test]
    fn axis_picker_edits_the_focused_axis() {
        let mut scatter = ScatterState::new();
        let (x, y) = (scatter.x_axis, scatter.y_axis);
        let (mut cursor, mut field) = (metric_idx(x), AxisField::X);
        let mut key = |code| {
            let action = axis_key(&mut cursor, &mut field, &mut scatter, code);
            assert_eq!(action, Action::None);
            (cursor, scatter.x_axis, scatter.y_axis)
        };
        let (row, new_x, same_y) = key(DOWN);
        assert_eq!((new_x, same_y), (AxisMetric::ALL[row], y));
        assert_ne!(new_x, x);
        // Switching axis moves to what that axis is set to.
        assert_eq!(key(KeyCode::Tab), (metric_idx(y), new_x, y));
        let (row, same_x, new_y) = key(UP);
        assert_eq!((same_x, new_y), (new_x, AxisMetric::ALL[row]));
        assert_eq!(key(KeyCode::Left).0, metric_idx(new_x));
    }
}
