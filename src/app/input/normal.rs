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

//! Keys with no dialog open.

use crossterm::event::KeyCode;

use super::{digit_view, Action};
use crate::app::screensaver::Screensaver;
use crate::app::sorting::{sort_idx, sort_mode_at_idx};
use crate::app::views::{view_cli_name, view_idx, FullscreenView};
use crate::app::App;
use crate::ui::dialogs::{view_steps_scale, view_uses_col_keys, view_uses_scale, view_uses_span};
use crate::ui::{HELP_SORTS, VIEW_PICKER_ORDER};

impl App {
    /// Ctrl-C, Ctrl-Q and Shift-T never get here: they work everywhere.
    pub(super) fn normal_key(&self, code: KeyCode) -> Action {
        let view = view_cli_name(self.fullscreen_view);
        let has_targets = !self.states.is_empty();
        let can_sort = self.states.len() > 1;
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Action::Quit,

            // Dialogs.
            KeyCode::Char('h') | KeyCode::Enter => Action::OpenHelp,
            KeyCode::Char('e') => Action::OpenExplain { make_room: true },
            // Undocumented.
            KeyCode::Char('A') => Action::OpenAbout,
            KeyCode::Char('v') if has_targets => Action::OpenViewPicker,
            KeyCode::Char('s') if can_sort => Action::OpenSortPicker,
            KeyCode::Char('t') => Action::OpenThemePicker,
            KeyCode::Char('y') if view_uses_scale(view) => Action::OpenScalePicker,
            KeyCode::Char('x') if view_uses_span(view) => Action::OpenSpanPicker,
            KeyCode::Char('w') => Action::OpenWindowPicker,
            KeyCode::Char('a') if self.has_axis_picker() => Action::OpenAxisPicker,
            KeyCode::Char('c') => Action::OpenColumns,
            KeyCode::Char('d') => Action::OpenSaveDefaults,

            // Toggles and one-off actions.
            KeyCode::Char(' ') => Action::ToggleFreezeWithToast { make_room: true },
            KeyCode::Char('i') if self.tui.in_alt_screen() || self.saver.is_some() => {
                Action::ToggleHeaders
            }
            KeyCode::Char('k') if view_uses_col_keys(view) => {
                Action::ToggleColKeys { resize: true }
            }
            KeyCode::Char('l') => Action::ToggleLogging,
            KeyCode::Char('r') => Action::RefreshDns,

            // Stepping.
            KeyCode::Char('V') if has_targets => {
                let next = (view_idx(self.fullscreen_view) + 1) % VIEW_PICKER_ORDER.len();
                Action::EnterViewWithToast(VIEW_PICKER_ORDER[next])
            }
            KeyCode::Char('S') if can_sort => {
                let next = (sort_idx(self.sorting.mode()) + 1) % HELP_SORTS.len();
                Action::SetSortWithToast(sort_mode_at_idx(next))
            }
            KeyCode::Up | KeyCode::Down if view_steps_scale(view) => Action::StepScale {
                up: code == KeyCode::Up,
            },
            KeyCode::Up | KeyCode::Down
                if self.fullscreen_view == FullscreenView::Single && self.target_count == 1 =>
            {
                Action::StepHistory {
                    more: code == KeyCode::Up,
                }
            }
            // Older samples are on the left, so Left reaches further back.
            KeyCode::Left | KeyCode::Right if view_uses_span(view) => Action::StepSpan {
                longer: code == KeyCode::Left,
            },
            _ if has_targets => digit_view(code).map_or(Action::None, Action::EnterView),
            _ => Action::None,
        }
    }

    fn has_axis_picker(&self) -> bool {
        self.saver
            .as_ref()
            .is_some_and(|s| s.metric().is_some() || matches!(s, Screensaver::Scatter(_)))
    }
}
