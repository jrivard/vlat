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

use super::{logo::LogoAnim, Theme};
use crate::cli::{OutputFormat, SortMode, ViewMode};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

mod notices;
pub use notices::*;
mod pickers;
pub use pickers::*;
mod help;
pub use help::*;
mod explain;
pub use explain::*;
mod save_defaults;
pub use save_defaults::*;
mod about;
pub use about::*;
mod columns;
pub use columns::*;
mod scale_picker;
pub use scale_picker::*;
mod span_picker;
pub use span_picker::*;
mod axis_step;
pub use axis_step::*;
mod dial;
use dial::*;
mod window_picker;
pub use window_picker::*;

// ── Main menu ─────────────────────────────────────────────────────────────────

/// A row of the main menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HelpItem {
    /// A divider between groups of rows.
    Separator,
    ViewMenu,
    AxisMenu,
    SortMenu,
    ThemeMenu,
    SetWindow,
    SetScale,
    SetSpan,
    ToggleExtraStats,
    ToggleColKeys,
    ToggleHeaders,
    FreezeToggle,
    LoggingMenu,
    ReResolve,
    SaveDefaults,
    Explain,
    Quit,
}

impl HelpItem {
    /// The key that does this from the normal view, as the menu shows it.
    /// In the menu, it selects the row and does what Enter would.
    pub fn hotkey(self) -> Option<char> {
        Some(match self {
            HelpItem::Separator => return None,
            HelpItem::ViewMenu => 'v',
            HelpItem::AxisMenu => 'a',
            HelpItem::SortMenu => 's',
            HelpItem::ThemeMenu => 't',
            HelpItem::SetWindow => 'w',
            HelpItem::SetScale => 'y',
            HelpItem::SetSpan => 'x',
            HelpItem::ToggleExtraStats => 'c',
            HelpItem::ToggleColKeys => 'k',
            HelpItem::ToggleHeaders => 'i',
            HelpItem::FreezeToggle => ' ',
            HelpItem::LoggingMenu => 'l',
            HelpItem::ReResolve => 'r',
            HelpItem::SaveDefaults => 'd',
            HelpItem::Explain => 'e',
            HelpItem::Quit => 'q',
        })
    }
}

/// Returns true if the item at `idx` should be skipped during Up/Down navigation.
pub fn nav_skip(items: &[HelpItem], idx: usize) -> bool {
    matches!(items.get(idx), None | Some(HelpItem::Separator))
}

/// Keys reflect display order (see VIEW_DISPLAY_ORDER below), not array index.
/// "list" and "single" share the '0' jump-key and a single picker slot - only
/// one of them is ever shown/reachable at a time, chosen by target count (see
/// the compact-section handling in the picker draw functions and the `_` arm
/// of `App::enter_view_id`).
pub const HELP_VIEWS: &[(&str, &str, &str)] = &[
    ("0", "list",   "one line per target, no graph"),
    ("1", "graph",  "fullscreen area chart"),
    ("7", "worm",   "retro worm screensaver"),
    ("6", "radar",  "radar sweep"),
    ("2", "ekg",    "EKG monitor"),
    ("3", "bars",   "vertical bars: RTT height, avg ─, p95 ╌, ghost trail"),
    ("4", "cards",  "grid of per-target panels"),
    ("8", "bubble",  "floating latency bubbles — size = avg RTT"),
    ("5", "scatter", "scatter plot: avg RTT vs packet loss (a: pick axes)"),
    // pong (index 9) is intentionally excluded from VIEW_DISPLAY_ORDER and
    // VIEW_PICKER_ORDER below - it's still WIP and hidden from the in-app
    // picker/hotkeys. The entry is kept here (and the view itself fully
    // implemented in ui/pong.rs) so it's not lost; re-add its index to both
    // order arrays below, and bump the "ambient" count in VIEW_GROUPS (and give it a HELP_VIEWS key), once
    // it's ready to ship.
    ("9", "pong",    "pong screensaver \u{2014} fast, jittery bounces mean rough latency; slow, steady ones mean a calm connection"),
    ("0", "single",  "detailed view for one target (single target only)"),
];

/// Maps a '1'..'9' hotkey position to a HELP_VIEWS index. This is exactly
/// VIEW_PICKER_ORDER minus its leading list/single slot, so the digit keys
/// count straight down the picker: the useful views first, ambient
/// screensavers last. list/single use '0' instead (handled separately - see
/// `App::enter_view_id`), and pong (index 9) is deliberately hidden (see
/// the comment above HELP_VIEWS).
/// Hotkey order: graph, ekg, bars, cards, scatter, radar, worm, bubble
pub const VIEW_DISPLAY_ORDER: &[usize] = &[1, 4, 5, 6, 8, 3, 2, 7];

/// Maps view-picker cursor index to HELP_VIEWS index: a merged list/single
/// slot followed by VIEW_DISPLAY_ORDER. The first (compact) slot holds index
/// 10 (single) as a sentinel meaning "list or single, whichever fits the
/// current target count" - the draw functions and `App::enter_view_id`'s `_` arm
/// both resolve it that way, so it never needs its own list (index 0) slot.
/// pong (index 9) is deliberately hidden (see the comment above HELP_VIEWS).
/// Display order: list/single, graph, ekg, bars, cards, scatter, radar, worm, bubble
pub const VIEW_PICKER_ORDER: &[usize] = &[10, 1, 4, 5, 6, 8, 3, 2, 7];

/// Section layout: (name, picker-cursor start, item count)
const VIEW_GROUPS: &[(&str, usize, usize)] = &[
    ("compact", 0, 1),
    ("timeline", 1, 2),
    ("snapshot", 3, 3),
    ("ambient", 6, 3),
];

pub const HELP_SORTS: &[(&str, &str)] = &[
    ("none", "specified order \u{2014} no automatic sorting"),
    ("name", "alphabetical by label or hostname"),
    ("avg", "lowest average RTT to top"),
    ("loss", "fewest packet drops to top"),
    ("jitter", "smoothest jitter to top"),
    ("mtr", "best combined latency and loss to top"),
    ("std", "most consistent RTT (lowest stddev) to top"),
    ("p01", "lowest best-case (p01) RTT to top"),
    ("p10", "lowest 10th-percentile RTT to top"),
    ("p50", "lowest median RTT to top"),
    ("p95", "lowest 95th-percentile RTT to top"),
    ("p99", "lowest 99th-percentile RTT to top"),
    ("cv", "lowest coefficient of variation (std/avg) to top"),
    (
        "jitpct",
        "lowest relative jitter (jitter/RTT medians) to top",
    ),
    ("srtt", "lowest smoothed RTT (RFC\u{00a0}6298 SRTT) to top"),
    ("seen", "most recently responded (host up) to top"),
    ("lost", "longest without a drop to top"),
];

/// Per-row symbol for the sort picker, one entry per `HELP_SORTS` row (same order).
/// Reuses the exact glyph the 'c' column dialog shows for the matching stat, so a
/// sort mode and its column read as the same thing across both dialogs.
const SORT_SYMBOLS_ASCII: &[&str] = &[
    " ", "a", "~", "v", "j", "w", "s", "0", "1", "p", "5", "9", "%", "J", "t", "u", "d",
];
const SORT_SYMBOLS_UNICODE: &[&str] = &[
    " ", "a", "\u{2248}", "\u{21e3}", "\u{03b4}", "\u{03a9}", "\u{00b1}", "\u{2080}", "\u{2081}",
    "\u{00bd}", "\u{2085}", "\u{2089}", "%", "\u{0394}", "\u{03c4}", "\u{2191}", "\u{2193}",
];

/// Section layout for the sort picker: (display name, start index into HELP_SORTS, item count)
pub const SORT_GROUPS: &[(&str, usize, usize)] = &[
    ("basic", 0, 2),   // none, name
    ("stats", 2, 5),   // avg, loss, jitter, mtr, std
    ("detail", 7, 10), // p01, p10, p50, p95, p99, cv, jitpct, srtt, seen, lost
];

pub const HELP_THEMES: &[&str] = &[
    "colorful",
    "nord",
    "gruvbox",
    "dracula",
    "solarized",
    "okabe",
    "highcontrast",
    "light",
    "phosphor",
    "retro",
    "greyscale",
    "nocolor",
];

/// Views whose drawing follows the shared chart scale (the ones where the
/// 'y' scale picker does something visible).
pub fn view_uses_scale(view: ViewMode) -> bool {
    use ViewMode as V;
    matches!(
        view,
        V::List | V::Single | V::Graph | V::Ekg | V::Bars | V::Pong
    )
}

/// Views that always auto-scale, ignoring a fixed chart scale.
pub fn view_auto_scale_only(view: ViewMode) -> bool {
    view == ViewMode::Cards
}

/// Fullscreen views where Up/Down step the chart scale. All of them also use
/// the 'y' picker, which the notice points to.
pub fn view_steps_scale(view: ViewMode) -> bool {
    matches!(view, ViewMode::Graph | ViewMode::Ekg | ViewMode::Bars)
}

/// Views with a time axis the 'x' picker can change (Left/Right step it).
pub fn view_uses_span(view: ViewMode) -> bool {
    matches!(view, ViewMode::Graph | ViewMode::Ekg)
}

/// Views where 'k' toggles the column-key legend.  The single view never
/// shows the legend: its stats are labelled with words instead.
pub fn view_uses_col_keys(view: ViewMode) -> bool {
    view != ViewMode::Single
}

/// Views with per-target header rows that 'i' toggles.
pub fn view_has_header_rows(view: ViewMode) -> bool {
    use ViewMode as V;
    matches!(
        view,
        V::Graph | V::Worm | V::Radar | V::Ekg | V::Pong | V::Bubble
    )
}

/// Views with an 'a' picker: scatter axes, or the worm/radar metric.
pub fn view_has_axis_menu(view: ViewMode) -> bool {
    matches!(view, ViewMode::Scatter | ViewMode::Worm | ViewMode::Radar)
}

/// The main menu's rows in `view`: settings to choose, then switches, then
/// actions, then quit.
pub fn help_menu_items(view: ViewMode) -> Vec<HelpItem> {
    use HelpItem as I;
    let mut items = vec![I::ViewMenu];
    if view_has_axis_menu(view) {
        items.push(I::AxisMenu);
    }
    items.extend([I::SortMenu, I::ThemeMenu, I::SetWindow]);
    if view_uses_scale(view) {
        items.push(I::SetScale);
    }
    if view_uses_span(view) {
        items.push(I::SetSpan);
    }
    items.extend([I::ToggleExtraStats, I::Separator]);
    if view_uses_col_keys(view) {
        items.push(I::ToggleColKeys);
    }
    if view_has_header_rows(view) {
        items.push(I::ToggleHeaders);
    }
    items.extend([
        I::FreezeToggle,
        I::Separator,
        I::LoggingMenu,
        I::ReResolve,
        I::SaveDefaults,
        I::Explain,
        I::Separator,
        I::Quit,
    ]);
    items
}

// ─────────────────────────────────────────────────────────────────────────────

/// Which axis list currently has keyboard focus in the scatter axis picker.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AxisField {
    X,
    Y,
}

/// The settings the defaults file can save, as the session has them now.
#[derive(Clone, Debug, PartialEq)]
pub struct DefaultsValues {
    pub view: Option<ViewMode>,
    pub theme: &'static str,
    pub sort: SortMode,
    pub keys: bool,
    pub window: u64,
    pub scale: Option<f64>,
    pub span: Option<u64>,
    /// The columns as a --columns value.
    pub cols: String,
    /// The single view's history rows (--history-rows).
    pub history_rows: u16,
}

/// What to do with each setting the defaults file can save: Some(true) =
/// save the current value, Some(false) = clear the key, None = leave it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SaveChoices {
    pub view: Option<bool>,
    pub theme: Option<bool>,
    pub sort: Option<bool>,
    pub keys: Option<bool>,
    pub window: Option<bool>,
    pub scale: Option<bool>,
    pub span: Option<bool>,
    pub cols: Option<bool>,
    pub history_rows: Option<bool>,
}

/// The settings as the defaults file has them; None where it doesn't set one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefaultsFileValues {
    pub view: Option<String>,
    pub theme: Option<String>,
    pub sort: Option<String>,
    pub keys: Option<String>,
    pub window: Option<String>,
    pub scale: Option<f64>,
    pub span: Option<u64>,
    pub cols: Option<String>,
    pub history_rows: Option<String>,
}

/// The "save defaults" dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveDefaultsDialog {
    pub config_path: String,
    pub cursor: usize,
    pub current: DefaultsValues,
    /// The current columns as a change from the default set, for display.
    pub cols_delta: String,
    pub save: SaveChoices,
    pub file: DefaultsFileValues,
}

// Only one dialog exists at a time, so the size of SaveDefaults doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(PartialEq)]
pub enum DialogMode {
    None,
    Warning {
        dismiss_at: crate::time::Instant,
        message: String,
    },
    /// The main menu ('h'). `cursor` is an item rather than a row, so it
    /// stays put when changing the view changes which rows there are.
    Help {
        logo: LogoAnim,
        cursor: HelpItem,
    },
    Explain {
        scroll: u16,
    },
    /// Undocumented about screen ('A'): logo, build version, and the effective
    /// command line for this session (snapshotted when the dialog opens).
    About {
        logo: LogoAnim,
        command: String,
    },
    FilenameInput {
        format: OutputFormat,
        input: String,
    },
    FreezeNotice {
        dismiss_at: crate::time::Instant,
        now_frozen: bool,
    },
    SortNotice {
        dismiss_at: crate::time::Instant,
        sort_mode: SortMode,
    },
    ThemeNotice {
        dismiss_at: crate::time::Instant,
        theme_name: &'static str,
    },
    /// Shown after an arrow key steps the chart scale or the time axis.
    AxisNotice {
        dismiss_at: crate::time::Instant,
        notice: AxisNotice,
    },
    SortPicker {
        cursor: usize,
    },
    ThemePicker {
        cursor: usize,
    },
    ViewPicker {
        cursor: usize,
    },
    /// Scatter-view axis picker ('a'). `cursor` indexes AxisMetric::ALL within
    /// whichever axis `field` currently has focus; selection is applied live
    /// to the active ScatterState as the cursor moves (see app/input), so this
    /// variant only needs to track navigation position.
    AxisPicker {
        cursor: usize,
        field: AxisField,
    },
    /// Single-metric picker ('a') shared by the worm and radar views. Single-
    /// column counterpart to `AxisPicker` - `cursor` indexes `AxisMetric::ALL`;
    /// the metric it lands on is applied live to whichever screensaver is
    /// active (WormState or RadarState) as the cursor moves (see app/input), so
    /// this variant only needs to track navigation position.
    MetricPicker {
        cursor: usize,
    },
    /// Chart-scale picker ('y'): auto, a preset off the wheel, or a typed max.
    ScalePicker(ScalePicker),
    /// Graph and EKG time-axis picker ('x'): auto, a preset off the wheel, or a typed span.
    SpanPicker(SpanPicker),
    ViewNotice {
        dismiss_at: crate::time::Instant,
        view: ViewMode,
    },
    /// Shown after the undocumented Ctrl-A toggles ASCII mode.
    AsciiNotice {
        dismiss_at: crate::time::Instant,
        now_ascii: bool,
    },
    /// Shown after 'r' asks for DNS to be looked up again.
    DnsNotice {
        dismiss_at: crate::time::Instant,
        lookup: DnsLookup,
    },
    /// Stats-window picker ('w'): lifetime, a preset off the dial, or a typed window.
    WindowPicker(WindowPicker),
    /// `identity` caches the effective on/off state of the 5 identity columns
    /// (mode, name, port, addr, resolve) - auto rules resolved when the dialog
    /// opens, then flipped to explicit on/off as the user toggles them.
    StatColumnToggle {
        cursor: usize,
        identity: [bool; 5],
    },
    SaveDefaults(SaveDefaultsDialog),
}

impl DialogMode {
    /// A notice that closes by itself, and on any key (which then does what
    /// it would have without it).
    pub fn is_toast(&self) -> bool {
        matches!(
            self,
            DialogMode::FreezeNotice { .. }
                | DialogMode::SortNotice { .. }
                | DialogMode::ThemeNotice { .. }
                | DialogMode::AxisNotice { .. }
                | DialogMode::ViewNotice { .. }
                | DialogMode::AsciiNotice { .. }
                | DialogMode::DnsNotice { .. }
        )
    }

    /// When a toast closes by itself.
    pub fn toast_dismiss_at(&self) -> Option<crate::time::Instant> {
        match self {
            DialogMode::FreezeNotice { dismiss_at, .. }
            | DialogMode::SortNotice { dismiss_at, .. }
            | DialogMode::ThemeNotice { dismiss_at, .. }
            | DialogMode::AxisNotice { dismiss_at, .. }
            | DialogMode::ViewNotice { dismiss_at, .. }
            | DialogMode::AsciiNotice { dismiss_at, .. }
            | DialogMode::DnsNotice { dismiss_at, .. } => Some(*dismiss_at),
            _ => None,
        }
    }
}

/// What asking for DNS to be looked up again did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DnsLookup {
    /// Turned off with --no-dns-refresh.
    Off,
    /// Looking up this many hostnames: none when there are only IP
    /// addresses, or their lookups are already running.
    Hosts(usize),
}

/// The main menu's height (rows + 2 border rows) in `view`, to make room
/// for it inline.
pub fn help_dialog_ideal_height(view: ViewMode) -> u16 {
    help_menu_items(view).len() as u16 + 2
}

pub fn centered_rect(width: u16, height: u16, r: Rect) -> Rect {
    let x = r.x + r.width.saturating_sub(width) / 2;
    let y = r.y + r.height.saturating_sub(height) / 2;
    let w = width.min(r.width);
    let h = height.min(r.height);
    Rect::new(x, y, w, h)
}

/// Blanks what's behind a dialog, and a row and column around it, so that it
/// stands apart from a busy view.
pub(crate) fn clear_behind(f: &mut Frame, dialog: Rect) {
    let margin = Rect::new(
        dialog.x.saturating_sub(1),
        dialog.y.saturating_sub(1),
        dialog.width + 1 + dialog.x.min(1),
        dialog.height + 1 + dialog.y.min(1),
    );
    f.render_widget(Clear, margin.intersection(f.area()));
}

/// The box around a dialog: rounded, in a quiet shade of the label color so its
/// title and selection stand out instead.
pub(crate) fn dialog_block(theme: &Theme) -> Block<'static> {
    let quiet = |c: u8| (u16::from(c) * 3 / 5) as u8;
    let (r, g, b) = theme.dlg_help_label;
    let color = theme.c((quiet(r), quiet(g), quiet(b)));
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
}

/// Black-on-title-color tag at the start of a dialog's title.
pub(crate) fn dialog_title_style(theme: &Theme) -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD)
}

/// A dialog title that is just the black-on-title-color tag.
fn dialog_title(text: &'static str, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(text, dialog_title_style(theme)))
}

/// The body lines a dialog keeps in view when it's too short for all of them:
/// `top..=bottom`, `bottom` past the end meaning the last line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Focus {
    top: usize,
    bottom: usize,
}

impl Focus {
    pub(crate) fn line(i: usize) -> Self {
        Self { top: i, bottom: i }
    }

    /// A cursor on line `row`, with what goes with it: everything above the
    /// first item (the hints), the section header just above an item that
    /// starts one, and everything below the last (a legend, the blank).
    pub(crate) fn cursor(row: usize, header_above: bool, first: bool, last: bool) -> Self {
        let top = if first {
            0
        } else {
            row - usize::from(header_above)
        };
        let bottom = if last { usize::MAX } else { row };
        Self { top, bottom }
    }
}

thread_local! {
    /// The title tag of the dialog last drawn, and how far it was scrolled.
    /// One dialog is open at a time; remembering where it was lets it stay
    /// put while the cursor moves within view, instead of snapping around.
    static DIALOG_SCROLL: std::cell::RefCell<(String, u16)> = Default::default();
}

/// How far to scroll `content_h` lines shown `visible` at a time, from
/// `prev`, so `focus` is in view: no further than it takes, and its top when
/// it can't all fit.
fn scroll_to_show(focus: Focus, prev: u16, content_h: u16, visible: u16) -> u16 {
    let max = content_h.saturating_sub(visible);
    let bottom = focus.bottom.min(content_h.saturating_sub(1) as usize) as u16;
    let top = (focus.top as u16).min(bottom);
    let mut scroll = prev.min(max);
    if bottom >= scroll + visible {
        scroll = (bottom + 1).saturating_sub(visible);
    }
    scroll.min(top).min(max)
}

/// Draws `body` in a bordered dialog box centered in `area`: `width` wide (at
/// most the screen less 4) and as tall as its content (at most the screen).
/// Too short for all of it, the body scrolls just far enough to show `focus`
/// (the cursor's line, say), from where it was last drawn when the same
/// dialog was, and a scrollbar marks the right edge.
/// Returns the box's area.
fn render_dialog_box(
    f: &mut Frame,
    area: Rect,
    body: Vec<Line<'_>>,
    width: u16,
    title: Line<'_>,
    focus: Focus,
    theme: &Theme,
) -> Rect {
    render_dialog_box_with_footer(f, area, body, width, title, None, focus, theme)
}

/// `render_dialog_box`, with `footer` on the bottom border.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_dialog_box_with_footer(
    f: &mut Frame,
    area: Rect,
    body: Vec<Line<'_>>,
    width: u16,
    title: Line<'_>,
    footer: Option<Line<'_>>,
    focus: Focus,
    theme: &Theme,
) -> Rect {
    let tag: String = title
        .spans
        .first()
        .map(|s| s.content.to_string())
        .unwrap_or_default();
    DIALOG_SCROLL.with_borrow_mut(|(last_tag, scroll)| {
        if *last_tag != tag {
            *scroll = 0;
            *last_tag = tag;
        }
        render_scrolled_box(f, area, body, width, title, footer, focus, scroll, theme)
    })
}

/// `render_dialog_box_with_footer`, for a box that stays open under others:
/// it keeps its own `scroll` between frames.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_scrolled_box(
    f: &mut Frame,
    area: Rect,
    body: Vec<Line<'_>>,
    width: u16,
    title: Line<'_>,
    footer: Option<Line<'_>>,
    focus: Focus,
    scroll: &mut u16,
    theme: &Theme,
) -> Rect {
    use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState};
    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = width.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    let visible = dialog_h.saturating_sub(2);
    *scroll = scroll_to_show(focus, *scroll, content_h, visible);
    let scroll = *scroll;

    let mut block = dialog_block(theme).title(title);
    if let Some(footer) = footer {
        block = block.title_bottom(footer);
    }
    clear_behind(f, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(block)
            .scroll((scroll, 0))
            .alignment(Alignment::Left),
        dialog_area,
    );
    if content_h > visible {
        let mut sb = ScrollbarState::new(content_h.saturating_sub(visible) as usize + 1)
            .position(scroll as usize);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .style(Style::default().fg(theme.c(theme.dlg_help_label))),
            dialog_area,
            &mut sb,
        );
    }
    dialog_area
}

#[cfg(test)]
mod margin_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    /// A 20x10 screen full of '#' after clearing behind `dialog`: the cleared
    /// columns and rows.
    fn cleared(dialog: Rect) -> (Vec<u16>, Vec<u16>) {
        let mut term = Terminal::new(TestBackend::new(20, 10)).unwrap();
        term.draw(|f| {
            f.render_widget(
                Paragraph::new(vec![Line::raw("#".repeat(20)); 10]),
                f.area(),
            );
            clear_behind(f, dialog);
        })
        .unwrap();
        let buf = term.backend().buffer();
        let blank = |x, y| buf[(x, y)].symbol() == " ";
        (
            (0..20).filter(|&x| (0..10).any(|y| blank(x, y))).collect(),
            (0..10).filter(|&y| (0..20).any(|x| blank(x, y))).collect(),
        )
    }

    #[test]
    fn a_dialog_has_a_blank_row_and_column_around_it() {
        let (cols, rows) = cleared(Rect::new(5, 3, 8, 4));
        assert_eq!(cols, (4..14).collect::<Vec<_>>());
        assert_eq!(rows, (2..8).collect::<Vec<_>>());
    }

    #[test]
    fn the_margin_stops_at_the_screen_edge() {
        let (cols, rows) = cleared(Rect::new(0, 0, 20, 10));
        assert_eq!((cols.len(), rows.len()), (20, 10));
        let (cols, rows) = cleared(Rect::new(0, 0, 5, 3));
        assert_eq!((cols.len(), rows.len()), (6, 4));
    }
}

#[cfg(test)]
mod view_order_tests {
    use super::*;

    /// The picker lists views in hotkey order: slot 0 is list/single ('0'),
    /// then each following slot's key is its position, so the digits count
    /// straight down the dialog with no gaps or jumps.
    #[test]
    fn picker_keys_count_down_in_order() {
        assert_eq!(VIEW_PICKER_ORDER[0], 10);
        assert_eq!(&VIEW_PICKER_ORDER[1..], VIEW_DISPLAY_ORDER);
        for (pos, &idx) in VIEW_PICKER_ORDER.iter().enumerate() {
            assert_eq!(
                HELP_VIEWS[idx].0,
                pos.to_string(),
                "view {}",
                HELP_VIEWS[idx].1
            );
        }
        let mut next = 0;
        for &(_, start, count) in VIEW_GROUPS {
            assert_eq!(start, next);
            next += count;
        }
        assert_eq!(next, VIEW_PICKER_ORDER.len());
    }
}
