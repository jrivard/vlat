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

//! Keys for the help menu and its sub-menus.
//!
//! Some keys work like they do with no dialog open, but not all.  Those that
//! open a picker there open a sub-menu here, and many leave help open.

use std::time::{Duration, Instant};

use crossterm::event::KeyCode;

use super::{digit_view, move_cursor, theme_idx, Action};
use crate::app::sorting::{sort_idx, sort_mode_at_idx};
use crate::app::views::{view_cli_name, view_idx, FullscreenView};
use crate::cli::{OutputFormat, SortMode};
use crate::constants::HELP_DISMISS_SECS;
use crate::ui::dialogs::{
    item_section, nav_skip, view_uses_col_keys, view_uses_scale, view_uses_span,
};
use crate::ui::{
    help_menu_items, HelpItem, HelpSubMenu, HELP_SORTS, HELP_THEMES, VIEW_PICKER_ORDER,
};

/// The help dialog's own state, and what it needs to know about the app.
pub struct HelpKeys<'a> {
    pub dismiss_at: &'a mut Instant,
    pub cursor: &'a mut usize,
    pub sub_menu: &'a mut Option<HelpSubMenu>,
    pub collapsed: &'a mut [bool; 3],

    pub view: FullscreenView,
    pub n_targets: usize,
    /// Whether there are headers for 'i' to toggle.
    pub has_headers: bool,
    pub logging: bool,
    pub sort: &'a SortMode,
    pub theme: &'static str,
}

impl HelpKeys<'_> {
    pub fn key(&mut self, code: KeyCode) -> Action {
        if self.sub_menu.is_some() {
            self.sub_menu_key(code)
        } else {
            self.menu_key(code)
        }
    }

    fn sub_menu_key(&mut self, code: KeyCode) -> Action {
        let Some(sub) = self.sub_menu.as_mut() else {
            return Action::None;
        };
        let (cursor, len) = match &mut *sub {
            // Not HELP_VIEWS, which also has the hidden pong view.
            HelpSubMenu::View { cursor } => (cursor, VIEW_PICKER_ORDER.len()),
            HelpSubMenu::Sort { cursor } => (cursor, HELP_SORTS.len()),
            HelpSubMenu::Theme { cursor } => (cursor, HELP_THEMES.len()),
            HelpSubMenu::Logging { cursor } => (cursor, if self.logging { 3 } else { 2 }),
        };
        if move_cursor(cursor, len, code) {
            return Action::None;
        }
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                *self.sub_menu = None;
                Action::None
            }
            KeyCode::Enter => match *sub {
                HelpSubMenu::View { cursor } => {
                    Action::EnterViewWithToast(VIEW_PICKER_ORDER[cursor])
                }
                HelpSubMenu::Sort { cursor } => Action::SetSortWithToast(sort_mode_at_idx(cursor)),
                HelpSubMenu::Theme { cursor } => Action::SetThemeWithToast(cursor),
                HelpSubMenu::Logging { cursor } if cursor == 2 || self.logging => {
                    *self.sub_menu = None;
                    self.stay_open(Action::StopLogging)
                }
                HelpSubMenu::Logging { cursor: 1 } => Action::OpenFilenameInput(OutputFormat::Json),
                HelpSubMenu::Logging { .. } => Action::OpenFilenameInput(OutputFormat::Csv),
            },
            _ => Action::None,
        }
    }

    fn menu_key(&mut self, code: KeyCode) -> Action {
        let items = self.items();
        // For these, select the menu item and activate it, so that the key and
        // the menu always behave the same.
        let hotkey_item = match code {
            KeyCode::Char('y') => Some(HelpItem::SetScale),
            KeyCode::Char('x') => Some(HelpItem::SetSpan),
            KeyCode::Char('c') => Some(HelpItem::ToggleExtraStats),
            KeyCode::Char('a') => Some(HelpItem::AxisMenu),
            _ => None,
        };
        if let Some(pos) = hotkey_item.and_then(|h| items.iter().position(|i| *i == h)) {
            *self.cursor = pos;
            return self.activate(items[pos]);
        }
        match code {
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Char('q') => Action::Close,
            KeyCode::Up | KeyCode::Down => {
                // Not `move_cursor`: 'k' toggles the column keys.
                move_cursor(self.cursor, items.len(), code);
                while nav_skip(&items, *self.cursor, self.collapsed) {
                    move_cursor(self.cursor, items.len(), code);
                }
                Action::None
            }
            KeyCode::Left | KeyCode::Right => {
                self.toggle_section(&items);
                Action::None
            }
            KeyCode::Enter => match items.get(*self.cursor) {
                Some(&item) => self.activate(item),
                None => Action::None,
            },
            KeyCode::Char('e') => Action::OpenExplain { make_room: false },
            KeyCode::Char('d') => Action::OpenSaveDefaults,
            _ => {
                let action = self.hotkey(code);
                self.stay_open(action)
            }
        }
    }

    /// Keys that restart the countdown to help closing.  (Even those that do
    /// nothing, or replace help.)
    fn hotkey(&mut self, code: KeyCode) -> Action {
        let has_targets = self.n_targets > 0;
        match code {
            KeyCode::Char('v') if has_targets => self.open_view_menu(),
            KeyCode::Char('s') => self.open_sort_menu(),
            KeyCode::Char('t') => self.open_theme_menu(),
            KeyCode::Char(' ') => Action::ToggleFreezeWithToast { make_room: false },
            KeyCode::Char('i') if self.has_headers => Action::ToggleHeaders,
            KeyCode::Char('k') if view_uses_col_keys(view_cli_name(self.view)) => {
                Action::ToggleColKeys { resize: false }
            }
            KeyCode::Char('w') => Action::OpenWindowPicker,
            KeyCode::Char('r') => Action::RefreshDns,
            KeyCode::Char('l') => Action::ToggleLogging,
            _ if has_targets => digit_view(code).map_or(Action::None, Action::EnterView),
            _ => Action::None,
        }
    }

    /// Enter on a menu item.
    fn activate(&mut self, item: HelpItem) -> Action {
        match item {
            HelpItem::ToggleHelp | HelpItem::CloseHelp => Action::Close,
            HelpItem::Separator { .. } => Action::None,
            HelpItem::Quit => Action::Quit,

            HelpItem::ViewMenu => self.open_view_menu(),
            HelpItem::SortMenu => self.open_sort_menu(),
            HelpItem::ThemeMenu => self.open_theme_menu(),
            HelpItem::LoggingMenu if self.logging => self.stay_open(Action::StopLogging),
            HelpItem::LoggingMenu => self.open(HelpSubMenu::Logging { cursor: 0 }),

            HelpItem::ToggleColKeys => self.stay_open(Action::ToggleColKeys { resize: false }),
            HelpItem::ToggleHeaders => self.stay_open(Action::ToggleHeaders),
            HelpItem::FreezeToggle => self.stay_open(Action::ToggleFreeze),
            HelpItem::ReResolve => self.stay_open(Action::RefreshDns),

            HelpItem::ToggleExtraStats => Action::OpenColumns,
            HelpItem::Explain => Action::OpenExplain { make_room: true },
            HelpItem::AxisMenu => Action::OpenAxisPicker,
            HelpItem::SetScale => Action::OpenScalePicker,
            HelpItem::SetSpan => Action::OpenSpanPicker,
            HelpItem::SetWindow => Action::OpenWindowPicker,
            HelpItem::SaveDefaults => Action::OpenSaveDefaults,
        }
    }

    /// Collapse or expand the section the cursor is in, keeping the cursor
    /// somewhere visible.
    fn toggle_section(&mut self, items: &[HelpItem]) {
        let Some(section) = item_section(items, *self.cursor) else {
            return;
        };
        let collapsed = &mut self.collapsed[section as usize];
        *collapsed = !*collapsed;
        let new_cursor = if *collapsed {
            items.iter().position(
                |i| matches!(i, HelpItem::Separator { sec: Some(s), .. } if *s == section),
            )
        } else {
            // From the section's separator to its first item.
            (*self.cursor + 1..items.len()).find(|&i| {
                !matches!(items[i], HelpItem::Separator { .. })
                    && !nav_skip(items, i, self.collapsed)
            })
        };
        if let Some(cursor) = new_cursor {
            *self.cursor = cursor;
        }
    }

    fn open_view_menu(&mut self) -> Action {
        self.open(HelpSubMenu::View {
            cursor: view_idx(self.view),
        })
    }

    /// Does nothing with only one target, as there's nothing to sort.
    fn open_sort_menu(&mut self) -> Action {
        if self.n_targets <= 1 {
            return Action::None;
        }
        self.open(HelpSubMenu::Sort {
            cursor: sort_idx(self.sort),
        })
    }

    fn open_theme_menu(&mut self) -> Action {
        self.open(HelpSubMenu::Theme {
            cursor: theme_idx(self.theme),
        })
    }

    fn open(&mut self, sub_menu: HelpSubMenu) -> Action {
        *self.sub_menu = Some(sub_menu);
        Action::None
    }

    /// Restart the countdown to help closing.
    fn stay_open(&mut self, action: Action) -> Action {
        *self.dismiss_at = Instant::now() + Duration::from_secs(HELP_DISMISS_SECS);
        action
    }

    /// The menu's rows, which depend on the view.
    fn items(&self) -> Vec<HelpItem> {
        use FullscreenView as V;
        let name = view_cli_name(self.view);
        help_menu_items(
            self.n_targets > 1,
            view_uses_col_keys(name),
            matches!(
                self.view,
                V::Graph | V::Worm | V::Radar | V::Ekg | V::Bars | V::Pong
            ),
            matches!(self.view, V::Scatter | V::Worm | V::Radar),
            view_uses_scale(name),
            view_uses_span(name),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Help's state, for a view with two targets unless changed.
    struct Help {
        dismiss_at: Instant,
        cursor: usize,
        sub_menu: Option<HelpSubMenu>,
        collapsed: [bool; 3],
        view: FullscreenView,
        n_targets: usize,
        logging: bool,
    }

    impl Help {
        fn new() -> Self {
            Self {
                dismiss_at: Instant::now(),
                cursor: 0,
                sub_menu: None,
                collapsed: [false; 3],
                view: FullscreenView::Graph,
                n_targets: 2,
                logging: false,
            }
        }

        fn keys(&mut self) -> HelpKeys<'_> {
            HelpKeys {
                dismiss_at: &mut self.dismiss_at,
                cursor: &mut self.cursor,
                sub_menu: &mut self.sub_menu,
                collapsed: &mut self.collapsed,
                view: self.view,
                n_targets: self.n_targets,
                has_headers: true,
                logging: self.logging,
                sort: &SortMode::Avg,
                theme: "nord",
            }
        }

        /// Returns the action, and whether the countdown restarted.
        fn key(&mut self, code: KeyCode) -> (Action, bool) {
            let before = self.dismiss_at;
            let action = self.keys().key(code);
            (action, self.dismiss_at != before)
        }

        fn char(&mut self, ch: char) -> (Action, bool) {
            self.key(KeyCode::Char(ch))
        }

        fn select(&mut self, item: HelpItem) {
            let items = self.keys().items();
            self.cursor = items.iter().position(|i| *i == item).unwrap();
        }
    }

    #[test]
    fn single_view_help_has_no_column_keys() {
        let mut help = Help::new();
        help.view = FullscreenView::Single;
        help.n_targets = 1;
        assert!(!help.keys().items().contains(&HelpItem::ToggleColKeys));
        assert_eq!(help.char('k').0, Action::None);
        help.view = FullscreenView::List;
        assert!(help.keys().items().contains(&HelpItem::ToggleColKeys));
    }

    #[test]
    fn hotkeys_that_differ_from_normal_mode() {
        for (ch, action, restarts) in [
            ('e', Action::OpenExplain { make_room: false }, false),
            ('k', Action::ToggleColKeys { resize: false }, true),
            (
                ' ',
                Action::ToggleFreezeWithToast { make_room: false },
                true,
            ),
        ] {
            assert_eq!(Help::new().char(ch), (action, restarts), "{ch:?}");
        }
    }

    #[test]
    fn menu_items_that_differ_from_their_hotkeys() {
        for (item, action, restarts) in [
            (
                HelpItem::Explain,
                Action::OpenExplain { make_room: true },
                false,
            ),
            (HelpItem::FreezeToggle, Action::ToggleFreeze, true),
        ] {
            let mut help = Help::new();
            help.select(item);
            assert_eq!(help.key(KeyCode::Enter), (action, restarts));
        }
    }

    #[test]
    fn logging_menu_and_hotkey() {
        let mut help = Help::new();
        assert_eq!(help.char('l'), (Action::ToggleLogging, true));
        help.select(HelpItem::LoggingMenu);
        assert_eq!(help.key(KeyCode::Enter), (Action::None, false));
        let csv = Action::OpenFilenameInput(OutputFormat::Csv);
        assert_eq!(help.key(KeyCode::Enter).0, csv);
        help.key(KeyCode::Down);
        let json = Action::OpenFilenameInput(OutputFormat::Json);
        assert_eq!(help.key(KeyCode::Enter).0, json);

        help.logging = true;
        assert_eq!(help.key(KeyCode::Enter), (Action::StopLogging, true));
        assert!(help.sub_menu.is_none());
        assert_eq!(help.key(KeyCode::Enter), (Action::StopLogging, true));
    }

    #[test]
    fn picker_hotkeys_open_sub_menus_at_the_current_choice() {
        let mut help = Help::new();
        assert_eq!(help.char('s'), (Action::None, true));
        let row = sort_idx(&SortMode::Avg);
        assert!(help.sub_menu == Some(HelpSubMenu::Sort { cursor: row }));
        assert_eq!(
            help.key(KeyCode::Enter).0,
            Action::SetSortWithToast(SortMode::Avg)
        );
        // Esc goes back to the menu, without closing help.
        assert_eq!(help.key(KeyCode::Esc).0, Action::None);
        assert!(help.sub_menu.is_none());
        assert_eq!(help.key(KeyCode::Esc).0, Action::Close);

        help.char('t');
        assert_eq!(help.key(KeyCode::Enter).0, Action::SetThemeWithToast(1));
        help.sub_menu = None;
        help.char('v');
        assert_eq!(help.key(KeyCode::Enter).0, Action::EnterViewWithToast(1));
    }

    #[test]
    fn sorting_needs_more_than_one_target() {
        let mut help = Help::new();
        help.n_targets = 1;
        assert_eq!(help.char('s'), (Action::None, true));
        help.select(HelpItem::SortMenu);
        assert_eq!(help.key(KeyCode::Enter), (Action::None, false));
        assert!(help.sub_menu.is_none());
    }

    #[test]
    fn item_hotkeys_only_work_when_the_item_is_there() {
        let mut help = Help::new();
        assert_eq!(help.char('x'), (Action::OpenSpanPicker, false));
        assert!(help.keys().items()[help.cursor] == HelpItem::SetSpan);
        help.view = FullscreenView::List;
        // It isn't there, but this still restarts the countdown.
        assert_eq!(help.char('x'), (Action::None, true));
        assert_eq!(help.char('a'), (Action::None, true));
        help.view = FullscreenView::Scatter;
        assert_eq!(help.char('a'), (Action::OpenAxisPicker, false));
    }

    #[test]
    fn unknown_keys_restart_the_countdown_but_moving_does_not() {
        let mut help = Help::new();
        // Shift-T arrives as Null.
        assert_eq!(help.key(KeyCode::Null), (Action::None, true));
        for code in [KeyCode::Down, KeyCode::Up, KeyCode::Right] {
            assert_eq!(help.key(code), (Action::None, false), "{code:?}");
        }
    }

    #[test]
    fn moving_visits_every_item_but_skips_collapsed_sections() {
        for (collapsed, n_skipped) in [([false; 3], 4), ([true; 3], 0)] {
            let mut help = Help::new();
            help.collapsed = collapsed;
            let items = help.keys().items();
            let mut visited = vec![help.cursor];
            loop {
                help.key(KeyCode::Down);
                if help.cursor == 0 {
                    break;
                }
                assert!(!nav_skip(&items, help.cursor, &collapsed));
                visited.push(help.cursor);
            }
            if collapsed == [false; 3] {
                assert_eq!(visited.len(), items.len() - n_skipped);
            } else {
                // Help, explain, three sections, quit and close.
                assert_eq!(visited.len(), 7);
            }
            help.key(KeyCode::Up);
            assert_eq!(help.cursor, items.len() - 1, "wraps");
        }
    }

    #[test]
    fn collapsing_a_section_keeps_the_cursor_visible() {
        let mut help = Help::new();
        help.select(HelpItem::FreezeToggle);
        help.key(KeyCode::Left);
        assert_eq!(help.collapsed, [true, false, false]);
        let items = help.keys().items();
        assert!(matches!(
            items[help.cursor],
            HelpItem::Separator { sec: Some(0), .. }
        ));
        help.key(KeyCode::Right);
        assert_eq!(help.collapsed, [false; 3]);
        assert!(items[help.cursor] == HelpItem::ToggleColKeys);
        // The first items aren't in a section.
        help.cursor = 0;
        help.key(KeyCode::Left);
        assert_eq!(help.collapsed, [false; 3]);
    }
}
