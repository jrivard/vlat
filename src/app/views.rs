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

//! The views, and switching between them.

use std::io;

use super::screensaver::Screensaver;
use super::tui::{inline_height, term_size};
use super::App;
use crate::cli::ViewMode;
use crate::ui::VIEW_PICKER_ORDER;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FullscreenView {
    List,
    Single,
    Graph,
    Worm,
    Radar,
    Ekg,
    Bars,
    Cards,
    Pong,
    Bubble,
    Scatter,
}

impl FullscreenView {
    /// The view `--view` starts in.  Single needs exactly one target.
    pub fn at_startup(mode: &ViewMode, target_count: usize) -> Self {
        match mode {
            ViewMode::Worm => Self::Worm,
            ViewMode::Radar => Self::Radar,
            ViewMode::Ekg => Self::Ekg,
            ViewMode::Bars => Self::Bars,
            ViewMode::Cards => Self::Cards,
            ViewMode::Bubble => Self::Bubble,
            ViewMode::Scatter => Self::Scatter,
            ViewMode::Graph => Self::Graph,
            ViewMode::Single if target_count == 1 => Self::Single,
            ViewMode::List | ViewMode::Single => Self::List,
            ViewMode::Pong => Self::Pong,
        }
    }

    pub fn notice_label(&self) -> (&'static str, &'static str) {
        match self {
            FullscreenView::List => ("list", "one line per target, no graph"),
            FullscreenView::Single => ("single", "detailed view for one target"),
            FullscreenView::Graph => ("graph", "fullscreen area graph"),
            FullscreenView::Worm => ("worm", "worm screensaver"),
            FullscreenView::Radar => ("radar", "radar sweep"),
            FullscreenView::Ekg => ("ekg", "EKG monitor"),
            FullscreenView::Bars => ("bars", "vertical bar chart"),
            FullscreenView::Cards => ("cards", "grid of per-target panels"),
            FullscreenView::Pong => ("pong", "pong"),
            FullscreenView::Bubble => ("bubble", "floating latency bubbles"),
            FullscreenView::Scatter => ("scatter", "scatter plot: avg RTT vs loss (a: pick axes)"),
        }
    }
}

/// CLI name of a view.
pub fn view_cli_name(view: FullscreenView) -> &'static str {
    match view {
        FullscreenView::List => "list",
        FullscreenView::Single => "single",
        FullscreenView::Graph => "graph",
        FullscreenView::Worm => "worm",
        FullscreenView::Radar => "radar",
        FullscreenView::Ekg => "ekg",
        FullscreenView::Bars => "bars",
        FullscreenView::Cards => "cards",
        FullscreenView::Bubble => "bubble",
        FullscreenView::Scatter => "scatter",
        FullscreenView::Pong => "pong",
    }
}

/// A view's position in `VIEW_PICKER_ORDER`.
pub fn view_idx(view: FullscreenView) -> usize {
    let help_idx = match view {
        // List and single share the picker's merged slot (help_idx 10 - see
        // VIEW_PICKER_ORDER in ui/dialogs.rs), so both look it up the same way.
        FullscreenView::List => 10,
        FullscreenView::Single => 10,
        FullscreenView::Graph => 1,
        FullscreenView::Worm => 2,
        FullscreenView::Radar => 3,
        FullscreenView::Ekg => 4,
        FullscreenView::Bars => 5,
        FullscreenView::Cards => 6,
        FullscreenView::Bubble => 7,
        FullscreenView::Scatter => 8,
        FullscreenView::Pong => 9,
    };
    VIEW_PICKER_ORDER
        .iter()
        .position(|&i| i == help_idx)
        .unwrap_or(0)
}

impl App {
    /// Switch to a view by display id: 0=list, 1=fullscreen graph, 2=worm,
    /// 3=radar, 4=ekg, 5=bars, 6=cards, 7=bubble, 8=scatter, 9=pong, 10=single
    /// (the HELP_VIEWS order).
    ///
    /// The '1'..'9' hotkeys follow picker order instead (see VIEW_DISPLAY_ORDER):
    /// digit - 1 is a position in VIEW_DISPLAY_ORDER, which maps to this id. The
    /// '0' hotkey and the picker's merged compact slot both pass id 10, which
    /// means single (exactly one target) or list (otherwise).
    pub fn enter_view_id(&mut self, id: usize) -> io::Result<()> {
        match id {
            0 => self.enter_list(),
            1 => self.enter_graph(),
            2 => self.enter_screensaver(FullscreenView::Worm),
            3 => self.enter_screensaver(FullscreenView::Radar),
            4 => self.enter_screensaver(FullscreenView::Ekg),
            5 => self.enter_screensaver(FullscreenView::Bars),
            6 => self.enter_screensaver(FullscreenView::Cards),
            7 => self.enter_screensaver(FullscreenView::Bubble),
            8 => self.enter_screensaver(FullscreenView::Scatter),
            9 => self.enter_screensaver(FullscreenView::Pong),
            _ if self.states.len() == 1 => self.enter_single(),
            _ => self.enter_list(),
        }
    }

    /// Switch to the fullscreen graph: the only target's, or all of them.
    fn enter_graph(&mut self) -> io::Result<()> {
        self.fullscreen_view = FullscreenView::Graph;
        self.used_other_view = true;
        if self.states.len() == 1 {
            self.fullscreen_target = Some(0);
        } else {
            self.fullscreen_all = true;
        }
        self.close_all_views();
        self.tui.enter_alt_screen()
    }

    /// Switch to a screensaver view, with fresh state.  Going from one
    /// screensaver to another doesn't clear the terminal first: they repaint
    /// the whole frame, so clearing would only flicker.
    fn enter_screensaver(&mut self, new_view: FullscreenView) -> io::Result<()> {
        self.fullscreen_view = new_view;
        self.used_other_view = true;
        let from_other_screensaver =
            self.tui.in_alt_screen() && self.saver.as_ref().is_some_and(|s| s.view() != new_view);
        self.leave_graph();
        self.close_all_views();
        if !self.tui.in_alt_screen() {
            self.tui.enter_alt_screen()?;
        } else if !from_other_screensaver {
            self.tui.clear()?;
        }
        self.saver = Screensaver::new(new_view, &self.states, &self.args, term_size());
        Screensaver::sync_flags(self.saver.as_ref(), &mut self.args);
        Ok(())
    }

    /// Switch to the inline list view (one row per target, no graph).
    fn enter_list(&mut self) -> io::Result<()> {
        self.fullscreen_view = FullscreenView::List;
        self.used_other_view = true;
        self.leave_graph();
        self.close_all_views();
        self.args.list = true;
        self.tui
            .show_inline(inline_height(self.target_count, self.show_col_keys, 0))
    }

    /// Switch to the inline single-target view.  Only meaningful with exactly
    /// one target; callers must check that first.  Unlike list, it reserves
    /// rows for the scrolling per-return history.
    fn enter_single(&mut self) -> io::Result<()> {
        self.fullscreen_view = FullscreenView::Single;
        self.leave_graph();
        self.close_all_views();
        self.args.single = true;
        self.tui.show_inline(inline_height(
            self.target_count,
            self.show_col_keys,
            self.args.history_rows,
        ))
    }

    fn leave_graph(&mut self) {
        self.fullscreen_target = None;
        self.fullscreen_all = false;
        self.args.fullscreen = false;
    }

    /// Reset the screensaver, list and single state and flags; the caller then
    /// sets up the one view it's entering.
    fn close_all_views(&mut self) {
        self.saver = None;
        Screensaver::sync_flags(None, &mut self.args);
        self.args.list = false;
        self.args.single = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::HELP_VIEWS;
    use clap::ValueEnum;

    #[test]
    fn every_view_mode_starts_in_its_own_view() {
        for mode in ViewMode::value_variants() {
            let name = mode.to_possible_value().unwrap();
            let view = FullscreenView::at_startup(mode, 1);
            assert_eq!(view_cli_name(view), name.get_name());
            assert!(view_idx(view) < HELP_VIEWS.len());
        }
    }

    #[test]
    fn single_falls_back_to_list_unless_there_is_one_target() {
        for (n, view) in [
            (0, FullscreenView::List),
            (1, FullscreenView::Single),
            (2, FullscreenView::List),
        ] {
            assert_eq!(FullscreenView::at_startup(&ViewMode::Single, n), view);
        }
    }

    #[test]
    fn closing_views_clears_every_view_flag() {
        let mut app = App::for_test(&[], 2);
        let a = &mut app.args;
        (a.list, a.single, a.worm, a.fullscreen) = (true, true, true, true);
        (app.fullscreen_target, app.fullscreen_all) = (Some(0), true);

        app.close_all_views();
        let a = &app.args;
        assert!(!(a.list || a.single || a.worm));
        assert!(a.fullscreen && app.fullscreen_all, "left to leave_graph");

        app.leave_graph();
        assert!(!app.args.fullscreen && !app.fullscreen_all);
        assert_eq!(app.fullscreen_target, None);
    }
}
