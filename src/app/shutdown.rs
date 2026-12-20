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

//! Shutting down: save, draw one last frame, hand the terminal back, and print
//! the summary.

use std::io::{self, Write};

use crossterm::{
    cursor::{self, MoveTo},
    execute,
    terminal::{self, Clear, ClearType, LeaveAlternateScreen},
};
use ratatui::buffer::Buffer;

use super::summary::{
    buffer_content_rows, dump_buffer_ansi, print_summary, summary_width, SummaryOpts,
    SummaryTargets,
};
use super::summary_json::print_json;
use super::App;
use crate::cli::ViewMode;
use crate::signals::Signal;
use crate::ui::DialogMode;

/// What to do with what's on screen, so that the summary prints in the right
/// place.
///
/// Inline cleanup goes by rows on screen, never by rows up from the cursor:
/// drawing leaves the cursor anywhere in the view, so that would also erase
/// what's above it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cleanup {
    /// Inline: clear from this row down, and print there.
    ClearFrom(u16),
    /// Inline: leave the view on screen, and print from this row.
    KeepAbove(u16),
    /// Leave the alternate screen, which restores the main screen and where
    /// its cursor was.
    LeaveAlt(MainScreen),
    Nothing,
}

/// What to do with the main screen after leaving the alternate one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MainScreen {
    /// Replace it with the final frame.
    ShowFinalFrame,
    /// Clear from the cursor down.  It's where the inline view's top row was,
    /// or where it was when vlat started if it started in a screensaver.
    ClearBelow,
    /// Started in the graph: what was there before is already back.
    Keep,
}

impl App {
    /// Shut down after the main loop ends.  Returns the exit code.
    ///
    /// The caller should exit the process without dropping anything.
    pub fn shutdown(&mut self) -> io::Result<i32> {
        // From here on a signal (e.g. a second Ctrl-C from `timeout`) exits
        // immediately.
        crate::signals::release();

        self.apply_updates();
        // Save first, so the run can be restarted from the moment it ended.
        let session_saved = self.save_session();
        self.save_summary_json(false);
        self.probes.stop();

        if self.headless {
            self.print_summary_json()?;
            self.print_session_notice();
            self.stats.log("stats (final)");
            crate::logfile::write("vlat stopped");
            return Ok(self.exit_signal.map_or(0, |s| s.exit_code()));
        }

        // The terminal is usually gone: restore what we can, print nothing.
        if let Some(sig @ Signal::Hup) = self.exit_signal {
            self.tui.close();
            crate::signals::restore_terminal();
            crate::logfile::write("vlat stopped (terminal hung up)");
            return Ok(sig.exit_code());
        }
        // Likewise if the terminal failed, which a hangup usually explains.
        if let Some(err) = &self.terminal_error {
            self.tui.close();
            crate::signals::restore_terminal();
            crate::logfile::write("vlat stopped (terminal failed)");
            if let Some(sig) = self.exit_signal {
                return Ok(sig.exit_code());
            }
            // Not with eprintln!, which panics if stderr has gone too.
            let _ = writeln!(io::stderr(), "vlat: {err}");
            return Ok(1);
        }

        // Draw the view once more without any dialog, for `Cleanup` to keep or
        // measure.  This MUST use the main loop's renderer, which handles every
        // view and the frozen display.  A separate version here once handled
        // only list and graph, so Ctrl-C in any other view kept a *list* frame.
        self.dialog = DialogMode::None;
        self.tui.finish_resize()?;
        let final_frame = self.render()?.buffer.clone();
        let cleanup = self.cleanup(&final_frame);

        self.tui.close();
        terminal::disable_raw_mode()?;
        cleanup.run(&final_frame);
        if self.args.summary_json_to_stdout() {
            self.print_summary_json()?;
        } else {
            self.print_exit_summary(session_saved);
        }
        self.print_session_notice();

        self.stats.log("stats (final)");
        crate::logfile::write("vlat stopped, cya on the flip side");
        Ok(self.exit_signal.map_or(0, |s| s.exit_code()))
    }

    /// Whether the run never left single view.  If so, its summary takes the
    /// view's place (or goes right below it, with `keep_display`), rather than
    /// following a blank line.  Single view is always inline.
    ///
    /// This doesn't affect which summary is printed: that only depends on the
    /// number of targets (see `print_summary`).
    fn single_view_only(&self) -> bool {
        self.fullscreen_view == ViewMode::Single && !self.used_other_view
    }

    fn cleanup(&self, final_frame: &Buffer) -> Cleanup {
        // The buffer's area is where the viewport is on screen.
        let top = final_frame.area.y;
        // The row below the view.  `viewport_h` would leave a gap: the viewport
        // grows when a dialog opens and never shrinks back.  So measure what
        // was drawn, unless that's nothing.
        let below_view = || match buffer_content_rows(final_frame) {
            0 => top + self.tui.viewport_h(),
            rows => top + rows,
        };

        // Where a row has scrolled off, this is only approximate: nothing can
        // undo that.
        if self.single_view_only() {
            Cleanup::ClearFrom(if self.keep_display { below_view() } else { top })
        } else if self.tui.in_alt_screen() {
            Cleanup::LeaveAlt(if self.keep_display {
                MainScreen::ShowFinalFrame
            } else if self.args.fullscreen {
                MainScreen::Keep
            } else {
                MainScreen::ClearBelow
            })
        } else if self.tui.viewport_h() == 0 {
            Cleanup::Nothing
        } else if self.keep_display {
            Cleanup::KeepAbove(below_view())
        } else {
            Cleanup::ClearFrom(top)
        }
    }

    fn print_exit_summary(&self, session_saved: bool) {
        // Leave a blank line after whatever is still on screen.
        if !self.single_view_only() {
            println!();
        }
        let exec_cmds: Vec<String> = self
            .targets
            .iter()
            .map(|t| t.exec_cmd.to_string())
            .collect();
        let elapsed_ms = crate::session::epoch_ms().saturating_sub(self.session_ctx.started_at_ms);
        // Only point to the saved session if it really was saved.
        let more_cmd = if session_saved {
            self.session_ctx.summary_command()
        } else {
            None
        };
        print_summary(
            SummaryTargets {
                states: &self.states,
                mode_labels: &self.mode_labels,
                exec_cmds: &exec_cmds,
            },
            &self.args,
            elapsed_ms / 1000,
            &SummaryOpts {
                width: summary_width(),
                more_cmd: more_cmd.as_deref(),
            },
        );
    }

    /// The --summary-json snapshot, on stdout.
    fn print_summary_json(&self) -> io::Result<()> {
        print_json(&self.summary_json(false)?)
    }

    fn print_session_notice(&self) {
        if let Some(notice) = &*self.session_ctx.notice.borrow() {
            let _ = writeln!(io::stderr(), "vlat: {notice}");
        }
    }
}

impl Cleanup {
    /// Errors are ignored: there's nothing better to do than carry on.
    fn run(self, final_frame: &Buffer) {
        let mut out = io::stdout();
        // Drawing hides the cursor, and the process exits without running
        // destructors, so always show it again.
        let _ = execute!(out, cursor::Show);
        match self {
            Self::ClearFrom(row) => {
                let _ = execute!(out, MoveTo(0, row), Clear(ClearType::FromCursorDown));
            }
            Self::KeepAbove(row) => {
                let _ = execute!(out, MoveTo(0, row));
            }
            Self::LeaveAlt(main_screen) => {
                let _ = execute!(out, LeaveAlternateScreen);
                crate::signals::set_alt_screen(false);
                main_screen.restore(final_frame);
            }
            Self::Nothing => {}
        }
        let _ = out.flush();
    }
}

impl MainScreen {
    fn restore(self, final_frame: &Buffer) {
        let mut out = io::stdout();
        match self {
            Self::ShowFinalFrame => {
                let _ = execute!(out, Clear(ClearType::All), MoveTo(0, 0));
                dump_buffer_ansi(final_frame);
            }
            Self::ClearBelow => {
                let _ = execute!(out, Clear(ClearType::FromCursorDown));
            }
            Self::Keep => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tui::Tui;
    use ratatui::layout::Rect;

    const TOP: u16 = 7;
    /// Bigger than the view, as it is once a dialog has been open.
    const VIEWPORT_H: u16 = 20;

    /// A final frame with text in its first `rows` rows.
    fn frame(rows: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, TOP, 10, VIEWPORT_H));
        for y in TOP..TOP + rows {
            buf[(0, y)].set_symbol("x");
        }
        buf
    }

    fn inline_app(view: ViewMode, used_other_view: bool) -> App {
        let mut app = App::for_test(&[], 1);
        app.tui = Tui::detached_inline(VIEWPORT_H);
        app.fullscreen_view = view;
        app.used_other_view = used_other_view;
        app
    }

    #[test]
    fn single_view_is_replaced_by_its_summary_or_kept_above_it() {
        let mut app = inline_app(ViewMode::Single, false);
        assert_eq!(app.cleanup(&frame(3)), Cleanup::ClearFrom(TOP));
        app.keep_display = true;
        assert_eq!(app.cleanup(&frame(3)), Cleanup::ClearFrom(TOP + 3));
    }

    #[test]
    fn other_inline_views_are_cleared_from_their_top_row_or_kept() {
        for (view, used_other_view) in [
            (ViewMode::List, true),
            // Back in single view, after visiting another.
            (ViewMode::Single, true),
        ] {
            let mut app = inline_app(view, used_other_view);
            assert_eq!(app.cleanup(&frame(3)), Cleanup::ClearFrom(TOP));
            app.keep_display = true;
            assert_eq!(app.cleanup(&frame(3)), Cleanup::KeepAbove(TOP + 3));
        }
    }

    #[test]
    fn blank_frames_count_as_the_whole_viewport() {
        for (used_other_view, cleanup) in [
            (false, Cleanup::ClearFrom(TOP + VIEWPORT_H)),
            (true, Cleanup::KeepAbove(TOP + VIEWPORT_H)),
        ] {
            let mut app = inline_app(ViewMode::Single, used_other_view);
            app.keep_display = true;
            assert_eq!(app.cleanup(&frame(0)), cleanup);
        }
    }

    #[test]
    fn an_empty_viewport_needs_no_cleanup() {
        let mut app = inline_app(ViewMode::List, true);
        app.tui = Tui::detached_inline(0);
        for keep_display in [false, true] {
            app.keep_display = keep_display;
            assert_eq!(app.cleanup(&frame(0)), Cleanup::Nothing);
        }
    }

    #[test]
    fn alternate_screen_cleanup_depends_on_how_it_was_entered() {
        for (keep_display, started_in_graph, main_screen) in [
            (false, false, MainScreen::ClearBelow),
            (false, true, MainScreen::Keep),
            (true, false, MainScreen::ShowFinalFrame),
            (true, true, MainScreen::ShowFinalFrame),
        ] {
            let mut app = App::for_test(&[], 1);
            app.fullscreen_view = ViewMode::Graph;
            app.used_other_view = true;
            app.keep_display = keep_display;
            app.args.fullscreen = started_in_graph;
            assert_eq!(app.cleanup(&frame(3)), Cleanup::LeaveAlt(main_screen));
        }
    }
}
