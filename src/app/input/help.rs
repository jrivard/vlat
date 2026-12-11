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

//! Keys for the main menu ('h').
//!
//! A row's hotkey selects it and does what Enter would, so the menu and the
//! keys behave the same.  Left/Right change a value in place, without a
//! toast: the menu shows the new value.  What a row opens returns to the
//! menu when it closes (see `App::apply`).

use crossterm::event::KeyCode;

use super::{digit_view, theme_idx, Action};
use crate::app::sorting::{sort_idx, sort_mode_at_idx};
use crate::app::views::view_idx;
use crate::cli::{OutputFormat, SortMode, ViewMode};
use crate::ui::dialogs::{menu_cursor_pos, nav_skip};
use crate::ui::{help_menu_items, HelpItem, HELP_SORTS, HELP_THEMES, VIEW_PICKER_ORDER};

/// The menu's cursor, and what it needs to know about the app.
pub struct HelpKeys<'a> {
    pub cursor: &'a mut HelpItem,
    pub view: ViewMode,
    pub n_targets: usize,
    /// Whether there are headers for 'i' to toggle.
    pub has_headers: bool,
    pub logging: bool,
    pub sort: &'a SortMode,
    pub theme: &'static str,
}

impl HelpKeys<'_> {
    pub fn key(&mut self, code: KeyCode) -> Action {
        let items = help_menu_items(self.view);
        let pos = menu_cursor_pos(&items, *self.cursor);
        match code {
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => Action::Close,
            KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End => {
                *self.cursor = items[step(&items, pos, code)];
                Action::None
            }
            KeyCode::Left | KeyCode::Right => self.adjust(items[pos], code == KeyCode::Right),
            KeyCode::Enter => self.activate(items[pos]),
            KeyCode::Char(c) => {
                let row = items
                    .iter()
                    .copied()
                    .find(|i| i.hotkey() == Some(c) && *i != HelpItem::Quit);
                if let Some(item) = row {
                    *self.cursor = item;
                    self.activate(item)
                } else if self.n_targets > 0 {
                    digit_view(code).map_or(Action::None, Action::MenuEnterView)
                } else {
                    Action::None
                }
            }
            _ => Action::None,
        }
    }

    /// Enter on a row (or its hotkey).
    fn activate(&self, item: HelpItem) -> Action {
        match item {
            HelpItem::Separator => Action::None,
            HelpItem::ViewMenu if self.n_targets == 0 => Action::None,
            HelpItem::ViewMenu => Action::OpenViewPicker,
            HelpItem::AxisMenu => Action::OpenAxisPicker,
            HelpItem::SortMenu if self.n_targets <= 1 => Action::None,
            HelpItem::SortMenu => Action::OpenSortPicker,
            HelpItem::ThemeMenu => Action::OpenThemePicker,
            HelpItem::SetWindow => Action::OpenWindowPicker,
            HelpItem::SetScale => Action::OpenScalePicker,
            HelpItem::SetSpan => Action::OpenSpanPicker,
            HelpItem::ToggleExtraStats => Action::OpenColumns,
            HelpItem::ToggleColKeys => Action::ToggleColKeys { resize: false },
            HelpItem::ToggleHeaders if self.has_headers => Action::ToggleHeaders,
            HelpItem::ToggleHeaders => Action::None,
            HelpItem::FreezeToggle => Action::ToggleFreeze,
            HelpItem::LoggingMenu if self.logging => Action::StopLogging,
            HelpItem::LoggingMenu => Action::OpenFilenameInput(OutputFormat::Csv),
            HelpItem::ReResolve => Action::RefreshDns,
            HelpItem::SaveDefaults => Action::OpenSaveDefaults,
            HelpItem::Explain => Action::OpenExplain { make_room: true },
            HelpItem::Quit => Action::Quit,
        }
    }

    /// Left/Right on a row: the previous or next value, stopping at either
    /// end, or flip a switch.
    fn adjust(&self, item: HelpItem, forward: bool) -> Action {
        let next = |at: usize, len: usize| -> Option<usize> {
            let to = if forward {
                (at + 1).min(len - 1)
            } else {
                at.saturating_sub(1)
            };
            (to != at).then_some(to)
        };
        match item {
            HelpItem::ViewMenu if self.n_targets > 0 => {
                let at = view_idx(self.view);
                next(at, VIEW_PICKER_ORDER.len()).map_or(Action::None, |i| {
                    Action::MenuEnterView(VIEW_PICKER_ORDER[i])
                })
            }
            HelpItem::SortMenu if self.n_targets > 1 => next(sort_idx(self.sort), HELP_SORTS.len())
                .map_or(Action::None, |i| Action::SetSort(sort_mode_at_idx(i))),
            HelpItem::ThemeMenu => next(theme_idx(self.theme), HELP_THEMES.len())
                .map_or(Action::None, Action::SetTheme),
            HelpItem::SetScale => Action::MenuStepScale { up: forward },
            HelpItem::SetSpan => Action::MenuStepSpan { longer: forward },
            HelpItem::ToggleColKeys | HelpItem::ToggleHeaders | HelpItem::FreezeToggle => {
                self.activate(item)
            }
            _ => Action::None,
        }
    }
}

/// The row Up/Down/Home/End move to from `pos`, skipping dividers and
/// stopping at either end.
fn step(items: &[HelpItem], pos: usize, code: KeyCode) -> usize {
    let last = items.len() - 1;
    let (mut at, down) = match code {
        KeyCode::Home => (0, true),
        KeyCode::End => (last, false),
        KeyCode::Up if pos > 0 => (pos - 1, false),
        KeyCode::Down if pos < last => (pos + 1, true),
        _ => return pos,
    };
    while nav_skip(items, at) {
        match (down, at) {
            (true, a) if a < last => at += 1,
            (false, a) if a > 0 => at -= 1,
            _ => return pos,
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu in the graph view with two targets, unless changed.
    struct Menu {
        cursor: HelpItem,
        view: ViewMode,
        n_targets: usize,
        logging: bool,
    }

    impl Menu {
        fn new() -> Self {
            Self {
                cursor: HelpItem::ViewMenu,
                view: ViewMode::Graph,
                n_targets: 2,
                logging: false,
            }
        }

        fn key(&mut self, code: KeyCode) -> Action {
            HelpKeys {
                cursor: &mut self.cursor,
                view: self.view,
                n_targets: self.n_targets,
                has_headers: true,
                logging: self.logging,
                sort: &SortMode::Avg,
                theme: "nord",
            }
            .key(code)
        }

        fn char(&mut self, ch: char) -> Action {
            self.key(KeyCode::Char(ch))
        }
    }

    #[test]
    fn moving_skips_dividers_and_stops_at_the_ends() {
        let mut menu = Menu::new();
        let items = help_menu_items(menu.view);
        let mut visited = vec![menu.cursor];
        loop {
            menu.key(KeyCode::Down);
            if menu.cursor == *visited.last().unwrap() {
                break;
            }
            visited.push(menu.cursor);
        }
        let n_dividers = items.iter().filter(|&&i| i == HelpItem::Separator).count();
        assert_eq!(visited.len(), items.len() - n_dividers);
        assert_eq!(menu.cursor, HelpItem::Quit, "stops at the bottom");
        menu.key(KeyCode::Home);
        assert_eq!(menu.cursor, HelpItem::ViewMenu);
        menu.key(KeyCode::Up);
        assert_eq!(menu.cursor, HelpItem::ViewMenu, "stops at the top");
        menu.key(KeyCode::End);
        assert_eq!(menu.cursor, HelpItem::Quit);
    }

    #[test]
    fn hotkeys_select_their_row_and_do_what_enter_does() {
        for (ch, item, action) in [
            ('v', HelpItem::ViewMenu, Action::OpenViewPicker),
            ('s', HelpItem::SortMenu, Action::OpenSortPicker),
            ('t', HelpItem::ThemeMenu, Action::OpenThemePicker),
            ('y', HelpItem::SetScale, Action::OpenScalePicker),
            (
                'k',
                HelpItem::ToggleColKeys,
                Action::ToggleColKeys { resize: false },
            ),
            (' ', HelpItem::FreezeToggle, Action::ToggleFreeze),
            (
                'l',
                HelpItem::LoggingMenu,
                Action::OpenFilenameInput(OutputFormat::Csv),
            ),
            (
                'e',
                HelpItem::Explain,
                Action::OpenExplain { make_room: true },
            ),
        ] {
            let mut menu = Menu::new();
            assert_eq!(menu.char(ch), action, "{ch:?}");
            assert_eq!(menu.cursor, item, "{ch:?}");
            let mut menu = Menu::new();
            menu.cursor = item;
            assert_eq!(menu.key(KeyCode::Enter), action, "Enter on {item:?}");
        }
    }

    #[test]
    fn q_and_esc_close_the_menu_rather_than_quitting() {
        for code in [KeyCode::Esc, KeyCode::Char('q'), KeyCode::Char('h')] {
            assert_eq!(Menu::new().key(code), Action::Close, "{code:?}");
        }
        let mut menu = Menu::new();
        menu.cursor = HelpItem::Quit;
        assert_eq!(menu.key(KeyCode::Enter), Action::Quit);
    }

    #[test]
    fn left_and_right_change_values_in_place() {
        let mut menu = Menu::new();
        let at = view_idx(ViewMode::Graph);
        let next = Action::MenuEnterView(VIEW_PICKER_ORDER[at + 1]);
        assert_eq!(menu.key(KeyCode::Right), next);
        menu.cursor = HelpItem::SortMenu;
        let prev = sort_mode_at_idx(sort_idx(&SortMode::Avg) - 1);
        assert_eq!(menu.key(KeyCode::Left), Action::SetSort(prev));
        menu.cursor = HelpItem::ThemeMenu;
        assert_eq!(
            menu.key(KeyCode::Left),
            Action::SetTheme(theme_idx("nord") - 1)
        );
        menu.cursor = HelpItem::SetScale;
        assert_eq!(menu.key(KeyCode::Right), Action::MenuStepScale { up: true });
        menu.cursor = HelpItem::FreezeToggle;
        assert_eq!(menu.key(KeyCode::Left), Action::ToggleFreeze);
        // Nothing to change in place.
        menu.cursor = HelpItem::SetWindow;
        assert_eq!(menu.key(KeyCode::Right), Action::None);
    }

    #[test]
    fn values_stop_at_their_ends() {
        let mut menu = Menu::new();
        menu.view = ViewMode::List; // the first
        assert_eq!(menu.key(KeyCode::Left), Action::None);
    }

    #[test]
    fn sorting_needs_more_than_one_target() {
        let mut menu = Menu::new();
        menu.n_targets = 1;
        menu.cursor = HelpItem::SortMenu;
        assert_eq!(menu.key(KeyCode::Enter), Action::None);
        assert_eq!(menu.key(KeyCode::Right), Action::None);
        assert_eq!(menu.char('s'), Action::None);
    }

    #[test]
    fn logging_stops_when_on() {
        let mut menu = Menu::new();
        menu.logging = true;
        assert_eq!(menu.char('l'), Action::StopLogging);
    }

    #[test]
    fn rows_only_in_some_views_and_their_hotkeys() {
        let mut menu = Menu::new();
        assert_eq!(menu.char('x'), Action::OpenSpanPicker);
        menu.view = ViewMode::List;
        assert_eq!(menu.char('x'), Action::None);
        assert_eq!(menu.char('a'), Action::None);
        menu.view = ViewMode::Scatter;
        assert_eq!(menu.char('a'), Action::OpenAxisPicker);
        menu.view = ViewMode::Single;
        menu.n_targets = 1;
        assert_eq!(menu.char('k'), Action::None);
    }

    #[test]
    fn digits_enter_views_without_closing() {
        assert_eq!(
            Menu::new().char('1'),
            Action::MenuEnterView(VIEW_PICKER_ORDER[1])
        );
    }

    #[test]
    fn a_cursor_on_a_row_this_view_lacks_starts_at_the_top() {
        let mut menu = Menu::new();
        menu.cursor = HelpItem::SetSpan;
        menu.view = ViewMode::List;
        menu.key(KeyCode::Down);
        let items = help_menu_items(ViewMode::List);
        assert_eq!(menu.cursor, items[1]);
    }
}
