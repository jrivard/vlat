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

//! The terminal: raw mode, the ratatui viewport, and switching between the
//! inline view (drawn in the normal screen) and the alternate screen.
//!
//! A viewport can't be resized in place, so every change replaces the ratatui
//! `Terminal`.  The order matters: the old one must be dropped first (dropping
//! it writes a show-cursor escape), then the cursor moved and the old content
//! erased, and only then the new one opened, because an inline viewport anchors
//! itself at wherever the cursor is.  `terminal` is an `Option` so the old one
//! can be dropped at the right moment; assigning over it would drop it last.

use std::io::{self, Stdout, Write};

use crossterm::{
    cursor, execute,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend, CompletedFrame, Frame, Terminal, TerminalOptions, Viewport,
};

/// Discard any keystrokes still queued in the console's input buffer (e.g. the
/// Enter that launched vlat) before the raw-mode event loop starts reading -
/// otherwise they surface as the app's first "keypress" immediately on start.
#[cfg(target_os = "windows")]
fn flush_console_input() {
    use windows_sys::Win32::System::Console::{
        FlushConsoleInputBuffer, GetStdHandle, STD_INPUT_HANDLE,
    };
    unsafe {
        let h = GetStdHandle(STD_INPUT_HANDLE);
        let _ = FlushConsoleInputBuffer(h);
    }
}

#[cfg(not(target_os = "windows"))]
fn flush_console_input() {}

pub fn term_size() -> (u16, u16) {
    terminal::size().unwrap_or((80, 24))
}

/// Height of the list/single inline view.  Only a lone target has history
/// rows; list view has none, so it passes 0.
pub fn inline_height(n_targets: usize, col_keys: bool, history_rows: u16) -> u16 {
    let history = if n_targets == 1 { history_rows } else { 0 };
    n_targets as u16 + if col_keys { 2 } else { 0 } + history
}

/// How many rows above the cursor the old inline content can take up once the
/// terminal has re-wrapped it from `old_w` to `new_w` columns.
fn wrapped_rows(viewport_h: u16, old_w: u16, new_w: u16, cursor_row: u16) -> u16 {
    let wrap_factor = u32::from(old_w.max(1)).div_ceil(u32::from(new_w.max(1)));
    (u32::from(viewport_h) * wrap_factor).min(u32::from(cursor_row)) as u16
}

/// Move up `rows` and erase from there to the end of the screen.
fn erase_rows_above(rows: u16) -> io::Result<()> {
    if rows > 0 {
        let mut out = io::stdout();
        write!(out, "\x1b[{rows}A\x1b[J")?;
        out.flush()?;
    }
    Ok(())
}

pub struct Tui {
    /// `None` only while being replaced, and after `close`.
    terminal: Option<Terminal<CrosstermBackend<Stdout>>>,
    /// Height of the inline viewport; on the alternate screen, the last one.
    viewport_h: u16,
    /// Minimum inline height while a dialog is open.
    min_dialog_h: u16,
    in_alt_screen: bool,
    /// Width at the last resize, to work out how far old content wrapped.
    last_w: u16,
}

impl Tui {
    /// Enter raw mode and open the first viewport.  Alternate-screen views
    /// leave the main screen (and the user's cursor position) untouched.
    pub fn start(alt_screen: bool, viewport_h: u16, min_dialog_h: u16) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        flush_console_input();
        let mut tui = Self {
            terminal: None,
            viewport_h,
            min_dialog_h,
            in_alt_screen: false,
            last_w: term_size().0,
        };
        if alt_screen {
            tui.open_alt_screen()?;
        } else {
            tui.open(Viewport::Inline(viewport_h))?;
        }
        Ok(tui)
    }

    pub fn in_alt_screen(&self) -> bool {
        self.in_alt_screen
    }

    pub fn viewport_h(&self) -> u16 {
        self.viewport_h
    }

    pub fn draw(&mut self, render: impl FnOnce(&mut Frame)) -> io::Result<CompletedFrame<'_>> {
        self.terminal().draw(render)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.terminal().clear()
    }

    /// Switch to a fullscreen viewport on the alternate screen.
    pub fn enter_alt_screen(&mut self) -> io::Result<()> {
        // Entering saves the cursor position; leaving restores it, so put it
        // at the top of the inline view for `show_inline` to clear from.
        let top = self.viewport_top();
        let _ = execute!(io::stdout(), cursor::MoveTo(0, top));
        self.close();
        self.open_alt_screen()
    }

    /// Switch to an inline viewport of `height` rows, leaving the alternate
    /// screen if it's active.
    pub fn show_inline(&mut self, height: u16) -> io::Result<()> {
        let was_alt = self.in_alt_screen;
        // Both of these need the old terminal, so they come before dropping it.
        let top = self.viewport_top();
        if was_alt {
            let _ = execute!(io::stdout(), LeaveAlternateScreen);
            self.set_alt_screen(false);
        }
        self.viewport_h = height;
        self.close();
        if was_alt {
            // Leaving restored the cursor to where it was on entry (the inline
            // view's top row) - clear from there down.
            let _ = execute!(io::stdout(), Clear(ClearType::FromCursorDown));
        } else {
            let _ = execute!(
                io::stdout(),
                cursor::MoveTo(0, top),
                Clear(ClearType::FromCursorDown)
            );
        }
        self.open(Viewport::Inline(height))?;
        self.clear()
    }

    /// Change the inline viewport's height, if it's showing and differs.
    pub fn resize_inline(&mut self, height: u16) -> io::Result<()> {
        if self.in_alt_screen || height == self.viewport_h {
            return Ok(());
        }
        self.show_inline(height)
    }

    /// Grow the inline viewport to fit a dialog of `needed` rows.  It's never
    /// shrunk back afterwards, so this scrolls the screen at most a few times.
    /// Does nothing on the alternate screen, where dialogs always have room.
    pub fn ensure_dialog_space(&mut self, needed: u16) -> io::Result<()> {
        let needed = needed.max(self.min_dialog_h);
        if self.in_alt_screen || needed <= self.viewport_h {
            return Ok(());
        }
        let old_h = std::mem::replace(&mut self.viewport_h, needed);
        self.close();
        erase_rows_above(old_h)?;
        self.open(Viewport::Inline(needed))?;
        self.clear()
    }

    /// Clean up after the terminal was resized to `new_w` columns.  The caller
    /// must redraw.
    pub fn handle_resize(&mut self, new_w: u16) -> io::Result<()> {
        if self.in_alt_screen {
            let _ = self.clear();
        } else {
            // When the terminal gets narrower, the old inline lines wrap,
            // leaving orphaned duplicates above ratatui's next draw position.
            // Erase every row they could have wrapped into, then start fresh.
            let (_, cursor_row) = cursor::position().unwrap_or((0, self.viewport_h));
            erase_rows_above(wrapped_rows(
                self.viewport_h,
                self.last_w,
                new_w,
                cursor_row,
            ))?;
            self.close();
            self.open(Viewport::Inline(self.viewport_h))?;
        }
        self.last_w = new_w;
        Ok(())
    }

    /// Drop the ratatui terminal, which shows the cursor again.  Raw mode and
    /// the alternate screen are left as they are.  Nothing can be drawn after.
    pub fn close(&mut self) {
        drop(self.terminal.take());
    }

    fn terminal(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        self.terminal.as_mut().expect("terminal is open")
    }

    /// The viewport's top row on screen.
    fn viewport_top(&mut self) -> u16 {
        self.terminal().get_frame().area().y
    }

    /// Open a new terminal; any old one must already be closed.
    fn open(&mut self, viewport: Viewport) -> io::Result<()> {
        debug_assert!(self.terminal.is_none(), "close the old terminal first");
        let backend = CrosstermBackend::new(io::stdout());
        self.terminal = Some(Terminal::with_options(
            backend,
            TerminalOptions { viewport },
        )?);
        Ok(())
    }

    fn open_alt_screen(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnterAlternateScreen)?;
        self.set_alt_screen(true);
        self.open(Viewport::Fullscreen)?;
        self.clear()
    }

    /// Record the active screen, here and for the signal handler.
    fn set_alt_screen(&mut self, on: bool) {
        self.in_alt_screen = on;
        crate::signals::set_alt_screen(on);
    }
}

#[cfg(test)]
impl Tui {
    /// A `Tui` with no terminal, as if on the alternate screen, where dialogs
    /// don't need room made for them.  Anything that does need one panics.
    pub fn detached() -> Self {
        Self {
            terminal: None,
            viewport_h: 0,
            min_dialog_h: 0,
            in_alt_screen: true,
            last_w: 80,
        }
    }

    /// Like `detached`, but as if showing an inline view.
    pub fn detached_inline(viewport_h: u16) -> Self {
        Self {
            viewport_h,
            in_alt_screen: false,
            ..Self::detached()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_height_counts_targets_keys_and_single_target_history() {
        assert_eq!(inline_height(1, false, 0), 1);
        assert_eq!(inline_height(1, true, 0), 3);
        assert_eq!(inline_height(1, true, 5), 8);
        assert_eq!(inline_height(4, true, 5), 6, "no history for several");
    }

    #[test]
    fn wrapped_rows_covers_rewrapped_content_up_to_the_cursor() {
        assert_eq!(wrapped_rows(5, 100, 100, 50), 5, "same width");
        assert_eq!(wrapped_rows(5, 100, 200, 50), 5, "wider never wraps");
        assert_eq!(wrapped_rows(5, 100, 99, 50), 10, "any narrower can wrap");
        assert_eq!(wrapped_rows(5, 100, 50, 50), 10);
        assert_eq!(wrapped_rows(5, 100, 33, 50), 20);
        assert_eq!(wrapped_rows(5, 100, 50, 7), 7, "stops at the screen top");
    }

    #[test]
    fn wrapped_rows_survives_extreme_sizes() {
        assert_eq!(wrapped_rows(5, 0, 0, 50), 5);
        assert_eq!(wrapped_rows(u16::MAX, u16::MAX, 1, u16::MAX), u16::MAX);
    }
}
