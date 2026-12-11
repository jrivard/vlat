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

//! Keyboard handling.
//!
//! Each key becomes an `Action`.  An open dialog turns it into one with a
//! function that can change only the dialog's own state (its cursor or text);
//! with no dialog open, `normal_key` does it.  `App::apply` then carries out
//! the action, with the dialog no longer borrowed, so it's free to replace it.

mod actions;
mod dialogs;
mod help;
mod normal;
mod pickers;

use std::io;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use super::events::Flow;
use super::screensaver::Screensaver;
use super::App;
use crate::cli::{OutputFormat, SortMode};
use crate::ui::dialogs::PickerOutcome;
use crate::ui::{explain_max_scroll, DialogMode};
use crate::ui::{HELP_THEMES, VIEW_DISPLAY_ORDER};

/// What a key asks the app to do.  Where the same action behaves differently
/// depending on where it came from, it says how.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    None,
    /// Close the dialog.
    Close,
    Quit,

    // Views, by display id (see `enter_view_id`).
    EnterView(usize),
    EnterViewWithToast(usize),
    /// Enter a view with the view picker still open.
    PreviewView(usize),
    /// Enter a view and close the view picker.
    PickView(usize),
    /// Enter a view with the main menu still open.
    MenuEnterView(usize),

    SetSort(SortMode),
    SetSortWithToast(SortMode),
    ReverseSort,

    // Themes, by position in HELP_THEMES.
    PreviewTheme(usize),
    /// Set the theme, flashing its name, without a toast.
    SetTheme(usize),

    SetScale(PickerOutcome<f64>),
    SetSpan(PickerOutcome<u64>),
    SetWindow(PickerOutcome<u64>),
    StepScale {
        up: bool,
    },
    StepSpan {
        longer: bool,
    },
    /// Step the scale or span from the main menu: no toast, as the menu
    /// shows the new value.
    MenuStepScale {
        up: bool,
    },
    MenuStepSpan {
        longer: bool,
    },
    /// Show one more, or one fewer, row of single view's history.
    StepHistory {
        more: bool,
    },

    /// Set whether an identity column (mode, name, port, addr, resolve) shows.
    SetIdentityColumn(usize, bool),
    /// Toggle a stat column: the base stats, then EXTRA_STAT_ALL.
    ToggleStatColumn(usize),
    /// Save what's selected in the save-defaults dialog.
    WriteDefaults,
    StartLogging {
        path: String,
        format: OutputFormat,
    },
    StopLogging,
    /// Stop logging, or ask for a filename to start.
    ToggleLogging,

    ToggleColKeys {
        /// Resize the inline view to fit.
        resize: bool,
    },
    ToggleHeaders,
    /// Flip ASCII mode, with a toast.
    ToggleAscii,
    ToggleFreezeWithToast {
        make_room: bool,
    },
    RefreshDns,

    OpenAbout,
    /// The metric or axis picker, depending on the view.
    OpenAxisPicker,
    OpenColumns,
    OpenExplain {
        make_room: bool,
    },
    OpenHelp,
    OpenSaveDefaults,
    OpenScalePicker,
    OpenSortPicker,
    OpenSpanPicker,
    OpenThemePicker,
    OpenViewPicker,
    OpenWindowPicker,
    /// Without a toast: the help menu stays open and shows the new state.
    ToggleFreeze,
    OpenFilenameInput(OutputFormat),
}

impl App {
    /// Handle a key or a terminal resize.
    pub fn on_terminal_event(&mut self, event: Option<io::Result<Event>>) -> io::Result<Flow> {
        match event {
            // The main loop deals with it, once the size has settled.
            Some(Ok(Event::Resize(..))) => {
                self.tui.note_resize();
                Ok(Flow::Redraw)
            }
            Some(Ok(Event::Key(key))) if key.kind != KeyEventKind::Release => {
                self.on_key(key.code, key.modifiers)
            }
            _ => Ok(Flow::Idle),
        }
    }

    /// Every key repaints, unless it quits.
    fn on_key(&mut self, mut code: KeyCode, mods: KeyModifiers) -> io::Result<Flow> {
        // Ctrl-C / Ctrl-Q always quit, keeping the current view on screen with
        // the summary printed below it.  This comes before any dialog or view
        // gets the key, so that none of them, however new, can swallow it.
        if mods.contains(KeyModifiers::CONTROL)
            && matches!(code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            self.keep_display = true;
            return Ok(Flow::Quit);
        }
        // Any key clears a toast, and is then handled as if it wasn't there.
        if self.dialog.is_toast() {
            self.dialog = DialogMode::None;
        }
        // Shift-T cycles the theme from anywhere but text entry, where it's
        // just a letter.  Dialogs still get a key, but one that means nothing,
        // so those that any key closes do close.
        if code == KeyCode::Char('T') && !matches!(self.dialog, DialogMode::FilenameInput { .. }) {
            self.cycle_theme();
            code = KeyCode::Null;
        }
        let action = self.key_action(code, mods);
        self.apply(action)
    }

    /// What a key means right now.  Changes nothing outside the open dialog,
    /// except that the axis and metric pickers apply selections directly.
    fn key_action(&mut self, code: KeyCode, mods: KeyModifiers) -> Action {
        match &mut self.dialog {
            // Undocumented.
            DialogMode::None
                if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('a') =>
            {
                Action::ToggleAscii
            }
            DialogMode::None => self.normal_key(code),
            DialogMode::Warning { .. } | DialogMode::About { .. } => Action::Close,
            DialogMode::Help { cursor, .. } => help::HelpKeys {
                cursor,
                view: self.fullscreen_view,
                n_targets: self.states.len(),
                has_headers: self.tui.in_alt_screen() || self.saver.is_some(),
                logging: self.output_file.is_some(),
                sort: self.sorting.mode(),
                theme: self.args.theme.name,
            }
            .key(code),
            DialogMode::Explain { scroll } => {
                let max = explain_max_scroll(self.args.ascii, self.tui.viewport_h());
                dialogs::explain_key(scroll, max, code)
            }
            DialogMode::FilenameInput { format, input } => {
                dialogs::filename_key(format, input, code, mods)
            }
            DialogMode::StatColumnToggle { cursor, identity } => {
                dialogs::columns_key(cursor, identity, code)
            }
            DialogMode::SaveDefaults(d) => dialogs::save_defaults_key(d, code),
            DialogMode::ViewPicker { cursor } => pickers::view_key(cursor, code),
            DialogMode::SortPicker { cursor } => pickers::sort_key(cursor, code),
            DialogMode::ThemePicker { cursor } => pickers::theme_key(cursor, code),
            // These two close if their view has gone.
            DialogMode::AxisPicker { cursor, field } => {
                match self.saver.as_mut().and_then(Screensaver::scatter_mut) {
                    Some(scatter) => pickers::axis_key(cursor, field, scatter, code),
                    None => Action::Close,
                }
            }
            DialogMode::MetricPicker { cursor } => {
                match self.saver.as_mut().filter(|s| s.metric().is_some()) {
                    Some(saver) => pickers::metric_key(cursor, saver, code),
                    None => Action::Close,
                }
            }
            DialogMode::ScalePicker(picker) => Action::SetScale(picker.handle_key(code)),
            DialogMode::SpanPicker(picker) => Action::SetSpan(picker.handle_key(code)),
            DialogMode::WindowPicker(picker) => Action::SetWindow(picker.handle_key(code)),
            // `on_key` has already cleared these.
            DialogMode::FreezeNotice { .. }
            | DialogMode::SortNotice { .. }
            | DialogMode::ThemeNotice { .. }
            | DialogMode::AxisNotice { .. }
            | DialogMode::ViewNotice { .. }
            | DialogMode::AsciiNotice { .. }
            | DialogMode::DnsNotice { .. } => Action::None,
        }
    }
}

/// The view (by display id) a digit key means.  '1'..'9' follow the order the
/// view picker shows; '0' is its list/single row.
fn digit_view(code: KeyCode) -> Option<usize> {
    match code {
        KeyCode::Char('0') => Some(10),
        KeyCode::Char(ch @ '1'..='9') => {
            let pos = ch as usize - '1' as usize;
            Some(VIEW_DISPLAY_ORDER.get(pos).copied().unwrap_or(0))
        }
        _ => None,
    }
}

/// A theme's position in HELP_THEMES; the first if it isn't one of them.
fn theme_idx(name: &str) -> usize {
    HELP_THEMES.iter().position(|&n| n == name).unwrap_or(0)
}

/// Move `cursor` through `len` rows, stopping at either end, if `code` is
/// Up/k or Down/j.  Returns whether it was one of those.
fn move_cursor(cursor: &mut usize, len: usize, code: KeyCode) -> bool {
    *cursor = match code {
        KeyCode::Up | KeyCode::Char('k') => cursor.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => (*cursor + 1).min(len.saturating_sub(1)),
        _ => return false,
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ViewMode;
    use crossterm::event::{KeyEvent, KeyEventState};
    use std::time::Instant;

    fn flow(app: &mut App, code: KeyCode) -> Flow {
        app.on_key(code, KeyModifiers::NONE).unwrap()
    }

    /// Press a key that doesn't quit.
    fn press(app: &mut App, code: KeyCode) {
        assert_eq!(flow(app, code), Flow::Redraw);
    }

    fn warning() -> DialogMode {
        DialogMode::Warning {
            dismiss_at: Instant::now(),
            message: String::new(),
        }
    }

    fn filename() -> DialogMode {
        DialogMode::FilenameInput {
            format: OutputFormat::Csv,
            input: String::new(),
        }
    }

    fn is_open(app: &App) -> bool {
        !matches!(app.dialog, DialogMode::None)
    }

    fn menu_cursor(app: &App) -> Option<crate::ui::HelpItem> {
        match app.dialog {
            DialogMode::Help { cursor, .. } => Some(cursor),
            _ => None,
        }
    }

    #[test]
    fn what_the_menu_opens_returns_to_it_and_it_remembers_its_row() {
        use crate::ui::HelpItem;
        let mut app = App::for_test(&[], 2);
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(menu_cursor(&app), Some(HelpItem::ViewMenu));
        press(&mut app, KeyCode::Char('t'));
        assert!(matches!(app.dialog, DialogMode::ThemePicker { .. }));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            menu_cursor(&app),
            Some(HelpItem::ThemeMenu),
            "back after Enter"
        );
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Esc);
        assert_eq!(
            menu_cursor(&app),
            Some(HelpItem::SetWindow),
            "back after Esc"
        );
        press(&mut app, KeyCode::Esc);
        assert!(!is_open(&app));
        // Opened from the normal view, a picker closes back to it.
        press(&mut app, KeyCode::Char('t'));
        press(&mut app, KeyCode::Esc);
        assert!(!is_open(&app));
        // The menu opens on the row it was left on.
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(menu_cursor(&app), Some(HelpItem::SetWindow));
    }

    #[test]
    fn re_resolving_says_so_and_closes_the_menu() {
        use crate::ui::dialogs::DnsLookup;
        let mut app = App::for_test(&[], 2);
        press(&mut app, KeyCode::Char('r'));
        assert!(matches!(
            app.dialog,
            DialogMode::DnsNotice {
                lookup: DnsLookup::Hosts(_),
                ..
            }
        ));
        press(&mut app, KeyCode::Null);
        // From the menu, by its key or Enter on its row (up from Quit past
        // Explain and Save as defaults).
        for keys in [
            &[KeyCode::Char('r')][..],
            &[
                KeyCode::End,
                KeyCode::Up,
                KeyCode::Up,
                KeyCode::Up,
                KeyCode::Enter,
            ],
        ] {
            press(&mut app, KeyCode::Char('h'));
            for &k in keys {
                press(&mut app, k);
            }
            assert!(
                matches!(app.dialog, DialogMode::DnsNotice { .. }),
                "{keys:?}"
            );
            // Any key clears it, and the menu doesn't come back.
            press(&mut app, KeyCode::Null);
            assert!(!is_open(&app), "{keys:?}");
        }
    }

    #[test]
    fn re_resolving_when_turned_off_says_that() {
        use crate::ui::dialogs::DnsLookup;
        let mut app = App::for_test(&["--no-dns-refresh"], 2);
        press(&mut app, KeyCode::Char('r'));
        assert!(matches!(
            app.dialog,
            DialogMode::DnsNotice {
                lookup: DnsLookup::Off,
                ..
            }
        ));
    }

    #[test]
    fn ctrl_c_and_ctrl_q_quit_from_any_dialog() {
        for key in ['c', 'q'] {
            for dialog in [
                DialogMode::None,
                filename(),
                DialogMode::Explain { scroll: 0 },
                DialogMode::ThemePicker { cursor: 0 },
            ] {
                let mut app = App::for_test(&[], 1);
                app.dialog = dialog;
                let flow = app.on_key(KeyCode::Char(key), KeyModifiers::CONTROL);
                assert_eq!(flow.unwrap(), Flow::Quit);
                assert!(app.keep_display);
            }
        }
    }

    #[test]
    fn plain_q_and_esc_quit_only_with_no_dialog_open() {
        for code in [KeyCode::Char('q'), KeyCode::Esc] {
            let mut app = App::for_test(&[], 1);
            app.dialog = DialogMode::Explain { scroll: 0 };
            press(&mut app, code);
            assert!(!is_open(&app));
            assert_eq!(flow(&mut app, code), Flow::Quit);
            assert!(!app.keep_display);
        }
    }

    #[test]
    fn ctrl_a_toggles_ascii_with_a_toast() {
        let mut app = App::for_test(&[], 1);
        let was = app.args.ascii;
        let flow = app.on_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(flow.unwrap(), Flow::Redraw);
        assert_eq!(app.args.ascii, !was);
        assert!(
            matches!(app.dialog, DialogMode::AsciiNotice { now_ascii, .. } if now_ascii == !was)
        );
        let flow = app.on_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(flow.unwrap(), Flow::Redraw);
        assert_eq!(app.args.ascii, was);
    }

    #[test]
    fn ctrl_a_does_nothing_with_a_dialog_open() {
        let mut app = App::for_test(&[], 1);
        app.dialog = DialogMode::Explain { scroll: 0 };
        let was = app.args.ascii;
        let flow = app.on_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(flow.unwrap(), Flow::Redraw);
        assert_eq!(app.args.ascii, was);
        assert!(matches!(app.dialog, DialogMode::Explain { .. }));
    }

    #[test]
    fn keys_go_straight_through_toasts() {
        let mut app = App::for_test(&[], 1);
        press(&mut app, KeyCode::Char(' '));
        assert!(matches!(app.dialog, DialogMode::FreezeNotice { .. }));
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(app.dialog, DialogMode::Explain { .. }));
    }

    #[test]
    fn shift_t_cycles_the_theme_everywhere_but_text_entry() {
        let shift_t = KeyCode::Char('T');
        let mut app = App::for_test(&[], 1);
        let first = app.args.theme.name;
        press(&mut app, shift_t);
        assert!(matches!(app.dialog, DialogMode::ThemeNotice { .. }));
        assert_ne!(app.args.theme.name, first);
        assert!(app.args.theme_changed.is_some());

        // It doesn't replace a dialog with its toast...
        let second = app.args.theme.name;
        app.dialog = DialogMode::Explain { scroll: 0 };
        press(&mut app, shift_t);
        assert!(matches!(app.dialog, DialogMode::Explain { .. }));
        assert_ne!(app.args.theme.name, second);

        // ...but still counts as a key to those that close on any key.
        app.dialog = warning();
        press(&mut app, shift_t);
        assert!(!is_open(&app));

        let before = app.args.theme.name;
        app.dialog = filename();
        press(&mut app, shift_t);
        assert!(matches!(&app.dialog, DialogMode::FilenameInput { input, .. } if input == "T"));
        assert_eq!(app.args.theme.name, before);
    }

    #[test]
    fn previewing_a_theme_does_not_mark_it_changed() {
        let mut app = App::for_test(&[], 1);
        press(&mut app, KeyCode::Char('t'));
        let before = app.args.theme.name;
        press(&mut app, KeyCode::Down);
        assert_ne!(app.args.theme.name, before);
        assert_eq!(app.args.theme_changed, None);
        assert!(matches!(app.dialog, DialogMode::ThemePicker { .. }));
    }

    #[test]
    fn only_presses_and_repeats_count_as_keys() {
        for (kind, flow) in [
            (KeyEventKind::Press, Flow::Quit),
            (KeyEventKind::Repeat, Flow::Quit),
            (KeyEventKind::Release, Flow::Idle),
        ] {
            let mut app = App::for_test(&[], 1);
            let key = KeyEvent {
                code: KeyCode::Char('q'),
                modifiers: KeyModifiers::NONE,
                kind,
                state: KeyEventState::NONE,
            };
            let event = Some(Ok(Event::Key(key)));
            assert_eq!(app.on_terminal_event(event).unwrap(), flow, "{kind:?}");
        }
        let mut app = App::for_test(&[], 1);
        assert_eq!(app.on_terminal_event(None).unwrap(), Flow::Idle);
        let focus = Some(Ok(Event::FocusGained));
        assert_eq!(app.on_terminal_event(focus).unwrap(), Flow::Idle);
    }

    #[test]
    fn axis_and_metric_pickers_close_if_their_view_is_gone() {
        for dialog in [
            DialogMode::MetricPicker { cursor: 0 },
            DialogMode::AxisPicker {
                cursor: 0,
                field: crate::ui::AxisField::X,
            },
        ] {
            let mut app = App::for_test(&[], 1);
            app.dialog = dialog;
            press(&mut app, KeyCode::Down);
            assert!(!is_open(&app));
        }
    }

    #[test]
    fn normal_keys_depend_on_the_view_and_targets() {
        let key = |view, n, code| {
            let mut app = App::for_test(&[], n);
            app.fullscreen_view = view;
            app.normal_key(code)
        };
        use ViewMode::{Cards, Graph, List, Single};
        let (up, left) = (KeyCode::Up, KeyCode::Left);
        assert_eq!(key(Graph, 1, up), Action::StepScale { up: true });
        assert_eq!(key(Single, 1, up), Action::StepHistory { more: true });
        assert_eq!(key(List, 2, up), Action::None);
        assert_eq!(key(Graph, 1, left), Action::StepSpan { longer: true });
        assert_eq!(key(List, 1, left), Action::None);

        let ch = KeyCode::Char;
        assert_eq!(key(List, 1, ch('y')), Action::OpenScalePicker);
        assert_eq!(key(Cards, 1, ch('y')), Action::None);
        assert_eq!(key(List, 1, ch('s')), Action::None);
        assert_eq!(key(List, 2, ch('s')), Action::OpenSortPicker);
        assert_eq!(key(List, 1, ch('a')), Action::None);
        assert_eq!(key(List, 1, ch('0')), Action::EnterView(10));
        assert_eq!(key(List, 0, ch('0')), Action::None);
    }

    #[test]
    fn normal_mode_makes_room_where_help_does_not() {
        let mut app = App::for_test(&[], 1);
        app.fullscreen_view = ViewMode::List;
        for (ch, action) in [
            ('e', Action::OpenExplain { make_room: true }),
            ('k', Action::ToggleColKeys { resize: true }),
            (' ', Action::ToggleFreezeWithToast { make_room: true }),
        ] {
            assert_eq!(app.normal_key(KeyCode::Char(ch)), action);
        }
    }

    #[test]
    fn k_does_nothing_in_single_view() {
        let mut app = App::for_test(&[], 1);
        app.fullscreen_view = ViewMode::Single;
        assert_eq!(app.normal_key(KeyCode::Char('k')), Action::None);
    }
}
