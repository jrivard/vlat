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

//! The welcome dialog, shown when vlat starts with no targets: the saved
//! sessions to restart, and presets of well-known hosts to try.
//!
//! It's a menu like the main one ('h').  On a wide terminal a preview of the
//! selected row sits beside it; on a narrow one, Right opens the same details
//! in a dialog.

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, LeaveAlternateScreen};
use crossterm::{cursor, execute};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Padding, Paragraph},
    Frame,
};

use crate::app::tui::Tui;
use crate::cli::{SortMode, ThemeName};
use crate::session::{self, epoch_ms, SessionFile, TargetData};
use crate::ui::dialogs::{
    dialog_block, dialog_title_style, render_dialog_box_with_footer, render_scrolled_box, Focus,
    MenuStyles,
};
use crate::ui::labels::wrap_text;
use crate::ui::logo::LogoAnim;
use crate::ui::Theme;

// ── presets ──────────────────────────────────────────────────────────────────

/// A ready-made set of well-known targets.  Running one is the same as typing
/// its arguments: the defaults file and the user's own flags still apply.
#[derive(Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    /// What's in it, for the menu row.
    pub summary: &'static str,
    /// What it's good for, for the preview.
    pub about: &'static str,
    /// The --sort it starts with.
    pub sort: SortMode,
    pub targets: &'static [&'static str],
}

/// Only "Around the world" and "IPv4 vs IPv6" use ICMP, which needs privileges
/// a fresh install may not have.  Mail is on the submission port (587), as many
/// networks block 25.  Mail and time servers are probed less often: they may
/// limit clients that ask every second.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Web sites",
        summary: "HTTPS to eight big sites",
        about: "Are the big sites up, and how quickly do they answer?",
        sort: SortMode::Avg,
        targets: &[
            "https://www.google.com,label=Google",
            "https://www.cloudflare.com,label=Cloudflare",
            "https://github.com,label=GitHub",
            "https://www.wikipedia.org,label=Wikipedia",
            "https://www.amazon.com,label=Amazon",
            "https://www.apple.com,label=Apple",
            "https://www.microsoft.com,label=Microsoft",
            "https://www.linux.org,label=Linux.org",
        ],
    },
    Preset {
        name: "Internet check",
        summary: "DNS, web, mail and time",
        about: "Is it me or the internet? Checks a few well-known servers of each kind.",
        sort: SortMode::Avg,
        targets: &[
            "dns://1.1.1.1,label=Cloudflare DNS",
            "dns://9.9.9.9,label=Quad9 DNS",
            "https://github.com,label=GitHub HTTPS",
            "https://www.wikipedia.org,label=Wikipedia HTTPS",
            "smtp://smtp.gmail.com:587,interval=5s,label=Gmail SMTP",
            "smtp://smtp-mail.outlook.com:587,interval=5s,label=Outlook SMTP",
            "ntp://time.cloudflare.com,interval=5s,label=Cloudflare NTP",
            "ntp://time.google.com,interval=5s,label=Google NTP",
        ],
    },
    Preset {
        name: "Around the world",
        summary: "One city per continent",
        about: "How far away is everything? Pings a Vultr test server on six continents.",
        sort: SortMode::Avg,
        targets: &[
            "nj-us-ping.vultr.com:icmp,label=North America",
            "fra-de-ping.vultr.com:icmp,label=Europe",
            "sgp-ping.vultr.com:icmp,label=Asia",
            "syd-au-ping.vultr.com:icmp,label=Oceania",
            "sao-br-ping.vultr.com:icmp,label=South America",
            "jnb-za-ping.vultr.com:icmp,label=Africa",
        ],
    },
    Preset {
        name: "Public DNS",
        summary: "Over IPv4, IPv6 and TLS",
        about: "Which public DNS service answers fastest from here?",
        sort: SortMode::Avg,
        targets: &[
            "dns://1.1.1.1,label=Cloudflare",
            "dns://8.8.8.8,label=Google",
            "dns://9.9.9.9,label=Quad9",
            "dns://[2606:4700:4700::1111],label=Cloudflare v6",
            "dns://[2001:4860:4860::8888],label=Google v6",
            "dns://[2620:fe::fe],label=Quad9 v6",
            "tls://one.one.one.one:853,label=Cloudflare DoT",
            "tls://dns.google:853,label=Google DoT",
            "tls://dns.quad9.net:853,label=Quad9 DoT",
        ],
    },
    Preset {
        name: "IPv4 vs IPv6",
        summary: "Ping four sites over each",
        about: "Is IPv6 working here, and is it any slower? Pings the same sites over both.",
        // Keeps each site's pair together.
        sort: SortMode::None,
        targets: &[
            "www.google.com:icmp,ip=4,label=Google v4",
            "www.google.com:icmp,ip=6,label=Google v6",
            "www.cloudflare.com:icmp,ip=4,label=Cloudflare v4",
            "www.cloudflare.com:icmp,ip=6,label=Cloudflare v6",
            "www.wikipedia.org:icmp,ip=4,label=Wikipedia v4",
            "www.wikipedia.org:icmp,ip=6,label=Wikipedia v6",
            "www.linux.org:icmp,ip=4,label=Linux.org v4",
            "www.linux.org:icmp,ip=6,label=Linux.org v6",
        ],
    },
];

impl Preset {
    /// The settings a preset starts with, ahead of the user's own.
    fn settings(&self) -> Vec<String> {
        ["--view", "ekg", "--sort", self.sort.as_str()]
            .map(String::from)
            .into()
    }

    fn target_specs(&self) -> Vec<String> {
        self.targets.iter().map(|t| t.to_string()).collect()
    }

    /// The arguments to run it with.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = self.settings();
        argv.extend(self.target_specs());
        argv
    }

    fn command(&self) -> String {
        session::command_line(&[self.settings()], &self.target_specs())
    }
}

// ── state ────────────────────────────────────────────────────────────────────

/// What the user picked.
pub enum WelcomeChoice {
    /// Re-run the session (saved settings + targets, fresh probe data).
    Restart(PathBuf, SessionFile),
    /// Print the end-of-session summary and exit.
    Summary(PathBuf, SessionFile),
    Preset(&'static Preset),
}

/// A row the cursor can be on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    /// Index into `WelcomeState::sessions`.
    Session(usize),
    /// Index into `PRESETS`.
    Preset(usize),
    /// Delete the unnamed sessions (asks first).
    ClearHistory,
    Quit,
}

enum Row {
    Item(Item),
    Heading(&'static str),
    /// Stands in for items a section doesn't have.
    Text(&'static str),
    Blank,
}

/// Something to do with the selected row.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Start,
    Summary,
    Copy,
    Rename,
    Delete,
    Back,
}

impl Act {
    /// The details dialog's menu for a session.
    const SESSION: &'static [Act] = &[
        Act::Start,
        Act::Summary,
        Act::Copy,
        Act::Rename,
        Act::Delete,
        Act::Back,
    ];
    /// The details dialog's menu for a preset.
    const PRESET: &'static [Act] = &[Act::Start, Act::Copy, Act::Back];

    fn of(item: Item) -> &'static [Act] {
        match item {
            Item::Session(_) => Act::SESSION,
            Item::Preset(_) => Act::PRESET,
            Item::ClearHistory | Item::Quit => &[],
        }
    }

    /// Its label (with whether it opens a dialog) and key.
    fn label(self) -> (&'static str, bool, &'static str) {
        match self {
            Act::Start => ("Start", false, ""),
            Act::Summary => ("Print summary and exit", false, "s"),
            Act::Copy => ("Copy command", false, "c"),
            Act::Rename => ("Rename", true, "r"),
            Act::Delete => ("Delete", true, "d"),
            Act::Back => ("Back", false, "Esc"),
        }
    }
}

/// A dialog on top of everything else.
enum Popup {
    Rename(String),
    /// Asks before doing `ask`; `yes` while the cursor is on Confirm.
    Confirm {
        ask: Ask,
        yes: bool,
    },
    Keys,
}

/// What a confirm dialog asks about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Delete,
    ClearHistory,
}

impl Popup {
    /// Starts on Cancel: these can't be undone.
    fn confirm(ask: Ask) -> Self {
        Popup::Confirm { ask, yes: false }
    }
}

struct Flash {
    message: String,
    is_error: bool,
    shown_at: Instant,
}

/// After a key: keep going, or leave with this choice (None = quit).
enum Outcome {
    Stay,
    Exit(Option<Box<WelcomeChoice>>),
}

struct WelcomeState {
    /// Only for the dialog itself: the run settles its own theme.
    theme_name: ThemeName,
    theme: Theme,
    ascii: bool,
    logo: LogoAnim,
    /// Newest first.
    sessions: Vec<(PathBuf, SessionFile)>,
    /// Files of sessions that aren't listed; cleared along with the history.
    hidden: Vec<PathBuf>,
    cursor: Item,
    /// The cursor in the details dialog's menu, while it's open.
    details: Option<usize>,
    popup: Option<Popup>,
    flash: Option<Flash>,
    /// How far the menu is scrolled; settled when it's drawn.
    menu_scroll: Cell<u16>,
}

impl WelcomeState {
    fn new(theme_name: ThemeName, ascii: bool, mut sessions: Vec<(PathBuf, SessionFile)>) -> Self {
        let hidden = sessions
            .extract_if(.., |(_, s)| s.hidden)
            .map(|(path, _)| path)
            .collect();
        // The most recent named session, else the most recent, else a preset.
        let cursor = sessions
            .iter()
            .position(|(_, s)| s.name.is_some())
            .or((!sessions.is_empty()).then_some(0))
            .map_or(Item::Preset(0), Item::Session);
        Self {
            theme: theme_name.to_theme(),
            theme_name,
            ascii,
            logo: LogoAnim::new(),
            sessions,
            hidden,
            cursor,
            details: None,
            popup: None,
            flash: None,
            menu_scroll: Cell::new(0),
        }
    }

    /// How many sessions clearing the history deletes, of those listed.
    fn unnamed_count(&self) -> usize {
        let unnamed = self.sessions.iter().filter(|(_, s)| s.name.is_none());
        unnamed.count()
    }

    /// The menu: sessions, then presets (which go first when there are no
    /// sessions yet), then clear and quit.
    fn rows(&self) -> Vec<Row> {
        let (named, unnamed): (Vec<usize>, Vec<usize>) =
            (0..self.sessions.len()).partition(|&i| self.sessions[i].1.name.is_some());
        let session_row = |i| Row::Item(Item::Session(i));
        let section = |heading, items: Vec<Row>| {
            let mut rows = vec![Row::Blank, Row::Heading(heading)];
            rows.extend(items);
            rows
        };

        let mut rows = Vec::new();
        let presets = (0..PRESETS.len()).map(|i| Row::Item(Item::Preset(i)));
        let presets = section("Try one of these", presets.collect());
        let recent = if unnamed.is_empty() {
            vec![Row::Text("Nothing yet. Your runs will show up here.")]
        } else {
            unnamed.iter().copied().map(session_row).collect()
        };
        let recent = section("Recent", recent);
        if self.sessions.is_empty() {
            rows.extend(presets);
            rows.extend(recent);
        } else {
            if !named.is_empty() {
                let named = named.into_iter().map(session_row).collect();
                rows.extend(section("Your sessions", named));
            }
            rows.extend(recent);
            rows.extend(presets);
        }
        rows.push(Row::Blank);
        if !unnamed.is_empty() {
            rows.push(Row::Item(Item::ClearHistory));
        }
        rows.push(Row::Item(Item::Quit));
        rows
    }

    /// The rows the cursor can be on, in order.
    fn items(&self) -> Vec<Item> {
        self.rows()
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) => Some(*i),
                _ => None,
            })
            .collect()
    }

    fn session(&self) -> Option<&(PathBuf, SessionFile)> {
        match self.cursor {
            Item::Session(i) => self.sessions.get(i),
            _ => None,
        }
    }

    /// The command the selected row would run.
    fn command(&self) -> Option<String> {
        match self.cursor {
            Item::Session(i) => Some(session::restart_command(&self.sessions[i].1)),
            Item::Preset(i) => Some(PRESETS[i].command()),
            Item::ClearHistory | Item::Quit => None,
        }
    }

    /// What to call the selected row in a dialog title.
    fn title(&self) -> String {
        match self.cursor {
            Item::Session(i) => {
                let s = &self.sessions[i].1;
                s.name
                    .clone()
                    .unwrap_or_else(|| target_names(&s.targets).join(", "))
            }
            Item::Preset(i) => PRESETS[i].name.to_string(),
            Item::ClearHistory => "clear history".to_string(),
            Item::Quit => "quit".to_string(),
        }
    }

    fn ellipsis(&self) -> &'static str {
        if self.ascii {
            "..."
        } else {
            "\u{2026}"
        }
    }

    fn flash(&mut self, message: impl Into<String>, is_error: bool) {
        self.flash = Some(Flash {
            message: message.into(),
            is_error,
            shown_at: Instant::now(),
        });
    }

    // ── keys ─────────────────────────────────────────────────────────────────

    fn handle_key(&mut self, k: KeyEvent) -> Outcome {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return match k.code {
                KeyCode::Char('c') => Outcome::Exit(None),
                _ => Outcome::Stay,
            };
        }
        if let Some(popup) = self.popup.take() {
            self.popup_key(popup, k.code);
            return Outcome::Stay;
        }
        match k.code {
            KeyCode::Char('T') => {
                self.theme_name = ThemeName::cycle_next(self.theme.name);
                self.theme = self.theme_name.to_theme();
            }
            KeyCode::Char('?') => self.popup = Some(Popup::Keys),
            KeyCode::Char('s') => return self.act(Act::Summary),
            KeyCode::Char('c') => return self.act(Act::Copy),
            KeyCode::Char('r') => return self.act(Act::Rename),
            KeyCode::Char('d') | KeyCode::Delete => return self.act(Act::Delete),
            code => {
                return match self.details {
                    Some(sel) => self.details_key(sel, code),
                    None => self.menu_key(code),
                }
            }
        }
        Outcome::Stay
    }

    fn menu_key(&mut self, code: KeyCode) -> Outcome {
        let items = self.items();
        let pos = items.iter().position(|&i| i == self.cursor).unwrap_or(0);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = items[pos.saturating_sub(1)],
            KeyCode::Down | KeyCode::Char('j') => {
                self.cursor = items[(pos + 1).min(items.len() - 1)]
            }
            KeyCode::Home => self.cursor = items[0],
            KeyCode::End => self.cursor = items[items.len() - 1],
            KeyCode::Enter => return self.act(Act::Start),
            KeyCode::Char('x') if self.unnamed_count() > 0 => {
                self.popup = Some(Popup::confirm(Ask::ClearHistory))
            }
            KeyCode::Right | KeyCode::Char(' ') if !Act::of(self.cursor).is_empty() => {
                self.details = Some(0)
            }
            KeyCode::Char('q') | KeyCode::Esc => return Outcome::Exit(None),
            _ => {}
        }
        Outcome::Stay
    }

    fn details_key(&mut self, sel: usize, code: KeyCode) -> Outcome {
        let acts = Act::of(self.cursor);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.details = Some(sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => {
                self.details = Some((sel + 1).min(acts.len() - 1))
            }
            KeyCode::Enter | KeyCode::Char(' ') => return self.act(acts[sel]),
            KeyCode::Left | KeyCode::Char('q') | KeyCode::Esc => self.details = None,
            _ => {}
        }
        Outcome::Stay
    }

    fn act(&mut self, act: Act) -> Outcome {
        let exit = |c| Outcome::Exit(Some(Box::new(c)));
        if self.cursor == Item::Quit {
            return match act {
                Act::Start => Outcome::Exit(None),
                _ => Outcome::Stay,
            };
        }
        if self.cursor == Item::ClearHistory {
            if act == Act::Start {
                self.popup = Some(Popup::confirm(Ask::ClearHistory));
            }
            return Outcome::Stay;
        }
        if !Act::of(self.cursor).contains(&act) {
            self.flash("only for saved sessions", true);
            return Outcome::Stay;
        }
        let session = self.session().cloned();
        match (act, self.cursor, session) {
            (Act::Start, _, Some((path, s))) => return exit(WelcomeChoice::Restart(path, s)),
            (Act::Start, Item::Preset(i), _) => return exit(WelcomeChoice::Preset(&PRESETS[i])),
            (Act::Summary, _, Some((path, s))) => return exit(WelcomeChoice::Summary(path, s)),
            (Act::Copy, ..) => {
                let copied = self
                    .command()
                    .is_some_and(|c| copy_to_clipboard(&c).is_ok());
                if copied {
                    self.flash("command copied to clipboard (OSC 52)", false);
                } else {
                    self.flash("clipboard copy failed", true);
                }
            }
            (Act::Rename, _, Some((_, s))) => {
                self.popup = Some(Popup::Rename(s.name.unwrap_or_default()))
            }
            (Act::Delete, ..) => self.popup = Some(Popup::confirm(Ask::Delete)),
            (Act::Back, ..) => self.details = None,
            _ => {}
        }
        Outcome::Stay
    }

    /// A key while `popup` is open; it stays open only if put back.
    fn popup_key(&mut self, popup: Popup, code: KeyCode) {
        match (popup, code) {
            (Popup::Rename(_), KeyCode::Esc) => {}
            (Popup::Rename(buf), KeyCode::Enter) => self.rename(buf.trim()),
            (Popup::Rename(mut buf), code) => {
                match code {
                    KeyCode::Backspace => {
                        buf.pop();
                    }
                    KeyCode::Char(c) => buf.push(c),
                    _ => {}
                }
                self.popup = Some(Popup::Rename(buf));
            }
            (Popup::Confirm { .. }, KeyCode::Char('q') | KeyCode::Esc) => {}
            (Popup::Confirm { ask, yes }, KeyCode::Enter | KeyCode::Char(' ')) => {
                match (yes, ask) {
                    (false, _) => {}
                    (true, Ask::Delete) => self.delete(),
                    (true, Ask::ClearHistory) => self.clear_history(),
                }
            }
            (Popup::Confirm { ask, yes }, code) => {
                let yes = match code {
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::Home => true,
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::End => false,
                    KeyCode::Tab | KeyCode::BackTab => !yes,
                    _ => yes,
                };
                self.popup = Some(Popup::Confirm { ask, yes });
            }
            (Popup::Keys, KeyCode::Char('?' | 'q') | KeyCode::Enter | KeyCode::Esc) => {}
            (popup, _) => self.popup = Some(popup),
        }
    }

    fn rename(&mut self, name: &str) {
        let Item::Session(i) = self.cursor else {
            return;
        };
        if name.is_empty() {
            return;
        }
        match session::rename_session(&mut self.sessions[i], name) {
            Ok(()) => self.flash(format!("renamed to '{name}'"), false),
            Err(e) => self.flash(e.to_string(), true),
        }
    }

    fn delete(&mut self) {
        let Item::Session(i) = self.cursor else {
            return;
        };
        if let Err(e) = remove_session_file(&self.sessions[i].0) {
            self.flash(format!("can't delete: {e}"), true);
            return;
        }
        // Stay on the same spot in the menu, not the same index: the menu
        // lists named sessions first.
        let pos = self.items().iter().position(|&it| it == self.cursor);
        self.sessions.remove(i);
        self.details = None;
        let items = self.items();
        self.cursor = items[pos.unwrap_or(0).min(items.len() - 1)];
        self.flash("session deleted", false);
    }

    /// Deletes every unnamed session, listed or not.  Any that can't be
    /// deleted stay listed.
    fn clear_history(&mut self) {
        let mut error = None;
        let mut keep = |path: &PathBuf| match remove_session_file(path) {
            Ok(()) => false,
            Err(e) => {
                error = Some(e);
                true
            }
        };
        self.sessions
            .retain(|(path, s)| s.name.is_some() || keep(path));
        self.hidden.retain(|path| keep(path));
        self.cursor = self.items()[0];
        match error {
            None => self.flash("session history cleared", false),
            Some(e) => self.flash(format!("can't delete: {e}"), true),
        }
    }
}

/// Removes a session's file; one that's already gone is fine.
fn remove_session_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

// ── event loop ───────────────────────────────────────────────────────────────

const FLASH_TIME: Duration = Duration::from_secs(3);

/// Runs the welcome dialog on the alternate screen, so what was in the terminal
/// is back once it closes.  Returns what was picked, or None if the user quit.
pub fn run_welcome(theme_name: ThemeName, ascii: bool) -> io::Result<Option<WelcomeChoice>> {
    let st = WelcomeState::new(theme_name, ascii, session::list_sessions());
    let choice = event_loop(st);
    // Even if that failed: the error has to be readable.
    let _ = terminal::disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, cursor::Show);
    crate::signals::set_alt_screen(false);
    choice
}

fn event_loop(mut st: WelcomeState) -> io::Result<Option<WelcomeChoice>> {
    let mut tui = Tui::start(true, 0, 0)?;
    loop {
        if st
            .flash
            .as_ref()
            .is_some_and(|f| f.shown_at.elapsed() >= FLASH_TIME)
        {
            st.flash = None;
        }
        st.logo.tick();

        tui.finish_resize()?;
        tui.draw(|f| {
            st.draw(f);
            if st.ascii {
                crate::ui::theme::square_corners(f);
            }
            crate::ui::output_colors::finish_frame(f, &st.theme);
        })?;

        // Wakes for the logo, and for a status message to expire.
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Resize(..) => tui.note_resize(),
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if let Outcome::Exit(choice) = st.handle_key(k) {
                    return Ok(choice.map(|c| *c));
                }
            }
            _ => {}
        }
    }
}

/// Copy `text` to the system clipboard via the OSC 52 escape sequence.
/// Supported by most modern terminals (xterm, kitty, WezTerm, iTerm2,
/// Windows Terminal, tmux with set-clipboard); silently ignored elsewhere.
fn copy_to_clipboard(text: &str) -> io::Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use std::io::Write;
    let mut out = io::stdout();
    write!(out, "\x1b]52;c;{}\x07", STANDARD.encode(text.as_bytes()))?;
    out.flush()
}

// ── drawing ──────────────────────────────────────────────────────────────────

/// The menu's width with the preview beside it, and without.
const MENU_MIN_W: u16 = 52;
const MENU_WIDE_MAX_W: u16 = 60;
const MENU_NARROW_MAX_W: u16 = 66;
const PREVIEW_MIN_W: u16 = 43;
const PREVIEW_MAX_W: u16 = 64;
/// Tall enough for most previews, however few rows the menu has.
const PREVIEW_MIN_H: u16 = 18;
/// The menu scrolls rather than take over a tall terminal.
const MENU_MAX_H: u16 = 24;
const DETAILS_MAX_W: u16 = 66;
const POPUP_W: u16 = 54;
/// Targets listed in the details dialog before "+N more".
const DETAILS_TARGETS: usize = 10;
/// Lines of the command shown in the preview; the details have all of it.
const PREVIEW_COMMAND_LINES: usize = 2;

const GREETING: &str = "Welcome to vlat. What would you like to watch?";
/// The tip under the menu, and the command it gives.
const TIP: (&str, &str) = ("Tip: name your own with  ", "vlat example.net 192.168.1.1");

/// Widths of the menu and, when there's room for it, the preview.
fn widths(area_w: u16) -> (u16, Option<u16>) {
    let avail = area_w.saturating_sub(4);
    if avail > MENU_MIN_W + PREVIEW_MIN_W {
        let menu = (avail / 2).clamp(MENU_MIN_W, MENU_WIDE_MAX_W);
        let preview = (avail - 1 - menu).min(PREVIEW_MAX_W);
        (menu, Some(preview))
    } else {
        (avail.min(MENU_NARROW_MAX_W), None)
    }
}

impl WelcomeState {
    /// Height of the menu's box (and the preview's).
    fn menu_h(&self, wide: bool) -> u16 {
        let min = if wide { PREVIEW_MIN_H } else { 0 };
        (self.rows().len() as u16 + 2).clamp(min, MENU_MAX_H)
    }

    /// The logo, greeting, menu and preview in the middle of the screen, with
    /// the status line right under them, and any open dialog on top.  A short
    /// screen does without the logo, then the greeting.
    fn draw(&self, f: &mut Frame) {
        let area = f.area();
        if area.height < 4 || area.width < 8 {
            return;
        }
        let (menu_w, preview_w) = widths(area.width);
        let ideal_h = self.menu_h(preview_w.is_some());
        // The greeting and a gap above the menu, the status line below it.
        let logo_h = match LogoAnim::HEIGHT {
            h if !self.ascii && area.height >= ideal_h + 3 + h => h,
            _ => 0,
        };
        let greeting_h = if area.height >= 12 { 2 } else { 0 };
        let menu_h = ideal_h.min(area.height - 1 - greeting_h);
        let top = area.y + (area.height - logo_h - greeting_h - menu_h - 1) / 2;
        if logo_h > 0 {
            let w = LogoAnim::WIDTH.min(area.width);
            let logo = Rect::new(area.x + (area.width - w) / 2, top, w, logo_h);
            self.logo.render(f, logo, &self.theme);
        }
        if greeting_h > 0 {
            let style = MenuStyles::new(self.ascii, &self.theme).label;
            let line = Line::styled(GREETING, style.add_modifier(Modifier::BOLD));
            let row = Rect::new(area.x, top + logo_h, area.width, 1);
            f.render_widget(Paragraph::new(line).centered(), row);
        }

        let y = top + logo_h + greeting_h;
        let total_w = menu_w + preview_w.map_or(0, |w| w + 1);
        let left = area.x + (area.width - total_w) / 2;
        self.draw_menu(f, Rect::new(left, y, menu_w, menu_h));
        if let Some(w) = preview_w {
            self.draw_preview(f, Rect::new(left + menu_w + 1, y, w, menu_h));
        }
        self.draw_status(f, Rect::new(left, y + menu_h, total_w, 1));

        if self.details.is_some() {
            self.draw_details(f, area);
        }
        if let Some(popup) = &self.popup {
            self.draw_popup(f, area, popup);
        }
    }

    fn draw_menu(&self, f: &mut Frame, area: Rect) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let inner_w = area.width.saturating_sub(2) as usize;
        let mut rows = self.rows();
        let visible = area.height.saturating_sub(2) as usize;
        if rows.len() > visible {
            // Better without the blank line at the top than scrolled.
            rows.remove(0);
        }
        // Clear and quit go at the very bottom, any spare room above them.
        let is_last_group = |r: &Row| matches!(r, Row::Item(Item::ClearHistory | Item::Quit));
        if let Some(at) = rows.iter().position(is_last_group) {
            let spare = visible.saturating_sub(rows.len());
            rows.splice(at..at, std::iter::repeat_with(|| Row::Blank).take(spare));
        }
        let name_w = self.name_w();
        let mut focus = Focus::line(0);
        let first = self.items()[0];
        let heading = Style::default()
            .fg(self.theme.dlg_help_title)
            .add_modifier(Modifier::BOLD);
        let mut body: Vec<Line<'static>> = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            body.push(match row {
                Row::Blank => Line::raw(""),
                Row::Heading(t) => Line::styled(format!("  {t}"), heading),
                Row::Text(t) => {
                    let text = trunc(t, inner_w.saturating_sub(6), self.ellipsis());
                    Line::styled(format!("    {text}"), st.dim)
                }
                Row::Item(item) => {
                    let is_sel = *item == self.cursor;
                    if is_sel {
                        let heading_above = i > 0 && matches!(rows[i - 1], Row::Heading(_));
                        let last = *item == Item::Quit;
                        focus = Focus::cursor(i, heading_above, *item == first, last);
                    }
                    self.item_line(*item, is_sel, inner_w, name_w, &st)
                }
            });
        }
        let footers: [&str; 2] = if self.ascii {
            [
                " Up/Dn move  Enter start  Right details  ? keys ",
                " Enter start  ? keys  Esc quit ",
            ]
        } else {
            [
                " \u{2191}\u{2193} move  \u{23ce} start  \u{2192} details  ? keys  Esc quit ",
                " \u{23ce} start  ? keys  Esc quit ",
            ]
        };
        let footer = footers
            .into_iter()
            .find(|t| t.chars().count() <= inner_w)
            .map(|t| Line::from(Span::styled(t, st.dim)));
        let version = concat!(" v", env!("CARGO_PKG_VERSION"), " ");
        let title = Line::styled(version, st.dim).right_aligned();
        let mut scroll = self.menu_scroll.get();
        render_scrolled_box(
            f,
            // The box is drawn 4 columns narrower than the area it's given.
            Rect::new(
                area.x.saturating_sub(2),
                area.y,
                area.width + 4,
                area.height,
            ),
            body,
            area.width,
            title,
            footer,
            focus,
            &mut scroll,
            &self.theme,
        );
        self.menu_scroll.set(scroll);
    }

    /// Width of the name column, shared by named sessions and presets.
    fn name_w(&self) -> usize {
        let names = self.sessions.iter().filter_map(|(_, s)| s.name.as_deref());
        names
            .chain(PRESETS.iter().map(|p| p.name))
            .map(|n| n.chars().count())
            .max()
            .unwrap_or(0)
            .min(20)
    }

    fn item_line(
        &self,
        item: Item,
        is_sel: bool,
        inner_w: usize,
        name_w: usize,
        st: &MenuStyles,
    ) -> Line<'static> {
        let dots = self.ellipsis();
        let (name, right) = match item {
            Item::Session(i) => {
                let s = &self.sessions[i].1;
                (s.name.clone(), age_str(s.saved_at_ms()))
            }
            Item::Preset(i) => (Some(PRESETS[i].name.to_string()), String::new()),
            Item::ClearHistory => (None, "x".to_string()),
            Item::Quit => (None, "q".to_string()),
        };
        let name = name.map_or(String::new(), |n| {
            format!("{:<name_w$}  ", trunc(&n, name_w, dots))
        });
        // Indented under its heading, the selection bar a column wider than
        // the text on both sides; and a gap before anything on the right.
        let right_w = right.chars().count();
        let gap = if right_w > 0 { 2 } else { 0 };
        let room = inner_w.saturating_sub(6 + name.chars().count() + right_w + gap);
        let text = match item {
            Item::Session(i) => fit_targets(&self.sessions[i].1.targets, room, dots),
            Item::Preset(i) => trunc(PRESETS[i].summary, room, dots),
            Item::ClearHistory => trunc(&format!("Clear history{dots}"), room, dots),
            Item::Quit => trunc("Quit", room, dots),
        };
        let pad = " ".repeat(room.saturating_sub(text.chars().count()) + gap);
        let sel = st.sel.patch(st.sel_bg);
        let (name_sty, text_sty, right_sty) = match item {
            _ if is_sel => (sel, sel, sel),
            Item::ClearHistory | Item::Quit => (st.dim, st.dim, st.dim),
            _ => (st.value, st.label, st.dim),
        };
        Line::from(vec![
            Span::raw("   "),
            Span::styled(format!(" {name}"), name_sty),
            Span::styled(format!("{text}{pad}"), text_sty),
            Span::styled(format!("{right} "), right_sty),
        ])
    }

    fn draw_preview(&self, f: &mut Frame, area: Rect) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let mut block = dialog_block(&self.theme).padding(Padding::new(1, 1, 1, 0));
        if self.cursor != Item::Quit {
            let room = area.width.saturating_sub(6) as usize;
            let title = trunc(&self.title(), room, self.ellipsis());
            block = block.title(Span::styled(
                format!(" {title} "),
                st.value.add_modifier(Modifier::BOLD),
            ));
        }
        let inner = block.inner(area);
        let (w, room) = (inner.width as usize, inner.height as usize);
        // As many targets as leave room for what's below them.
        let mut cap = room;
        let mut body = self.info_lines(w, cap, PREVIEW_COMMAND_LINES, &st);
        while body.len() > room && cap > 1 {
            cap -= 1;
            body = self.info_lines(w, cap, PREVIEW_COMMAND_LINES, &st);
        }
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(body).block(block), area);
    }

    /// What's known about the selected row, `w` wide, with at most
    /// `max_targets` of its targets and `max_cmd` lines of its command.
    fn info_lines(
        &self,
        w: usize,
        max_targets: usize,
        max_cmd: usize,
        st: &MenuStyles,
    ) -> Vec<Line<'static>> {
        let dots = self.ellipsis();
        let text_w = w.saturating_sub(2);
        let intro = match self.cursor {
            Item::Session(i) => {
                let at = self.sessions[i].1.saved_at_ms();
                let date = crate::logfile::format_epoch_secs(at / 1000);
                let date = date.trim_end_matches('Z').replace('T', " ");
                let date = &date[..date.len().saturating_sub(3)]; // drop :SS
                format!("Last run {} ({date} UTC).", age_str(at))
            }
            Item::Preset(i) => PRESETS[i].about.to_string(),
            Item::ClearHistory => self.clear_text().join(" "),
            Item::Quit => "See you next time.".to_string(),
        };
        let mut body: Vec<Line<'static>> = wrap_text(&intro, text_w.max(10))
            .iter()
            .map(|line| Line::styled(format!(" {line}"), st.label))
            .collect();
        if matches!(self.cursor, Item::ClearHistory | Item::Quit) {
            return body;
        }
        body.push(Line::raw(""));
        let total = match self.cursor {
            Item::Session(i) => {
                let s = &self.sessions[i].1;
                if s.target_data.is_empty() {
                    body.push(Line::from(Span::styled(" No replies recorded.", st.dim)));
                } else {
                    body.push(Line::from(Span::styled(stat_header(text_w), st.dim)));
                }
                for d in s.target_data.iter().take(max_targets) {
                    body.push(Line::from(Span::styled(
                        stat_line(d, text_w, dots),
                        st.label,
                    )));
                }
                s.target_data.len()
            }
            Item::Preset(i) => {
                let targets = PRESETS[i].targets;
                for t in targets.iter().take(max_targets) {
                    let host = t.split(',').next().unwrap_or(t);
                    let name = format!(" {:<16}", trunc(target_name(t), 15, dots));
                    let host = trunc(host, w.saturating_sub(18), dots);
                    body.push(Line::from(vec![
                        Span::styled(name, st.value),
                        Span::styled(host, st.label),
                    ]));
                }
                targets.len()
            }
            Item::ClearHistory | Item::Quit => 0,
        };
        if total > max_targets {
            let more = format!(" +{} more", total - max_targets);
            body.push(Line::from(Span::styled(more, st.dim)));
        }
        body.push(Line::raw(""));
        let cmd = format!("$ {}", self.command().unwrap_or_default());
        let cmd = wrap_text(&cmd, text_w.max(10));
        for (i, line) in cmd.iter().take(max_cmd).enumerate() {
            let cut = i + 1 == max_cmd && cmd.len() > max_cmd;
            let line = if cut {
                trunc(&format!("{line} {dots}"), text_w, dots)
            } else {
                line.clone()
            };
            body.push(Line::styled(format!(" {line}"), st.dim));
        }
        body
    }

    /// What clearing the history does.
    fn clear_text(&self) -> [String; 2] {
        let sessions = match self.unnamed_count() {
            1 => "the unnamed session".to_string(),
            n => format!("all {n} unnamed sessions"),
        };
        [
            format!("Deletes {sessions}."),
            "Named sessions are kept.".to_string(),
        ]
    }

    /// The line under the menu: a status message, or a tip.
    fn draw_status(&self, f: &mut Frame, area: Rect) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let room = area.width.saturating_sub(6) as usize;
        let line = match &self.flash {
            Some(fl) => {
                let error = Style::default().fg(self.theme.dlg_warning);
                let style = if fl.is_error { error } else { st.on };
                Line::styled(trunc(&fl.message, room, self.ellipsis()), style)
            }
            // Half a command is no help.
            None if TIP.0.len() + TIP.1.len() > room => return,
            None => Line::from(vec![
                Span::styled(TIP.0, st.dim),
                Span::styled(TIP.1, st.label),
            ]),
        };
        let area = Rect::new(area.x + 3, area.y, room as u16, 1);
        f.render_widget(Paragraph::new(line), area);
    }

    /// The details dialog's lines, `w` wide, and which one the cursor is on.
    fn details_body(&self, w: usize) -> (Vec<Line<'static>>, usize) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let mut body = self.info_lines(w, DETAILS_TARGETS, usize::MAX, &st);
        body.push(Line::raw(""));
        let mut sel_line = 0;
        for (i, act) in Act::of(self.cursor).iter().enumerate() {
            let (label, opens, key) = act.label();
            let dots = if opens { st.ellipsis } else { "" };
            let is_sel = self.details == Some(i);
            if is_sel {
                sel_line = body.len();
            }
            body.push(action_line(&format!("{label}{dots}"), key, is_sel, w, &st));
        }
        (body, sel_line)
    }

    fn draw_details(&self, f: &mut Frame, area: Rect) {
        let width = DETAILS_MAX_W.min(area.width.saturating_sub(4));
        let inner_w = width.saturating_sub(2) as usize;
        let (body, sel_line) = self.details_body(inner_w);
        let last = sel_line + 1 == body.len();
        let first = self.details == Some(0);
        let focus = Focus::cursor(sel_line, true, first && area.height > 12, last);
        let title = trunc(&self.title(), inner_w.saturating_sub(2), self.ellipsis());
        let title = Line::from(Span::styled(
            format!(" {title} "),
            dialog_title_style(&self.theme),
        ));
        render_dialog_box_with_footer(f, area, body, width, title, None, focus, &self.theme);
    }

    fn draw_popup(&self, f: &mut Frame, area: Rect, popup: &Popup) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let warn = Style::default().fg(self.theme.dlg_warning);
        let inner_w = POPUP_W.min(area.width.saturating_sub(4)).saturating_sub(2) as usize;
        let mut focus = Focus::line(0);
        let (title, footer, body) = match popup {
            Popup::Rename(buf) => {
                // The end of a long name, where the typing is.
                let skip = buf.chars().count().saturating_sub(POPUP_W as usize - 12);
                let tail: String = buf.chars().skip(skip).collect();
                let caret = if self.ascii { "_" } else { "\u{258f}" };
                let body = vec![Line::from(vec![
                    Span::styled(" Name: ", st.label),
                    Span::styled(tail, st.value),
                    Span::styled(caret, st.label),
                ])];
                (" rename session ", " Enter save  Esc cancel ", body)
            }
            Popup::Confirm { ask, yes } => {
                let (title, mut body) = match ask {
                    Ask::Delete => {
                        let what = trunc(&self.title(), POPUP_W as usize - 14, self.ellipsis());
                        let what = Line::styled(format!(" Delete '{what}'?"), warn);
                        (" delete session ", vec![what])
                    }
                    Ask::ClearHistory => {
                        let [what, kept] = self.clear_text();
                        let body = vec![
                            Line::styled(format!(" {what}"), warn),
                            Line::styled(format!(" {kept}"), st.label),
                        ];
                        (" clear history ", body)
                    }
                };
                body.push(Line::raw(""));
                focus = Focus::cursor(body.len() + usize::from(!yes), false, *yes, !yes);
                body.push(action_line("Confirm", "", *yes, inner_w, &st));
                body.push(action_line("Cancel", "Esc", !yes, inner_w, &st));
                let footer = if self.ascii {
                    " Up/Dn move  Enter select "
                } else {
                    " \u{2191}\u{2193} move  \u{23ce} select "
                };
                (title, footer, body)
            }
            Popup::Keys => {
                let keys = [
                    (
                        if self.ascii {
                            "Up/Dn, j/k"
                        } else {
                            "\u{2191}\u{2193}, j/k"
                        },
                        "move",
                    ),
                    ("Enter", "start the session or preset"),
                    (
                        if self.ascii {
                            "Right, Space"
                        } else {
                            "\u{2192}, Space"
                        },
                        "details",
                    ),
                    ("s", "print the session's summary and exit"),
                    ("c", "copy the command to the clipboard"),
                    ("r", "rename the session"),
                    ("d, Delete", "delete the session (asks first)"),
                    ("x", "clear the history (asks first)"),
                    ("Shift+T", "next theme"),
                    ("q, Esc", "close, or quit"),
                ];
                let body = keys
                    .iter()
                    .map(|(k, what)| {
                        Line::from(vec![
                            Span::styled(format!(" {k:<14}"), st.value),
                            Span::styled(*what, st.label),
                        ])
                    })
                    .collect();
                (" keys ", " Esc close ", body)
            }
        };
        let title = Line::from(Span::styled(title, dialog_title_style(&self.theme)));
        let footer = Line::from(Span::styled(footer, st.dim));
        render_dialog_box_with_footer(
            f,
            area,
            body,
            POPUP_W,
            title,
            Some(footer),
            focus,
            &self.theme,
        );
    }
}

/// A row of a dialog's action menu, `w` wide: its label, and its key on the right.
fn action_line(
    label: &str,
    key: &'static str,
    is_sel: bool,
    w: usize,
    st: &MenuStyles,
) -> Line<'static> {
    let pad = " ".repeat(w.saturating_sub(2 + label.chars().count() + key.len()));
    let (label_sty, key_sty) = if is_sel {
        (st.sel, st.sel)
    } else {
        (st.label, st.dim)
    };
    let line = Line::from(vec![
        Span::styled(format!(" {label}{pad}"), label_sty),
        Span::styled(format!("{key} "), key_sty),
    ]);
    if is_sel {
        line.style(st.sel_bg)
    } else {
        line
    }
}

// ── text ─────────────────────────────────────────────────────────────────────

/// `s` cut to at most `w` columns, ending in `ellipsis` if cut.
fn trunc(s: &str, w: usize, ellipsis: &str) -> String {
    if s.chars().count() <= w {
        return s.to_string();
    }
    let dots = ellipsis.chars().count();
    if w < dots {
        return s.chars().take(w).collect();
    }
    s.chars().take(w - dots).collect::<String>() + ellipsis
}

/// What to call a target: its label, or the spec without its overrides.
fn target_name(spec: &str) -> &str {
    let mut parts = spec.split(',');
    let base = parts.next().unwrap_or(spec);
    parts
        .filter_map(|p| p.trim().strip_prefix("label="))
        .rfind(|l| !l.is_empty())
        .unwrap_or(base)
}

fn target_names(specs: &[String]) -> Vec<&str> {
    specs.iter().map(|t| target_name(t)).collect()
}

/// As many target names as fit in `w` columns, then how many more there are.
fn fit_targets(specs: &[String], w: usize, ellipsis: &str) -> String {
    let names = target_names(specs);
    let all = names.join("  ");
    if all.chars().count() <= w {
        return all;
    }
    for shown in (1..names.len()).rev() {
        let text = format!("{}  +{}", names[..shown].join("  "), names.len() - shown);
        if text.chars().count() <= w {
            return text;
        }
    }
    let more = match names.len() {
        0 | 1 => String::new(),
        n => format!("  +{}", n - 1),
    };
    let first = names.first().copied().unwrap_or("");
    trunc(first, w.saturating_sub(more.len()), ellipsis) + &more
}

/// Compact age: "3m ago", "5h ago", "2d ago".
fn age_str(at_ms: u64) -> String {
    let secs = epoch_ms().saturating_sub(at_ms) / 1000;
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3_600 => format!("{}m ago", secs / 60),
        3_600..86_400 => format!("{}h ago", secs / 3_600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

/// A line of the stats table, `w` wide.  Jitter is left out of a narrow one,
/// to leave room for the target.
fn stats_row(w: usize, ellipsis: &str, cols: [&str; 5]) -> String {
    let [target, avg, loss, jitter, sent] = cols;
    let jitter = if w >= 52 {
        format!("{jitter:>9}")
    } else {
        String::new()
    };
    let stats = format!("{avg:>10}{loss:>8}{jitter}{sent:>8}");
    let name_w = w.saturating_sub(stats.chars().count());
    format!(" {:<name_w$}{stats}", trunc(target, name_w, ellipsis))
}

fn stat_header(w: usize) -> String {
    stats_row(w, "", ["target", "avg", "loss", "jitter", "sent"])
}

/// One saved target's lifetime stats, lined up with `stat_header`.
fn stat_line(d: &TargetData, w: usize, ellipsis: &str) -> String {
    let replies = d.total_sent.saturating_sub(d.drops as u64);
    let ms = |sum: f64, n: u64| match n {
        0 => "-".to_string(),
        n => format!("{:.1}ms", sum / n as f64),
    };
    let loss = match d.total_sent {
        0 => "-".to_string(),
        n => format!("{:.1}%", d.drops as f64 / n as f64 * 100.0),
    };
    let avg = ms(d.latency_sum, replies);
    let jitter = ms(d.jitter_sum, d.jitter_count);
    let sent = d.total_sent.to_string();
    stats_row(w, ellipsis, [&d.label, &avg, &loss, &jitter, &sent])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn sess(name: Option<&str>, targets: &[&str]) -> (PathBuf, SessionFile) {
        let file = SessionFile {
            version: session::SESSION_VERSION,
            name: name.map(String::from),
            hidden: false,
            started_at: crate::output::epoch_ms_to_iso(0),
            saved_at: crate::output::epoch_ms_to_iso(epoch_ms() - 7_300_000),
            targets: targets.iter().map(|t| t.to_string()).collect(),
            args: vec![vec!["--view".into(), "graph".into()]],
            extra_stats: vec![],
            single_stats: None,
            hidden_base_stats: vec![],
            column_vis: Default::default(),
            target_data: vec![],
        };
        (PathBuf::from("/nonexistent/vlat-test.json"), file)
    }

    fn state(sessions: Vec<(PathBuf, SessionFile)>) -> WelcomeState {
        WelcomeState::new(ThemeName::Default, false, sessions)
    }

    fn some_sessions() -> Vec<(PathBuf, SessionFile)> {
        vec![
            sess(None, &["8.8.8.8", "1.1.1.1"]),
            sess(Some("home"), &["192.168.1.1,label=router", "example.net"]),
        ]
    }

    fn press(st: &mut WelcomeState, code: KeyCode) -> Outcome {
        st.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn screen(st: &WelcomeState, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| {
            st.draw(f);
            if st.ascii {
                crate::ui::theme::square_corners(f);
            }
        })
        .unwrap();
        let buf = t.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn presets_parse_and_start_sorted_in_the_ekg_unless_told_otherwise() {
        use crate::cli::{Args, PingMode, ViewMode};
        use clap::Parser;
        for p in PRESETS {
            let mut argv = vec!["vlat".to_string()];
            argv.extend(p.argv());
            let args = Args::parse_from(&argv);
            assert!(args.view == ViewMode::Ekg && args.sort == p.sort);
            assert_eq!(args.targets.len(), p.targets.len());
            for t in &args.targets {
                let spec = crate::resolver::parse_target_spec(t, &args).unwrap();
                assert!(spec.overrides.label.is_some(), "{t}");
                let icmp = spec.mode == PingMode::Icmp;
                let pings = ["Around the world", "IPv4 vs IPv6"].contains(&p.name);
                assert_eq!(icmp, pings, "{t}");
            }
            argv.extend(["--view", "cards", "--sort", "name"].map(String::from));
            let args = Args::parse_from(&argv);
            assert!(args.view == ViewMode::Cards && args.sort == SortMode::Name);
        }
    }

    #[test]
    fn starts_on_the_latest_named_session_and_enter_restarts_it() {
        let mut st = state(some_sessions());
        assert_eq!(st.cursor, Item::Session(1));
        match press(&mut st, KeyCode::Enter) {
            Outcome::Exit(Some(c)) => {
                assert!(
                    matches!(*c, WelcomeChoice::Restart(_, s) if s.name.as_deref() == Some("home"))
                )
            }
            _ => panic!("didn't start"),
        }
    }

    #[test]
    fn cursor_steps_over_rules_and_stops_at_the_ends() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Up);
        assert_eq!(st.cursor, Item::Session(1));
        for want in [Item::Session(0), Item::Preset(0), Item::Preset(1)] {
            press(&mut st, KeyCode::Down);
            assert_eq!(st.cursor, want);
        }
        press(&mut st, KeyCode::End);
        press(&mut st, KeyCode::Down);
        assert_eq!(st.cursor, Item::Quit);
        assert!(matches!(
            press(&mut st, KeyCode::Enter),
            Outcome::Exit(None)
        ));
    }

    #[test]
    fn first_run_offers_only_presets() {
        let mut st = state(vec![]);
        assert_eq!(st.cursor, Item::Preset(0));
        let s = screen(&st, 80, 24);
        assert!(s.contains(GREETING) && s.contains(TIP.1), "{s}");
        let at = |text: &str| s.find(text).unwrap_or_else(|| panic!("no {text}: {s}"));
        assert!(at("Try one of these") < at("Nothing yet."), "{s}");
        assert!(!s.contains("Your sessions"), "{s}");
        for p in PRESETS {
            assert!(s.contains(p.name), "{s}");
        }
        assert!(matches!(
            press(&mut st, KeyCode::Enter),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::Preset(p) if p == &PRESETS[0])
        ));
    }

    #[test]
    fn hidden_sessions_are_not_listed() {
        let mut sessions = some_sessions();
        sessions[0].1.hidden = true;
        let st = state(sessions);
        assert_eq!(st.sessions.len(), 1);
        assert_eq!(st.sessions[0].1.name.as_deref(), Some("home"));
    }

    #[test]
    fn clearing_history_asks_first_and_keeps_named_sessions() {
        let dir = std::env::temp_dir().join(format!("vlat-test-clear-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut sessions = some_sessions();
        sessions.push(sess(None, &["9.9.9.9"]));
        sessions[2].1.hidden = true;
        let files: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.json"))).collect();
        for (s, file) in sessions.iter_mut().zip(&files) {
            std::fs::write(file, "{}").unwrap();
            s.0 = file.clone();
        }
        let left = || files.iter().map(|f| f.exists()).collect::<Vec<_>>();

        let mut st = state(sessions);
        st.cursor = Item::ClearHistory;
        press(&mut st, KeyCode::Enter);
        assert!(screen(&st, 80, 24).contains("Deletes the unnamed session."));
        // It starts on Cancel, and letters don't answer it.
        press(&mut st, KeyCode::Char('y'));
        assert!(st.popup.is_some());
        press(&mut st, KeyCode::Enter);
        assert!(st.popup.is_none());
        press(&mut st, KeyCode::Char('x'));
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Esc);
        assert!(st.popup.is_none());
        assert_eq!(left(), [true, true, true]);

        press(&mut st, KeyCode::Char('x'));
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Enter);
        assert_eq!(left(), [false, true, false], "only the named one stays");
        assert_eq!(st.cursor, Item::Session(0));
        assert!(
            !st.items().contains(&Item::ClearHistory),
            "nothing to clear"
        );
        press(&mut st, KeyCode::Char('x'));
        assert!(st.popup.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn preset_summaries_fit_the_narrowest_menu_with_a_preview() {
        let s = screen(&state(vec![]), 100, 30);
        for p in PRESETS {
            assert!(s.contains(p.summary), "{}: {s}", p.name);
        }
    }

    #[test]
    fn presets_cannot_be_renamed_deleted_or_summarized() {
        let mut st = state(vec![]);
        for key in ['r', 'd', 's'] {
            st.flash = None;
            assert!(matches!(press(&mut st, KeyCode::Char(key)), Outcome::Stay));
            assert!(st.popup.is_none() && st.flash.is_some(), "{key}");
        }
    }

    #[test]
    fn deleting_keeps_the_place_and_ends_on_the_presets() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Char('d'));
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Enter);
        assert_eq!(st.cursor, Item::Session(0));
        press(&mut st, KeyCode::Char('d'));
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Enter);
        assert_eq!(st.cursor, Item::Preset(0));
    }

    #[test]
    fn confirm_dialogs_show_both_choices_even_when_short() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Char('d'));
        for (w, h) in [(80, 24), (40, 12)] {
            let s = screen(&st, w, h);
            assert!(s.contains("Confirm") && s.contains("Cancel"), "{s}");
        }
    }

    #[test]
    fn letters_typed_in_a_name_are_not_commands() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Char('r'));
        for c in "Tdq?".chars() {
            press(&mut st, KeyCode::Char(c));
        }
        assert!(matches!(&st.popup, Some(Popup::Rename(b)) if b == "homeTdq?"));
        press(&mut st, KeyCode::Esc);
        assert!(st.popup.is_none());
    }

    #[test]
    fn preview_shows_only_when_there_is_room() {
        let st = state(some_sessions());
        let wide = screen(&st, 100, 30);
        assert!(wide.contains("No replies recorded."), "{wide}");
        let narrow = screen(&st, 80, 30);
        assert!(!narrow.contains("No replies recorded."), "{narrow}");
        for screen in [wide, narrow] {
            let at = |text: &str| {
                screen
                    .find(text)
                    .unwrap_or_else(|| panic!("no {text}: {screen}"))
            };
            assert!(at("Your sessions") < at("Recent") && at("Recent") < at("Try one"));
        }
    }

    #[test]
    fn every_size_draws_every_dialog() {
        for (w, h) in [
            (1, 1),
            (8, 4),
            (20, 6),
            (40, 10),
            (80, 24),
            (100, 12),
            (200, 60),
        ] {
            for item in [
                Item::Session(0),
                Item::Preset(0),
                Item::ClearHistory,
                Item::Quit,
            ] {
                let mut st = state(some_sessions());
                st.cursor = item;
                screen(&st, w, h);
                press(&mut st, KeyCode::Right);
                screen(&st, w, h);
                for popup in [
                    Popup::Keys,
                    Popup::confirm(Ask::Delete),
                    Popup::confirm(Ask::ClearHistory),
                    Popup::Rename("x".into()),
                ] {
                    st.popup = Some(popup);
                    screen(&st, w, h);
                }
            }
        }
    }

    #[test]
    fn ascii_mode_has_no_fancy_text() {
        let mut st = state(some_sessions());
        st.ascii = true;
        let s = screen(&st, 100, 30);
        assert!(
            s.chars().all(|c| c.is_ascii() || "┌┐└┘─│".contains(c)),
            "{s}"
        );
    }

    #[test]
    fn targets_collapse_to_a_count() {
        let t: Vec<String> = ["10.0.0.1", "10.0.0.2,label=b", "10.0.0.3"]
            .map(String::from)
            .into();
        assert_eq!(fit_targets(&t, 40, "…"), "10.0.0.1  b  10.0.0.3");
        assert_eq!(fit_targets(&t, 16, "…"), "10.0.0.1  b  +1");
        assert_eq!(fit_targets(&t, 12, "…"), "10.0.0.1  +2");
        assert_eq!(fit_targets(&t, 9, "…"), "10.0…  +2");
    }
}
