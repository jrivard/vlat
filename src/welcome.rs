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
//! runs to restart, and presets of well-known hosts to try.
//!
//! It's a menu like the main one ('h').  On a wide terminal a preview of the
//! selected row sits beside it.  Enter opens the row's dialog, but starts a
//! preset that has no saved runs, as its dialog would have nothing else.
//!
//! A row of "Named targets" or "Recent" is a list of targets with every saved run
//! of them, under its name if it has one.  Its dialog starts a new run, with the
//! latest one's settings, or lists them all to pick from.  A preset is such a row
//! too, under "Try one of these", but can't be given a name there.
//!
//! Every color here comes from the theme: the dialogs' own through `MenuStyles`
//! and the dialog helpers, and the stats' as the live views have them.

use std::cell::Cell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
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

use crate::app::{fmt_thousands, saved_target_state, tui::Tui};
use crate::cli::{SortMode, ThemeName};
use crate::constants::THEME_NOTICE_SECS;
use crate::session::{self, epoch_ms, SessionError, SessionFile, TargetData, TargetList};
use crate::types::Sample;
use crate::ui::dialogs::{
    dialog_block, dialog_section_rule, dialog_title_style, draw_theme_notice_dialog,
    render_dialog_box_with_footer, render_scrolled_box, Focus, MenuStyles,
};
use crate::ui::labels::wrap_text;
use crate::ui::logo::LogoAnim;
use crate::ui::status_text::format_elapsed;
use crate::ui::widgets::{recent_sparkline_spans, run_quality_span};
use crate::ui::{fmt_loss, run_quality_cell, QualityCell, Theme};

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
    fn settings(&self) -> [Vec<String>; 2] {
        let sort = self.sort.as_str();
        [["--view", "ekg"], ["--sort", sort]].map(|g| g.map(String::from).into())
    }

    fn target_specs(&self) -> Vec<String> {
        self.targets.iter().map(|t| t.to_string()).collect()
    }

    /// The arguments to run it with.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = self.settings().concat();
        argv.extend(self.target_specs());
        argv
    }

    fn target_key(&self) -> Vec<String> {
        session::target_key(&self.target_specs())
    }

    /// The preset with these targets, if any: index into `PRESETS`.
    fn find(key: &[String]) -> Option<usize> {
        PRESETS.iter().position(|p| p.target_key() == key)
    }

    /// Whether these are a preset's targets.
    pub fn has_key(key: &[String]) -> bool {
        Self::find(key).is_some()
    }
}

// ── state ────────────────────────────────────────────────────────────────────

/// What the user picked.
pub enum WelcomeChoice {
    /// Re-run it (saved settings + targets, fresh probe data).
    Restart(PathBuf, SessionFile),
    /// Print the end-of-session summary and exit; with its targets' name and
    /// the command that prints it, if there is one.
    Summary(PathBuf, SessionFile, Option<String>, Option<String>),
    /// Print everything recorded about it and exit; with its targets' name.
    FullStats(PathBuf, SessionFile, Option<String>),
    /// Print its summary as JSON and exit.
    SummaryJson(SessionFile),
    /// Run the targets of a name that has no saved runs.
    Targets(Vec<String>),
    /// Run a preset that has no saved runs.
    Preset(&'static Preset),
}

/// A row the cursor can be on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    /// A list of targets and its runs: index into `WelcomeState::groups`.
    List(usize),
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
    /// With the latest run's settings, else the preset's or the defaults.
    Start,
    /// With this run's, where they aren't the latest's.
    StartLikeThis,
    Summary,
    FullStats,
    SummaryJson,
    Copy,
    Rename,
    Delete,
    Back,
}

impl Act {
    /// The menu for a run.
    const RUN: &'static [Act] = &[
        Act::StartLikeThis,
        Act::Summary,
        Act::FullStats,
        Act::SummaryJson,
        Act::Copy,
        Act::Delete,
        Act::Back,
    ];

    /// Its label (with whether it opens a dialog) and key.
    fn label(self) -> (&'static str, bool, &'static str) {
        match self {
            Act::Start => ("Start new run", false, ""),
            Act::StartLikeThis => ("Start with these settings", false, ""),
            Act::Summary => ("Print summary and exit", false, "s"),
            Act::FullStats => ("Print full stats and exit", false, "f"),
            // Not "j", which moves down.
            Act::SummaryJson => ("Print JSON summary and exit", false, "J"),
            Act::Copy => ("Copy command", false, "c"),
            Act::Rename => ("Rename targets", true, ""),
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
}

/// What a confirm dialog asks about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    /// Index into `WelcomeState::sessions`.
    DeleteRun(usize),
    /// The selected row: its name, and its runs.  A preset itself stays.
    DeleteList,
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

/// What to tell about the selected row.
#[derive(Clone, Copy)]
enum Info {
    /// What a new run of it would be.
    New,
    /// What naming it does.
    Name,
    /// What deleting it does.
    Delete,
    /// How this run went: index into `WelcomeState::sessions`.
    Run(usize),
    /// The same, for the latest one.
    Last(usize),
}

/// After a key: keep going, or leave with this choice (None = quit).
enum Outcome {
    Stay,
    Exit(Option<Box<WelcomeChoice>>),
}

/// A menu row: a list of targets and the runs of it.
struct Group {
    /// None for targets that haven't been given one.
    name: Option<String>,
    /// The preset these are the targets of, named or not: index into `PRESETS`.
    preset: Option<usize>,
    /// In the latest run's order.
    targets: Vec<String>,
    key: Vec<String>,
    /// Indexes into `WelcomeState::sessions`, so newest first.
    runs: Vec<usize>,
}

impl Group {
    fn preset(&self) -> Option<&'static Preset> {
        self.preset.map(|i| &PRESETS[i])
    }

    /// The preset it's listed as: one that wasn't given a name.
    fn unnamed_preset(&self) -> Option<&'static Preset> {
        self.preset().filter(|_| self.name.is_none())
    }

    /// What its dialog has above the runs.  A preset has its own name, and only
    /// its runs can be deleted.
    fn heads(&self) -> &'static [Act] {
        match (self.unnamed_preset(), self.runs.is_empty()) {
            (Some(_), true) => &[Act::Start],
            (Some(_), false) => &[Act::Start, Act::Delete],
            (None, _) => &[Act::Start, Act::Rename, Act::Delete],
        }
    }

    /// The first run's place in its dialog.
    fn first_run(&self) -> usize {
        self.heads().len()
    }

    /// Its name, or the preset's.
    fn label(&self) -> Option<&str> {
        let preset = || self.preset().map(|p| p.name);
        self.name.as_deref().or_else(preset)
    }
}

/// The menu rows: the named target lists and then the rest, each with the most
/// recently run first; and last the presets that have no name, in their order.
fn group(sessions: &[(PathBuf, SessionFile)], lists: &[TargetList]) -> Vec<Group> {
    let mut by_key: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
    for (i, (_, s)) in sessions.iter().enumerate() {
        by_key.entry(s.target_key()).or_default().push(i);
    }
    let mut groups: Vec<Group> = lists
        .iter()
        .map(|l| {
            let key = l.target_key();
            let runs = by_key.remove(&key).unwrap_or_default();
            let latest = runs.first().map(|&i| &sessions[i].1.targets);
            Group {
                name: Some(l.name.clone()),
                preset: Preset::find(&key),
                targets: latest.unwrap_or(&l.targets).clone(),
                key,
                runs,
            }
        })
        .collect();
    for (i, p) in PRESETS.iter().enumerate() {
        let key = p.target_key();
        if groups.iter().any(|g| g.key == key) {
            continue;
        }
        let runs = by_key.remove(&key).unwrap_or_default();
        let latest = runs.first().map(|&i| sessions[i].1.targets.clone());
        groups.push(Group {
            name: None,
            preset: Some(i),
            targets: latest.unwrap_or_else(|| p.target_specs()),
            key,
            runs,
        });
    }
    groups.extend(by_key.into_iter().map(|(key, runs)| Group {
        name: None,
        preset: None,
        targets: sessions[runs[0]].1.targets.clone(),
        key,
        runs,
    }));
    groups.sort_by_key(|g| match (&g.name, g.preset) {
        (Some(_), _) => (0, latest_run(g)),
        (None, None) => (1, latest_run(g)),
        (None, Some(i)) => (2, i),
    });
    groups
}

/// Its latest run, for sorting: after all others if it has none.
fn latest_run(g: &Group) -> usize {
    g.runs.first().copied().unwrap_or(usize::MAX)
}

struct WelcomeState {
    /// Only for the dialog itself: the run settles its own theme.
    theme_name: ThemeName,
    theme: Theme,
    ascii: bool,
    logo: LogoAnim,
    /// When the `recent` column above the menu started moving.
    demo_start: Instant,
    /// Where the sessions and names are.
    dir: PathBuf,
    /// Every run, newest first.
    sessions: Vec<(PathBuf, SessionFile)>,
    /// How each of a run's targets did, by the run's file.
    quality: HashMap<PathBuf, Vec<QualityCell>>,
    lists: Vec<TargetList>,
    /// From `sessions` and `lists`.
    groups: Vec<Group>,
    /// The file `vlat --summary` goes by.
    latest: Option<PathBuf>,
    cursor: Item,
    /// The cursor in a list's dialog, while it's open: on one of
    /// `Group::heads`, or after those on one of its runs.
    list_pos: Option<usize>,
    /// The cursor in the dialog of what to do with a run, while it's open.
    details: Option<usize>,
    popup: Option<Popup>,
    flash: Option<Flash>,
    /// When the notice of a theme change closes, while it's showing.
    theme_notice: Option<Instant>,
    /// How far the menu is scrolled; settled when it's drawn.
    menu_scroll: Cell<u16>,
}

impl WelcomeState {
    fn new(
        theme_name: ThemeName,
        ascii: bool,
        dir: PathBuf,
        sessions: Vec<(PathBuf, SessionFile)>,
        lists: Vec<TargetList>,
    ) -> Self {
        let latest = sessions.first().map(|(path, _)| path.clone());
        let quality = sessions
            .iter()
            .map(|(path, s)| (path.clone(), run_quality(s)));
        let quality = quality.collect();
        let groups = group(&sessions, &lists);
        // The most recent named list, else the most recent, else the preset
        // that is, or the first.
        let cursor = match groups[0].unnamed_preset() {
            Some(_) => (0..groups.len()).min_by_key(|&g| latest_run(&groups[g])),
            None => None,
        };
        let cursor = Item::List(cursor.unwrap_or(0));
        Self {
            theme: theme_name.to_theme(),
            theme_name,
            ascii,
            logo: LogoAnim::new(),
            demo_start: Instant::now(),
            dir,
            sessions,
            quality,
            lists,
            groups,
            latest,
            cursor,
            list_pos: None,
            details: None,
            popup: None,
            flash: None,
            theme_notice: None,
            menu_scroll: Cell::new(0),
        }
    }

    /// How many sessions clearing the history deletes.
    fn unnamed_count(&self) -> usize {
        let unnamed = self.groups.iter().filter(|g| g.name.is_none());
        unnamed.map(|g| g.runs.len()).sum()
    }

    /// The target list the cursor is on.
    fn group(&self) -> Option<&Group> {
        match self.cursor {
            Item::List(g) => self.groups.get(g),
            _ => None,
        }
    }

    /// The run the cursor is on, or that Start is for.
    fn run(&self) -> Option<usize> {
        let g = self.group()?;
        let at = self.list_pos.unwrap_or(0).saturating_sub(g.first_run());
        g.runs.get(at).copied()
    }

    /// The run the cursor is on.
    fn picked_run(&self) -> Option<usize> {
        let first = self.group()?.first_run();
        self.run().filter(|_| self.list_pos >= Some(first))
    }

    /// What the cursor in a list's dialog is on, unless that's a run.
    fn head(&self) -> Option<Act> {
        self.group()?.heads().get(self.list_pos?).copied()
    }

    /// What can be done with the picked run.
    fn acts(&self) -> &'static [Act] {
        match self.cursor {
            // Start new run already does the first.
            Item::List(_) if self.is_like_latest() => &Act::RUN[1..],
            Item::List(_) => Act::RUN,
            Item::ClearHistory | Item::Quit => &[],
        }
    }

    /// Whether starting the picked run's settings is the same as starting a new
    /// run, which has the latest one's.
    fn is_like_latest(&self) -> bool {
        let latest = self.group().and_then(|g| g.runs.first());
        let (Some(&latest), Some(run)) = (latest, self.run()) else {
            return false;
        };
        self.sessions[run].1.starts_like(&self.sessions[latest].1)
    }

    /// The menu: sessions, then presets (which go first when there are no
    /// others yet), then clear and quit.
    fn rows(&self) -> Vec<Row> {
        let (presets, others): (Vec<usize>, Vec<usize>) =
            (0..self.groups.len()).partition(|&g| self.groups[g].unnamed_preset().is_some());
        let (named, unnamed): (Vec<usize>, Vec<usize>) =
            others.iter().partition(|&&g| self.groups[g].name.is_some());
        let session_row = |g| Row::Item(Item::List(g));
        let section = |heading, items: Vec<Row>| {
            let mut rows = vec![Row::Blank, Row::Heading(heading)];
            rows.extend(items);
            rows
        };

        let mut rows = Vec::new();
        let presets = match presets.is_empty() {
            true => Vec::new(),
            false => section(
                "Try one of these",
                presets.into_iter().map(session_row).collect(),
            ),
        };
        let recent = if unnamed.is_empty() {
            vec![Row::Text("Nothing yet. Your targets will show up here.")]
        } else {
            unnamed.into_iter().map(session_row).collect()
        };
        let recent = section("Recent", recent);
        if others.is_empty() {
            rows.extend(presets);
            rows.extend(recent);
        } else {
            if !named.is_empty() {
                let named = named.into_iter().map(session_row).collect();
                rows.extend(section("Named targets", named));
            }
            rows.extend(recent);
            rows.extend(presets);
        }
        rows.push(Row::Blank);
        if self.unnamed_count() > 0 {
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

    /// What to call the selected row in a dialog title.
    fn title(&self) -> String {
        match self.cursor {
            Item::List(g) => {
                let g = &self.groups[g];
                let targets = || target_names(&g.targets).join(", ");
                g.label().map_or_else(targets, String::from)
            }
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
        // Any key closes the notice, and is then handled as if it wasn't there.
        self.theme_notice = None;
        // Undocumented here.  As in the views: from anywhere but text entry, and
        // with a notice unless that would cover another dialog.
        if k.code == KeyCode::Char('T') && !matches!(self.popup, Some(Popup::Rename(_))) {
            self.next_theme();
            return Outcome::Stay;
        }
        if let Some(popup) = self.popup.take() {
            self.popup_key(popup, k.code);
            return Outcome::Stay;
        }
        if let Some(act) = self.hotkey(k.code) {
            return self.act(act);
        }
        match (self.details, self.list_pos) {
            (Some(sel), _) => self.details_key(sel, k.code),
            (None, Some(pos)) => self.list_key(pos, k.code),
            (None, None) => self.menu_key(k.code),
        }
    }

    /// What a key does to what the cursor is on: only the actions on screen,
    /// with theirs beside them, have one.
    fn hotkey(&self, code: KeyCode) -> Option<Act> {
        self.details?;
        let key = match code {
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Delete => "d".to_string(),
            _ => return None,
        };
        let mut acts = self.acts().iter().copied();
        acts.find(|act| act.label().2 == key)
    }

    fn next_theme(&mut self) {
        self.theme_name = ThemeName::cycle_next(self.theme.name);
        self.theme = self.theme_name.to_theme();
        if self.popup.is_none() && self.details.is_none() && self.list_pos.is_none() {
            self.theme_notice = Some(Instant::now() + Duration::from_secs(THEME_NOTICE_SECS));
        }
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
            KeyCode::Enter | KeyCode::Char(' ') => match self.cursor {
                Item::List(_) if self.group().is_some_and(|g| g.heads() == [Act::Start]) => {
                    return self.act(Act::Start)
                }
                Item::List(_) => self.list_pos = Some(0),
                Item::ClearHistory => self.popup = Some(Popup::confirm(Ask::ClearHistory)),
                Item::Quit => return Outcome::Exit(None),
            },
            KeyCode::Char('x') if self.unnamed_count() > 0 => {
                self.popup = Some(Popup::confirm(Ask::ClearHistory))
            }
            KeyCode::Char('q') | KeyCode::Esc => return Outcome::Exit(None),
            _ => {}
        }
        Outcome::Stay
    }

    fn list_key(&mut self, pos: usize, code: KeyCode) -> Outcome {
        let last = self.group().map_or(0, |g| g.first_run() + g.runs.len() - 1);
        let pos = match code {
            KeyCode::Up | KeyCode::Char('k') => pos.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => (pos + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(act) = self.head() {
                    return self.act(act);
                }
                self.details = Some(0);
                pos
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.list_pos = None;
                return Outcome::Stay;
            }
            _ => pos,
        };
        self.list_pos = Some(pos);
        Outcome::Stay
    }

    fn details_key(&mut self, sel: usize, code: KeyCode) -> Outcome {
        let acts = self.acts();
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.details = Some(sel.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => {
                self.details = Some((sel + 1).min(acts.len() - 1))
            }
            KeyCode::Enter | KeyCode::Char(' ') => return self.act(acts[sel]),
            KeyCode::Char('q') | KeyCode::Esc => self.details = None,
            _ => {}
        }
        Outcome::Stay
    }

    fn act(&mut self, act: Act) -> Outcome {
        let exit = |c| Outcome::Exit(Some(Box::new(c)));
        let run = self.run();
        let session = run.map(|i| self.sessions[i].clone());
        let name = self.group().and_then(|g| g.name.clone());
        match (act, self.cursor, session) {
            (Act::Start | Act::StartLikeThis, _, Some((path, s))) => {
                return exit(WelcomeChoice::Restart(path, s))
            }
            (Act::Start | Act::StartLikeThis, Item::List(g), None) => {
                let g = &self.groups[g];
                return exit(match g.preset() {
                    Some(p) => WelcomeChoice::Preset(p),
                    None => WelcomeChoice::Targets(g.targets.clone()),
                });
            }
            (Act::Summary, Item::List(_), Some((path, s))) => {
                let cmd = self.summary_command(run);
                return exit(WelcomeChoice::Summary(path, s, name, cmd));
            }
            (Act::FullStats, Item::List(_), Some((path, s))) => {
                return exit(WelcomeChoice::FullStats(path, s, name));
            }
            (Act::SummaryJson, Item::List(_), Some((_, s))) => {
                return exit(WelcomeChoice::SummaryJson(s));
            }
            (Act::Rename, Item::List(_), _) => {
                self.popup = Some(Popup::Rename(name.unwrap_or_default()))
            }
            (Act::Delete, Item::List(_), _) => {
                // Above the runs it's for all of them.
                let ask = self.picked_run().map_or(Ask::DeleteList, Ask::DeleteRun);
                self.popup = Some(Popup::confirm(ask));
            }
            (Act::Copy, Item::List(_), Some((_, s))) => {
                if copy_to_clipboard(&session::restart_command(&s)).is_ok() {
                    self.flash("command copied to clipboard (OSC 52)", false);
                } else {
                    self.flash("clipboard copy failed", true);
                }
            }
            (Act::Back, ..) => self.details = None,
            // Not offered for these.
            _ => {}
        }
        Outcome::Stay
    }

    /// The command that prints `run`'s summary: there's only one for the latest
    /// of all, or of a name.
    fn summary_command(&self, run: Option<usize>) -> Option<String> {
        let g = self.group()?;
        match &g.name {
            Some(name) if run == g.runs.first().copied() => {
                Some(format!("vlat --summary {}", session::shell_quote(name)))
            }
            _ => {
                let is_latest = Some(&self.sessions[run?].0) == self.latest.as_ref();
                is_latest.then(|| "vlat --summary".to_string())
            }
        }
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
                    (true, Ask::DeleteRun(i)) => self.delete_run(i),
                    (true, Ask::DeleteList) => self.delete_list(),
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
        }
    }

    /// Names the selected targets, or takes their name away if it's empty.
    fn rename(&mut self, name: &str) {
        let Some(g) = self.group() else { return };
        let (old, key) = (g.name.clone(), g.key.clone());
        let (lists, message) = match (&old, name) {
            (None, "") => return,
            (Some(old), "") => (
                session::remove_list(&self.dir, old),
                format!("name '{old}' removed"),
            ),
            (_, name) => (
                session::rename_list(&self.dir, name, &g.targets),
                format!("named '{name}'"),
            ),
        };
        match lists {
            Ok(lists) => {
                self.lists = lists;
                self.regroup(&key);
                self.flash(message, false);
            }
            Err(e) => self.flash(e.to_string(), true),
        }
    }

    /// Settles the menu after a change.  The cursor follows the row for `key`;
    /// if that's gone it stays at the same place in the menu.
    fn regroup(&mut self, key: &[String]) {
        let at = self.items().iter().position(|&it| it == self.cursor);
        let old_first = self.group().map_or(0, Group::first_run);
        self.groups = group(&self.sessions, &self.lists);
        let mut groups = self.groups.iter();
        let same = groups.position(|g| g.key == key);
        if let Some(g) = same {
            self.cursor = Item::List(g);
            let g = &self.groups[g];
            let (first, runs) = (g.first_run(), g.runs.len());
            self.list_pos = self.list_pos.map(|pos| match runs {
                // Back to Start, once the last run is gone, or if what's above
                // the runs isn't the same.
                0 if pos >= old_first => 0,
                _ if first != old_first => 0,
                _ => pos.min(first + runs - 1),
            });
        } else {
            let items = self.items();
            self.cursor = items[at.unwrap_or(0).min(items.len() - 1)];
            self.list_pos = None;
            self.details = None;
        }
    }

    /// Deletes these sessions.  Any that can't be deleted stay listed.
    fn delete_runs(&mut self, runs: &[usize]) -> io::Result<()> {
        let mut result = Ok(());
        let mut i = 0;
        self.sessions.retain(|(path, _)| {
            i += 1;
            if !runs.contains(&(i - 1)) {
                return true;
            }
            match remove_session_file(path) {
                Ok(()) => false,
                Err(e) => {
                    result = Err(e);
                    true
                }
            }
        });
        result
    }

    fn delete_run(&mut self, i: usize) {
        let Some(g) = self.group() else { return };
        let key = g.key.clone();
        let deleted = self.delete_runs(&[i]);
        self.details = None;
        self.regroup(&key);
        match deleted {
            Ok(()) => self.flash("run deleted", false),
            Err(e) => self.flash(format!("can't delete: {e}"), true),
        }
    }

    /// Deletes the selected row: its runs, and then its name.  A preset is still
    /// listed after that.
    fn delete_list(&mut self) {
        let Some(g) = self.group() else { return };
        let (name, key, runs) = (g.name.clone(), g.key.clone(), g.runs.clone());
        let mut error = self.delete_runs(&runs).err().map(|e| e.to_string());
        if let (Some(name), None) = (&name, &error) {
            match session::remove_list(&self.dir, name) {
                Ok(lists) => self.lists = lists,
                Err(e) => error = Some(e.to_string()),
            }
        }
        self.regroup(&key);
        match error {
            None => self.flash("deleted", false),
            Some(e) => self.flash(format!("can't delete: {e}"), true),
        }
    }

    /// Deletes every unnamed session, presets' too.  Any that can't be deleted
    /// stay listed.
    fn clear_history(&mut self) {
        let unnamed = self.groups.iter().filter(|g| g.name.is_none());
        let runs: Vec<usize> = unnamed.flat_map(|g| g.runs.clone()).collect();
        let result = self.delete_runs(&runs);
        self.groups = group(&self.sessions, &self.lists);
        self.cursor = self.items()[0];
        match result {
            Ok(()) => self.flash("history cleared", false),
            Err(e) => self.flash(format!("can't delete: {e}"), true),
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
    let dir = session::sessions_dir();
    let sessions = session::list_sessions();
    let lists: Result<_, SessionError> = session::load_target_lists(&dir);
    let error = lists.as_ref().err().map(|e| e.to_string());
    let lists = lists.unwrap_or_default();
    let mut st = WelcomeState::new(theme_name, ascii, dir, sessions, lists);
    if let Some(e) = error {
        st.flash(format!("no names: {e}"), true);
    }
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
        if st.theme_notice.is_some_and(|at| Instant::now() >= at) {
            st.theme_notice = None;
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
/// The details dialog's width with its panes side by side, and stacked.
const DETAILS_MAX_W: u16 = 110;
const DETAILS_STACKED_MAX_W: u16 = 66;
/// Its left pane, with the sessions, and the least for the right.
const DETAILS_LEFT_MIN_W: usize = 34;
const DETAILS_LEFT_MAX_W: usize = 44;
const DETAILS_RIGHT_MIN_W: usize = 38;
/// The dialog of what to do with a session.
const ACTIONS_W: u16 = 42;
const POPUP_W: u16 = 54;
/// Targets listed in the details dialog before "+N more".
const DETAILS_TARGETS: usize = 10;

/// The made-up `recent` column above the menu: its width, the time between its
/// probes, and its scale (ms).
const DEMO_W: usize = 40;
const DEMO_STEP: Duration = Duration::from_secs(1);
const DEMO_SCALE: f64 = 100.0;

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

/// Where what's above the menu goes; the heights include the gap under each,
/// and are 0 for what there's no room for.
#[derive(Clone, Copy)]
struct Header {
    top: u16,
    logo_h: u16,
    demo_h: u16,
}

impl Header {
    fn bottom(self) -> u16 {
        self.top + self.logo_h + self.demo_h
    }
}

impl WelcomeState {
    /// Height of the menu's box (and the preview's).
    fn menu_h(&self, wide: bool) -> u16 {
        let min = if wide { PREVIEW_MIN_H } else { 0 };
        (self.rows().len() as u16 + 2).clamp(min, MENU_MAX_H)
    }

    /// The menu's screen, or the selected row's dialog in its place, and any other
    /// open dialog on top.
    ///
    /// The logo, a made-up `recent` column, the menu and preview in the middle of the screen, with
    /// the status line right under them.  A short
    /// screen does without the logo, then the column.
    fn draw(&self, f: &mut Frame) {
        let area = f.area();
        if area.height < 4 || area.width < 8 {
            return;
        }
        let (menu_w, preview_w) = widths(area.width);
        let ideal_h = self.menu_h(preview_w.is_some());
        // A gap under the logo and the column, the status line below the menu.
        let logo_h = match LogoAnim::HEIGHT + 1 {
            h if !self.ascii && area.height >= ideal_h + 3 + h => h,
            _ => 0,
        };
        let demo_h = if area.height >= 12 { 2 } else { 0 };
        let menu_h = ideal_h.min(area.height - 1 - demo_h);
        let top = area.y + (area.height - logo_h - demo_h - menu_h - 1) / 2;
        let header = Header {
            top,
            logo_h,
            demo_h,
        };
        if self.list_pos.is_some() {
            self.draw_details(f, area, header);
        } else {
            self.draw_header(f, area, header);
            let y = header.bottom();
            let total_w = menu_w + preview_w.map_or(0, |w| w + 1);
            let left = area.x + (area.width - total_w) / 2;
            self.draw_menu(f, Rect::new(left, y, menu_w, menu_h));
            if let Some(w) = preview_w {
                self.draw_preview(f, Rect::new(left + menu_w + 1, y, w, menu_h));
            }
            self.draw_status(f, Rect::new(left, y + menu_h, total_w, 1));
        }
        if let (Some(_), Some(sel)) = (self.list_pos, self.details) {
            self.draw_actions(f, area, sel);
        }
        if let Some(popup) = &self.popup {
            self.draw_popup(f, area, popup);
        }
        if let Some(closes_at) = self.theme_notice {
            let left = closes_at.saturating_duration_since(Instant::now());
            let (theme, secs) = (&self.theme, left.as_secs());
            draw_theme_notice_dialog(f, area, self.ascii, theme, theme.name, secs);
        }
    }

    /// The logo and the made-up `recent` column.
    fn draw_header(&self, f: &mut Frame, area: Rect, header: Header) {
        if header.logo_h > 0 {
            let w = LogoAnim::WIDTH.min(area.width);
            let x = area.x + (area.width - w) / 2;
            let logo = Rect::new(x, header.top, w, LogoAnim::HEIGHT);
            self.logo.render(f, logo, &self.theme);
        }
        if header.demo_h > 0 {
            let step = self.demo_start.elapsed().as_millis() / DEMO_STEP.as_millis();
            let line = Line::from(self.demo_spans(step as u64, area.width as usize));
            let row = Rect::new(area.x, header.top + header.logo_h, area.width, 1);
            f.render_widget(Paragraph::new(line).centered(), row);
        }
    }

    /// The made-up `recent` column after `step` more probes, at most `w` wide:
    /// full from the start, and drawn like a real one.
    fn demo_spans(&self, step: u64, w: usize) -> Vec<Span<'static>> {
        let w = DEMO_W.min(w.saturating_sub(4));
        let samples: Vec<Sample> = (step..step + w as u64).map(demo_sample).collect();
        recent_sparkline_spans(&samples, DEMO_SCALE, w, self.ascii, &self.theme)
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
            None,
            focus,
            &mut scroll,
            &self.theme,
        );
        self.menu_scroll.set(scroll);
    }

    fn age(&self, i: usize) -> String {
        age_str(self.sessions[i].1.saved_at_ms())
    }

    /// Width of the name column, shared by named sessions and presets.
    fn name_w(&self) -> usize {
        let names = self.groups.iter().filter_map(Group::label);
        names.map(|n| n.chars().count()).max().unwrap_or(0).min(20)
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
            Item::List(g) => {
                let g = &self.groups[g];
                let age = g.runs.first().map(|&i| self.age(i)).unwrap_or_default();
                (g.label().map(String::from), age)
            }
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
            Item::List(g) => match self.groups[g].unnamed_preset() {
                Some(p) => trunc(p.summary, room, dots),
                None => fit_targets(&self.groups[g].targets, room, dots),
            },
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
        // The latest run, while the details dialog is on others.
        let run = self.group().and_then(|g| g.runs.first().copied());
        let info = run.map_or(Info::New, Info::Last);
        let lines = |cap| self.info_lines(info, w, cap, &st);
        let mut body = lines(cap);
        while body.len() > room && cap > 1 {
            cap -= 1;
            body = lines(cap);
        }
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(body).block(block), area);
    }

    /// `info` about the selected row, `w` wide, with at most `max_targets` of its
    /// targets.
    fn info_lines(
        &self,
        info: Info,
        w: usize,
        max_targets: usize,
        st: &MenuStyles,
    ) -> Vec<Line<'static>> {
        let text = |text: &str| {
            let lines = wrap_text(text, w.saturating_sub(2).max(10));
            let lines = lines
                .iter()
                .map(|l| Line::styled(format!(" {l}"), st.label));
            lines.collect::<Vec<_>>()
        };
        let latest = self.group().and_then(|g| g.runs.first());
        let preset = self.group().and_then(Group::preset);
        let mut body = match (self.cursor, info) {
            (_, Info::Run(i)) => self.run_lines("", i, st),
            (_, Info::Last(i)) => self.run_lines("Last run ", i, st),
            (Item::List(_), Info::New) => text(match (latest, preset) {
                (Some(_), _) => "A new run, with the latest settings.",
                (None, Some(p)) => p.about,
                (None, None) => "No saved runs yet. A new run, with the default settings.",
            }),
            (Item::List(g), Info::Delete) => {
                let g = &self.groups[g];
                let runs = match (g.runs.len(), g.name.is_some()) {
                    (0, _) => "the name",
                    (1, true) => "the name and the saved run",
                    (1, false) => "the saved run",
                    (_, true) => "the name and all the saved runs",
                    (_, false) => "all the saved runs",
                };
                text(&format!("Deletes {runs}. Asks first."))
            }
            (Item::List(_), Info::Name) => text("A name for these targets and all their runs."),
            (Item::ClearHistory, _) => return text(&self.clear_text().join(" ")),
            (Item::Quit, _) => return text("See you next time."),
        };
        body.push(Line::raw(""));
        let (total, settings) = match (self.cursor, info) {
            (_, Info::Run(i) | Info::Last(i)) => {
                let (path, s) = &self.sessions[i];
                let quality = self.quality.get(path).map_or(&[][..], |q| q);
                body.extend(self.stat_table(&s.target_data, quality, w, max_targets, st));
                (s.target_data.len(), s.settings())
            }
            _ => {
                let targets = self.group().map_or(&[][..], |g| &g.targets);
                let specs = targets.iter().map(String::as_str);
                body.extend(self.spec_table(specs, w, max_targets, st));
                (targets.len(), self.start_settings())
            }
        };
        if total > max_targets {
            let more = format!(" +{} more", total - max_targets);
            body.push(Line::styled(more, st.dim));
        }
        if matches!(info, Info::Name | Info::Delete) {
            return body;
        }
        body.push(Line::raw(""));
        body.push(dialog_section_rule("Settings", w, self.ascii, &self.theme));
        body.extend(self.settings_lines(&settings, w, st));
        body
    }

    /// When a run was, then how long it took and how much it sent:
    /// "2h ago · 20 Dec 05:18 UTC", "ran 14m · 1,680 probes".
    fn run_lines(&self, lead: &str, i: usize, st: &MenuStyles) -> Vec<Line<'static>> {
        let sep = if self.ascii { " - " } else { " \u{b7} " };
        let s = &self.sessions[i].1;
        let at = (s.saved_at_ms() / 1000) as i64;
        let date = DateTime::<Utc>::from_timestamp(at, 0).unwrap_or_default();
        let probes = match s.target_data.iter().map(|d| d.total_sent).sum() {
            1 => "1 probe".to_string(),
            n => format!("{} probes", fmt_thousands(n)),
        };
        let line = |lead: String, main: String, rest: String| {
            Line::from(vec![
                Span::styled(format!(" {lead}"), st.dim),
                Span::styled(main, st.label),
                Span::styled(sep, st.dim),
                Span::styled(rest, st.label),
            ])
        };
        let date = date.format("%-d %b %H:%M UTC").to_string();
        vec![
            line(lead.to_string(), self.age(i), date),
            line("ran ".to_string(), self.run_time(i), probes),
        ]
    }

    /// How long a run took.
    fn run_time(&self, i: usize) -> String {
        let s = &self.sessions[i].1;
        format_elapsed(s.saved_at_ms().saturating_sub(s.started_at_ms()) as f64 / 1000.0)
    }

    /// The settings a new run of the selected targets starts with, other than
    /// the defaults: the latest run's, or the preset's.
    fn start_settings(&self) -> Vec<(String, String)> {
        let Some(g) = self.group() else {
            return Vec::new();
        };
        match (g.runs.first(), g.preset()) {
            (Some(&i), _) => self.sessions[i].1.settings(),
            (None, Some(p)) => session::setting_pairs(&p.settings()),
            (None, None) => Vec::new(),
        }
    }

    /// A run's settings in a few words.
    fn run_words(&self, i: usize) -> String {
        setting_words(&self.sessions[i].1.settings())
    }

    /// A dot for how a run went, after its worst target: its color, and where
    /// there are none its shape.
    fn run_dot(&self, i: usize, st: &MenuStyles) -> (&'static str, Style) {
        let quality = self.quality.get(&self.sessions[i].0);
        let worst = quality.and_then(|q| q.iter().map(|&c| severity(c)).max());
        let (shape, style) = match worst.unwrap_or(0) {
            0 => ("-", st.dim),
            1 => ("+", Style::default().fg(self.theme.rtt_good)),
            2 => ("!", Style::default().fg(self.theme.rtt_warn)),
            _ => ("x", Style::default().fg(self.theme.drop_color)),
        };
        let shaped = self.ascii || self.theme.plain;
        (if shaped { shape } else { "\u{25cf}" }, style)
    }

    /// A run's targets and how they did, colored like the live views.  Loss is
    /// left out where there's no room for it.
    fn stat_table(
        &self,
        data: &[TargetData],
        quality: &[QualityCell],
        w: usize,
        max: usize,
        st: &MenuStyles,
    ) -> Vec<Line<'static>> {
        if data.is_empty() {
            return vec![Line::styled(" No replies recorded.", st.dim)];
        }
        const AVG_W: usize = 10;
        const LOSS_W: usize = 8;
        let shown = &data[..data.len().min(max)];
        let words: Vec<_> = (0..shown.len())
            .map(|i| quality.get(i).copied().unwrap_or(QualityCell::NoData))
            .map(|cell| run_quality_span(cell, self.ascii, &self.theme))
            .collect();
        let quality_w = words.iter().map(Span::width).max();
        let quality_w = 2 + quality_w.unwrap_or(0).max("quality".len());
        let longest = shown.iter().map(|d| d.label.chars().count()).max();
        let longest = longest.unwrap_or(0).max("target".len());
        let room = w.saturating_sub(1 + AVG_W + quality_w);
        let with_loss = room >= longest.min(10) + LOSS_W;
        let loss_w = if with_loss { LOSS_W } else { 0 };
        let name_w = longest.min(room.saturating_sub(loss_w));
        let loss_head = if with_loss { "loss" } else { "" };
        let name = trunc("target", name_w, "");
        let head = format!(
            " {name:<name_w$}{:>AVG_W$}{loss_head:>loss_w$}  quality",
            "avg"
        );
        let mut lines = vec![Line::styled(head, st.dim)];
        for (d, word) in shown.iter().zip(words) {
            let name = trunc(&d.label, name_w, self.ellipsis());
            let mut spans = vec![Span::styled(format!(" {name:<name_w$}"), st.value)];
            let (avg, avg_sty) = match d.total_sent.saturating_sub(d.drops as u64) {
                0 => ("-".to_string(), st.dim),
                replies => {
                    let ms = d.latency_sum / replies as f64;
                    let color = self.theme.latency_threshold_color(ms);
                    (format!("{ms:.1}ms"), Style::default().fg(color))
                }
            };
            spans.push(Span::styled(format!("{avg:>AVG_W$}"), avg_sty));
            if with_loss {
                let rate = d.drops as f64 / d.total_sent.max(1) as f64;
                let (loss, loss_sty) = match (d.total_sent, d.drops) {
                    (0, _) => ("-".to_string(), st.dim),
                    (_, 0) => ("0%".to_string(), st.dim),
                    _ => {
                        let color = self.theme.drop_num_color(rate);
                        (fmt_loss(rate * 100.0), Style::default().fg(color))
                    }
                };
                spans.push(Span::styled(format!("{loss:>LOSS_W$}"), loss_sty));
            }
            spans.push(Span::raw("  "));
            spans.push(word);
            lines.push(Line::from(spans));
        }
        lines
    }

    /// Targets that have no stats to show: their names and hosts.
    fn spec_table<'a>(
        &self,
        specs: impl Iterator<Item = &'a str>,
        w: usize,
        max: usize,
        st: &MenuStyles,
    ) -> Vec<Line<'static>> {
        let dots = self.ellipsis();
        let row = |t: &str| {
            let host = t.split(',').next().unwrap_or(t);
            let name = format!(" {:<16}", trunc(target_name(t), 15, dots));
            Line::from(vec![
                Span::styled(name, st.value),
                Span::styled(trunc(host, w.saturating_sub(18), dots), st.label),
            ])
        };
        specs.take(max).map(row).collect()
    }

    /// Settings as names and values, as many to a line as fit.
    fn settings_lines(
        &self,
        settings: &[(String, String)],
        w: usize,
        st: &MenuStyles,
    ) -> Vec<Line<'static>> {
        if settings.is_empty() {
            return vec![Line::styled(" All at their defaults.", st.dim)];
        }
        let mut lines: Vec<Line<'static>> = Vec::new();
        let room = w.saturating_sub(1);
        for (name, value) in settings {
            let value = trunc(
                value,
                room.saturating_sub(name.chars().count() + 2),
                self.ellipsis(),
            );
            let pair = [
                Span::styled(format!("{name} "), st.label),
                Span::styled(value, st.value),
            ];
            let pair_w = pair[0].width() + pair[1].width();
            match lines.last_mut().filter(|l| l.width() + 3 + pair_w <= room) {
                Some(line) => {
                    line.spans.push(Span::raw("   "));
                    line.spans.extend(pair);
                }
                None => {
                    let mut line = Line::raw(" ");
                    line.spans.extend(pair);
                    lines.push(line);
                }
            }
        }
        lines
    }

    /// What clearing the history does.
    fn clear_text(&self) -> [String; 2] {
        let sessions = match self.unnamed_count() {
            1 => "the unnamed run".to_string(),
            n => format!("all {n} unnamed runs"),
        };
        [
            format!("Deletes {sessions}."),
            "Runs of named targets are kept.".to_string(),
        ]
    }

    /// The line under the menu or a row's dialog: a status message, or in the
    /// menu a tip.
    fn draw_status(&self, f: &mut Frame, area: Rect) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let room = area.width.saturating_sub(6) as usize;
        let line = match &self.flash {
            Some(fl) => {
                let error = Style::default().fg(self.theme.dlg_warning);
                let style = if fl.is_error { error } else { st.on };
                Line::styled(trunc(&fl.message, room, self.ellipsis()), style)
            }
            None if self.list_pos.is_some() => return,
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

    /// The left pane of a row's dialog, `w` wide: Start and the target list's
    /// runs.  And which line the cursor is on.
    fn details_menu(&self, w: usize, st: &MenuStyles) -> (Vec<Line<'static>>, usize) {
        let Some(g) = self.group() else {
            return (Vec::new(), 0);
        };
        let runs = &g.runs;
        let pos = self.list_pos.unwrap_or(0);
        let (start, ..) = Act::Start.label();
        let latest = match (runs.first(), g.preset()) {
            (None, None) => String::new(),
            _ => setting_words(&self.start_settings()),
        };
        let room = w.saturating_sub(start.len() + 4);
        let latest = trunc(&latest, room, self.ellipsis());
        let heading = match runs.len() {
            0 | 1 => "Runs".to_string(),
            n => format!("Runs ({n})"),
        };
        let head = |(at, act): (usize, &Act)| {
            let label = match act {
                Act::Start => return action_line((start, st.on), &latest, pos == at, w, st),
                Act::Rename if g.name.is_none() => "Name targets",
                Act::Delete if g.unnamed_preset().is_some() => "Delete runs",
                Act::Delete => "Delete targets",
                _ => act.label().0,
            };
            let label = format!("{label}{}", st.ellipsis);
            action_line((&label, st.label), "", pos == at, w, st)
        };
        let mut body: Vec<_> = g.heads().iter().enumerate().map(head).collect();
        body.push(Line::raw(""));
        body.push(dialog_section_rule(&heading, w, self.ascii, &self.theme));
        // When and how long in columns, the settings in what's left.
        let cols: Vec<_> = runs
            .iter()
            .map(|&i| (self.age(i), self.run_time(i)))
            .collect();
        let widest = |text: fn(&(String, String)) -> &String| {
            cols.iter().map(|c| text(c).len()).max().unwrap_or(0)
        };
        let (age_w, time_w) = (widest(|c| &c.0), widest(|c| &c.1));
        let mut sel_line = pos.min(g.first_run() - 1);
        for (at, (&i, (age, time))) in runs.iter().zip(&cols).enumerate() {
            let (dot, dot_sty) = self.run_dot(i, st);
            let when = format!(" {age:<age_w$}  {time:>time_w$}  ");
            let room = w.saturating_sub(3 + when.len());
            let words = trunc(&self.run_words(i), room, self.ellipsis());
            let pad = " ".repeat(room.saturating_sub(words.chars().count()) + 1);
            let mut line = Line::from(vec![
                Span::styled(format!(" {dot}"), dot_sty),
                Span::styled(when, st.dim),
                Span::styled(words + &pad, st.value),
            ]);
            if pos == at + g.first_run() {
                sel_line = body.len();
                let spans = line.spans.into_iter();
                line = Line::from(spans.map(|s| s.style(st.sel)).collect::<Vec<_>>());
                line = line.style(st.sel_bg);
            }
            body.push(line);
        }
        if runs.is_empty() {
            body.push(Line::styled(" None saved.", st.dim));
        }
        (body, sel_line)
    }

    /// What can be done with the picked run, `w` wide.
    fn action_lines(&self, w: usize, st: &MenuStyles) -> Vec<Line<'static>> {
        let acts = self.acts().iter().enumerate();
        acts.map(|(i, act)| {
            let (label, opens, key) = act.label();
            let dots = if opens { st.ellipsis } else { "" };
            let style = match act {
                Act::Start | Act::StartLikeThis => st.on,
                _ => st.label,
            };
            let is_sel = self.details == Some(i);
            action_line((&format!("{label}{dots}"), style), key, is_sel, w, st)
        })
        .collect()
    }

    /// The dialog of what to do with the run picked in its targets' dialog.
    fn draw_actions(&self, f: &mut Frame, area: Rect, sel: usize) {
        let Some(i) = self.run() else { return };
        let st = MenuStyles::new(self.ascii, &self.theme);
        let width = ACTIONS_W.min(area.width.saturating_sub(4));
        let inner_w = width.saturating_sub(2) as usize;
        let body = self.action_lines(inner_w, &st);
        let title = format!("run {}", self.age(i));
        let title = trunc(&title, inner_w.saturating_sub(2), self.ellipsis());
        let title = Line::from(Span::styled(
            format!(" {title} "),
            dialog_title_style(&self.theme),
        ));
        let focus = Focus::line(sel);
        render_dialog_box_with_footer(f, area, body, width, title, None, focus, &self.theme);
    }

    /// The right pane of a row's dialog, `w` wide: the picked run's details, in
    /// at most `room` lines.  As tall as any of the listed runs needs, so the
    /// dialog keeps its size.
    fn details_info(&self, w: usize, room: usize, st: &MenuStyles) -> Vec<Line<'static>> {
        let fit = |info| {
            let mut targets = DETAILS_TARGETS;
            let mut body = self.info_lines(info, w, targets, st);
            while body.len() > room && targets > 1 {
                targets -= 1;
                body = self.info_lines(info, w, targets, st);
            }
            body.truncate(room);
            body
        };
        let info = match (self.picked_run(), self.head()) {
            (Some(i), _) => Info::Run(i),
            (None, Some(Act::Rename)) => Info::Name,
            (None, Some(Act::Delete)) => Info::Delete,
            _ => Info::New,
        };
        let mut body = fit(info);
        if let Some(g) = self.group() {
            let runs = g.runs.iter().map(|&i| Info::Run(i));
            let infos = std::iter::once(Info::New).chain(runs);
            let tallest = infos.map(|info| fit(info).len()).max().unwrap_or(0);
            body.resize(tallest, Line::raw(""));
        }
        body
    }

    /// A row's dialog: its runs on the left, the picked
    /// one's details on the right; or above them, when it's too narrow.
    /// It's where the menu was, if that leaves room for all of it; else it has
    /// the screen to itself, but for the status line.
    fn draw_details(&self, f: &mut Frame, area: Rect, header: Header) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let width = DETAILS_MAX_W.min(area.width.saturating_sub(4));
        let inner_w = width.saturating_sub(2) as usize;
        let side_by_side = inner_w > DETAILS_LEFT_MIN_W + DETAILS_RIGHT_MIN_W;
        let visible = area.height.saturating_sub(3) as usize;

        let (width, body, sel_line) = if side_by_side {
            let left_w = (inner_w * 2 / 5).clamp(DETAILS_LEFT_MIN_W, DETAILS_LEFT_MAX_W);
            let (mut left, mut sel_line) = self.details_menu(left_w, &st);
            let mut right = self.details_info(inner_w - left_w - 1, visible, &st);
            // A long list scrolls by itself: the details stay in view.
            let visible = visible.max(1);
            if left.len() > visible {
                let top = (sel_line + 1).saturating_sub(visible);
                left.drain(..top);
                left.truncate(visible);
                right.truncate(visible);
                sel_line -= top;
            }
            let h = left.len().max(right.len());
            left.resize(h, Line::raw(""));
            right.resize(h, Line::raw(""));
            let rows = left.into_iter().zip(right).map(|(left, right)| {
                let pad = " ".repeat(left_w.saturating_sub(left.width()));
                let mut spans = flat_spans(left);
                spans.push(Span::raw(pad));
                spans.push(Span::styled("\u{2502}", st.rule));
                spans.extend(flat_spans(right));
                Line::from(spans)
            });
            let mut rows: Vec<_> = rows.collect();
            if h < visible {
                let blank = [
                    Span::raw(" ".repeat(left_w)),
                    Span::styled("\u{2502}", st.rule),
                ];
                rows.insert(0, Line::from_iter(blank));
                sel_line += 1;
            }
            (width, rows, sel_line)
        } else {
            let width = width.min(DETAILS_STACKED_MAX_W);
            let w = width.saturating_sub(2) as usize;
            let mut body = self.details_info(w, usize::MAX, &st);
            body.push(Line::raw(""));
            let (menu, sel_line) = self.details_menu(w, &st);
            let sel_line = body.len() + sel_line;
            body.extend(menu);
            if body.len() < visible {
                body.insert(0, Line::raw(""));
                (width, body, sel_line + 1)
            } else {
                (width, body, sel_line)
            }
        };

        let first = self.list_pos == Some(0) && (side_by_side || area.height > 12);
        let focus = Focus::cursor(sel_line, sel_line > 0, first, false);
        let title = trunc(
            &self.title(),
            (width as usize).saturating_sub(4),
            self.ellipsis(),
        );
        let title = Line::from(Span::styled(
            format!(" {title} "),
            dialog_title_style(&self.theme),
        ));
        let h = (body.len() as u16 + 2).min(area.height - 1);
        let y = if header.bottom() + h < area.bottom() {
            self.draw_header(f, area, header);
            header.bottom()
        } else {
            area.y + (area.height - 1 - h) / 2
        };
        let place = Rect::new(area.x, y, area.width, h);
        let theme = &self.theme;
        let dialog =
            render_dialog_box_with_footer(f, place, body, width, title, None, focus, theme);
        self.draw_status(f, Rect::new(dialog.x, y + h, dialog.width, 1));
    }

    /// What a confirm dialog asks, at most `w` wide, and its title.
    fn confirm_text(
        &self,
        ask: Ask,
        w: usize,
        st: &MenuStyles,
    ) -> (&'static str, Vec<Line<'static>>) {
        let warn = Style::default().fg(self.theme.dlg_warning);
        match ask {
            Ask::DeleteRun(i) => {
                let (age, time) = (self.age(i), self.run_time(i));
                let run = format!("{age}, ran {time}, {}", self.run_words(i));
                let run = trunc(&run, w.saturating_sub(2), self.ellipsis());
                let body = vec![
                    Line::styled(" Delete this run?", warn),
                    Line::styled(format!(" {run}"), st.label),
                ];
                (" delete run ", body)
            }
            Ask::DeleteList => {
                let what = trunc(&self.title(), POPUP_W as usize - 14, self.ellipsis());
                let n = self.group().map_or(0, |g| g.runs.len());
                if self.group().and_then(Group::unnamed_preset).is_some() {
                    let runs = match n {
                        1 => "the saved run".to_string(),
                        n => format!("all {n} saved runs"),
                    };
                    let body = vec![
                        Line::styled(format!(" Delete {runs}?"), warn),
                        Line::styled(format!(" '{what}' stays in the menu."), st.label),
                    ];
                    return (" delete runs ", body);
                }
                let runs = match n {
                    0 => "It has no saved runs.".to_string(),
                    1 => "Its saved run goes too.".to_string(),
                    n => format!("All {n} of its saved runs go too."),
                };
                let runs = trunc(&runs, w.saturating_sub(2), self.ellipsis());
                let body = vec![
                    Line::styled(format!(" Delete '{what}'?"), warn),
                    Line::styled(format!(" {runs}"), st.label),
                ];
                (" delete ", body)
            }
            Ask::ClearHistory => {
                let [what, kept] = self.clear_text();
                let body = vec![
                    Line::styled(format!(" {what}"), warn),
                    Line::styled(format!(" {kept}"), st.label),
                ];
                (" clear history ", body)
            }
        }
    }

    fn draw_popup(&self, f: &mut Frame, area: Rect, popup: &Popup) {
        let st = MenuStyles::new(self.ascii, &self.theme);
        let inner_w = POPUP_W.min(area.width.saturating_sub(4)).saturating_sub(2) as usize;
        let mut focus = Focus::line(0);
        let (title, body) = match popup {
            Popup::Rename(buf) => {
                // The end of a long name, where the typing is.
                let skip = buf.chars().count().saturating_sub(POPUP_W as usize - 12);
                let tail: String = buf.chars().skip(skip).collect();
                let caret = if self.ascii { "_" } else { "\u{258f}" };
                let mut body = vec![Line::from(vec![
                    Span::styled(" Name: ", st.label),
                    Span::styled(tail, st.value),
                    Span::styled(caret, st.label),
                ])];
                let is_named = self.group().is_some_and(|g| g.name.is_some());
                if is_named {
                    body.push(Line::raw(""));
                    body.push(Line::styled(" Leave it empty to remove the name.", st.dim));
                }
                let title = if is_named {
                    " rename "
                } else {
                    " name these targets "
                };
                (title, body)
            }
            Popup::Confirm { ask, yes } => {
                let warn = Style::default().fg(self.theme.dlg_warning);
                let (title, mut body) = self.confirm_text(*ask, inner_w, &st);
                body.push(Line::raw(""));
                focus = Focus::cursor(body.len() + usize::from(!yes), false, *yes, !yes);
                body.push(action_line(("Confirm", warn), "", *yes, inner_w, &st));
                body.push(action_line(("Cancel", st.label), "Esc", !yes, inner_w, &st));
                (title, body)
            }
        };
        let title = Line::from(Span::styled(title, dialog_title_style(&self.theme)));
        render_dialog_box_with_footer(f, area, body, POPUP_W, title, None, focus, &self.theme);
    }
}

/// Made-up probe `n`: a latency that drifts, with some jitter, a spike now and
/// then, and the odd drop.
fn demo_sample(n: u64) -> Sample {
    // SplitMix64: scattered, but the same for the same `n`.
    let mut x = n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let jitter = (x >> 32) as f64 / u32::MAX as f64;
    match x % 100 {
        0..3 => Sample::Drop,
        3..10 => Sample::Hit(60.0 + 35.0 * jitter),
        _ => Sample::Hit(26.0 + 16.0 * (n as f64 / 7.0).sin() + 22.0 * jitter),
    }
}

/// A line's spans with the line's own style put on each, to join to others.
fn flat_spans(line: Line<'static>) -> Vec<Span<'static>> {
    let style = line.style;
    line.spans
        .into_iter()
        .map(|s| Span::styled(s.content, style.patch(s.style)))
        .collect()
}

/// A row of a dialog's action menu, `w` wide: its label, and something about it
/// (its key, say) on the right.
fn action_line(
    (label, style): (&str, Style),
    right: &str,
    is_sel: bool,
    w: usize,
    st: &MenuStyles,
) -> Line<'static> {
    let used = 2 + label.chars().count() + right.chars().count();
    let pad = " ".repeat(w.saturating_sub(used));
    let (label_sty, key_sty) = if is_sel {
        (st.sel, st.sel)
    } else {
        (style, st.dim)
    };
    let line = Line::from(vec![
        Span::styled(format!(" {label}{pad}"), label_sty),
        Span::styled(format!("{right} "), key_sty),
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

/// Compact age: "3m ago", "yesterday", "5d ago", then the date: "18 Dec".
fn age_str(at_ms: u64) -> String {
    let secs = epoch_ms().saturating_sub(at_ms) / 1000;
    match secs {
        0..60 => format!("{secs}s ago"),
        60..3_600 => format!("{}m ago", secs / 60),
        3_600..86_400 => format!("{}h ago", secs / 3_600),
        86_400..172_800 => "yesterday".to_string(),
        172_800..604_800 => format!("{}d ago", secs / 86_400),
        _ => {
            let date = DateTime::<Utc>::from_timestamp((at_ms / 1000) as i64, 0);
            // The year too, once the month alone could be this year's.
            let format = if secs < 300 * 86_400 {
                "%-d %b"
            } else {
                "%-d %b %Y"
            };
            date.unwrap_or_default().format(format).to_string()
        }
    }
}

/// How each of a run's targets did, as the exit summary has it.
fn run_quality(s: &SessionFile) -> Vec<QualityCell> {
    let warn_rtt = s.warn_rtt();
    let cell = |d| run_quality_cell(&saved_target_state(d), warn_rtt);
    s.target_data.iter().map(cell).collect()
}

/// How bad a quality is: 0 is too little data to say, 1 good, 3 the worst.
fn severity(cell: QualityCell) -> u8 {
    match cell {
        QualityCell::NoData => 0,
        QualityCell::Good => 1,
        QualityCell::Lossy | QualityCell::Word(..) => 2,
        QualityCell::Struggling | QualityCell::NoReply => 3,
    }
}

/// Settings in a few words: "ekg, by avg, every 500ms".
fn setting_words(settings: &[(String, String)]) -> String {
    if settings.is_empty() {
        return "default settings".to_string();
    }
    let word = |(name, value): &(String, String)| match (name.as_str(), value.as_str()) {
        ("view", v) => v.to_string(),
        ("columns", _) => "custom columns".to_string(),
        ("sort", "none") => "unsorted".to_string(),
        ("sort", v) => format!("by {v}"),
        ("interval", v) => format!("every {v}"),
        (name, "on") => name.to_string(),
        (name, v) => format!("{name} {v}"),
    };
    settings.iter().map(word).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;
    use ratatui::{backend::TestBackend, style::Color, Terminal};

    const HOME: &[&str] = &["192.168.1.1,label=router", "example.net"];

    fn sess(targets: &[&str]) -> (PathBuf, SessionFile) {
        let file = SessionFile {
            version: session::SESSION_VERSION,
            started_at: crate::output::epoch_ms_to_iso(epoch_ms() - 8_140_500),
            saved_at: crate::output::epoch_ms_to_iso(epoch_ms() - 7_300_000),
            targets: targets.iter().map(|t| t.to_string()).collect(),
            args: vec![vec!["--view".into(), "graph".into()]],
            extra_stats: default_columns(),
            single_stats: None,
            hidden_base_stats: vec![],
            column_vis: Default::default(),
            target_data: vec![],
        };
        (PathBuf::from("/nonexistent/vlat-test.json"), file)
    }

    fn default_columns() -> Vec<String> {
        let columns = crate::cli::default_extra_stats();
        columns.iter().map(|c| c.cli_name().to_string()).collect()
    }

    /// With HOME named, if there's a run of it.
    fn state_in(dir: &Path, sessions: Vec<(PathBuf, SessionFile)>) -> WelcomeState {
        let mut lists = vec![TargetList {
            name: "home".into(),
            targets: HOME.iter().map(|t| t.to_string()).collect(),
        }];
        lists.retain(|l| sessions.iter().any(|(_, s)| s.targets == l.targets));
        WelcomeState::new(ThemeName::Default, false, dir.into(), sessions, lists)
    }

    fn state(sessions: Vec<(PathBuf, SessionFile)>) -> WelcomeState {
        state_in(Path::new("/nonexistent"), sessions)
    }

    fn temp_dir(what: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vlat-test-{what}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Presses Enter until the menu is left: at most once for each dialog on
    /// the way from the menu to a run's actions.
    fn enter(st: &mut WelcomeState) -> Option<WelcomeChoice> {
        (0..3).find_map(|_| match press(st, KeyCode::Enter) {
            Outcome::Exit(choice) => choice.map(|c| *c),
            Outcome::Stay => None,
        })
    }

    /// Whether Enter gets to starting the run in `file`.
    fn starts(st: &mut WelcomeState, file: &str) -> bool {
        matches!(enter(st), Some(WelcomeChoice::Restart(p, _)) if p.ends_with(file))
    }

    /// Opens the selected list's dialog, if it isn't yet, and what names it.
    fn open_rename(st: &mut WelcomeState) {
        if st.list_pos.is_none() {
            press(st, KeyCode::Enter);
        }
        for key in [KeyCode::Home, KeyCode::Down, KeyCode::Enter] {
            press(st, key);
        }
        assert!(matches!(st.popup, Some(Popup::Rename(_))));
    }

    /// Names the selected list, and goes back to the menu.
    fn type_name(st: &mut WelcomeState, name: &str) {
        open_rename(st);
        st.popup = Some(Popup::Rename(name.into()));
        press(st, KeyCode::Enter);
        if st.list_pos.is_some() {
            press(st, KeyCode::Esc);
        }
    }

    /// Deletes the picked run, or from the menu the whole list.
    fn confirm_delete(st: &mut WelcomeState) {
        if st.list_pos.is_none() {
            ask_delete_list(st);
        } else {
            press(st, KeyCode::Enter);
            press(st, KeyCode::Char('d'));
        }
        press(st, KeyCode::Up);
        press(st, KeyCode::Enter);
    }

    /// From the menu, to the question whether to delete the whole list.
    fn ask_delete_list(st: &mut WelcomeState) {
        press(st, KeyCode::Enter);
        while st.head() != Some(Act::Delete) {
            press(st, KeyCode::Down);
        }
        press(st, KeyCode::Enter);
        assert!(matches!(
            st.popup,
            Some(Popup::Confirm {
                ask: Ask::DeleteList,
                ..
            })
        ));
    }

    fn some_sessions() -> Vec<(PathBuf, SessionFile)> {
        vec![sess(&["8.8.8.8", "1.1.1.1"]), sess(HOME)]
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
    fn starts_on_the_latest_named_session_and_enter_twice_restarts_it() {
        let mut st = state(some_sessions());
        assert_eq!(st.title(), "home");
        press(&mut st, KeyCode::Right);
        assert_eq!(st.list_pos, None, "Right does nothing");
        assert!(matches!(press(&mut st, KeyCode::Enter), Outcome::Stay));
        assert_eq!(st.list_pos, Some(0));
        assert!(starts(&mut st, "vlat-test.json"));
    }

    #[test]
    fn cursor_steps_over_rules_and_stops_at_the_ends() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Up);
        assert_eq!(st.cursor, Item::List(0));
        for want in [Item::List(1), Item::List(2), Item::List(3)] {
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
        assert_eq!((st.cursor, st.groups[0].preset), (Item::List(0), Some(0)));
        let s = screen(&st, 80, 24);
        assert!(s.contains(TIP.1), "{s}");
        let at = |text: &str| s.find(text).unwrap_or_else(|| panic!("no {text}: {s}"));
        assert!(at("Try one of these") < at("Nothing yet."), "{s}");
        assert!(!s.contains("Named targets"), "{s}");
        for p in PRESETS {
            assert!(s.contains(p.name), "{s}");
        }
        // With no runs to pick from, Enter starts it.
        assert!(matches!(press(&mut st, KeyCode::Enter),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::Preset(p) if p == &PRESETS[0])));
        assert_eq!(st.list_pos, None);
    }

    /// Runs of a preset, and of other targets, newest first.
    fn preset_runs(dir: &Path) -> Vec<(PathBuf, SessionFile)> {
        let mut sessions = vec![
            sess(PRESETS[1].targets),
            sess(&["9.9.9.9"]),
            sess(PRESETS[1].targets),
        ];
        sessions[2].1.targets.reverse();
        for (i, s) in sessions.iter_mut().enumerate() {
            s.0 = dir.join(format!("{i}.json"));
            std::fs::write(&s.0, "{}").unwrap();
        }
        sessions
    }

    #[test]
    fn a_preset_keeps_its_runs_in_its_own_row() {
        let dir = temp_dir("preset-runs");
        let mut st = state_in(&dir, preset_runs(&dir));
        assert_eq!(st.title(), "9.9.9.9");
        assert_eq!(st.groups.len(), 1 + PRESETS.len());
        st.cursor = Item::List(2);
        assert_eq!(st.title(), PRESETS[1].name);
        let s = screen(&st, 80, 30);
        let row = s.lines().find(|l| l.contains(PRESETS[1].name)).unwrap();
        assert!(row.contains("2h ago"), "{s}");
        press(&mut st, KeyCode::Enter);
        let s = screen(&st, 80, 30);
        for text in ["Delete runs", "Runs (2)", "view graph"] {
            assert!(s.contains(text), "no {text}: {s}");
        }
        assert!(!s.contains("Name targets"), "{s}");
        // As it was last run, and not as the preset has it.
        assert!(starts(&mut st, "0.json"));

        // Its runs can be deleted, but not the preset.
        st.list_pos = None;
        ask_delete_list(&mut st);
        let s = screen(&st, 80, 30);
        assert!(s.contains("Delete all 2 saved runs?"), "{s}");
        press(&mut st, KeyCode::Up);
        press(&mut st, KeyCode::Enter);
        assert_eq!(left(&dir), [false, true, false, false]);
        assert_eq!(st.title(), PRESETS[1].name);
        assert_eq!(st.list_pos, Some(0));
        assert!(!screen(&st, 80, 30).contains("Delete runs"));
        // Back in the menu, Enter starts it now.
        press(&mut st, KeyCode::Esc);
        assert!(matches!(press(&mut st, KeyCode::Enter),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::Preset(p) if p == &PRESETS[1])));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_preset_named_on_the_command_line_is_a_named_list() {
        let dir = temp_dir("preset-name");
        let specs = PRESETS[1].target_specs();
        let lists = session::rename_list(&dir, "is it me", &specs).unwrap();
        let sessions = preset_runs(&dir);
        let mut st = WelcomeState::new(ThemeName::Default, false, dir.clone(), sessions, lists);
        assert_eq!(
            (st.cursor, st.title().as_str()),
            (Item::List(0), "is it me")
        );
        assert_eq!(st.groups.len(), 1 + PRESETS.len());
        // Its runs aren't part of the history.
        st.clear_history();
        assert_eq!(left(&dir), [true, false, true, false]);
        // Without its name it's back among the presets, with its runs.
        type_name(&mut st, "");
        assert_eq!(st.title(), PRESETS[1].name);
        assert_eq!(st.group().unwrap().runs.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn with_only_presets_run_it_starts_on_the_latest() {
        let st = state(vec![sess(PRESETS[3].targets), sess(PRESETS[1].targets)]);
        assert_eq!(st.title(), PRESETS[3].name);
        let s = screen(&st, 80, 30);
        assert!(
            s.contains("Nothing yet.") && s.contains("Clear history"),
            "{s}"
        );
    }

    #[test]
    fn clearing_history_asks_first_and_keeps_named_sessions() {
        let dir = std::env::temp_dir().join(format!("vlat-test-clear-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut sessions = some_sessions();
        sessions.push(sess(PRESETS[0].targets));
        let files: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.json"))).collect();
        for (s, file) in sessions.iter_mut().zip(&files) {
            std::fs::write(file, "{}").unwrap();
            s.0 = file.clone();
        }
        let left = || files.iter().map(|f| f.exists()).collect::<Vec<_>>();

        let mut st = state(sessions);
        st.cursor = Item::ClearHistory;
        press(&mut st, KeyCode::Enter);
        assert!(screen(&st, 80, 24).contains("Deletes all 2 unnamed runs."));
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
        assert_eq!(st.cursor, Item::List(0));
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
    fn keys_work_only_where_they_are_shown() {
        let nothing = |st: &mut WelcomeState, keys: &str| {
            for key in keys.chars() {
                assert!(matches!(press(st, KeyCode::Char(key)), Outcome::Stay));
                assert!(st.popup.is_none() && st.flash.is_none(), "{key}");
            }
        };
        let mut st = state(vec![]);
        nothing(&mut st, "rdsc?x");
        let mut st = state(some_sessions());
        let s = screen(&st, 80, 30);
        for text in ["  x ", "  q "] {
            assert!(s.contains(text), "no {text}: {s}");
        }
        nothing(&mut st, "rdsc?");
        press(&mut st, KeyCode::Enter);
        nothing(&mut st, "rdsc?xt");
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Enter);
        assert!(screen(&st, 80, 30).contains("Delete 'home'?"));
        press(&mut st, KeyCode::Esc);
        // A run's actions have theirs beside them.
        press(&mut st, KeyCode::Down);
        nothing(&mut st, "rdsc?xt");
        press(&mut st, KeyCode::Enter);
        nothing(&mut st, "r?xt");
        assert!(matches!(
            press(&mut st, KeyCode::Char('s')),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::Summary(..))
        ));
        assert!(matches!(
            press(&mut st, KeyCode::Char('f')),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::FullStats(..))
        ));
        assert!(matches!(press(&mut st, KeyCode::Char('j')), Outcome::Stay));
        assert!(matches!(
            press(&mut st, KeyCode::Char('J')),
            Outcome::Exit(Some(c)) if matches!(*c, WelcomeChoice::SummaryJson(..))
        ));
    }

    #[test]
    fn a_row_has_its_dialog_in_place_of_the_menu() {
        let mut st = state(graded_runs());
        for item in [Item::List(0), Item::List(1)] {
            for (w, h) in [(120, 40), (80, 24), (50, 24), (80, 12)] {
                (st.cursor, st.list_pos, st.details) = (item, None, None);
                st.list_pos = Some(0);
                let s = screen(&st, w, h);
                assert!(
                    s.contains("Start new run") && !s.contains('\u{23ce}'),
                    "{s}"
                );
                assert!(
                    !s.contains("Try one of these") && !s.contains(env!("CARGO_PKG_VERSION")),
                    "{s}"
                );
                assert!(!s.contains(TIP.1), "{s}");
                // What it says about a key is right under it.
                st.flash("copied", false);
                let s = screen(&st, w, h);
                let lines: Vec<_> = s.lines().collect();
                let at = lines.iter().position(|l| l.contains("copied")).unwrap();
                assert!(lines[at - 1].contains('\u{2570}'), "{s}");
                st.flash = None;
            }
        }
    }

    #[test]
    fn a_run_offers_its_settings_only_if_start_has_others() {
        let mut st = state(graded_runs());
        let label = Act::StartLikeThis.label().0;
        for (pos, offered) in [(3, false), (4, true), (5, true)] {
            (st.list_pos, st.details) = (Some(pos), Some(0));
            assert_eq!(screen(&st, 100, 30).contains(label), offered, "{pos}");
        }
        // The same settings as the latest, in an earlier run.
        st.sessions[2].1.args = st.sessions[0].1.args.clone();
        assert!(!screen(&st, 100, 30).contains(label));
    }

    #[test]
    fn the_recent_column_above_the_menu_moves() {
        let st = state(vec![]);
        let text = |step| -> Vec<String> {
            let spans = st.demo_spans(step, 80).into_iter();
            spans.map(|s| s.content.into_owned()).collect()
        };
        assert!(text(0).len() == DEMO_W && !text(0).contains(&" ".to_string()));
        // The newest is on the left; the others move over.
        assert_eq!(text(1)[1..], text(0)[..DEMO_W - 1]);
        let drops = (0..400).filter(|&n| demo_sample(n).is_drop()).count();
        assert!((2..30).contains(&drops), "{drops}");
        let shown = |h| screen(&st, 80, h).contains(&text(0).concat());
        assert!(shown(24) && !shown(11));
    }

    #[test]
    fn shift_t_changes_the_theme_with_a_notice() {
        let mut st = state(some_sessions());
        assert!(!screen(&st, 80, 30).contains("theme"));
        press(&mut st, KeyCode::Char('T'));
        let s = screen(&st, 80, 30);
        assert!(
            s.contains("theme changed") && s.contains("theme: nord"),
            "{s}"
        );
        // The next key closes it, and still does what it's for.
        press(&mut st, KeyCode::Enter);
        assert!(st.theme_notice.is_none() && st.list_pos == Some(0));
        // No notice over a dialog, and just a letter in a name.
        press(&mut st, KeyCode::Char('T'));
        assert!(st.theme_notice.is_none() && st.theme.name == "gruvbox");
        open_rename(&mut st);
        press(&mut st, KeyCode::Char('T'));
        assert_eq!(st.theme.name, "gruvbox");
    }

    #[test]
    fn start_tells_of_the_new_run_and_not_the_latest() {
        let mut st = state(graded_runs());
        assert!(screen(&st, 120, 30).contains("Last run 2h ago"));
        press(&mut st, KeyCode::Enter);
        // Narrow, so that there's no preview behind it.
        let s = screen(&st, 80, 30);
        assert!(s.contains("A new run, with the latest settings."), "{s}");
        assert!(!s.contains("quality") && !s.contains("probes"), "{s}");
        let start = s.lines().position(|l| l.contains("Start new run")).unwrap();
        let above = s.lines().nth(start - 1).unwrap();
        assert!(above.chars().all(|c| " \u{2502}".contains(c)), "{s}");
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 80, 30);
        assert!(
            s.contains("Rename targets\u{2026}") && s.contains("A name for these"),
            "{s}"
        );
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 80, 30);
        assert!(s.contains("Deletes the name and all the saved"), "{s}");
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 80, 30);
        assert!(s.contains("ran 14m \u{b7} 1,680 probes"), "{s}");
    }

    #[test]
    fn deleting_keeps_the_place_and_ends_on_the_presets() {
        let dir = temp_dir("delete-place");
        let mut st = state_in(&dir, some_sessions());
        confirm_delete(&mut st);
        assert_eq!(st.title(), "8.8.8.8, 1.1.1.1");
        confirm_delete(&mut st);
        assert_eq!((st.cursor, st.groups[0].preset), (Item::List(0), Some(0)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn confirm_dialogs_show_both_choices_even_when_short() {
        let mut st = state(some_sessions());
        ask_delete_list(&mut st);
        for (w, h) in [(80, 24), (40, 12)] {
            let s = screen(&st, w, h);
            assert!(s.contains("Confirm") && s.contains("Cancel"), "{s}");
        }
    }

    #[test]
    fn letters_typed_in_a_name_are_not_commands() {
        let mut st = state(some_sessions());
        open_rename(&mut st);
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
            assert!(at("Named targets") < at("Recent") && at("Recent") < at("Try one"));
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
            for item in [Item::List(0), Item::List(2), Item::ClearHistory, Item::Quit] {
                let mut st = state(some_sessions());
                st.cursor = item;
                screen(&st, w, h);
                press(&mut st, KeyCode::Enter);
                screen(&st, w, h);
                for popup in [
                    Popup::confirm(Ask::DeleteList),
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

    /// Three runs of one target list, and another list, newest first.
    fn repeated_runs(dir: &Path) -> Vec<(PathBuf, SessionFile)> {
        let mut sessions = vec![
            sess(&["a.example", "b.example"]),
            sess(&["9.9.9.9"]),
            sess(&["b.example", "a.example"]),
            sess(&["a.example", "b.example"]),
        ];
        sessions[2].1.args = vec![vec!["--view".into(), "ekg".into()]];
        sessions[3].1.args.clear();
        for (i, s) in sessions.iter_mut().enumerate() {
            s.0 = dir.join(format!("{i}.json"));
            std::fs::write(&s.0, "{}").unwrap();
        }
        sessions
    }

    fn left(dir: &Path) -> [bool; 4] {
        [0, 1, 2, 3].map(|i| dir.join(format!("{i}.json")).exists())
    }

    #[test]
    fn sessions_with_the_same_targets_share_a_row() {
        let dir = temp_dir("runs");
        let mut st = state_in(&dir, repeated_runs(&dir));
        assert_eq!(st.groups.len(), 2 + PRESETS.len());
        let s = screen(&st, 80, 30);
        assert!(s.contains("  2h ago") && !s.contains("(3)"), "{s}");

        press(&mut st, KeyCode::Enter);
        let s = screen(&st, 80, 30);
        for text in [
            "Start new run",
            "Name targets\u{2026}",
            "Runs (3)",
            " graph ",
            " ekg ",
            "default settings",
            "A new run",
            "Settings",
            "view graph",
            "Delete targets\u{2026}",
        ] {
            assert!(s.contains(text), "no {text}: {s}");
        }
        assert!(!s.contains("Copy command") && !s.contains("$ vlat"), "{s}");
        // It opens on Start, which is for the latest.
        assert!(starts(&mut st, "0.json"));
        // The details follow the cursor, and Enter on a session opens the
        // rest of what can be done with it.
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 80, 30);
        assert!(s.contains("view ekg"), "{s}");
        assert!(matches!(press(&mut st, KeyCode::Enter), Outcome::Stay));
        let s = screen(&st, 80, 30);
        assert!(
            s.contains("Start with these settings") && s.contains("Copy command"),
            "{s}"
        );
        assert!(starts(&mut st, "2.json"));
        // Esc goes back a dialog at a time.
        press(&mut st, KeyCode::Esc);
        assert_eq!((st.list_pos, st.details), (Some(4), None));

        // Deleting is for the one the cursor is on, to the last.
        confirm_delete(&mut st);
        assert_eq!(left(&dir), [true, true, false, true]);
        assert!(st.list_pos == Some(4) && st.sessions[st.run().unwrap()].0.ends_with("3.json"));
        confirm_delete(&mut st);
        confirm_delete(&mut st);
        assert_eq!(left(&dir), [false, true, false, false]);
        assert_eq!((st.list_pos, st.cursor), (None, Item::List(0)));
        assert_eq!(st.title(), "9.9.9.9");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_name_is_for_the_targets_and_all_their_runs() {
        let dir = temp_dir("name-runs");
        let on_disk = |dir: &Path| {
            let lists = session::load_target_lists(dir).unwrap();
            lists.into_iter().map(|l| l.name).collect::<Vec<_>>()
        };
        let mut st = state_in(&dir, repeated_runs(&dir));
        type_name(&mut st, "home");
        assert_eq!(on_disk(&dir), ["home"]);
        assert_eq!((st.title().as_str(), st.run()), ("home", Some(0)));
        assert_eq!(st.group().unwrap().runs.len(), 3);
        assert!(starts(&mut st, "0.json"));
        press(&mut st, KeyCode::Esc);
        let s = screen(&st, 80, 30);
        assert!(s.contains("Named targets") && s.contains("  2h ago"), "{s}");

        // Clearing the history spares them all.
        st.clear_history();
        assert_eq!(left(&dir), [true, false, true, true]);

        // Without its runs the name stays, and can still be started.
        for _ in 0..3 {
            st.list_pos = Some(st.group().unwrap().first_run());
            confirm_delete(&mut st);
        }
        assert_eq!(left(&dir), [false; 4]);
        let s = screen(&st, 80, 30);
        assert!(
            s.contains("None saved.") && s.contains("All at their defaults."),
            "{s}"
        );
        st.list_pos = None;
        assert!(matches!(enter(&mut st),
            Some(WelcomeChoice::Targets(t)) if t == ["a.example", "b.example"]));

        type_name(&mut st, "work");
        assert_eq!(on_disk(&dir), ["work"]);
        type_name(&mut st, "");
        assert!(on_disk(&dir).is_empty() && st.groups.len() == PRESETS.len());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn deleting_a_row_deletes_its_name_and_runs() {
        let dir = temp_dir("delete-row");
        let mut st = state_in(&dir, repeated_runs(&dir));
        type_name(&mut st, "home");
        ask_delete_list(&mut st);
        assert!(screen(&st, 80, 30).contains("All 3 of its saved runs go too."));
        press(&mut st, KeyCode::Esc);
        press(&mut st, KeyCode::Esc);
        assert_eq!(left(&dir), [true; 4]);
        confirm_delete(&mut st);
        assert_eq!(left(&dir), [false, true, false, false]);
        assert!(session::load_target_lists(&dir).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn summary_commands_are_only_for_what_they_print() {
        let mut st = state(repeated_runs(&temp_dir("summary-cmd")));
        assert_eq!(st.summary_command(Some(0)).unwrap(), "vlat --summary");
        assert_eq!(st.summary_command(Some(2)), None);
        st.groups[0].name = Some("my home".into());
        let cmd = st.summary_command(Some(0)).unwrap();
        assert_eq!(cmd, "vlat --summary 'my home'");
        assert_eq!(st.summary_command(Some(2)), None);
    }

    #[test]
    fn a_lone_session_is_listed_too() {
        let mut st = state(some_sessions());
        press(&mut st, KeyCode::Enter);
        let s = screen(&st, 80, 24);
        for text in ["Start new run", "Runs", "view graph", "A new run"] {
            assert!(s.contains(text), "no {text}: {s}");
        }
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Enter);
        assert!(screen(&st, 80, 24).contains("Copy command"));
    }

    #[test]
    fn repeats_of_a_session_are_listed_with_their_settings() {
        let repeat = || sess(&["a.example"]);
        let mut st = state(vec![repeat(), repeat()]);
        press(&mut st, KeyCode::Enter);
        let s = screen(&st, 80, 24);
        // Beside Start too, as that's with the latest's; and in the details.
        assert_eq!(s.matches("graph").count(), 4, "{s}");
    }

    #[test]
    fn a_long_session_list_scrolls_beside_the_details() {
        let numbered = |i: usize| {
            let mut s = sess(&["a.example"]);
            s.1.args = vec![vec!["--window".into(), format!("{}s", 100 + i)]];
            s
        };
        let mut st = state((0..20).map(numbered).collect());
        press(&mut st, KeyCode::Enter);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        for i in 0..20 {
            press(&mut st, KeyCode::Down);
            let s = screen(&st, 80, 16);
            let window = format!("window 1m{}s", 40 + i);
            // Its settings, beside the list.
            assert!(s.contains(&window), "{s}");
            assert!(s.contains("ran 14m"), "{s}");
        }
    }

    #[test]
    fn session_list_draws_at_every_size() {
        let dir = temp_dir("sizes");
        let mut st = state_in(&dir, repeated_runs(&dir));
        press(&mut st, KeyCode::Enter);
        for (w, h) in [(1, 1), (8, 4), (20, 6), (40, 10), (80, 24), (200, 60)] {
            for ask in [Ask::DeleteRun(0), Ask::DeleteList] {
                st.popup = None;
                screen(&st, w, h);
                st.popup = Some(Popup::confirm(ask));
                screen(&st, w, h);
            }
        }
        std::fs::remove_dir_all(&dir).ok();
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

    /// `sent` probes of a target, `drops` lost, the rest answered in `ms`.
    fn data(label: &str, sent: u64, drops: u32, ms: f64) -> TargetData {
        let replies = sent - u64::from(drops);
        let mut d = TargetData {
            label: label.into(),
            custom_label: true,
            mode_label: "icmp".into(),
            port: None,
            exec_cmd: String::new(),
            addr: None,
            total_sent: sent,
            drops,
            dups: 0,
            latency_sum: ms * replies as f64,
            latency_sq_sum: ms * ms * replies as f64,
            jitter_sum: 0.1 * replies as f64,
            jitter_count: replies,
            lifetime_min: ms,
            lifetime_max: ms,
            max_drop_streak: 1,
            ip_changes: 0,
            srtt: ms,
            rtt_hist: Default::default(),
            jitter_hist: Default::default(),
            losses: None,
            bytes: None,
        };
        for _ in 0..replies {
            d.rtt_hist.insert(ms);
            d.jitter_hist.insert(0.1);
        }
        d
    }

    /// Three runs of HOME: all good, one lossy target, and too short to tell.
    fn graded_runs() -> Vec<(PathBuf, SessionFile)> {
        let now = epoch_ms();
        let ago = |mins: u64| crate::output::epoch_ms_to_iso(now - mins * 60_000);
        let run = |i: u64, saved: u64, mins: u64, args: &[&[&str]], data| {
            let mut s = sess(HOME);
            s.0 = format!("/nonexistent/{i}.json").into();
            s.1.saved_at = ago(saved);
            s.1.started_at = ago(saved + mins);
            let group = |g: &&[&str]| g.iter().map(|a| a.to_string()).collect();
            s.1.args = args.iter().map(group).collect();
            s.1.target_data = data;
            s
        };
        let good = vec![
            data("router", 840, 0, 1.2),
            data("example.net", 840, 0, 24.8),
        ];
        let lossy = vec![
            data("router", 840, 0, 1.2),
            data("example.net", 840, 84, 189.6),
        ];
        let short = vec![data("router", 2, 0, 1.2), data("example.net", 2, 0, 24.8)];
        let (ekg, graph) = (&["--view", "ekg"][..], &["--view", "graph"][..]);
        vec![
            run(0, 125, 14, &[ekg, &["--sort", "avg"]], good),
            run(1, 26 * 60, 190, &[graph], lossy),
            run(2, 3 * 24 * 60, 1, &[ekg, &["--interval", "500ms"]], short),
        ]
    }

    /// The colors of each cell drawn that has text, or a background.
    fn colors(st: &WelcomeState, w: u16, h: u16) -> Vec<(String, Style)> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| st.draw(f)).unwrap();
        let cells = t.backend().buffer().content().iter();
        cells
            .map(|c| (c.symbol().to_string(), c.style()))
            .filter(|(text, style)| text != " " || style.bg != Some(Color::Reset))
            .collect()
    }

    #[test]
    fn runs_show_when_how_long_and_how_they_went() {
        let mut st = state(graded_runs());
        press(&mut st, KeyCode::Enter);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 120, 30);
        for text in [
            "2h ago        14m  ekg, by avg",
            "yesterday  3h 10m  graph",
            "3d ago      1m 0s  ekg, every 500ms",
            "189.6ms     10%  lossy",
        ] {
            assert!(s.contains(text), "no {text}: {s}");
        }
        st.list_pos = Some(0);
        let dots = |st: &WelcomeState| {
            let cells = colors(st, 120, 30).into_iter();
            let dots = cells.filter(|(text, _)| text == "\u{25cf}");
            dots.map(|(_, style)| style.fg).collect::<Vec<_>>()
        };
        let t = &st.theme;
        let gray = Some(t.c(t.dlg_help_label));
        assert_eq!(dots(&st), [Some(t.rtt_good), Some(t.rtt_warn), gray]);
        // Without colors, the shape tells.
        st.theme = ThemeName::Nocolor.to_theme();
        let s = screen(&st, 120, 30);
        for text in ["+ 2h ago", "! yesterday", "- 3d ago"] {
            assert!(s.contains(text), "no {text}: {s}");
        }
    }

    #[test]
    fn loss_gives_way_before_the_quality_word() {
        let mut st = state(graded_runs());
        press(&mut st, KeyCode::Enter);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        press(&mut st, KeyCode::Down);
        let s = screen(&st, 80, 24);
        assert!(s.contains("loss") && s.contains(" UTC"), "{s}");
        let s = screen(&st, 36, 40);
        assert!(s.contains("quality") && !s.contains("loss"), "{s}");
    }

    #[test]
    fn every_dialog_takes_its_colors_from_the_theme() {
        for theme in ThemeName::value_variants() {
            let mut st = state(graded_runs());
            st.theme = theme.to_theme();
            let t = st.theme.clone();
            let mut allowed = vec![
                Color::Reset,
                Color::Black, // on the title color
                t.c(t.dlg_help_label),
                t.c(t.col_key_rule),
                t.dlg_help_key,
                t.dlg_help_title,
                t.dlg_warning,
                t.rtt_good,
                t.rtt_warn,
                t.drop_color,
                t.ip_change,
                t.c(t.grad_low),
                t.c(t.grad_mid),
                t.c(t.grad_high),
                t.drop_num_color(0.1),
            ];
            let demo = (0..200).flat_map(|step| st.demo_spans(step, 120));
            allowed.extend(demo.filter_map(|s| s.style.fg));
            let mut t2 = Terminal::new(TestBackend::new(3, 3)).unwrap();
            t2.draw(|f| f.render_widget(dialog_block(&t), f.area()))
                .unwrap();
            allowed.push(t2.backend().buffer()[(0, 0)].fg);
            let check = |st: &WelcomeState| {
                // Too short for the logo, which has the theme's gradient.
                for (text, style) in colors(st, 120, 24) {
                    for color in [style.fg, style.bg].into_iter().flatten() {
                        assert!(allowed.contains(&color), "{} {text:?} {color:?}", t.name);
                    }
                }
            };
            for item in st.items() {
                (st.cursor, st.list_pos, st.details) = (item, None, None);
                check(&st);
                press(&mut st, KeyCode::Enter);
                for _ in 0..5 {
                    check(&st);
                    press(&mut st, KeyCode::Down);
                }
                check(&st);
                press(&mut st, KeyCode::Enter);
                check(&st);
                for popup in [
                    Popup::Rename("x".into()),
                    Popup::confirm(Ask::DeleteRun(1)),
                    Popup::confirm(Ask::DeleteList),
                    Popup::confirm(Ask::ClearHistory),
                ] {
                    st.popup = Some(popup);
                    check(&st);
                }
                st.popup = None;
            }
        }
    }
}
