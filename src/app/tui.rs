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
//! it writes a show-cursor escape), then the old content erased, and only then
//! the new one opened, because an inline viewport anchors itself at wherever
//! the cursor is.  Between draws, the cursor is kept at the start of the inline
//! view's top row (see `park_cursor`).  `terminal` is an `Option` so the old one
//! can be dropped at the right moment; assigning over it would drop it last.

use std::io::{self, Stdout};
use std::time::{Duration, Instant};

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

/// Height of the inline list view: a row per target, under the column-key
/// legend if it's on.
pub fn inline_height(n_targets: usize, col_keys: bool) -> u16 {
    n_targets as u16 + if col_keys { 2 } else { 0 }
}

/// Height of the inline single view: its history rows above the name/status,
/// stats and recent-trend rows.  The column-key legend never shows there, so
/// whether it's on makes no difference.
pub fn single_height(history_rows: u16) -> u16 {
    3 + history_rows
}

/// How long the terminal size must stay the same before an inline view is
/// redrawn after a resize.  tmux passes resizes on at most every 250 ms, but
/// rewraps its screen straight away: anything drawn in between goes in the
/// wrong place.
const RESIZE_SETTLE: Duration = Duration::from_millis(300);

/// Put the hidden cursor at the start of an inline view's top row, `top`.
/// Everything that opens or draws an inline view does this, so that's always
/// where the cursor is.
///
/// Terminals that rewrap lines on a resize move the cursor along with the
/// text, so it still marks where the view starts afterwards, however far its
/// lines have wrapped (see `Tui::finish_resize`).  This writes to stdout
/// directly, so ratatui's record of the cursor position goes stale; only its
/// own resize uses that, which `Tui::finish_resize` keeps from running.
fn park_cursor(top: u16) -> io::Result<()> {
    execute!(io::stdout(), cursor::MoveTo(0, top))
}

pub struct Tui {
    /// `None` only while being replaced, and after `close`.
    terminal: Option<Terminal<CrosstermBackend<Stdout>>>,
    /// Height of the inline viewport; on the alternate screen, the last one.
    viewport_h: u16,
    /// Minimum inline height while a dialog is open.
    min_dialog_h: u16,
    in_alt_screen: bool,
    /// The terminal size when last checked.
    size: (u16, u16),
    /// When the last resize not yet dealt with was noticed.
    resized_at: Option<Instant>,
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
            size: term_size(),
            resized_at: None,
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

    /// Record that the terminal was resized.  The size alone doesn't show
    /// this: it may have been changed and changed back.
    pub fn note_resize(&mut self) {
        self.resized_at = Some(Instant::now());
    }

    /// Whether a resize hasn't been dealt with yet.
    pub fn resize_pending(&self) -> bool {
        self.resized_at.is_some()
    }

    /// Like `resize_pending`, but first checks the size, as a resize can come
    /// before its event.
    pub fn check_resize(&mut self) -> bool {
        let size = term_size();
        if size != self.size {
            self.size = size;
            self.note_resize();
        }
        self.resize_pending()
    }

    /// Whether a pending resize can be dealt with.  An inline view waits until
    /// the size has stopped changing, e.g. while a window edge is dragged:
    /// redrawing moves the cursor, so a resize that comes in the middle of a
    /// redraw leaves the old view's rewrapped lines behind.
    pub fn resize_settled(&mut self) -> bool {
        self.check_resize();
        self.in_alt_screen
            || self
                .resized_at
                .is_some_and(|t| t.elapsed() >= RESIZE_SETTLE)
    }

    /// Deal with a pending resize.  Until then, nothing must be drawn: ratatui
    /// would deal with it itself, and its inline resize clears the whole
    /// screen when the terminal gets narrower.
    pub fn finish_resize(&mut self) -> io::Result<()> {
        if !self.check_resize() {
            return Ok(());
        }
        self.resized_at = None;
        if self.in_alt_screen {
            let _ = self.clear();
            return Ok(());
        }
        // Clear from the parked cursor: everything the view's lines wrapped
        // into is below it.  Never count rows up from the cursor instead: how
        // far the lines wrapped depends on the terminal.
        self.show_inline(self.viewport_h)
    }

    /// Draw a frame.  Any resize must have been dealt with (see
    /// `finish_resize`).  An inline view then parks the cursor at its
    /// top-left corner (see `park_cursor`).
    pub fn draw(&mut self, render: impl FnOnce(&mut Frame)) -> io::Result<CompletedFrame<'_>> {
        let in_alt_screen = self.in_alt_screen;
        let frame = self
            .terminal
            .as_mut()
            .expect("terminal is open")
            .draw(render)?;
        if !in_alt_screen {
            park_cursor(frame.buffer.area.y)?;
        }
        Ok(frame)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.terminal().clear()
    }

    /// Switch to a fullscreen viewport on the alternate screen.
    pub fn enter_alt_screen(&mut self) -> io::Result<()> {
        // Entering saves the cursor position and leaving restores it, so
        // `show_inline` clears from the inline view's top row.
        self.close();
        self.open_alt_screen()
    }

    /// Switch to an inline viewport of `height` rows, leaving the alternate
    /// screen if it's active.
    pub fn show_inline(&mut self, height: u16) -> io::Result<()> {
        if self.in_alt_screen {
            // This needs the old terminal, so it comes before dropping it.
            let _ = execute!(io::stdout(), LeaveAlternateScreen);
            self.set_alt_screen(false);
        }
        self.viewport_h = height;
        self.close();
        // The cursor is at the start of the old inline view's top row: it was
        // parked there, or leaving the alternate screen restored it there.
        let _ = execute!(io::stdout(), Clear(ClearType::FromCursorDown));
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
        self.show_inline(needed)
    }

    /// Drop the ratatui terminal, showing the cursor again.  Raw mode and the
    /// alternate screen are left as they are.  Nothing can be drawn after.
    ///
    /// If the cursor can't be shown, the terminal has gone (e.g. it was
    /// closed), so the ratatui terminal is forgotten instead: dropping it would
    /// try again and then print to stderr, which panics if that has gone too.
    pub fn close(&mut self) {
        if let Some(mut terminal) = self.terminal.take() {
            if terminal.show_cursor().is_ok() {
                drop(terminal);
            } else {
                std::mem::forget(terminal);
            }
        }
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
        let inline = matches!(viewport, Viewport::Inline(_));
        let backend = CrosstermBackend::new(io::stdout());
        self.terminal = Some(Terminal::with_options(
            backend,
            TerminalOptions { viewport },
        )?);
        // Opening an inline view leaves the cursor on its bottom row, and a
        // resize can come before the first draw.
        if inline {
            let top = self.viewport_top();
            park_cursor(top)?;
        }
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

impl Drop for Tui {
    fn drop(&mut self) {
        self.close();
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
            size: term_size(),
            resized_at: None,
        }
    }

    /// Like `detached`, but as if showing an inline view.
    pub fn detached_inline(viewport_h: u16) -> Self {
        let mut tui = Self::detached();
        tui.viewport_h = viewport_h;
        tui.in_alt_screen = false;
        tui
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_height_counts_targets_and_keys() {
        assert_eq!(inline_height(1, false), 1);
        assert_eq!(inline_height(4, true), 6);
    }

    #[test]
    fn single_height_counts_history_and_matches_the_old_default() {
        assert_eq!(single_height(0), 3);
        assert_eq!(single_height(5), 8);
    }

    #[test]
    fn inline_views_wait_for_a_resize_to_settle() {
        let mut tui = Tui::detached_inline(5);
        assert!(!tui.check_resize());
        tui.note_resize();
        assert!(tui.resize_pending());
        assert!(!tui.resize_settled(), "too soon");
        tui.resized_at = Instant::now().checked_sub(RESIZE_SETTLE);
        assert!(tui.resize_settled());
    }

    #[test]
    fn the_alternate_screen_does_not_wait_for_a_resize_to_settle() {
        let mut tui = Tui::detached();
        tui.note_resize();
        assert!(tui.resize_settled());
    }
}
