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

use super::{logo::LogoAnim, scatter::AxisMetric, Theme};
use crate::cli::{BaseStat, ExtraStat, OutputFormat, SortMode};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
    Frame,
};

// ── Interactive help menu ─────────────────────────────────────────────────────

#[derive(PartialEq, Clone)]
pub enum HelpSubMenu {
    View { cursor: usize },
    Sort { cursor: usize },
    Theme { cursor: usize },
    Logging { cursor: usize },
}

#[derive(Clone, Copy, PartialEq)]
pub enum HelpItem {
    ToggleHelp,
    Explain,
    /// Section separator. `sec` is the collapsible-section index, or `None` for a plain divider.
    Separator {
        label: &'static str,
        sec: Option<u8>,
    },
    ToggleColKeys,
    ToggleExtraStats,
    ToggleHeaders,
    FreezeToggle,
    ViewMenu,
    AxisMenu,
    SortMenu,
    ThemeMenu,
    SetWindow,
    SetScale,
    SetSpan,
    SaveDefaults,
    ReResolve,
    LoggingMenu,
    Quit,
    CloseHelp,
}

/// Returns the section index (0/1/2) that owns the item at `idx`,
/// or `None` for items before the first collapsible separator.
pub fn item_section(items: &[HelpItem], idx: usize) -> Option<u8> {
    match items.get(idx) {
        Some(HelpItem::Separator { sec, .. }) => *sec,
        _ => {
            let mut cur = None;
            for (i, item) in items.iter().enumerate() {
                if i == idx {
                    return cur;
                }
                if let HelpItem::Separator { sec, .. } = item {
                    cur = *sec;
                }
            }
            None
        }
    }
}

/// Returns true if the item at `idx` should be skipped during Up/Down navigation.
pub fn nav_skip(items: &[HelpItem], idx: usize, collapsed: &[bool; 3]) -> bool {
    match items.get(idx) {
        Some(HelpItem::Separator { sec: None, .. }) => true,
        Some(HelpItem::Separator { sec: Some(s), .. }) => !collapsed[*s as usize],
        Some(_) => {
            let mut cur_sec = None;
            for (i, item) in items.iter().enumerate() {
                if i == idx {
                    break;
                }
                if let HelpItem::Separator { sec, .. } = item {
                    cur_sec = *sec;
                }
            }
            cur_sec.is_some_and(|s| collapsed[s as usize])
        }
        None => true,
    }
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
    "phosphor",
    "retro",
    "nocolor",
];

/// Views whose drawing follows the shared chart scale (the ones where the
/// 'y' scale picker does something visible).
pub fn view_uses_scale(view: &str) -> bool {
    matches!(view, "list" | "single" | "graph" | "ekg" | "bars" | "pong")
}

/// Views that always auto-scale, ignoring a fixed chart scale.
pub fn view_auto_scale_only(view: &str) -> bool {
    view == "cards"
}

/// Fullscreen views where Up/Down step the chart scale. All of them also use
/// the 'y' picker, which the notice points to.
pub fn view_steps_scale(view: &str) -> bool {
    matches!(view, "graph" | "ekg" | "bars")
}

/// Views with a time axis the 'x' picker can change (Left/Right step it).
pub fn view_uses_span(view: &str) -> bool {
    matches!(view, "graph" | "ekg")
}

/// Views where 'k' toggles the column-key legend.  The single view never
/// shows the legend: its stats are labelled with words instead.
pub fn view_uses_col_keys(view: &str) -> bool {
    view != "single"
}

pub fn help_menu_items(
    sort_available: bool,
    show_col_keys: bool,
    has_headers: bool,
    show_axis_menu: bool,
    show_scale: bool,
    show_span: bool,
) -> Vec<HelpItem> {
    let _ = sort_available; // sort always present; used by caller for dimmed rendering
    let mut items = vec![
        HelpItem::ToggleHelp,
        HelpItem::Explain,
        HelpItem::Separator {
            label: "toggles",
            sec: Some(0),
        },
    ];
    if show_col_keys {
        items.push(HelpItem::ToggleColKeys);
    }
    items.push(HelpItem::ToggleExtraStats);
    if has_headers {
        items.push(HelpItem::ToggleHeaders);
    }
    items.extend([
        HelpItem::FreezeToggle,
        HelpItem::Separator {
            label: "display",
            sec: Some(1),
        },
        HelpItem::ViewMenu,
    ]);
    if show_axis_menu {
        items.push(HelpItem::AxisMenu);
    }
    items.extend([HelpItem::SortMenu, HelpItem::ThemeMenu, HelpItem::SetWindow]);
    if show_scale {
        items.push(HelpItem::SetScale);
    }
    if show_span {
        items.push(HelpItem::SetSpan);
    }
    items.extend([
        HelpItem::Separator {
            label: "utilities",
            sec: Some(2),
        },
        HelpItem::SaveDefaults,
        HelpItem::ReResolve,
        HelpItem::LoggingMenu,
        HelpItem::Separator {
            label: "",
            sec: None,
        },
        HelpItem::Quit,
        HelpItem::CloseHelp,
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
    pub view: Option<&'static str>,
    pub theme: &'static str,
    pub sort: &'static str,
    pub keys: bool,
    pub window: u64,
    pub scale: Option<f64>,
    pub span: Option<u64>,
    /// The columns as a --columns value.
    pub cols: String,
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
    Help {
        page: usize,
        scroll: u16,
        dismiss_at: crate::time::Instant,
        logo: LogoAnim,
        cursor: usize,
        sub_menu: Option<HelpSubMenu>,
        collapsed: [bool; 3],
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
        view_name: &'static str,
        view_desc: &'static str,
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

/// Returns the ideal height (content lines + 2 border rows) for the help dialog.
/// Used by the inline-mode viewport expansion logic before rendering.
pub fn help_dialog_ideal_height(current_view: &str, _sort_name: &str) -> u16 {
    // h, e, sep, k, x, Space, sep, v, s, t, w, sep, d, r, c/j, sep, q, Esc  =  18
    let mut n: u16 = 18;
    if matches!(
        current_view,
        "graph" | "worm" | "radar" | "ekg" | "pong" | "bubble"
    ) {
        n += 1;
    } // i
    if current_view == "scatter" {
        n += 1;
    } // a
    n + 2 // border rows
}

pub fn centered_rect(width: u16, height: u16, r: Rect) -> Rect {
    let x = r.x + r.width.saturating_sub(width) / 2;
    let y = r.y + r.height.saturating_sub(height) / 2;
    let w = width.min(r.width);
    let h = height.min(r.height);
    Rect::new(x, y, w, h)
}

pub fn draw_frozen_notice(f: &mut Frame, area: Rect, ascii: bool, theme: &Theme, _tick: u64) {
    let icon = if ascii { "|| " } else { "\u{23f8}  " };
    let label = " FROZEN \u{2014} Space to resume ";
    let full_text = format!("{}{}", icon, label);
    let text_w = full_text.chars().count() as u16;

    let bar_style = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_warning)
        .add_modifier(Modifier::BOLD);

    if area.width < text_w || area.height == 0 {
        return;
    }

    // Position changes every 10 seconds. Use the 10-second slot as a hash seed
    // so each slot maps to a stable pseudo-random (x, y) within the available area.
    let slot = crate::time::SystemTime::now()
        .duration_since(crate::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 10;
    let h = slot
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let h2 = h
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);

    let max_x = area.width.saturating_sub(text_w) as u64;
    let max_y = area.height.saturating_sub(1) as u64;

    let bx = area.x
        + if max_x > 0 {
            (h % (max_x + 1)) as u16
        } else {
            0
        };
    let by = area.y
        + if max_y > 0 {
            (h2 % (max_y + 1)) as u16
        } else {
            0
        };

    let render_rect = Rect::new(bx, by, text_w, 1);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(full_text, bar_style))),
        render_rect,
    );
}

pub fn draw_freeze_notice_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    now_frozen: bool,
    secs_left: u64,
) {
    let (icon, verb) = if now_frozen {
        (if ascii { "|| " } else { "\u{23f8}  " }, "frozen")
    } else {
        (if ascii { "> " } else { "\u{25b6}  " }, "resumed")
    };
    let timer_str = if secs_left > 0 {
        format!(" {}s ", secs_left)
    } else {
        "    ".to_string()
    };
    let title = Line::from(vec![
        Span::styled(
            format!(" {} display {} ", icon, verb),
            Style::default()
                .fg(Color::Black)
                .bg(theme.dlg_warning)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(timer_str, Style::default().fg(theme.c(theme.dlg_timer))),
    ]);
    let body = vec![Line::from(vec![
        Span::raw("  "),
        Span::styled(
            if now_frozen {
                if ascii {
                    "display is now frozen -- Space to resume"
                } else {
                    "display is now frozen \u{2014} Space to resume"
                }
            } else {
                if ascii {
                    "display resumed -- Space to freeze again"
                } else {
                    "display resumed \u{2014} Space to freeze again"
                }
            },
            Style::default().fg(theme.c(theme.dlg_help_label)),
        ),
        Span::raw("  "),
    ])];
    let dialog_w = 54u16.min(area.width.saturating_sub(4));
    let dialog_h = 3u16;
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_warning))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_sort_notice_dialog(
    f: &mut Frame,
    area: Rect,
    _ascii: bool,
    theme: &Theme,
    sort_mode: &SortMode,
    secs_left: u64,
) {
    let name = sort_mode.as_str();
    let (mode_name, description) = HELP_SORTS
        .iter()
        .find(|&&(n, _)| n == name)
        .copied()
        .unwrap_or((name, ""));
    let timer_str = if secs_left > 0 {
        format!(" {}s ", secs_left)
    } else {
        "    ".to_string()
    };
    let title = Line::from(vec![
        Span::styled(
            " s \u{2014} sort order changed ",
            Style::default()
                .fg(Color::Black)
                .bg(theme.dlg_help_title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(timer_str, Style::default().fg(theme.c(theme.dlg_timer))),
    ]);
    let body = vec![
        Line::raw(""),
        Line::from(vec![
            Span::raw("  sort: "),
            Span::styled(
                mode_name.to_owned(),
                Style::default()
                    .fg(theme.dlg_help_title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  \u{2014}  "),
            Span::styled(
                description.to_owned(),
                Style::default().fg(theme.c(theme.dlg_help_label)),
            ),
            Span::raw("  "),
        ]),
        Line::raw(""),
    ];
    let dialog_w = 62u16.min(area.width.saturating_sub(4));
    let dialog_h = 5u16;
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_theme_notice_dialog(
    f: &mut Frame,
    area: Rect,
    _ascii: bool,
    theme: &Theme,
    theme_name: &str,
    secs_left: u64,
) {
    let notice = ValueNotice {
        title: " t \u{2014} theme changed ",
        name: "theme",
        value: theme_name,
        note: "",
        key: None,
    };
    draw_value_notice(f, area, theme, &notice, secs_left);
}

pub fn draw_axis_notice_dialog(
    f: &mut Frame,
    area: Rect,
    theme: &Theme,
    n: &AxisNotice,
    secs_left: u64,
) {
    let notice = ValueNotice {
        title: n.title,
        name: n.name,
        value: &n.value,
        note: n.limit,
        key: Some(n.key),
    };
    draw_value_notice(f, area, theme, &notice, secs_left);
}

/// What a value notice says: one setting's new value, then an optional note.
/// `key` adds a line naming the hotkey that opens the full dialog.
struct ValueNotice<'a> {
    title: &'static str,
    name: &'a str,
    value: &'a str,
    note: &'static str,
    key: Option<&'static str>,
}

/// Auto-dismissing notice showing one setting's new value.
fn draw_value_notice(
    f: &mut Frame,
    area: Rect,
    theme: &Theme,
    notice: &ValueNotice,
    secs_left: u64,
) {
    let &ValueNotice {
        title,
        name,
        value,
        note,
        key,
    } = notice;
    let timer_str = if secs_left > 0 {
        format!(" {}s ", secs_left)
    } else {
        "    ".to_string()
    };
    let title = Line::from(vec![
        Span::styled(
            title,
            Style::default()
                .fg(Color::Black)
                .bg(theme.dlg_help_title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(timer_str, Style::default().fg(theme.c(theme.dlg_timer))),
    ]);
    let mut body = vec![
        Line::raw(""),
        Line::from(vec![
            Span::raw(format!("  {name}: ")),
            Span::styled(
                value.to_owned(),
                Style::default()
                    .fg(theme.dlg_help_title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::raw(note),
        ]),
    ];
    if let Some(key) = key {
        let label = Style::default().fg(theme.c(theme.dlg_help_label));
        body.push(Line::from(vec![
            Span::styled("  press ", label),
            Span::styled(
                key,
                Style::default()
                    .fg(theme.dlg_help_key)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" for full settings", label),
        ]));
    }
    body.push(Line::raw(""));
    let dialog_w = 62u16.min(area.width.saturating_sub(4));
    let dialog_h = body.len() as u16 + 2;
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_sort_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
    reverse: bool,
) {
    let st = SortPickerStyles::new(ascii, theme);
    let nav_str = if ascii {
        "  Up/Down to select   Enter/s to confirm   R to reverse   Esc to cancel"
    } else {
        "  \u{2191}\u{2193} to select   Enter/s to confirm   R to reverse   Esc to cancel"
    };

    // Reverse-sort is a real on/off toggle, so it keeps a checkbox.
    let mark_on = if ascii { "x" } else { "\u{2713}" };
    let (rev_mark, rev_style) = if reverse {
        (mark_on, st.check)
    } else {
        (" ", st.hint)
    };

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), st.hint)),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  r     ["),
            Span::styled(rev_mark, rev_style),
            Span::styled("]", st.hint),
            Span::styled("  reverse sort  (worst to top)", st.label),
        ]),
        Line::raw(""),
    ];

    let cursor = cursor.min(HELP_SORTS.len().saturating_sub(1));
    let symbols: &[&str] = if ascii {
        SORT_SYMBOLS_ASCII
    } else {
        SORT_SYMBOLS_UNICODE
    };
    for &(sec_name, start, count) in SORT_GROUPS {
        let sep_str = if ascii {
            format!(" -- {} ", sec_name)
        } else {
            format!(" \u{2500}\u{2500} {} ", sec_name)
        };
        body.push(Line::from(Span::styled(sep_str, st.hint)));
        for (i, &(name, desc)) in HELP_SORTS.iter().enumerate().skip(start).take(count) {
            let sym = symbols.get(i).copied().unwrap_or(" ");
            body.push(st.row(name, sym, desc, i == cursor));
        }
    }
    body.push(Line::raw(""));

    let title = dialog_title(" s \u{2014} select sort order ", theme);
    render_dialog_box(f, area, body, 66, title, theme);
}

/// Styles and glyphs of the sort picker.
struct SortPickerStyles {
    key: Style,
    label: Style,
    sel_fg: Style,
    sel_bg: Style,
    hint: Style,
    // Matches the 'c' column dialog's checkbox/symbol palette exactly.
    check: Style,
    sym: Style,
    /// The metric list is single-select: only the active row gets a mark, so it
    /// doesn't read as a checkbox list. The selection bar itself marks the rest.
    radio_on: &'static str,
    /// Width of the longest sort name.
    name_w: usize,
}

impl SortPickerStyles {
    fn new(ascii: bool, theme: &Theme) -> Self {
        SortPickerStyles {
            key: Style::default()
                .fg(theme.dlg_help_key)
                .add_modifier(Modifier::BOLD),
            label: Style::default().fg(theme.c(theme.dlg_help_label)),
            sel_fg: Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            sel_bg: Style::default().bg(theme.dlg_help_title),
            hint: Style::default()
                .fg(theme.c(theme.dlg_help_label))
                .add_modifier(Modifier::DIM),
            check: Style::default()
                .fg(theme.rtt_good)
                .add_modifier(Modifier::BOLD),
            sym: Style::default()
                .fg(theme.dlg_help_title)
                .add_modifier(Modifier::DIM),
            radio_on: if ascii { ">" } else { "\u{25b8}" },
            name_w: HELP_SORTS
                .iter()
                .map(|&(name, _)| name.len())
                .max()
                .unwrap_or(0),
        }
    }

    /// One sort-mode row.
    fn row(&self, name: &str, sym: &'static str, desc: &str, is_sel: bool) -> Line<'static> {
        let name = format!("{:<w$}", name, w = self.name_w);
        if is_sel {
            let sel_fg = self.sel_fg;
            Line::from(vec![
                Span::styled("  ", sel_fg),
                Span::styled(self.radio_on, sel_fg),
                Span::styled(" ", sel_fg),
                Span::styled(name, sel_fg),
                Span::styled(" ", sel_fg),
                Span::styled(sym, sel_fg),
                Span::styled(format!("  {}", desc), sel_fg),
                Span::raw("  "),
            ])
            .style(self.sel_bg)
        } else {
            Line::from(vec![
                Span::styled("  ", self.hint),
                Span::styled(" ", self.hint),
                Span::styled(" ", self.hint),
                Span::styled(name, self.key),
                Span::styled(" ", self.hint),
                Span::styled(sym, self.sym),
                Span::styled(format!("  {}", desc), self.label),
            ])
        }
    }
}

/// Black-on-title-color tag at the start of a dialog's title.
fn dialog_title_style(theme: &Theme) -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD)
}

/// A dialog title that is just the black-on-title-color tag.
fn dialog_title(text: &'static str, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(text, dialog_title_style(theme)))
}

/// Draws `body` in a bordered dialog box centered in `area`: `width` wide (at
/// most the screen less 4) and as tall as its content (at most the screen).
/// Returns the box's area.
fn render_dialog_box(
    f: &mut Frame,
    area: Rect,
    body: Vec<Line<'_>>,
    width: u16,
    title: Line<'_>,
    theme: &Theme,
) -> Rect {
    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = width.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
    dialog_area
}

pub fn draw_theme_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
) {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let sel_fg = Style::default()
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let sel_bg = Style::default().bg(theme.dlg_help_title);
    let hint = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);

    let pref_n: &str = "  ";
    let pref_s: &str = if ascii { "> " } else { "\u{25b8} " };

    let nav_str = if ascii {
        "  Up/Down to preview   Enter to confirm   Esc to cancel"
    } else {
        "  \u{2191}\u{2193} to preview   Enter to confirm   Esc to cancel"
    };

    let cursor = cursor.min(HELP_THEMES.len().saturating_sub(1));

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), hint)),
        Line::raw(""),
    ];

    for (i, &name) in HELP_THEMES.iter().enumerate() {
        let is_sel = i == cursor;
        if is_sel {
            body.push(
                Line::from(vec![
                    Span::styled(format!("{}{}", pref_s, name), sel_fg),
                    Span::raw("  "),
                ])
                .style(sel_bg),
            );
        } else {
            body.push(Line::from(vec![
                Span::raw(pref_n),
                Span::styled(name.to_owned(), key),
            ]));
        }
    }
    body.push(Line::raw(""));

    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = 44u16.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    let title = Line::from(Span::styled(
        " t \u{2014} select theme ",
        Style::default()
            .fg(Color::Black)
            .bg(theme.dlg_help_title)
            .add_modifier(Modifier::BOLD),
    ));

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_view_notice_dialog(
    f: &mut Frame,
    area: Rect,
    _ascii: bool,
    theme: &Theme,
    view_name: &str,
    _view_desc: &str,
    secs_left: u64,
) {
    let timer_str = if secs_left > 0 {
        format!(" {}s ", secs_left)
    } else {
        "    ".to_string()
    };
    let title = Line::from(vec![
        Span::styled(
            "\n v \u{2014} view mode changed \n",
            Style::default()
                .fg(Color::Black)
                .bg(theme.dlg_help_title)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(timer_str, Style::default().fg(theme.c(theme.dlg_timer))),
    ]);
    let body = vec![
        Line::raw(""),
        Line::from(vec![
            Span::raw("  view mode: "),
            Span::styled(
                view_name.to_owned(),
                Style::default()
                    .fg(theme.dlg_help_title)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
        ]),
        Line::raw(""),
    ];
    let dialog_w = 62u16.min(area.width.saturating_sub(4));
    let dialog_h = 5u16;
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_view_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
    target_count: usize,
) {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let sel_fg = Style::default()
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let sel_bg = Style::default().bg(theme.dlg_help_title);
    let hint = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);

    let pref_n: &str = "  ";
    let pref_s: &str = if ascii { "> " } else { "\u{25b8} " };

    let nav_str = if ascii {
        "  Up/Down to preview   Enter to confirm   Esc to cancel"
    } else {
        "  \u{2191}\u{2193} to preview   Enter to confirm   Esc to cancel"
    };

    let cursor = cursor.min(VIEW_PICKER_ORDER.len().saturating_sub(1));

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), hint)),
        Line::raw(""),
    ];

    for &(sec_name, start, count) in VIEW_GROUPS {
        let sep_str = if ascii {
            format!(" -- {} ", sec_name)
        } else {
            format!(" \u{2500}\u{2500} {} ", sec_name)
        };
        body.push(Line::from(Span::styled(sep_str, hint)));
        for (display_idx, &help_idx) in VIEW_PICKER_ORDER.iter().enumerate().skip(start).take(count)
        {
            // help_idx 10 is the merged list/single slot - show whichever
            // applies to the current target count (see VIEW_PICKER_ORDER).
            let &(k, name, desc) = if help_idx == 10 && target_count != 1 {
                &HELP_VIEWS[0]
            } else {
                &HELP_VIEWS[help_idx]
            };
            let is_sel = display_idx == cursor;
            if is_sel {
                body.push(
                    Line::from(vec![
                        Span::styled(format!("{}{:<2} {:<6}", pref_s, k, name), sel_fg),
                        Span::styled(format!("  {}", desc), sel_fg),
                        Span::raw("  "),
                    ])
                    .style(sel_bg),
                );
            } else {
                body.push(Line::from(vec![
                    Span::raw(pref_n),
                    Span::styled(format!("{:<2} {:<6}", k, name), key),
                    Span::styled(format!("  {}", desc), label),
                ]));
            }
        }
    }
    body.push(Line::raw(""));

    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = 62u16.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    let title = Line::from(Span::styled(
        " v \u{2014} select view ",
        Style::default()
            .fg(Color::Black)
            .bg(theme.dlg_help_title)
            .add_modifier(Modifier::BOLD),
    ));

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

/// Scatter-view axis picker: two side-by-side columns of metrics (X, Y) plus
/// a log-scale toggle for the X axis. Selection applies live as the cursor
/// moves - see `axis_key` in app/input/pickers.rs.
pub fn draw_axis_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
    field: AxisField,
    axes: ScatterAxes,
) {
    let ScatterAxes {
        x: x_axis,
        y: y_axis,
        log_x,
    } = axes;
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);

    let nav_str = if ascii {
        "  Left/Right switch axis   Up/Down select   l log-scale X   Esc/a to close"
    } else {
        "  \u{2190}\u{2192} switch axis   \u{2191}\u{2193} select   l log-scale X   Esc/a to close"
    };

    let cursor = cursor.min(AxisMetric::ALL.len().saturating_sub(1));
    // Row each axis column marks: the cursor on the focused axis, the axis's
    // current metric on the other.
    let row_of = |axis: AxisField, metric: AxisMetric| {
        if field == axis {
            cursor
        } else {
            AxisMetric::ALL
                .iter()
                .position(|&m| m == metric)
                .unwrap_or(0)
        }
    };
    let x_row = row_of(AxisField::X, x_axis);
    let y_row = row_of(AxisField::Y, y_axis);

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), hint)),
        Line::raw(""),
        Line::from(vec![
            Span::styled(
                format!("{:<w$}", "X AXIS", w = AXIS_PICKER_COL_W),
                if field == AxisField::X { key } else { hint },
            ),
            Span::styled("Y AXIS", if field == AxisField::Y { key } else { hint }),
        ]),
    ];
    for (i, &m) in AxisMetric::ALL.iter().enumerate() {
        let x_mark = (i == x_row).then_some(field == AxisField::X);
        let y_mark = (i == y_row).then_some(field == AxisField::Y);
        body.push(Line::from(vec![
            axis_picker_cell(m, x_mark, true, ascii, theme),
            axis_picker_cell(m, y_mark, false, ascii, theme),
        ]));
    }

    body.push(Line::raw(""));
    let (log_check, log_style) = if log_x { ("[x]", key) } else { ("[ ]", hint) };
    body.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("l     ", key),
        Span::styled(log_check, log_style),
        Span::styled("  log-scale X axis", label),
    ]));
    body.push(Line::raw(""));

    let title = dialog_title(" a \u{2014} select scatter axes ", theme);
    render_dialog_box(f, area, body, 56, title, theme);
}

/// The scatter view's axes, as the axis picker shows them.
#[derive(Clone, Copy)]
pub struct ScatterAxes {
    pub x: AxisMetric,
    pub y: AxisMetric,
    pub log_x: bool,
}

/// Width of the axis picker's X column.
const AXIS_PICKER_COL_W: usize = 20;

/// One metric cell of the axis picker. `mark`: None = not this axis's row,
/// Some(focused) = this axis's row, highlighted when the axis has focus. The
/// X column pads to `AXIS_PICKER_COL_W`.
fn axis_picker_cell(
    m: AxisMetric,
    mark: Option<bool>,
    pad: bool,
    ascii: bool,
    theme: &Theme,
) -> Span<'static> {
    let pref = match mark {
        Some(_) if ascii => "> ",
        Some(_) => "\u{25b8} ",
        None => "  ",
    };
    let text = format!("{}{}", pref, m.label());
    let text = if pad {
        format!("{:<w$}", text, w = AXIS_PICKER_COL_W)
    } else {
        text
    };
    match mark {
        Some(true) => Span::styled(
            text,
            Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
        .style(Style::default().bg(theme.dlg_help_title)),
        Some(false) => Span::styled(
            text,
            Style::default()
                .fg(theme.dlg_help_key)
                .add_modifier(Modifier::BOLD),
        ),
        None => Span::styled(text, Style::default().fg(theme.c(theme.dlg_help_label))),
    }
}

/// Single-metric picker shared by the worm and radar views: a single column
/// of metrics - whichever one the cursor lands on drives that view's
/// screensaver behavior (worm speed/length, or radar blip distance).
/// Selection applies live as the cursor moves - see the
/// `metric_key` in app/input/pickers.rs. `view_label` names the
/// active view in the dialog title (e.g. "worm", "radar").
pub fn draw_metric_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
    view_label: &str,
) {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let sel_fg = Style::default()
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let sel_bg = Style::default().bg(theme.dlg_help_title);
    let hint = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);

    let pref_n: &str = "  ";
    let pref_s: &str = if ascii { "> " } else { "\u{25b8} " };

    let nav_str = if ascii {
        "  Up/Down select   Esc/a to close"
    } else {
        "  \u{2191}\u{2193} select   Esc/a to close"
    };

    let cursor = cursor.min(AxisMetric::ALL.len().saturating_sub(1));

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), hint)),
        Line::raw(""),
    ];

    for (i, &m) in AxisMetric::ALL.iter().enumerate() {
        let is_sel = i == cursor;
        if is_sel {
            body.push(
                Line::from(vec![
                    Span::styled(format!("{}{}", pref_s, m.label()), sel_fg),
                    Span::raw("  "),
                ])
                .style(sel_bg),
            );
        } else {
            body.push(Line::from(vec![
                Span::raw(pref_n),
                Span::styled(m.label(), key),
            ]));
        }
    }
    body.push(Line::raw(""));

    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = 30u16.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    let title = Line::from(Span::styled(
        format!(" a \u{2014} select {} metric ", view_label),
        Style::default()
            .fg(Color::Black)
            .bg(theme.dlg_help_title)
            .add_modifier(Modifier::BOLD),
    ));

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_warning_dialog(
    f: &mut Frame,
    area: Rect,
    message: &str,
    secs_left: u64,
    ascii: bool,
    theme: &Theme,
) {
    let timer_str = if secs_left > 0 {
        format!(" {}s ", secs_left)
    } else {
        " ".to_string()
    };
    let warn_icon = if ascii {
        " ! notice "
    } else {
        " \u{26a0} notice "
    };
    let em_dash = if ascii { " -- " } else { "  \u{2014} " };
    let title = Line::from(vec![
        Span::styled(
            warn_icon,
            Style::default()
                .fg(Color::Black)
                .bg(theme.dlg_warning)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(timer_str, Style::default().fg(theme.c(theme.dlg_timer))),
    ]);

    let body = vec![Line::from(vec![
        Span::raw(" "),
        Span::styled(
            if ascii {
                message.replace('\u{2014}', "--")
            } else {
                message.to_string()
            },
            Style::default().fg(theme.dlg_warning),
        ),
        Span::styled(
            format!("{}any key to dismiss", em_dash),
            Style::default()
                .fg(theme.c(theme.dlg_timer))
                .add_modifier(Modifier::DIM),
        ),
    ])];

    let dialog_w = 76u16.min(area.width.saturating_sub(4));
    let dialog_h = 3; // 1 body line + 2 border
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_warning))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_filename_dialog(
    f: &mut Frame,
    area: Rect,
    format: &OutputFormat,
    input: &str,
    theme: &Theme,
) {
    let is_json = matches!(format, OutputFormat::Json);
    let ext = if is_json { ".json" } else { ".csv" };
    let title = " Save log ";

    let sel = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);
    let dim = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);
    let hint = Style::default()
        .fg(theme.c(theme.dlg_help_label))
        .add_modifier(Modifier::DIM);

    let csv_style = if !is_json { sel } else { dim };
    let json_style = if is_json { sel } else { dim };

    let body = vec![
        Line::from(format!(
            "  Extension {} added automatically if omitted.",
            ext
        )),
        Line::from("  Esc or empty Enter to cancel."),
        Line::from(""),
        Line::from(vec![
            Span::raw("  Format: "),
            Span::styled(" CSV ", csv_style),
            Span::raw("  "),
            Span::styled(" JSON ", json_style),
            Span::styled("   Tab to toggle", hint),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            format!("  Filename: {}_", input),
            Style::default().add_modifier(Modifier::BOLD),
        )),
    ];

    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = 54u16.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(Span::styled(
                        title,
                        Style::default()
                            .fg(Color::Black)
                            .bg(theme.dlg_help_title)
                            .add_modifier(Modifier::BOLD),
                    )),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

/// Styles and glyphs shared by the help dialog's main menu and sub-menus.
#[derive(Clone, Copy)]
struct HelpStyles {
    key: Style,
    label: Style,
    sel: Style,
    sel_bg: Style,
    hint: Style,
    /// Matches the column dialog's "on" check color exactly.
    check_on: Style,
    /// Row prefix when unselected / selected.
    pref_n: &'static str,
    pref_s: &'static str,
    /// "Opens a sub-dialog" chevron.
    sub_m: &'static str,
    mark_on: &'static str,
}

impl HelpStyles {
    fn new(ascii: bool, theme: &Theme) -> Self {
        HelpStyles {
            key: Style::default()
                .fg(theme.dlg_help_key)
                .add_modifier(Modifier::BOLD),
            label: Style::default().fg(theme.c(theme.dlg_help_label)),
            sel: Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            sel_bg: Style::default().bg(theme.dlg_help_title),
            hint: Style::default()
                .fg(theme.c(theme.dlg_help_label))
                .add_modifier(Modifier::DIM),
            check_on: Style::default()
                .fg(theme.rtt_good)
                .add_modifier(Modifier::BOLD),
            pref_n: "  ",
            pref_s: if ascii { "> " } else { "\u{25b8} " },
            sub_m: if ascii { ">" } else { "\u{203a}" },
            mark_on: if ascii { "x" } else { "\u{2713}" },
        }
    }

    /// One main-menu row. Every row shares one fixed column layout - key(10,
    /// right-aligned) | gap | checkbox(3) | gap | chevron(1) | gap |
    /// description - matching the sort/column dialogs' fixed mark/symbol
    /// columns, so rows line up whether or not they carry a checkbox, a
    /// chevron, both, or neither.
    ///
    /// `checkbox`: Some(on) draws a colored [x]/[ ] mark; None reserves the
    /// same width blank. `chevron`: draws the "opens a sub-dialog" indicator
    /// in its own fixed slot. `forced_dim` keeps hint/dim styling even while
    /// selected - used for the single-target sort row, which should still
    /// read as unavailable under the cursor.
    fn row(&self, is_sel: bool, row: HelpRow) -> Line<'static> {
        let HelpRow {
            key: k,
            checkbox,
            chevron,
            desc,
            forced_dim,
        } = row;
        let pref = if is_sel { self.pref_s } else { self.pref_n };
        let box_str = match checkbox {
            Some(true) => format!("[{}]", self.mark_on),
            Some(false) => "[ ]".to_string(),
            None => "   ".to_string(),
        };
        let chev_str = if chevron { self.sub_m } else { " " };
        let ind = format!("{} {} ", box_str, chev_str);

        let (key_sty, ind_sty, desc_sty) = if forced_dim {
            (self.hint, self.hint, self.hint)
        } else if is_sel {
            (self.sel, self.sel, self.sel)
        } else {
            let ind_sty = match checkbox {
                Some(true) => self.check_on,
                Some(false) | None => self.hint,
            };
            (self.key, ind_sty, self.label)
        };

        let mut spans = vec![
            Span::styled(format!("{}{:>10}", pref, k), key_sty),
            Span::raw("  "),
            Span::styled(ind, ind_sty),
            Span::styled(desc, desc_sty),
        ];
        if is_sel {
            spans.push(Span::raw("  "));
        }
        Line::from(spans)
    }
}

/// What one main-menu row of the help dialog shows (see `HelpStyles::row`).
struct HelpRow {
    key: &'static str,
    checkbox: Option<bool>,
    chevron: bool,
    desc: String,
    forced_dim: bool,
}

impl HelpRow {
    fn new(
        key: &'static str,
        checkbox: Option<bool>,
        chevron: bool,
        desc: impl Into<String>,
    ) -> Self {
        HelpRow {
            key,
            checkbox,
            chevron,
            desc: desc.into(),
            forced_dim: false,
        }
    }
}

/// The live settings the help dialog's main menu reports on its rows.
struct HelpMenuState<'a> {
    current_view: &'a str,
    sort_name: &'a str,
    theme_name: &'a str,
    has_sort: bool,
    frozen: bool,
    show_col_keys: bool,
    show_headers: bool,
    extra_cols_on: bool,
    is_logging: bool,
    window_secs: u64,
    max_range: Option<f64>,
    span_secs: Option<u64>,
}

/// What the help dialog shows: its own state, then the live settings its
/// main menu reports.
pub struct HelpDialog<'a> {
    pub logo: &'a LogoAnim,
    pub cursor: usize,
    pub sub_menu: Option<&'a HelpSubMenu>,
    pub collapsed: &'a [bool; 3],
    pub secs_left: u64,
    pub current_view: &'a str,
    /// "n/a" when there's nothing to sort (one target).
    pub sort_name: &'a str,
    pub frozen: bool,
    pub window_secs: u64,
    pub is_logging: bool,
    pub show_col_keys: bool,
    pub show_headers: bool,
    pub extra_cols_on: bool,
    pub target_count: usize,
    pub max_range: Option<f64>,
    pub span_secs: Option<u64>,
}

pub fn draw_help_dialog(f: &mut Frame, area: Rect, ascii: bool, theme: &Theme, help: &HelpDialog) {
    let &HelpDialog {
        cursor,
        sub_menu,
        collapsed,
        current_view,
        sort_name,
        frozen,
        window_secs,
        is_logging,
        show_col_keys,
        show_headers,
        extra_cols_on,
        max_range,
        span_secs,
        ..
    } = help;
    let st = HelpStyles::new(ascii, theme);
    if let Some(sub) = sub_menu {
        draw_help_submenu(f, area, sub, help, ascii, theme, st);
        return;
    }

    let has_sort = sort_name != "n/a";
    let has_headers = matches!(
        current_view,
        "graph" | "worm" | "radar" | "ekg" | "pong" | "bubble"
    );
    let show_axis_menu = matches!(current_view, "scatter" | "worm" | "radar");
    let items = help_menu_items(
        has_sort,
        view_uses_col_keys(current_view),
        has_headers,
        show_axis_menu,
        view_uses_scale(current_view),
        view_uses_span(current_view),
    );
    let cursor = cursor.min(items.len().saturating_sub(1));
    let menu = HelpMenuState {
        current_view,
        sort_name,
        theme_name: theme.name,
        has_sort,
        frozen,
        show_col_keys,
        show_headers,
        extra_cols_on,
        is_logging,
        window_secs,
        max_range,
        span_secs,
    };
    let body = help_menu_body(&items, cursor, collapsed, &menu, ascii, theme, st);
    render_help_menu(f, area, body, help, ascii, theme, st.hint);
}

/// The logo and version line above a help dialog, when there's room for them
/// (and never under --ascii).
fn render_help_logo(
    f: &mut Frame,
    area: Rect,
    dialog_area: Rect,
    ascii: bool,
    logo: &LogoAnim,
    theme: &Theme,
) {
    if !ascii && dialog_area.y >= area.y + 4 {
        let logo_x = area.x + area.width.saturating_sub(LogoAnim::WIDTH) / 2;
        let logo_y = dialog_area.y - LogoAnim::HEIGHT - 1;
        let logo_area = Rect::new(
            logo_x,
            logo_y,
            LogoAnim::WIDTH.min(area.width),
            LogoAnim::HEIGHT,
        );
        logo.render(f, logo_area, theme);
        render_version(f, area, logo_y + LogoAnim::HEIGHT, theme);
    }
}

/// A help sub-menu: the view picker, or the generic list used for sort,
/// theme and logging.
fn draw_help_submenu(
    f: &mut Frame,
    area: Rect,
    sub: &HelpSubMenu,
    help: &HelpDialog,
    ascii: bool,
    theme: &Theme,
    st: HelpStyles,
) {
    let &HelpDialog {
        logo,
        is_logging,
        target_count,
        ..
    } = help;
    let nav_str = if ascii {
        "  Up/Down   Enter select   Esc back"
    } else {
        "  \u{2191}\u{2193}   Enter select   Esc back"
    };
    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), st.hint)),
        Line::raw(""),
    ];
    let (title, width) = if let HelpSubMenu::View { cursor: sc } = sub {
        // View sub-menu: sectioned layout (compact / graph / compare)
        push_help_view_rows(&mut body, *sc, target_count, ascii, theme, st);
        (" keys \u{203a} view ", 62u16)
    } else {
        let (title, items, sub_cursor) = help_submenu_items(sub, is_logging);
        push_help_list_rows(&mut body, &items, sub_cursor, st);
        (title, 60)
    };
    body.push(Line::raw(""));

    let title = Line::from(Span::styled(title, dialog_title_style(theme)));
    let dialog_area = render_dialog_box(f, area, body, width, title, theme);
    render_help_logo(f, area, dialog_area, ascii, logo, theme);
}

/// The view sub-menu's rows, grouped into sections.
fn push_help_view_rows(
    body: &mut Vec<Line<'static>>,
    sc: usize,
    target_count: usize,
    ascii: bool,
    theme: &Theme,
    st: HelpStyles,
) {
    let sc = sc.min(VIEW_PICKER_ORDER.len().saturating_sub(1));
    for &(sec_name, start, count) in VIEW_GROUPS {
        body.push(dialog_section_sep(sec_name, ascii, theme));
        for (display_idx, &help_idx) in VIEW_PICKER_ORDER.iter().enumerate().skip(start).take(count)
        {
            // help_idx 10 is the merged list/single slot - show whichever
            // applies to the current target count (see VIEW_PICKER_ORDER).
            let &(k, name, desc) = if help_idx == 10 && target_count != 1 {
                &HELP_VIEWS[0]
            } else {
                &HELP_VIEWS[help_idx]
            };
            if display_idx == sc {
                body.push(
                    Line::from(vec![
                        Span::styled(format!("{}{}  {:<5}", st.pref_s, k, name), st.sel),
                        Span::styled(format!("  {}", desc), st.sel),
                    ])
                    .style(st.sel_bg),
                );
            } else {
                body.push(Line::from(vec![
                    Span::raw(st.pref_n),
                    Span::styled(format!("{}  {:<5}", k, name), st.key),
                    Span::styled(format!("  {}", desc), st.label),
                ]));
            }
        }
    }
}

/// Title, (name, description) items and cursor of the sort, theme and
/// logging sub-menus.
fn help_submenu_items(
    sub: &HelpSubMenu,
    is_logging: bool,
) -> (&'static str, Vec<(&'static str, &'static str)>, usize) {
    match sub {
        HelpSubMenu::Sort { cursor: sc } => (
            " keys \u{203a} sort ",
            HELP_SORTS.iter().map(|&(n, d)| (n, d)).collect(),
            *sc,
        ),
        HelpSubMenu::Theme { cursor: sc } => (
            " keys \u{203a} theme ",
            HELP_THEMES.iter().map(|&n| (n, "")).collect(),
            *sc,
        ),
        HelpSubMenu::Logging { cursor: sc } => {
            let items: Vec<(&str, &str)> = if is_logging {
                vec![
                    ("CSV", "start CSV logging"),
                    ("JSON", "start JSON logging"),
                    ("stop", "stop current logging"),
                ]
            } else {
                vec![("CSV", "start CSV logging"), ("JSON", "start JSON logging")]
            };
            (" keys \u{203a} logging ", items, *sc)
        }
        HelpSubMenu::View { .. } => unreachable!(),
    }
}

/// The rows of a generic (sort, theme, logging) sub-menu.
fn push_help_list_rows(
    body: &mut Vec<Line<'static>>,
    items: &[(&'static str, &'static str)],
    cursor: usize,
    st: HelpStyles,
) {
    let sc = cursor.min(items.len().saturating_sub(1));
    for (i, (name, desc)) in items.iter().enumerate() {
        if i == sc {
            let mut spans: Vec<Span<'static>> =
                vec![Span::styled(format!("{}{:<6}", st.pref_s, name), st.sel)];
            if !desc.is_empty() {
                spans.push(Span::styled(format!("  {}", desc), st.sel));
            }
            body.push(Line::from(spans).style(st.sel_bg));
        } else {
            let mut spans: Vec<Span<'static>> = vec![
                Span::raw(st.pref_n),
                Span::styled(format!("{:<6}", name), st.key),
            ];
            if !desc.is_empty() {
                spans.push(Span::styled(format!("  {}", desc), st.label));
            }
            body.push(Line::from(spans));
        }
    }
}

/// The main menu's rows, and the row index the cursor lands on so the dialog
/// can scroll to keep it in view - `cursor` is an index into `items`, not the
/// rows (separators fold and collapsed items disappear), so this has to be
/// tracked as rows are actually emitted.
fn help_menu_body(
    items: &[HelpItem],
    cursor: usize,
    collapsed: &[bool; 3],
    menu: &HelpMenuState,
    ascii: bool,
    theme: &Theme,
    st: HelpStyles,
) -> HelpMenuBody {
    let mut sel_row: Option<u16> = None;
    let mut body: Vec<Line<'static>> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let is_sel = i == cursor;

        if let HelpItem::Separator { label, sec } = item {
            let sec_collapsed = sec.is_some_and(|s| collapsed[s as usize]);
            if is_sel && sec_collapsed {
                sel_row = Some(body.len() as u16);
            }
            // A collapsed header hints at how many items it's hiding.
            let hidden = sec_collapsed.then(|| section_len(items, i));
            body.push(help_separator_line(
                label, *sec, hidden, is_sel, ascii, theme, st,
            ));
            continue;
        }

        // Skip items that belong to a collapsed section
        if nav_skip(items, i, collapsed) {
            continue;
        }

        if is_sel {
            sel_row = Some(body.len() as u16);
        }
        let line = st.row(is_sel, help_item_row(item, menu, ascii));
        body.push(if is_sel { line.style(st.sel_bg) } else { line });
    }
    HelpMenuBody {
        lines: body,
        sel_row,
    }
}

/// The help main menu's rows, and the row the cursor is on (if any is).
struct HelpMenuBody {
    lines: Vec<Line<'static>>,
    sel_row: Option<u16>,
}

/// How many items follow the separator at `i`, up to the next separator.
fn section_len(items: &[HelpItem], i: usize) -> usize {
    items
        .iter()
        .skip(i + 1)
        .take_while(|it| !matches!(it, HelpItem::Separator { .. }))
        .count()
}

/// A separator / section header row of the main menu. `hidden`: how many
/// items a collapsed section hides; None when it's open.
fn help_separator_line(
    label: &str,
    sec: Option<u8>,
    hidden: Option<usize>,
    is_sel: bool,
    ascii: bool,
    theme: &Theme,
    st: HelpStyles,
) -> Line<'static> {
    if sec.is_none() {
        // Plain non-collapsible divider - same rule color and full
        // width as the named section separators below, so it reads
        // as part of the same visual family instead of a stray mark.
        let rule_sty = Style::default().fg(theme.c(theme.col_key_rule));
        let fill = if ascii {
            "-".repeat(55)
        } else {
            "\u{2500}".repeat(55)
        };
        return Line::from(Span::styled(format!("  {}", fill), rule_sty));
    }
    let Some(count) = hidden else {
        return dialog_section_sep(label, ascii, theme);
    };
    let open_icon = if ascii { "> " } else { "\u{25b8} " };
    let expand_hint = if ascii {
        format!("  [+{}]", count)
    } else {
        format!("  \u{25b9} ({})", count)
    };
    if is_sel {
        Line::from(vec![
            Span::styled(format!("{}{}", st.pref_s, label), st.sel),
            Span::styled(expand_hint, st.sel),
            Span::raw("  "),
        ])
        .style(st.sel_bg)
    } else {
        Line::from(vec![
            Span::styled(format!("  {}{}", open_icon, label), st.hint),
            Span::styled(expand_hint, st.hint),
        ])
    }
}

/// What a (non-separator) main-menu item shows.
fn help_item_row(item: &HelpItem, menu: &HelpMenuState, ascii: bool) -> HelpRow {
    // Longest value-row label ("set window") - the others pad out to it so
    // every "(value)" starts in the same column.
    const VALUE_LABEL_W: usize = 10;
    let value_desc =
        |lbl: &str, val: &str| -> String { format!("{:<w$} ({})", lbl, val, w = VALUE_LABEL_W) };
    match item {
        HelpItem::ToggleHelp => HelpRow::new("h", None, false, "toggle this help"),
        HelpItem::Explain => HelpRow::new("e", None, true, "explain output legend"),
        HelpItem::ToggleColKeys => {
            HelpRow::new("k", Some(menu.show_col_keys), false, "column keys")
        }
        HelpItem::ToggleExtraStats => {
            HelpRow::new("c", Some(menu.extra_cols_on), true, "show / hide columns")
        }
        HelpItem::AxisMenu => match menu.current_view {
            "worm" => HelpRow::new("a", None, true, "pick worm metric"),
            "radar" => HelpRow::new("a", None, true, "pick radar metric"),
            _ => HelpRow::new("a", None, true, "pick scatter axes / log scale"),
        },
        HelpItem::ToggleHeaders => {
            HelpRow::new("i", Some(menu.show_headers), false, "per-target statistics")
        }
        HelpItem::FreezeToggle => HelpRow::new("Space", Some(menu.frozen), false, "freeze display"),
        HelpItem::ViewMenu => HelpRow::new("v", None, true, value_desc("view", menu.current_view)),
        // Sort not available (single target): show dim with N/A note
        HelpItem::SortMenu if !menu.has_sort => HelpRow {
            forced_dim: true,
            ..HelpRow::new(
                "s",
                None,
                false,
                value_desc("sort", "N/A \u{2014} single target"),
            )
        },
        HelpItem::SortMenu => HelpRow::new("s", None, true, value_desc("sort", menu.sort_name)),
        HelpItem::ThemeMenu => HelpRow::new("t", None, true, value_desc("theme", menu.theme_name)),
        HelpItem::SetWindow => {
            let win_str = crate::cli::format_window_hms(menu.window_secs);
            HelpRow::new("w", None, true, value_desc("set window", &win_str))
        }
        HelpItem::SetScale => {
            // Arrow keys that adjust the axes directly.
            let scale_arrows = match (view_steps_scale(menu.current_view), ascii) {
                (false, _) => "",
                (true, true) => "  or Up/Down",
                (true, false) => "  or \u{2191}\u{2193}",
            };
            let val = scale_setting_str(menu.max_range);
            HelpRow::new(
                "y",
                None,
                true,
                value_desc("chart scale", &val) + scale_arrows,
            )
        }
        HelpItem::SetSpan => {
            let span_arrows = if ascii {
                "  or Left/Right"
            } else {
                "  or \u{2190}\u{2192}"
            };
            let val = span_setting_str(menu.span_secs);
            HelpRow::new("x", None, true, value_desc("time axis", &val) + span_arrows)
        }
        HelpItem::SaveDefaults => {
            HelpRow::new("d", None, true, "save current settings as defaults")
        }
        HelpItem::ReResolve => HelpRow::new("r", None, false, "re-resolve DNS now"),
        HelpItem::LoggingMenu if menu.is_logging => {
            HelpRow::new("l", None, false, "stop logging  (active)")
        }
        HelpItem::LoggingMenu => HelpRow::new("l", None, true, "start logging (CSV / JSON)"),
        HelpItem::Quit => HelpRow::new("q", None, false, "quit"),
        HelpItem::CloseHelp => HelpRow::new("Esc", None, false, "close / return to normal view"),
        HelpItem::Separator { .. } => unreachable!(),
    }
}

/// The main help menu box: title with countdown and nav hints, logo above,
/// body scrolled to keep `sel_row` in view, and a scrollbar when it doesn't fit.
fn render_help_menu(
    f: &mut Frame,
    area: Rect,
    body: HelpMenuBody,
    help: &HelpDialog,
    ascii: bool,
    theme: &Theme,
    hint: Style,
) {
    let HelpMenuBody {
        lines: body,
        sel_row,
    } = body;
    let &HelpDialog {
        logo, secs_left, ..
    } = help;
    let content_h = body.len() as u16;
    let ideal_h = content_h + 2;
    let dialog_h = ideal_h.min(area.height);
    let dialog_w = 60u16.min(area.width.saturating_sub(4));
    let visible_rows = dialog_h.saturating_sub(2);
    // Scroll just far enough to keep the selected row on screen - otherwise
    // the cursor can land past the visible window (e.g. a short terminal)
    // with no highlighted row anywhere in the dialog.
    let max_scroll = content_h.saturating_sub(visible_rows);
    let scroll = sel_row
        .map(|r| (r + 1).saturating_sub(visible_rows))
        .unwrap_or(0)
        .min(max_scroll);

    let scroll_hint = Style::default()
        .fg(theme.c(theme.dlg_timer))
        .add_modifier(Modifier::DIM);
    let nav_hint_str = if ascii {
        "  Up/Down   Enter   </> collapse"
    } else {
        "  \u{2191}\u{2193}   Enter   \u{2190}\u{2192} collapse"
    };
    let mut title_spans: Vec<Span<'static>> = vec![
        Span::styled(" keys ", dialog_title_style(theme)),
        Span::styled(
            format!(" {}s ", secs_left),
            Style::default().fg(theme.c(theme.dlg_timer)),
        ),
        Span::styled(nav_hint_str.to_owned(), hint),
    ];
    if content_h > visible_rows {
        title_spans.push(Span::styled(" \u{2191}\u{2193} scroll ", scroll_hint));
    }
    let title = Line::from(title_spans);

    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    render_help_logo(f, area, dialog_area, ascii, logo, theme);

    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .scroll((scroll, 0))
            .alignment(Alignment::Left),
        dialog_area,
    );
    if content_h > visible_rows {
        let mut sb_state = ScrollbarState::new(content_h as usize).position(scroll as usize);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .style(Style::default().fg(theme.c(theme.dlg_help_label))),
            dialog_area,
            &mut sb_state,
        );
    }
}

// Minimum visible content rows needed to show the explain dialog usefully.
const EXPLAIN_MIN_ROWS: u16 = 6;

/// Returns the clamped max scroll for the explain dialog given a terminal height.
pub fn explain_max_scroll(ascii: bool, terminal_height: u16) -> u16 {
    let dialog_h = terminal_height.saturating_sub(2).max(1);
    let visible_rows = dialog_h.saturating_sub(2);
    let total = explain_content_lines(ascii).len() as u16;
    total.saturating_sub(visible_rows)
}

fn span(text: impl Into<String>, style: Style) -> Span<'static> {
    Span::styled(text.into(), style)
}

fn raw(text: impl Into<String>) -> Span<'static> {
    Span::raw(text.into())
}

/// How the text columns relate to the window setting - shared by `vlat
/// --explain`, the in-app explain dialog and the rolling-window section.
pub const TEXT_COLUMNS_WINDOW_NOTE: &str =
    "status and quality describe recent behaviour: the last 5m (or the whole window, if shorter); status's loss count and % cover the window";

fn fmt_secs_short(secs: u64) -> String {
    if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// The "cv vs jitpct" note shared by `vlat --explain` and the in-app explain
/// dialog: (bold term, text) rows; an empty term continues the row above.
/// Thresholds come from `constants.rs` so the text can't drift from the grade.
pub fn cv_vs_jitpct_notes(ascii: bool) -> Vec<(&'static str, String)> {
    use crate::constants::*;
    let (ge, dash) = if ascii {
        (">=", "-")
    } else {
        ("\u{2265}", "\u{2014}")
    };
    let pct = |r: f64| format!("{:.0}%", r * 100.0);
    vec![
        (
            "cv    ",
            "how spread out the RTTs are overall (stddev / avg). Order doesn't".into(),
        ),
        (
            "      ",
            "matter, so slow drift and rare big outliers both push it up.".into(),
        ),
        (
            "jitpct",
            "how much RTT jumps from one reply to the next (median jitter / median".into(),
        ),
        (
            "      ",
            "RTT). Medians, so one outlier barely moves it, and neither does slow".into(),
        ),
        (
            "      ",
            "drift. High = a choppy link (bad for voice, video, games).".into(),
        ),
        (
            "e.g.  ",
            "steady 10ms with one 1000ms spike: cv over 100%, jitpct about 0%.".into(),
        ),
        (
            "      ",
            "Alternating 5ms/25ms: both high (jitpct 133%).".into(),
        ),
        (
            "jittery",
            format!(
                "quality word: jitpct {ge} {} and median jitter {ge} {}ms {dash} the ms floor",
                pct(GRADE_JITTERY_ENTER_RATIO),
                GRADE_JITTERY_ENTER_MS
            ),
        ),
        (
            "      ",
            format!(
                "keeps fast LAN hosts \"good\". Clears below {} or {}ms. It judges",
                pct(GRADE_JITTERY_STAY_RATIO),
                GRADE_JITTERY_STAY_MS
            ),
        ),
        (
            "      ",
            format!(
                "the last {}, so it can differ from the jitpct column (window or lifetime).",
                fmt_secs_short(GRADE_SPAN_SECS)
            ),
        ),
        (
            "spiky ",
            format!(
                "is the outlier check: p99 {ge} {}x median.",
                GRADE_SPIKY_ENTER_RATIO
            ),
        ),
    ]
}

/// Styles shared by the sections of the explain screen.
#[derive(Clone, Copy)]
struct ExplainStyles {
    hdr: Style,
    bld: Style,
    dim: Style,
    grn: Style,
    yel: Style,
    red: Style,
    mag: Style,
    red_bg: Style,
}

impl ExplainStyles {
    fn new() -> Self {
        let hdr = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let bld = Style::default().add_modifier(Modifier::BOLD);
        let dim = Style::default().add_modifier(Modifier::DIM);
        let grn = Style::default().fg(Color::Green);
        let yel = Style::default().fg(Color::Yellow);
        let red = Style::default().fg(Color::Red);
        let mag = Style::default().fg(Color::Magenta);
        let red_bg = Style::default()
            .fg(Color::White)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD);

        ExplainStyles {
            hdr,
            bld,
            dim,
            grn,
            yel,
            red,
            mag,
            red_bg,
        }
    }
}

pub fn explain_content_lines(ascii: bool) -> Vec<Line<'static>> {
    let st = ExplainStyles::new();
    // ── OUTPUT LEGEND ────────────────────────────────────────────────────────
    let mut lines: Vec<Line<'static>> =
        vec![Line::from(""), Line::from(span("OUTPUT LEGEND", st.hdr))];

    explain_numerical_stats(&mut lines, ascii, st);
    explain_stat_columns(&mut lines, ascii, st);
    explain_identity_columns(&mut lines, st);
    explain_trend_direction(&mut lines, ascii, st);
    explain_response_history(&mut lines, ascii, st);
    explain_range_bar(&mut lines, ascii, st);
    explain_timeline(&mut lines, ascii, st);
    explain_view_switching(&mut lines, st);
    explain_rolling_window(&mut lines, st);
    explain_sorting(&mut lines, st);
    explain_exit_summary(&mut lines, st);
    explain_probe_modes(&mut lines, st);
    lines
}

/// Numerical stats: the stats line and its symbols.
fn explain_numerical_stats(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, grn, .. } = st;
    // ── NUMERICAL STATS (first) ───────────────────────────────────────────────
    lines.push(Line::from(""));
    lines.push(Line::from(span("Numerical stats:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("23.3ms", grn),
            raw("  ~ 27.5ms  r 21ms<>34ms  j 2.1ms  "),
            span("v 0 0.0%", grn),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("23.3ms", grn),
            raw("  \u{2248} 27.5ms  \u{21D5} 21ms-34ms  \u{03b4} 2.1ms  "),
            span("\u{21e3} 0 0.0%", grn),
        ]));
    }
    lines.push(Line::from(""));
    if ascii {
        for (sym, desc) in [
            ("~", "window average RTT"),
            ("r", "range \u{2014} best and worst RTT seen in the window"),
            (
                "j",
                "average jitter \u{2014} mean abs. difference between consecutive RTTs",
            ),
            (
                "v",
                "drop count and loss %  (green = none  red = drops present)",
            ),
            ("+", "duplicate count and %  (shown only when non-zero)"),
        ] {
            lines.push(Line::from(vec![
                raw("  "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, desc) in [
            ("\u{2248}", "window average RTT"),
            (
                "\u{21D5}",
                "range \u{2014} best \u{2194} worst RTT seen in the window",
            ),
            (
                "\u{03b4}",
                "average jitter \u{2014} mean abs. difference between consecutive RTTs",
            ),
            (
                "\u{21e3}",
                "drop count and loss %  (green = none  red = drops present)",
            ),
            (
                "\u{2295}",
                "duplicate count and %  (shown only when non-zero)",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("  "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    }
}

/// Optional extra stat columns, and how cv differs from jitpct.
fn explain_stat_columns(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Optional extra stat columns \u{2014} enable with "),
        span("--columns", bld),
        raw(":"),
    ]));
    if ascii {
        for (sym, name, desc) in [
            ("w", "mtr   ", "mean time to reliability: avg \u{00f7} (1 \u{2212} loss)"),
            ("s", "std   ", "standard deviation of RTT"),
            ("0", "p01   ", "1st-percentile RTT"),
            ("1", "p10   ", "10th-percentile RTT"),
            ("p", "p50   ", "median RTT"),
            ("5", "p95   ", "95th-percentile RTT"),
            ("9", "p99   ", "99th-percentile RTT"),
            ("%", "cv    ", "coefficient of variation (stddev/avg %)"),
            ("t", "srtt  ", "RFC 6298 smoothed RTT"),
            ("u", "seen  ", "time since the last successful reply"),
            ("d", "lost  ", "time since the last drop (~ = none yet)"),
            ("i", "status", "verdict, loss record and coverage, e.g. lossy, worsening  (*)"),
            ("q", "quality", "slow / degraded / jittery / spiky / good / no reply  (~ = too soon)  (*)"),
            ("J", "jitpct", "relative jitter: median jitter / median RTT %  (~ = too soon)"),
            ("L", "loss  ", "packet loss %  (~ = nothing sent yet)"),
            ("e", "events", "last 30s: X / XX / XXX (drop / repeated / outage), XX+ (recovered), * (new IP), v ^ (trend changed); else . steady; blinks once when it changes, then X fades to x"),
        ] {
            lines.push(Line::from(vec![raw("    "), span(sym, bld), raw("  "), raw(format!("{name:<7}")), raw("  "), raw(desc)]));
        }
    } else {
        for (sym, name, desc) in [
            ("\u{03a9}", "mtr   ", "mean time to reliability: avg \u{00f7} (1 \u{2212} loss)"),
            ("\u{00b1}", "std   ", "standard deviation of RTT"),
            ("\u{2080}", "p01   ", "1st-percentile RTT"),
            ("\u{2081}", "p10   ", "10th-percentile RTT"),
            ("\u{00bd}", "p50   ", "median RTT"),
            ("\u{2085}", "p95   ", "95th-percentile RTT"),
            ("\u{2089}", "p99   ", "99th-percentile RTT"),
            ("%",        "cv    ", "coefficient of variation (stddev/avg %)"),
            ("\u{03c4}", "srtt  ", "RFC 6298 smoothed RTT"),
            ("\u{2191}", "seen  ", "time since the last successful reply"),
            ("\u{2193}", "lost  ", "time since the last drop (~ = none yet)"),
            ("\u{2139}", "status", "verdict, loss record and coverage, e.g. lossy, worsening  (*)"),
            ("\u{25c7}", "quality", "slow / degraded / jittery / spiky / good / no reply  (~ = too soon)  (*)"),
            ("\u{0394}", "jitpct", "relative jitter: median jitter / median RTT %  (~ = too soon)"),
            ("\u{2113}", "loss  ", "packet loss %  (~ = nothing sent yet)"),
            ("\u{2301}", "events", "last 30s: \u{2715} / \u{2715}\u{2715} / \u{2715}\u{2715}\u{2715} (drop / repeated / outage), \u{2715}\u{2715}\u{2934} (recovered), \u{21c4} (new IP), \u{2198} \u{2197} (trend changed); else \u{00b7} steady; \u{25f7} warming up; blinks once when it changes, then lightens \u{2715} \u{2192} \u{00d7} \u{2192} \u{02e3}"),
        ] {
            lines.push(Line::from(vec![raw("    "), span(sym, bld), raw("  "), raw(format!("{name:<7}")), raw("  "), raw(desc)]));
        }
    }
    lines.push(Line::from(format!("    (*) {}", TEXT_COLUMNS_WINDOW_NOTE)));
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  cv vs jitpct \u{2014} both are variation relative to RTT, but not the same kind:",
    )));
    for (term, text) in cv_vs_jitpct_notes(ascii) {
        lines.push(Line::from(vec![
            raw("    "),
            span(format!("{term:<7}"), bld),
            raw("  "),
            raw(text),
        ]));
    }
}

/// Identity columns, `--columns` shorthands and the current-RTT colours.
fn explain_identity_columns(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles {
        bld,
        grn,
        red,
        red_bg,
        ..
    } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Identity columns \u{2014} automatic by default, force on with "),
        span("--columns", bld),
        raw(", off via "),
        span("none", bld),
        raw(":"),
    ]));
    for (name, desc) in [
        (
            "mode   ",
            "probe-type badge  (auto: shown when targets have mixed modes)",
        ),
        (
            "name   ",
            "custom label or hostname  (auto: shown when one exists)",
        ),
        (
            "port   ",
            "port suffix on the mode badge, e.g. tcp:443  (auto: non-default ports)",
        ),
        ("addr   ", "resolved IP address  (auto: always shown)"),
        (
            "resolve",
            "DNS re-resolve counter \u{21bb}N  (auto: shown after 2+ IP changes)",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(vec![
        raw("  "),
        span("--columns all", bld),
        raw(" \u{2014} all columns   "),
        span("--columns none", bld),
        raw(" \u{2014} no columns   "),
        span("--columns default", bld),
        raw(" \u{2014} default set, composable (e.g. "),
        span("--columns default,mtr", bld),
        raw(")"),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Current RTT: "),
        span("green", grn),
        raw(" stable   "),
        span("red text", red),
        raw(" elevated   "),
        span(" red bg ", red_bg),
        raw(" sustained spike (3+ in a row)"),
    ]));
}

/// Trend indicators: the MTR direction arrows.
fn explain_trend_direction(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { hdr, dim, .. } = st;
    // ── TREND INDICATORS ─────────────────────────────────────────────────────
    lines.push(Line::from(""));
    lines.push(Line::from(span("Trend indicators:", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  MTR direction (shown left of target name):",
    )));
    lines.push(Line::from(""));
    if ascii {
        for (sym, style, desc) in [
            (
                "^",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                "improving steeply",
            ),
            ("^", Style::default().fg(Color::Green), "improving gently"),
            ("-", dim, "stable"),
            ("v", Style::default().fg(Color::Yellow), "degrading gently"),
            (
                "v",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
                "degrading steeply",
            ),
            (
                "x",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                "all recent probes dropped",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, style),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, style, desc) in [
            (
                "\u{2191}",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
                "improving steeply",
            ),
            (
                "\u{2197}",
                Style::default().fg(Color::Green),
                "improving gently",
            ),
            ("\u{2192}", dim, "stable"),
            (
                "\u{2198}",
                Style::default().fg(Color::Yellow),
                "degrading gently",
            ),
            (
                "\u{2193}",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
                "degrading steeply",
            ),
            (
                "\u{2715}",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                "all recent probes dropped",
            ),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, style),
                raw("  "),
                raw(desc),
            ]));
        }
    }
}

/// Per-response history glyphs.
fn explain_response_history(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles { bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(raw(
        "  Per-response history (shown right of stats, newest on left):",
    )));
    lines.push(Line::from(""));
    if ascii {
        for (sym, desc) in [
            (
                "o",
                "fast     (RTT < 25% of recent baseline)  \u{2014}  bright",
            ),
            ("o", "normal   (within normal range)  \u{2014}  medium"),
            (
                "O",
                "elevated (RTT > 175% of recent baseline)  \u{2014}  dim",
            ),
            ("X", "dropped"),
            (".", "pending / in-flight"),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    } else {
        for (sym, desc) in [
            (
                "\u{25CB}",
                "fast     (RTT < 25% of recent baseline)  \u{2014}  bright",
            ),
            (
                "\u{25CB}",
                "normal   (within normal range)  \u{2014}  medium",
            ),
            (
                "O",
                "elevated (RTT > 175% of recent baseline)  \u{2014}  dim",
            ),
            ("X", "dropped"),
            (".", "pending / in-flight"),
        ] {
            lines.push(Line::from(vec![
                raw("    "),
                span(sym, bld),
                raw("  "),
                raw(desc),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(raw("  Baseline = recent p95 RTT.  fast and normal both use \u{25CB} \u{2014} normal is dimmer.")));
    lines.push(Line::from(raw(
        "  All three speed levels use shades of the theme green \u{2014} no red circles.",
    )));
}

/// Range bar.
fn explain_range_bar(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr, dim, grn, yel, ..
    } = st;
    // Range bar
    lines.push(Line::from(""));
    lines.push(Line::from(span("Range bar:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("range  0ms [----", dim),
            span("|", grn),
            span("------", dim),
            span("o", yel),
            span("----*..----------------]  100ms", dim),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("range  0ms [\u{2500}\u{2500}\u{2500}\u{2500}", dim),
            span("\u{2577}", grn),
            span("\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}", dim),
            span("\u{25cf}", yel),
            span("\u{2500}\u{2500}\u{2500}\u{2500}\u{2022}\u{00b7}\u{00b7}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}]  100ms", dim),
        ]));
    }
    lines.push(Line::from(""));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("|", grn),
            raw("  window minimum \u{2014} best RTT in the rolling window"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("o", yel),
            raw("  current RTT position  ("),
            span("^ rising", yel),
            raw("  "),
            span("v falling", yel),
            raw(")"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("*..", dim),
            raw("  fading trail \u{2014} up to 4 previous positions"),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{2577}", grn),
            raw("  window minimum \u{2014} best RTT in the rolling window"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{25cf}", yel),
            raw("  current RTT position  ("),
            span("\u{2197} rising", yel),
            raw("  "),
            span("\u{2198} falling", yel),
            raw(")"),
        ]));
        lines.push(Line::from(vec![
            raw("  "),
            span("\u{2022}\u{00b7}\u{00b7}", dim),
            raw("   fading trail \u{2014} up to 4 previous positions"),
        ]));
    }
    lines.push(Line::from("  X    most recent probe was a drop"));
}

/// Timeline.
fn explain_timeline(lines: &mut Vec<Line<'static>>, ascii: bool, st: ExplainStyles) {
    let ExplainStyles {
        hdr,
        dim,
        grn,
        yel,
        red,
        mag,
        ..
    } = st;
    // Timeline
    lines.push(Line::from(""));
    lines.push(Line::from(span("Timeline:", hdr)));
    if ascii {
        lines.push(Line::from(vec![
            raw("  "),
            span("timeline  now ", dim),
            span("____##", grn),
            span("@@@@", yel),
            span("***", red),
            span("@", mag),
            span("@@##", yel),
            span("____", grn),
            raw("  30s"),
        ]));
    } else {
        lines.push(Line::from(vec![
            raw("  "),
            span("timeline  now ", dim),
            span("\u{28c0}\u{28c0}\u{28c0}\u{28c4}\u{28c4}", grn),
            span("\u{28f6}\u{28f6}\u{28f7}\u{28f7}", yel),
            span("\u{28ff}\u{28ff}\u{28ff}", red),
            span("\u{28f7}", mag),
            span("\u{28f6}\u{28c4}", yel),
            span("\u{28c0}\u{28c0}\u{28c0}\u{28c0}", grn),
            raw("  30s"),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  Past on the left; newest samples on the right (now).",
    ));
    if ascii {
        lines.push(Line::from(
            "  Each character encodes 2 samples across 4 height levels.",
        ));
    } else {
        lines.push(Line::from(
            "  Each braille cell encodes 2 samples across 4 height levels.",
        ));
    }
    lines.push(Line::from(vec![
        raw("  "),
        span("green (low)", grn),
        raw("  "),
        span("yellow (mid)", yel),
        raw("  "),
        span("red (high)", red),
        raw("  "),
        span("magenta", mag),
        raw(" = drop or no data"),
    ]));
    if ascii {
        lines.push(Line::from(
            "  Omit --ascii to use braille characters (requires a UTF-8 terminal).",
        ));
    } else {
        lines.push(Line::from(
            "  Use --ascii for block characters instead of braille.",
        ));
    }
}

/// View switching.
fn explain_view_switching(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, dim, .. } = st;
    // View switching
    lines.push(Line::from(""));
    lines.push(Line::from(span("View switching  (v / 0-8):", hdr)));
    lines.push(Line::from("  v  opens the view picker"));
    lines.push(Line::from(
        "  0=list/single  1=graph  2=ekg  3=bars  4=cards  5=scatter  6=radar  7=worm  8=bubble",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  "),
        span("list   ", bld),
        raw("  one line per target, no graph - useful for many targets"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("graph  ", bld),
        raw("  fullscreen area chart with labelled Y-axis, gridlines, and "),
        span("avg", dim),
        raw(" / "),
        span("p95", dim),
        raw(" reference lines  ("),
        span("y", bld),
        raw(" sets the chart scale, "),
        span("x", bld),
        raw(" the time axis)"),
    ]));
    lines.push(Line::from("          arrow keys adjust them directly: Up/Down scale (also in ekg, bars), Left/Right time axis (also in ekg)"));
    lines.push(Line::from(vec![
        raw("  "),
        span("worm   ", bld),
        raw("  retro worm screensaver - classic CGA palette"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("radar  ", bld),
        raw("  radar sweep - targets plotted by current RTT"),
    ]));
    lines.push(Line::from(vec![
        raw("  "),
        span("ekg    ", bld),
        raw("  EKG monitor - scrolling latency trace"),
    ]));
}

/// Rolling window.
fn explain_rolling_window(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    // Rolling window
    lines.push(Line::from(""));
    lines.push(Line::from(span("Rolling window  (-w):", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Stats are computed over a sliding time window (10s\u{2013}24h; default 1h) or lifetime (-w 0)."),
    ]));
    lines.push(Line::from(
        "  Only probes sent within the window are counted; older results expire automatically.",
    ));
    lines.push(Line::from(
        "  Set the window with -w:  vlat -w 60s   vlat -w 10m   vlat -w 1h   vlat -w 0 (lifetime)",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from("  Window-based:"));
    for (name, what) in [
        ("avg", "mean RTT over the window"),
        ("min", "best RTT seen in the window"),
        ("max", "worst RTT seen in the window"),
        (
            "jtr",
            "average jitter (mean abs. diff. between consecutive RTTs)",
        ),
        (
            "mtr",
            "mean time to reliability \u{2014} avg \u{00f7} (1 \u{2212} loss rate)",
        ),
        ("drp", "drops and loss % in the window"),
        (
            "RTT color",
            "green/red trend is relative to the window average",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(what),
        ]));
    }
    lines.push(Line::from(
        "  Every numeric column (cv, jitpct, p50, ...) and every sort key follows the setting.",
    ));
    lines.push(Line::from("  Lifetime percentiles (p01\u{2013}p99, jitpct) use a compact histogram: within 1%, exact min/max."));
    lines.push(Line::from(format!(
        "  Text columns: {}.",
        TEXT_COLUMNS_WINDOW_NOTE
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  Press "),
        span("w", bld),
        raw(" to change the window at runtime (0 = lifetime; resets the graph)."),
    ]));
    lines.push(Line::from(vec![
        raw("  Use "),
        span("x", bld),
        raw(" or "),
        span("--span", bld),
        raw(" to set the graph and ekg time axis, and "),
        span("-w", bld),
        raw(" to set the starting window (default 1h; 0 = lifetime)."),
    ]));
}

/// Sorting.
fn explain_sorting(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    // Sorting
    lines.push(Line::from(""));
    lines.push(Line::from(span("Sorting  (multi-target):", hdr)));
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  When watching multiple targets, rows can be sorted automatically in any view.",
    ));
    lines.push(Line::from(vec![
        raw("  Press "),
        span("s", bld),
        raw(" to cycle through modes, or set a default with "),
        span("--sort", bld),
        raw("."),
    ]));
    lines.push(Line::from(""));
    for (mode, desc) in [
        (
            "auto",
            "starts in mtr order \u{2014} best performers rise, worst sink (default)",
        ),
        (
            "mtr ",
            "best performers rise to the top; worst sink \u{2014} re-evaluated periodically",
        ),
        (
            "name",
            "alphabetical by label, hostname, or IP \u{2014} grouped by probe type",
        ),
        (
            "none",
            "specified order matching the command-line argument list",
        ),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(mode, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        raw("  In "),
        span("mtr", bld),
        raw(" mode a "),
        span("\u{25b2}", Style::default().fg(Color::Green)),
        raw(" or "),
        span("\u{25bc}", Style::default().fg(Color::Red)),
        raw(" arrow appears next to a target\u{2019}s label when it moves up or down."),
    ]));
    lines.push(Line::from(vec![
        raw("  mtr sort key: "),
        span("avg \u{00f7} (1 \u{2212} loss rate)", bld),
        raw(" \u{2014} penalises both high latency and packet loss."),
    ]));
    lines.push(Line::from(vec![raw(
        "  Targets with fewer than 3 samples or still waiting for a reply are not reordered.",
    )]));
}

/// Exit summary.
fn explain_exit_summary(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    lines.push(Line::from(""));
    lines.push(Line::from(span("Exit summary:", hdr)));
    lines.push(Line::from(
        "  (every value covers the whole session, whatever the -w window)",
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  One target: three lines shaped like the single view, in every view:",
    ));
    lines.push(Line::from(
        "    vlat: example.org  93.184.216.34  ran 2h 14m 05s",
    ));
    lines.push(Line::from("          avg 12.4  range 10-88  jitter 1.58  loss 9\u{00b7}8,040 (0.11%)  quality good  p95 15.0"));
    lines.push(Line::from(
        "          sent 8,040  received 8,031  address changes 2",
    ));
    lines.push(Line::from("    line 2: the base stats not hidden with x, then the quality word and number columns that are on"));
    lines.push(Line::from("    quality: judged over the whole run (slow / jittery / spiky / good; never degraded, which needs a recent baseline)"));
    lines.push(Line::from(
        "    dup and address changes appear only when non-zero",
    ));
    lines.push(Line::from(
        "  Several targets (or any deleted during the run): a table, columns:",
    ));
    for (name, desc) in [
        ("avg     ", "average RTT"),
        ("range   ", "best-worst RTT"),
        ("jitter  ", "average jitter"),
        ("loss    ", "drop count and loss %"),
        (
            "dup     ",
            "duplicate count and % (only when some target had duplicates)",
        ),
        (
            "changes ",
            "number of times the target's IP address changed (only when some did)",
        ),
        (
            "p95 ... ",
            "the number columns that are on (p95 by default; mtr, std, p99 ... when enabled)",
        ),
        ("sent    ", "total probes transmitted"),
        ("received", "probes that got a response"),
    ] {
        lines.push(Line::from(vec![
            raw("    "),
            span(name, bld),
            raw("  "),
            raw(desc),
        ]));
    }
    lines.push(Line::from(
        "  One line per target, times in milliseconds. Too wide for the terminal: columns drop",
    ));
    lines.push(Line::from("  right to left (extras, then dup / changes, received, sent, jitter, range; never avg or loss),"));
    lines.push(Line::from("  then names shorten, then the address goes; a note below the table lists what was left out"));
    lines.push(Line::from(
        "  and how to see it: vlat --summary prints a saved session's summary with every column.",
    ));
}

/// Probe modes and ICMP permissions.
fn explain_probe_modes(lines: &mut Vec<Line<'static>>, st: ExplainStyles) {
    let ExplainStyles { hdr, bld, .. } = st;
    // Probe modes
    lines.push(Line::from(""));
    lines.push(Line::from(span("Probe modes:", hdr)));
    lines.push(Line::from(
        "  (RTT is measured from probe start to first valid response for all types)",
    ));
    lines.push(Line::from(""));
    for (name, desc) in [
        ("icmp ", "Raw ICMP echo \u{2014} most accurate; requires root or CAP_NET_RAW."),
        ("udp  ", "Sends a UDP datagram; success on ICMP Port Unreachable reply."),
        ("tcp  ", "TCP connect; measures handshake RTT; refused counts as success."),
        ("http ", "HTTP GET /; any valid HTTP response counts as success."),
        ("https", "HTTPS GET / with TLS; cert validated against system trust store by default (skip with --tls-no-verify)."),
        ("dns  ", "DNS A-record query over UDP (default name: example.net)."),
        ("tls  ", "TCP connect + TLS handshake only; measures time to secure channel."),
        ("ntp  ", "NTP request over UDP; measures RTT to a time server (default port: 123)."),
        ("ssh  ", "TCP connect + read SSH-2.0 banner; measures time to first banner byte (default port: 22)."),
        ("smtp ", "TCP connect + read SMTP 220 greeting; measures time to first banner byte (default port: 25)."),
        ("smtps", "TLS connect + read SMTP 220 greeting (default port: 465)."),
        ("exec ", "Run a shell command via sh -c; exit 0 = Hit, non-zero = Drop. RTT = wall-clock duration."),
        ("quic ", "QUIC handshake \u{2014} UDP-based, measures QUIC+TLS 1.3 setup time (default port: 443)."),
    ] {
        lines.push(Line::from(vec![raw("  "), span(name, bld), raw("  "), raw(desc)]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(
        "  exec probes set VLAT_HOST, VLAT_IP, VLAT_PORT in the child environment.",
    ));
    lines.push(Line::from(
        "  All probes are killed after the timeout (max 60s); exec procs receive SIGKILL.",
    ));

    // ICMP permissions
    lines.push(Line::from(""));
    lines.push(Line::from(span("ICMP permissions:", hdr)));
    lines.push(Line::from(
        "  ICMP is the default mode; if it is unavailable vlat exits with an error.",
    ));
    lines.push(Line::from(
        "  Use --mode udp (or host:udp / host:tcp:443 per target) to probe without privileges.",
    ));
    lines.push(Line::from("  To enable ICMP:"));
    lines.push(Line::from("    sudo vlat ..."));
    lines.push(Line::from("    sudo setcap cap_net_raw+ep $(which vlat)"));
    lines.push(Line::from(""));
}

/// Full rendered height of the save-defaults dialog: nav hint, legend,
/// config path, header, 8 setting rows, spacer and save button, plus
/// surrounding blank lines and 2 border rows. Kept in sync with the body
/// built in `draw_save_defaults_dialog` below - callers use this (instead of
/// the generic `DIALOG_ROWS`) to reserve enough inline-viewport space before
/// opening the dialog, so it isn't clipped in non-fullscreen views.
pub const SAVE_DEFAULTS_DIALOG_H: u16 = 20;

/// Width of the save-defaults dialog's "current" column.
const SAVE_DEFAULTS_CURR_W: usize = 16;

/// Styles and glyphs of the save-defaults dialog.
struct SaveDefaultsStyles {
    key: Style,
    val: Style,
    dim: Style,
    /// Column headers, hints and the legend's tail.
    hint: Style,
    sel_fg: Style,
    sel_bg: Style,
    clr: Style,
    check_on: &'static str,
    check_off: &'static str,
    check_clear: &'static str,
    check_dis: &'static str,
    ellipsis: &'static str,
    ell_w: usize,
}

impl SaveDefaultsStyles {
    fn new(ascii: bool, theme: &Theme) -> Self {
        SaveDefaultsStyles {
            key: Style::default()
                .fg(theme.dlg_help_key)
                .add_modifier(Modifier::BOLD),
            val: Style::default()
                .fg(theme.dlg_help_title)
                .add_modifier(Modifier::BOLD),
            dim: Style::default().fg(theme.c(theme.dlg_help_label)),
            hint: Style::default()
                .fg(theme.c(theme.dlg_help_label))
                .add_modifier(Modifier::DIM),
            sel_fg: Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            sel_bg: Style::default().bg(theme.dlg_help_title),
            clr: Style::default()
                .fg(theme.dlg_warning)
                .add_modifier(Modifier::DIM),
            check_on: if ascii { "[x] " } else { "[\u{2713}] " },
            check_off: "[ ] ",
            check_clear: if ascii { "[-] " } else { "[\u{00d7}] " },
            check_dis: if ascii { "[-] " } else { "[\u{2014}] " },
            ellipsis: if ascii { "..." } else { "\u{2026}" },
            ell_w: if ascii { 3 } else { 1 },
        }
    }

    /// `s` padded to the "current" column, or cut with an ellipsis to fit it.
    fn truncate(&self, s: &str) -> String {
        const CURR_W: usize = SAVE_DEFAULTS_CURR_W;
        if s.chars().count() <= CURR_W {
            format!("{:<width$}", s, width = CURR_W)
        } else {
            let cut: String = s.chars().take(CURR_W.saturating_sub(self.ell_w)).collect();
            format!("{}{}", cut, self.ellipsis)
        }
    }

    /// A tristate toggle row.
    /// state: Some(true)=save, None=skip, Some(false)=clear
    fn row(
        &self,
        key: &str,
        state: Option<bool>,
        curr_val: &str,
        file_val: Option<&str>,
        is_sel: bool,
    ) -> Line<'static> {
        let (check, check_style_normal) = match state {
            Some(true) => (self.check_on, self.key),
            None => (self.check_off, self.dim),
            Some(false) => (self.check_clear, self.clr),
        };
        let curr_col = self.truncate(curr_val);
        let saved_col = file_val.unwrap_or(SAVE_DEFAULTS_NOT_SET);
        let curr_sty = if state == Some(false) {
            self.clr
        } else {
            self.val
        };
        if is_sel {
            Line::from(vec![
                Span::styled(format!("  {} ", check), self.sel_fg),
                Span::styled(format!("{:<8}", key), self.sel_fg),
                Span::styled(curr_col, self.sel_fg),
                Span::styled(saved_col.to_owned(), self.sel_fg),
                Span::raw("  "),
            ])
            .style(self.sel_bg)
        } else {
            Line::from(vec![
                Span::styled(format!("  {} ", check), check_style_normal),
                Span::styled(format!("{:<8}", key), self.dim),
                Span::styled(curr_col, curr_sty),
                Span::styled(saved_col.to_owned(), self.dim),
            ])
        }
    }
}

const SAVE_DEFAULTS_NOT_SET: &str = "(not set)";

pub fn draw_save_defaults_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    dialog: &SaveDefaultsDialog,
) {
    let SaveDefaultsDialog {
        config_path,
        cursor,
        current,
        cols_delta,
        save,
        file,
    } = dialog;
    let cursor = *cursor;
    let st = SaveDefaultsStyles::new(ascii, theme);

    // Column layout (inside dialog borders):
    //   2   indent
    //   4   check "[x] "
    //   1   gap
    //   8   key name (right-padded to 8)
    //   16  current value (right-padded to 16, truncated with ellipsis)
    //       saved value (remainder)
    // Total prefix before current column = 2 + 4 + 1 + 8 = 15
    let keys_str = if current.keys { "on" } else { "off" };
    let window_str = crate::cli::format_window_hms(current.window);
    let scale_str = scale_setting_str(current.scale);
    let span_str = span_setting_str(current.span);
    let file_span = file.span.map(|v| span_setting_str(Some(v)));
    let file_scale = file.scale.map(|v| scale_setting_str(Some(v)));

    let mut body = save_defaults_header(config_path, ascii, &st);
    body.push(if let Some(vn) = current.view {
        st.row("view", save.view, vn, file.view.as_deref(), cursor == 0)
    } else {
        Line::from(vec![
            Span::styled(format!("  {} ", st.check_dis), st.dim),
            Span::styled("view    ".to_owned(), st.dim),
            Span::styled(
                format!(
                    "{:<width$}",
                    "(pong \u{2014} no --view)",
                    width = SAVE_DEFAULTS_CURR_W
                ),
                st.dim,
            ),
            Span::styled(
                file.view
                    .as_deref()
                    .unwrap_or(SAVE_DEFAULTS_NOT_SET)
                    .to_owned(),
                st.dim,
            ),
        ])
    });
    body.extend([
        st.row(
            "theme",
            save.theme,
            current.theme,
            file.theme.as_deref(),
            cursor == 1,
        ),
        st.row(
            "sort",
            save.sort,
            current.sort,
            file.sort.as_deref(),
            cursor == 2,
        ),
        st.row(
            "keys",
            save.keys,
            keys_str,
            file.keys.as_deref(),
            cursor == 3,
        ),
        st.row(
            "window",
            save.window,
            &window_str,
            file.window.as_deref(),
            cursor == 4,
        ),
        st.row(
            "scale",
            save.scale,
            &scale_str,
            file_scale.as_deref(),
            cursor == 5,
        ),
        st.row(
            "span",
            save.span,
            &span_str,
            file_span.as_deref(),
            cursor == 6,
        ),
        st.row(
            "columns",
            save.cols,
            cols_delta,
            file.cols.as_deref(),
            cursor == 7,
        ),
    ]);
    push_save_defaults_footer(&mut body, cursor == 8, ascii, theme, &st);

    let title = dialog_title(" d \u{2014} save defaults ", theme);
    render_dialog_box(f, area, body, 72, title, theme);
}

/// The save-defaults dialog's lines above the setting rows: nav hint,
/// legend, config path and column headers.
fn save_defaults_header(
    config_path: &str,
    ascii: bool,
    st: &SaveDefaultsStyles,
) -> Vec<Line<'static>> {
    let nav_hint = if ascii {
        "  Up/Down navigate   Space/Enter toggle / select   Esc cancel"
    } else {
        "  \u{2191}\u{2193} navigate   Space/Enter toggle / select   Esc cancel"
    };

    // Header row: align "current" and "saved default" with data columns
    // 15 chars prefix (indent + check + gap + key), then CURR_W for current column
    let header_row = Line::from(vec![
        Span::raw(format!("{:>15}", "")),
        Span::styled(
            format!("{:<width$}", "current", width = SAVE_DEFAULTS_CURR_W),
            st.hint,
        ),
        Span::styled("saved default", st.hint),
    ]);

    // Legend explaining the three toggle states
    let legend_row = Line::from(vec![
        Span::raw("  "),
        Span::styled(st.check_on, st.key),
        Span::styled("save   ", st.dim),
        Span::styled(st.check_off, st.dim),
        Span::styled("skip   ", st.dim),
        Span::styled(st.check_clear, st.clr),
        Span::styled("clear from file", st.hint),
    ]);

    vec![
        Line::raw(""),
        Line::from(Span::styled(nav_hint.to_owned(), st.hint)),
        legend_row,
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(config_path.to_owned(), st.dim),
        ]),
        Line::raw(""),
        header_row,
    ]
}

/// The save-defaults dialog's rule, save button and trailing blank line.
fn push_save_defaults_footer(
    body: &mut Vec<Line<'static>>,
    save_selected: bool,
    ascii: bool,
    theme: &Theme,
    st: &SaveDefaultsStyles,
) {
    // Same full-width rule color as the main menu's plain divider, separating
    // the settings rows from the save action instead of a bare blank line.
    let rule_sty = Style::default().fg(theme.c(theme.col_key_rule));
    let rule_fill = if ascii {
        "-".repeat(68)
    } else {
        "\u{2500}".repeat(68)
    };
    body.push(Line::from(Span::styled(
        format!("  {}", rule_fill),
        rule_sty,
    )));
    body.push(if save_selected {
        Line::from(vec![
            Span::styled("  [ Save ]  ", st.sel_fg),
            Span::raw("  "),
        ])
        .style(st.sel_bg)
    } else {
        Line::from(Span::styled("  [ Save ]", st.key))
    });
    body.push(Line::raw(""));
}

const ABOUT_MAX_W: u16 = 76;

/// Width of the about dialog for a given screen width.
fn about_dialog_w(area_w: u16) -> u16 {
    ABOUT_MAX_W.min(area_w.saturating_sub(4))
}

/// Body lines of the about dialog, wrapped to fit inside a `dialog_w`-wide box.
/// Every line wraps (nothing is clipped at the border): a `label value` row
/// stays on one line when it fits, otherwise the value moves below the label.
fn about_lines(
    command: &str,
    files: &[crate::cli::InputFile],
    dialog_w: u16,
    ascii: bool,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let label = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let desc = Style::default().fg(theme.c(theme.dlg_help_label));
    let dim = Style::default()
        .fg(theme.c(theme.dlg_timer))
        .add_modifier(Modifier::DIM);
    let dash = if ascii { "-" } else { "\u{2014}" };
    const INDENT: &str = "   ";
    // Usable text width: inside the borders, minus 1 col of padding each side.
    let text_w = (dialog_w as usize).saturating_sub(4).max(8);
    let pad = |indent: &str, text: String, style: Style| {
        Line::from(vec![
            Span::raw(format!(" {}", indent)),
            Span::styled(text, style),
        ])
    };

    let mut lines = Vec::new();
    let tagline = format!("{} modern terminal latency monitor", dash);
    if 5 + tagline.chars().count() <= text_w {
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled("vlat", label),
            Span::styled(format!(" {}", tagline), desc),
        ]));
    } else {
        lines.push(pad("", "vlat".to_string(), label));
        for l in wrap_hard(&tagline, text_w) {
            lines.push(pad("", l, desc));
        }
    }

    let entry = |lines: &mut Vec<Line<'static>>, name: &str, value: &str, force_below: bool| {
        lines.push(Line::raw(""));
        if !force_below && name.len() + 1 + value.chars().count() <= text_w {
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(format!("{} ", name), label),
                Span::raw(value.to_string()),
            ]));
        } else {
            lines.push(pad("", name.to_string(), label));
            for l in wrap_hard(value, text_w.saturating_sub(INDENT.len()).max(8)) {
                lines.push(pad(INDENT, l, Style::default()));
            }
        }
    };
    entry(
        &mut lines,
        "version",
        &format!("v{}", crate::cli::VERSION),
        false,
    );
    entry(&mut lines, "command", command, true);

    // Input files: "   role      path (note)", the path wrapped under itself.
    if !files.is_empty() {
        lines.push(Line::raw(""));
        lines.push(pad("", "files".to_string(), label));
        let role_w = files.iter().map(|f| f.role.len()).max().unwrap_or(0);
        let lead_w = INDENT.len() + role_w + 2;
        let path_w = text_w.saturating_sub(lead_w).max(8);
        for file in files {
            let note = file.note.map(|n| format!(" ({n})"));
            let chunks = wrap_hard(&file.path, path_w);
            let last = chunks.len().saturating_sub(1);
            for (i, chunk) in chunks.into_iter().enumerate() {
                let lead = if i == 0 {
                    format!(" {INDENT}{:<role_w$}  ", file.role)
                } else {
                    " ".repeat(1 + lead_w)
                };
                let mut spans = vec![Span::styled(lead, desc), Span::raw(chunk.clone())];
                if i == last {
                    if let Some(n) = &note {
                        if chunk.chars().count() + n.chars().count() <= path_w {
                            spans.push(Span::styled(n.clone(), dim));
                        } else {
                            // Note on its own line(s) under the path, wrapped to the same column.
                            lines.push(Line::from(std::mem::take(&mut spans)));
                            let note_lines = wrap_hard(n.trim_start(), path_w);
                            let n_last = note_lines.len().saturating_sub(1);
                            for (j, nl) in note_lines.into_iter().enumerate() {
                                let l =
                                    vec![Span::raw(" ".repeat(1 + lead_w)), Span::styled(nl, dim)];
                                if j == n_last {
                                    spans = l;
                                } else {
                                    lines.push(Line::from(l));
                                }
                            }
                        }
                    }
                }
                lines.push(Line::from(spans));
            }
        }
    }

    lines.push(Line::raw(""));
    lines.push(pad("", "any key to close".to_string(), dim));
    lines
}

/// Word-wrap `s` to `width`, then split any word still longer than `width`
/// (e.g. a long URL target) so nothing is clipped at the dialog edge.
fn wrap_hard(s: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in crate::ui::labels::wrap_text(s, width) {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
            continue;
        }
        for chunk in chars.chunks(width.max(1)) {
            out.push(chunk.iter().collect());
        }
    }
    out
}

/// Rows the about dialog needs (body + borders), for growing the inline viewport.
pub fn about_dialog_height(
    command: &str,
    files: &[crate::cli::InputFile],
    area_w: u16,
    ascii: bool,
    theme: &Theme,
) -> u16 {
    about_lines(command, files, about_dialog_w(area_w), ascii, theme).len() as u16 + 2
}

pub fn draw_about_dialog(
    f: &mut Frame,
    area: Rect,
    logo: &LogoAnim,
    command: &str,
    files: &[crate::cli::InputFile],
    ascii: bool,
    theme: &Theme,
) {
    let dialog_w = about_dialog_w(area.width);
    let body = about_lines(command, files, dialog_w, ascii, theme);
    let dialog_h = (body.len() as u16 + 2).min(area.height);
    let dialog_area = centered_rect(dialog_w, dialog_h, area);

    if !ascii && dialog_area.y >= area.y + 4 {
        let logo_x = area.x + area.width.saturating_sub(LogoAnim::WIDTH) / 2;
        let logo_y = dialog_area.y - LogoAnim::HEIGHT - 1;
        logo.render(
            f,
            Rect::new(
                logo_x,
                logo_y,
                LogoAnim::WIDTH.min(area.width),
                LogoAnim::HEIGHT,
            ),
            theme,
        );
    }

    let title = Line::from(Span::styled(
        " about ",
        Style::default()
            .fg(Color::Black)
            .bg(theme.dlg_help_title)
            .add_modifier(Modifier::BOLD),
    ));
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

pub fn draw_explain_dialog(f: &mut Frame, area: Rect, scroll: u16, ascii: bool, theme: &Theme) {
    let dialog_w = 96u16.min(area.width.saturating_sub(2));
    let dialog_h = area.height.saturating_sub(2).max(1);
    let visible_rows = dialog_h.saturating_sub(2); // subtract borders

    let title_style = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);
    let border_style = Style::default().fg(theme.dlg_help_title);

    if visible_rows < EXPLAIN_MIN_ROWS {
        // Viewport too small - show a short notice instead
        let msg = Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "terminal too small \u{2014} resize to see explain",
                Style::default().fg(theme.c(theme.dlg_timer)),
            ),
        ]);
        let small_w = 52u16.min(area.width);
        let small_h = 3u16.min(area.height);
        let small_area = centered_rect(small_w, small_h, area);
        f.render_widget(Clear, small_area);
        f.render_widget(
            Paragraph::new(vec![msg]).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(border_style)
                    .title(Line::from(Span::styled(" explain ", title_style))),
            ),
            small_area,
        );
        return;
    }

    let lines = explain_content_lines(ascii);
    let total = lines.len() as u16;
    let max_scroll = total.saturating_sub(visible_rows);
    let scroll = scroll.min(max_scroll);

    let nav_hint = Style::default()
        .fg(theme.c(theme.dlg_timer))
        .add_modifier(Modifier::DIM);
    let title = if total > visible_rows {
        Line::from(vec![
            Span::styled(" explain ", title_style),
            Span::styled(" \u{2191}\u{2193} scroll  Esc close ", nav_hint),
        ])
    } else {
        Line::from(vec![
            Span::styled(" explain ", title_style),
            Span::styled(" Esc close ", nav_hint),
        ])
    };

    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(border_style)
                    .title(title),
            )
            .scroll((scroll, 0))
            .alignment(Alignment::Left),
        dialog_area,
    );
    let mut sb_state = ScrollbarState::new(total as usize).position(scroll as usize);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .style(Style::default().fg(theme.c(theme.dlg_help_label))),
        dialog_area,
        &mut sb_state,
    );
}

/// Number of items in the column toggle dialog (5 identity + 4 base + 18 extra).
pub const STAT_TOGGLE_COUNT: usize = 27;

/// Full rendered height of the column toggle dialog: 3 header lines, the items,
/// one separator per section, 1 trailing blank, plus 2 border rows.
pub const STAT_TOGGLE_DIALOG_H: u16 =
    3 + STAT_TOGGLE_COUNT as u16 + STAT_TOGGLE_SECTIONS.len() as u16 + 1 + 2;

/// Column id of `bar` (its bit in the space-hidden / no-data / not-in-view
/// masks) - the single view never draws the range bar.
pub const STAT_TOGGLE_BAR_ROW: usize = 21;

/// Dialog row order, as column ids. Ids are stable (they index the masks,
/// `symbols`/`rows` below and `EXTRA_STAT_ALL`: 0-4 identity, 5-8 base stats,
/// 9-26 extras); this table only decides where each one is drawn. Rows follow
/// a target row left to right, and the extras follow `EXTRA_STAT_DISPLAY_ORDER`,
/// so a lower row is dropped sooner on a narrow terminal.
pub const STAT_TOGGLE_ROW_ORDER: [usize; STAT_TOGGLE_COUNT] = [
    0, 1, 2, 3, 4, // identity: mode name port addr res
    26, 20, 21, 5, 6, 7, 8, // row: events recent bar avg range jitter drops
    25, 23, // extras: loss quality
    11, 12, 13, 14, 15, //   p01 p10 p50 p95 p99
    9, 17, //   mtr srtt
    10, 16, 24, //   std cv jitpct
    18, 19, //   seen lost
    22, //   status
];

/// Section separators: (first dialog row of the section, label).
pub const STAT_TOGGLE_SECTIONS: [(usize, &str); 3] = [
    (0, "identity"),
    (5, "row"),
    (12, "extras \u{00b7} narrow screens drop from the bottom"),
];

/// Column id shown at dialog row `cursor`.
pub fn stat_toggle_id(cursor: usize) -> usize {
    STAT_TOGGLE_ROW_ORDER[cursor]
}

/// Rows of the column dialog that `view` can't display (bit i = row i).
pub fn stat_toggles_not_in_view(view: &str) -> u32 {
    if view == "single" {
        1 << STAT_TOGGLE_BAR_ROW
    } else {
        0
    }
}

/// True when `view` puts its columns in per-target header rows that 'i' can hide.
/// List and single always show theirs; cards keep their stats inside each card.
pub fn columns_hidden_by_headers(view: &str, show_headers: bool) -> bool {
    !show_headers && !matches!(view, "list" | "single" | "cards")
}

/// Named section-header separator shared by dialogs that group their rows, e.g.
/// "  ─ identity ──────────────────────────────────". Rule chars use `col_key_rule`
/// (the same accent used for the column-key rule in the main display); the label
/// itself stays plain DIM rather than picking up that color, so it reads as text
/// sitting on the rule instead of part of it.
fn dialog_section_sep(label: &str, ascii: bool, theme: &Theme) -> Line<'static> {
    let rule_sty = Style::default().fg(theme.c(theme.col_key_rule));
    let label_sty = Style::default().add_modifier(Modifier::DIM);
    let n = 52usize.saturating_sub(label.chars().count());
    let (lead, fill): (String, String) = if ascii {
        ("  - ".into(), "-".repeat(n))
    } else {
        ("  \u{2500} ".into(), "\u{2500}".repeat(n))
    };
    Line::from(vec![
        Span::styled(lead, rule_sty),
        Span::styled(label.to_owned(), label_sty),
        Span::styled(format!(" {}", fill), rule_sty),
    ])
}

/// Per-row indicator symbol of the column dialog, by column id - the same glyph
/// shown in the column-keys row. Space for identity columns that have no
/// single-char key symbol.
const STAT_TOGGLE_SYMBOLS_ASCII: [&str; STAT_TOGGLE_COUNT] = [
    " ", " ", ":", " ", " ", "~", "r", "j", "v", "w", "s", "0", "1", "p", "5", "9", "%", "t", "u",
    "d", "o", "|", "i", "q", "J", "L", "e",
];
const STAT_TOGGLE_SYMBOLS: [&str; STAT_TOGGLE_COUNT] = [
    " ", " ", ":", " ", "\u{21bb}", "\u{2248}", "\u{21d5}", "\u{03b4}", "\u{21e3}", "\u{03a9}",
    "\u{00b1}", "\u{2080}", "\u{2081}", "\u{00bd}", "\u{2085}", "\u{2089}", "%", "\u{03c4}",
    "\u{2191}", "\u{2193}", "\u{25cb}", "\u{258f}", "\u{2139}", "\u{25c7}", "\u{0394}", "\u{2113}",
    "\u{2301}",
];

/// (name, description) of each column dialog row, indexed by column id (not
/// dialog row - see STAT_TOGGLE_ROW_ORDER for the drawn order).
const STAT_TOGGLE_LABELS: [(&str, &str); STAT_TOGGLE_COUNT] = [
    ("mode  ", "probe-type badge  (auto: mixed modes)"),
    ("name  ", "custom label or hostname"),
    ("port  ", "port on the mode badge, e.g. tcp:443"),
    ("addr  ", "resolved IP address"),
    ("res   ", "DNS re-resolve counter  (\u{21bb}N)"),
    ("avg   ", "window average RTT"),
    ("range ", "best\u{2194}worst RTT"),
    ("jitter", "average jitter"),
    ("drops ", "drops / probes sent"),
    ("mtr   ", "mean time to reliability"),
    ("std   ", "standard deviation of RTT"),
    ("p01   ", "1st-percentile RTT"),
    ("p10   ", "10th-percentile RTT"),
    ("p50   ", "median RTT"),
    ("p95   ", "95th-percentile RTT"),
    ("p99   ", "99th-percentile RTT"),
    ("cv    ", "coefficient of variation"),
    ("srtt  ", "smoothed RTT  (RFC 6298)"),
    ("seen  ", "time since last successful reply"),
    ("lost  ", "time since last drop"),
    ("recent", "per-probe sparkline on target row"),
    ("bar   ", "inline range bar on target row"),
    ("status", "verdict \u{00b7} loss record \u{00b7} coverage"),
    ("quality", "slow / degraded / jittery / spiky / good"),
    ("jitpct", "relative jitter: median jitter / median RTT"),
    ("loss  ", "packet loss %"),
    ("events", "recent drops / recovery / new IP, or trend"),
];

/// Whether column `id` is on:
/// Ids 0-4:  identity columns (effective state from `identity`)
/// Ids 5-8:  base stats (NOT in hidden_base)
/// Ids 9-26: extra stats (in extra_stats; EXTRA_STAT_ALL order)
fn stat_toggle_enabled(
    id: usize,
    identity: &[bool; 5],
    extra_stats: &[ExtraStat],
    hidden_base: &[BaseStat],
) -> bool {
    const BASE: [BaseStat; 4] = [
        BaseStat::Avg,
        BaseStat::Range,
        BaseStat::Jitter,
        BaseStat::Drops,
    ];
    match id {
        0..=4 => identity[id],
        5..=8 => !hidden_base.contains(&BASE[id - 5]),
        _ => extra_stats.contains(&crate::cli::EXTRA_STAT_ALL[id - 9]),
    }
}

/// Styles and glyphs of the column dialog.
struct ColToggleStyles {
    dim: Style,
    sel_fg: Style,
    sel_bg: Style,
    hint: Style,
    /// Warning-colored DIM, shared by the narrow, no-data and not-in-view marks.
    warn: Style,
    narrow_sym: &'static str,
    no_data_sym: &'static str,
    not_in_view_sym: &'static str,
    // enabled row: green check, bright bold name, normal-weight description
    check_on: Style,
    name_on: Style,
    mark_on: &'static str,
    sym: Style,
    warning: Color,
}

impl ColToggleStyles {
    fn new(ascii: bool, theme: &Theme) -> Self {
        ColToggleStyles {
            dim: Style::default().fg(theme.c(theme.dlg_help_label)),
            sel_fg: Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            sel_bg: Style::default().bg(theme.dlg_help_title),
            hint: Style::default()
                .fg(theme.c(theme.dlg_help_label))
                .add_modifier(Modifier::DIM),
            warn: Style::default()
                .fg(theme.dlg_warning)
                .add_modifier(Modifier::DIM),
            narrow_sym: if ascii { "!" } else { "\u{2194}" }, // ↔ — 1 terminal col
            no_data_sym: if ascii { "?" } else { "\u{00d8}" }, // Ø — 1 terminal col
            not_in_view_sym: if ascii { "-" } else { "\u{2013}" }, // – — 1 terminal col
            check_on: Style::default()
                .fg(theme.rtt_good)
                .add_modifier(Modifier::BOLD),
            name_on: Style::default()
                .fg(theme.dlg_help_key)
                .add_modifier(Modifier::BOLD),
            mark_on: if ascii { "x" } else { "\u{2713}" },
            sym: Style::default()
                .fg(theme.dlg_help_title)
                .add_modifier(Modifier::DIM),
            warning: theme.dlg_warning,
        }
    }
}

/// Which columns the column dialog shows as switched on.
pub struct ColumnsOn<'a> {
    pub identity: &'a [bool; 5],
    pub extra_stats: &'a [ExtraStat],
    pub hidden_base: &'a [BaseStat],
}

/// Why columns that are on may not be on screen. In the masks, bit i stands
/// for dialog row i.
#[derive(Clone, Copy)]
pub struct ColumnsHidden {
    /// No room for them.
    pub space: u32,
    /// No data for them yet.
    pub no_data: u32,
    /// The view doesn't show them.
    pub not_in_view: u32,
    /// The per-target statistics rows are hidden ('i'), and every column with them.
    pub by_headers: bool,
}

pub fn draw_stat_column_toggle_dialog(
    f: &mut Frame,
    area: Rect,
    cursor: usize,
    on: &ColumnsOn,
    hidden: ColumnsHidden,
    ascii: bool,
    theme: &Theme,
) {
    let &ColumnsOn {
        identity,
        extra_stats,
        hidden_base,
    } = on;
    let ColumnsHidden {
        space: space_hidden,
        no_data,
        not_in_view,
        by_headers: headers_hidden,
    } = hidden;
    let title = dialog_title(" c \u{2014} columns ", theme);

    let nav_hint = if ascii {
        "  Up/Down navigate   Space toggle   Esc close"
    } else {
        "  \u{2191}\u{2193} navigate   Space toggle   Esc close"
    };
    let st = ColToggleStyles::new(ascii, theme);
    let symbols = if ascii {
        &STAT_TOGGLE_SYMBOLS_ASCII
    } else {
        &STAT_TOGGLE_SYMBOLS
    };

    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_hint.to_owned(), st.hint)),
    ];
    // Headers hidden ('i') means none of these toggles are visible right now -
    // say so up front rather than letting every toggle look broken.
    if headers_hidden {
        let dash = if ascii { "-" } else { "\u{2014}" };
        body.push(Line::from(Span::styled(
            format!("  headers are hidden {} press i to show columns", dash),
            Style::default()
                .fg(theme.dlg_warning)
                .add_modifier(Modifier::BOLD),
        )));
    }
    for (pos, &i) in STAT_TOGGLE_ROW_ORDER.iter().enumerate() {
        if let Some(&(_, label)) = STAT_TOGGLE_SECTIONS.iter().find(|(start, _)| *start == pos) {
            body.push(dialog_section_sep(label, ascii, theme));
        }
        let enabled = stat_toggle_enabled(i, identity, extra_stats, hidden_base);
        let flags = ColToggleFlags {
            narrow: enabled && (space_hidden >> i) & 1 == 1,
            // Row 4 (resolve): no_data fires when auto-show condition isn't met (ip_changes <= 1),
            // same moment identity[4]=false; || i==4 lets Ø appear on the auto-hidden row.
            no_data: (no_data >> i) & 1 == 1 && (enabled || i == 4),
            not_in_view: (not_in_view >> i) & 1 == 1,
        };
        body.push(stat_toggle_row(
            i,
            symbols[i],
            enabled,
            flags,
            pos == cursor,
            &st,
        ));
    }
    push_stat_toggle_legend(&mut body, space_hidden, not_in_view, no_data, &st);
    body.push(Line::raw(""));

    render_dialog_box(f, area, body, 62, title, theme);
}

/// Why an enabled column dialog row may still not be on screen.
#[derive(Clone, Copy)]
struct ColToggleFlags {
    narrow: bool,
    no_data: bool,
    not_in_view: bool,
}

/// One row of the column dialog: status mark, checkbox, name, symbol, description.
fn stat_toggle_row(
    id: usize,
    sym: &'static str,
    enabled: bool,
    flags: ColToggleFlags,
    is_cursor: bool,
    st: &ColToggleStyles,
) -> Line<'static> {
    let (name, desc) = STAT_TOGGLE_LABELS[id];
    let (row_prefix, pfx_sty_normal) = if flags.not_in_view {
        (st.not_in_view_sym, st.warn)
    } else if flags.narrow {
        (st.narrow_sym, st.warn)
    } else if flags.no_data {
        (st.no_data_sym, st.warn)
    } else {
        (" ", st.dim)
    };
    let mark = if enabled { st.mark_on } else { " " };

    if is_cursor {
        let sel_fg = st.sel_fg;
        let pfx_fg = if flags.narrow || flags.no_data || flags.not_in_view {
            sel_fg.fg(st.warning)
        } else {
            sel_fg
        };
        return Line::from(vec![
            Span::styled(row_prefix.to_owned(), pfx_fg),
            Span::styled(" [", sel_fg),
            Span::styled(mark, sel_fg),
            Span::styled("] ", sel_fg),
            Span::styled(format!("{name:<7}"), sel_fg),
            Span::styled(" ", sel_fg),
            Span::styled(sym, sel_fg),
            Span::styled("  ", sel_fg),
            Span::styled(desc.to_owned(), sel_fg),
            Span::raw("  "),
        ])
        .style(st.sel_bg);
    }
    // Rows this view can't show are muted even when enabled; the mark still
    // reflects the setting, which carries over to views that do show it.
    let (mark_sty, nm_sty, dsc_sty) = if enabled && !flags.not_in_view {
        (st.check_on, st.name_on, st.dim)
    } else {
        (st.dim, st.dim, st.hint)
    };
    Line::from(vec![
        Span::styled(row_prefix.to_owned(), pfx_sty_normal),
        Span::styled(" [", st.dim),
        Span::styled(mark, mark_sty),
        Span::styled("] ", st.dim),
        Span::styled(format!("{name:<7}"), nm_sty),
        Span::styled(" ", st.dim),
        Span::styled(sym, st.sym),
        Span::styled("  ", st.dim),
        Span::styled(desc.to_owned(), dsc_sty),
    ])
}

/// Footnotes explaining the status marks that appear on some row.
fn push_stat_toggle_legend(
    body: &mut Vec<Line<'static>>,
    space_hidden: u32,
    not_in_view: u32,
    no_data: u32,
    st: &ColToggleStyles,
) {
    for (mask, sym, text) in [
        (
            space_hidden,
            st.narrow_sym,
            " = enabled but not shown (terminal too narrow)",
        ),
        (not_in_view, st.not_in_view_sym, " = not shown in this view"),
        (no_data, st.no_data_sym, " = no data to display"),
    ] {
        if mask != 0 {
            body.push(Line::raw(""));
            body.push(Line::from(vec![
                Span::styled("  ".to_owned(), st.hint),
                Span::styled(sym.to_owned(), st.warn),
                Span::styled(text.to_owned(), st.hint),
            ]));
        }
    }
}

/// Draw "v<version> (<git describe>)" on row `y`, centered across `area` (the
/// logo above it is centered the same way).  The string is wider than the logo,
/// so it is centered on the screen rather than the logo, and clipped on very
/// narrow terminals.
fn render_version(f: &mut Frame, area: Rect, y: u16, theme: &Theme) {
    let ver = format!("v{}", crate::cli::VERSION);
    let ver_w = (ver.chars().count() as u16).min(area.width);
    let ver_x = area.x + (area.width - ver_w) / 2;
    let ver_area = Rect::new(ver_x, y, ver_w, 1);
    f.render_widget(Clear, ver_area);
    f.render_widget(
        Paragraph::new(Span::styled(
            ver,
            Style::default().fg(theme.c(theme.dlg_help_label)),
        )),
        ver_area,
    );
}

// ── Chart scale picker ('y') ──────────────────────────────────────────────────

/// Preset chart maxima (ms) for the scale picker's wheel. A 1-1.5-2-3-5-7.5
/// ladder: it contains every bucket auto-scaling picks up to 500ms (see
/// `scale_bucket`), so switching from auto to a preset usually lands exactly
/// on the value already on screen, and it stays fine-grained in the common
/// 10-500ms range without dozens of steps out to 10s.
pub const SCALE_PRESETS: &[f64] = &[
    10.0, 20.0, 30.0, 50.0, 75.0, 100.0, 150.0, 200.0, 300.0, 400.0, 500.0, 750.0, 1_000.0,
    1_500.0, 2_000.0, 3_000.0, 5_000.0, 10_000.0,
];
/// Accepted range for a typed custom maximum (ms).
pub const SCALE_CUSTOM_MIN: f64 = 1.0;
pub const SCALE_CUSTOM_MAX: f64 = 60_000.0;
/// Rows the scale picker needs (inline mode grows the viewport to fit).
pub const SCALE_PICKER_H: u16 = 15;
/// Wheel rows shown above and below the selected preset.
const SCALE_WHEEL_REACH: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScaleMode {
    Auto,
    Preset,
    Custom,
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl ScaleMode {
    const ALL: [ScaleMode; 3] = [ScaleMode::Auto, ScaleMode::Preset, ScaleMode::Custom];
    fn label(self) -> &'static str {
        match self {
            ScaleMode::Auto => "auto",
            ScaleMode::Preset => "preset",
            ScaleMode::Custom => "custom",
        }
    }
    fn idx(self) -> usize {
        ScaleMode::ALL.iter().position(|&m| m == self).unwrap_or(0)
    }
}

/// State of the chart-scale dialog. The chosen maximum is applied live as the
/// wheel turns or the mode changes (see
/// `App::set_scale` in app/input); a typed custom value applies on Enter. Esc restores `prev`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScalePicker {
    pub mode: ScaleMode,
    /// Index into `SCALE_PRESETS`.
    pub wheel: usize,
    /// Custom-max text field.
    pub input: String,
    /// The field still holds its prefilled text: the first digit typed replaces it.
    pub input_fresh: bool,
    /// The last Enter on the custom field was rejected.
    pub invalid: bool,
    /// `--max-range` when the dialog opened (restored on Esc).
    pub prev: Option<f64>,
    /// The scale auto mode would pick, when the dialog opened (shown as a hint).
    pub auto_now: f64,
}

/// What a keypress in the scale, time-axis or window picker asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerOutcome<T> {
    /// `Some(v)`: set the value to `v` (`None` inside = auto, or lifetime for
    /// the window).
    pub set: Option<Option<T>>,
    pub close: bool,
}

fn fmt_scale_ms(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{:.0}", v)
    } else {
        format!("{}", v)
    }
}

/// Text for a `--max-range` setting: "auto" or e.g. "200ms".
pub fn scale_setting_str(max_range: Option<f64>) -> String {
    max_range.map_or_else(|| "auto".to_string(), |v| format!("{}ms", fmt_scale_ms(v)))
}

/// First preset at or above `v` (the last one if `v` is above them all).
fn preset_at_or_above(v: f64) -> usize {
    SCALE_PRESETS
        .iter()
        .position(|&p| p >= v - 1e-9)
        .unwrap_or(SCALE_PRESETS.len() - 1)
}

pub fn parse_scale_input(s: &str) -> Option<f64> {
    let v: f64 = s.trim().trim_end_matches("ms").trim().parse().ok()?;
    (v.is_finite() && (SCALE_CUSTOM_MIN..=SCALE_CUSTOM_MAX).contains(&v)).then_some(v)
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl ScalePicker {
    pub fn new(current: Option<f64>, auto_now: f64) -> Self {
        let (mode, wheel, input) = match current {
            None => (ScaleMode::Auto, preset_at_or_above(auto_now), String::new()),
            Some(v) => match SCALE_PRESETS.iter().position(|&p| (p - v).abs() < 1e-9) {
                Some(i) => (ScaleMode::Preset, i, fmt_scale_ms(v)),
                None => (ScaleMode::Custom, preset_at_or_above(v), fmt_scale_ms(v)),
            },
        };
        ScalePicker {
            mode,
            wheel,
            input,
            input_fresh: true,
            invalid: false,
            prev: current,
            auto_now,
        }
    }

    /// The fixed max this picker's current mode stands for (`Some(None)` = auto;
    /// `None` = nothing to apply, e.g. an empty or invalid custom field).
    fn value(&self) -> Option<Option<f64>> {
        match self.mode {
            ScaleMode::Auto => Some(None),
            ScaleMode::Preset => Some(Some(SCALE_PRESETS[self.wheel])),
            ScaleMode::Custom => parse_scale_input(&self.input).map(Some),
        }
    }

    fn set_mode(&mut self, mode: ScaleMode) -> PickerOutcome<f64> {
        self.mode = mode;
        self.invalid = false;
        if mode == ScaleMode::Custom && self.input.is_empty() {
            self.input = fmt_scale_ms(SCALE_PRESETS[self.wheel]);
            self.input_fresh = true;
        }
        PickerOutcome {
            set: self.value(),
            close: false,
        }
    }

    /// Turn the wheel by `delta` steps (positive = larger max). Turning from
    /// any mode switches to preset.
    fn turn(&mut self, delta: isize) -> PickerOutcome<f64> {
        let last = SCALE_PRESETS.len() as isize - 1;
        self.wheel = (self.wheel as isize + delta).clamp(0, last) as usize;
        self.set_mode(ScaleMode::Preset)
    }

    #[cfg(feature = "native")]
    pub fn handle_key(&mut self, code: crossterm::event::KeyCode) -> PickerOutcome<f64> {
        use crossterm::event::KeyCode;
        let stay = PickerOutcome {
            set: None,
            close: false,
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => PickerOutcome {
                set: Some(self.prev),
                close: true,
            },
            KeyCode::Enter | KeyCode::Char('y') => match self.value() {
                Some(v) => PickerOutcome {
                    set: Some(v),
                    close: true,
                },
                None => {
                    self.invalid = true;
                    stay
                }
            },
            KeyCode::Left | KeyCode::Char('h') | KeyCode::BackTab => {
                self.set_mode(ScaleMode::ALL[self.mode.idx().saturating_sub(1)])
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => {
                self.set_mode(ScaleMode::ALL[(self.mode.idx() + 1).min(ScaleMode::ALL.len() - 1)])
            }
            KeyCode::Char('a') => self.set_mode(ScaleMode::Auto),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('+') => self.turn(1),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('-') => self.turn(-1),
            KeyCode::PageUp => self.turn(3),
            KeyCode::PageDown => self.turn(-3),
            KeyCode::Home => self.turn(-(SCALE_PRESETS.len() as isize)),
            KeyCode::End => self.turn(SCALE_PRESETS.len() as isize),
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' => {
                if self.mode != ScaleMode::Custom || self.input_fresh {
                    self.input.clear();
                }
                self.mode = ScaleMode::Custom;
                self.input_fresh = false;
                self.invalid = false;
                if self.input.len() < 8 {
                    self.input.push(c);
                }
                // A typed value applies on Enter, not per keystroke (typing
                // "250" shouldn't flash 2 and 25 on the way).
                stay
            }
            KeyCode::Backspace if self.mode == ScaleMode::Custom => {
                if self.input_fresh {
                    self.input.clear();
                } else {
                    self.input.pop();
                }
                self.input_fresh = false;
                self.invalid = false;
                stay
            }
            _ => stay,
        }
    }
}

pub fn draw_scale_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    p: &ScalePicker,
) {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let sel = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = label.add_modifier(Modifier::DIM);

    let mut body: Vec<Line> = vec![Line::raw("")];

    // Mode tabs.
    let mut tabs = vec![Span::raw("   ")];
    for m in ScaleMode::ALL {
        let text = format!(" {} ", m.label());
        tabs.push(Span::styled(text, if m == p.mode { sel } else { key }));
        tabs.push(Span::raw("   "));
    }
    body.push(Line::from(tabs));
    body.push(Line::raw(""));

    // Wheel (larger values on top, like the y-axis), or the custom field in
    // its place, so the dialog keeps one height.
    let wheel_rows = 2 * SCALE_WHEEL_REACH + 1;
    if p.mode == ScaleMode::Custom {
        let pad = (wheel_rows - 1) / 2;
        body.extend(std::iter::repeat_n(Line::raw(""), pad - 1));
        let error = p.invalid.then(|| {
            format!(
                "enter {}-{} ms",
                fmt_scale_ms(SCALE_CUSTOM_MIN),
                fmt_scale_ms(SCALE_CUSTOM_MAX)
            )
        });
        body.extend(custom_field_lines(
            theme,
            "max",
            &p.input,
            " ms",
            p.input_fresh,
            error,
            "type a value, Enter to apply",
        ));
        body.extend(std::iter::repeat_n(Line::raw(""), wheel_rows - pad - 1));
    } else {
        let live = p.mode == ScaleMode::Preset;
        let (l_mark, r_mark) = if ascii {
            (">", "<")
        } else {
            ("\u{25b8}", "\u{25c2}")
        };
        for off in (-(SCALE_WHEEL_REACH as isize)..=SCALE_WHEEL_REACH as isize).rev() {
            let i = p.wheel as isize + off;
            let text = if (0..SCALE_PRESETS.len() as isize).contains(&i) {
                fmt_scale_ms(SCALE_PRESETS[i as usize])
            } else {
                String::new()
            };
            if off == 0 {
                let style = if live { key } else { hint };
                let marks = if live { label } else { hint };
                body.push(Line::from(vec![
                    Span::styled(format!("      {}  ", l_mark), marks),
                    Span::styled(format!("{:>6} ms", text), style),
                    Span::styled(format!("  {}", r_mark), marks),
                ]));
            } else {
                // Fade with distance from the selection, like a drum turning away.
                let style = if off.unsigned_abs() == 1 && live {
                    label
                } else {
                    hint
                };
                body.push(Line::from(Span::styled(
                    format!("         {:>6}", text),
                    style,
                )));
            }
        }
    }

    body.push(Line::raw(""));
    let now_str = match p.mode {
        ScaleMode::Auto => format!("   following the data: {}ms now", fmt_scale_ms(p.auto_now)),
        _ => format!("   auto would use {}ms", fmt_scale_ms(p.auto_now)),
    };
    body.push(Line::from(Span::styled(now_str, label)));
    body.push(Line::raw(""));
    let nav = if ascii {
        "  Up/Down turn  </> mode  0-9 type  Enter ok  Esc cancel"
    } else {
        "  \u{2191}\u{2193} turn  \u{2190}\u{2192} mode  0-9 type  \u{23ce} ok  Esc cancel"
    };
    body.push(Line::from(Span::styled(nav, hint)));

    draw_picker_frame(f, area, theme, " y \u{2014} chart scale ", body);
}

/// The custom-value field and the hint (or error) line under it, shared by the
/// scale, time-axis and window pickers.
fn custom_field_lines(
    theme: &Theme,
    name: &str,
    input: &str,
    unit: &'static str,
    fresh: bool,
    error: Option<String>,
    type_hint: &'static str,
) -> [Line<'static>; 2] {
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let warn = Style::default().fg(theme.dlg_warning);
    let field = if error.is_some() {
        warn
    } else {
        Style::default().fg(theme.dlg_help_key)
    };
    let cursor = if fresh { "" } else { "_" };
    [
        Line::from(vec![
            Span::styled(format!("      {name}: "), label),
            Span::styled(
                format!("{input}{cursor}"),
                field.add_modifier(Modifier::BOLD),
            ),
            Span::styled(unit, label),
        ]),
        match error {
            Some(e) => Line::from(Span::styled(format!("      {e}"), warn)),
            None => Line::from(Span::styled(
                format!("      {type_hint}"),
                label.add_modifier(Modifier::DIM),
            )),
        },
    ]
}

/// Bordered, centered box shared by the scale, time-axis and window pickers.
fn draw_picker_frame(
    f: &mut Frame,
    area: Rect,
    theme: &Theme,
    title: &'static str,
    body: Vec<Line>,
) {
    let dialog_h = (body.len() as u16 + 2).min(area.height);
    let dialog_w = 60u16.min(area.width.saturating_sub(4));
    let dialog_area = centered_rect(dialog_w, dialog_h, area);
    let title = Line::from(Span::styled(
        title,
        Style::default()
            .fg(Color::Black)
            .bg(theme.dlg_help_title)
            .add_modifier(Modifier::BOLD),
    ));
    f.render_widget(Clear, dialog_area);
    f.render_widget(
        Paragraph::new(body)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.dlg_help_title))
                    .title(title),
            )
            .alignment(Alignment::Left),
        dialog_area,
    );
}

#[cfg(all(test, feature = "native"))]
mod scale_picker_tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn opens_on_the_current_setting() {
        let p = ScalePicker::new(None, 200.0);
        assert_eq!((p.mode, SCALE_PRESETS[p.wheel]), (ScaleMode::Auto, 200.0));
        // Auto values between presets open the wheel on the next preset up.
        assert_eq!(SCALE_PRESETS[ScalePicker::new(None, 600.0).wheel], 750.0);
        let p = ScalePicker::new(Some(150.0), 50.0);
        assert_eq!((p.mode, SCALE_PRESETS[p.wheel]), (ScaleMode::Preset, 150.0));
        let p = ScalePicker::new(Some(250.0), 50.0);
        assert_eq!((p.mode, p.input.as_str()), (ScaleMode::Custom, "250"));
    }

    #[test]
    fn presets_cover_every_auto_bucket_up_to_500() {
        for ms in [5.0, 40.0, 90.0, 180.0, 260.0, 390.0, 480.0] {
            let b = crate::state::scale_bucket(ms);
            assert!(
                SCALE_PRESETS.contains(&b),
                "auto bucket {b} missing from presets"
            );
        }
    }

    #[test]
    fn turning_the_wheel_applies_live_and_clamps() {
        let mut p = ScalePicker::new(None, 100.0);
        let out = p.handle_key(KeyCode::Up);
        assert_eq!(
            out,
            PickerOutcome {
                set: Some(Some(150.0)),
                close: false
            }
        );
        assert_eq!(p.mode, ScaleMode::Preset);
        assert_eq!(p.handle_key(KeyCode::Down).set, Some(Some(100.0)));
        assert_eq!(p.handle_key(KeyCode::Home).set, Some(Some(10.0)));
        assert_eq!(p.handle_key(KeyCode::Down).set, Some(Some(10.0)));
        assert_eq!(p.handle_key(KeyCode::End).set, Some(Some(10_000.0)));
    }

    #[test]
    fn mode_switches_apply_and_auto_is_one_key() {
        let mut p = ScalePicker::new(Some(200.0), 50.0);
        assert_eq!(p.handle_key(KeyCode::Left).set, Some(None));
        assert_eq!(p.handle_key(KeyCode::Right).set, Some(Some(200.0)));
        // Custom prefills from the wheel, so switching to it changes nothing yet.
        assert_eq!(p.handle_key(KeyCode::Right).set, Some(Some(200.0)));
        assert_eq!(p.handle_key(KeyCode::Char('a')).set, Some(None));
    }

    #[test]
    fn typed_max_applies_on_enter_and_rejects_bad_values() {
        let mut p = ScalePicker::new(None, 100.0);
        for c in "250".chars() {
            assert_eq!(p.handle_key(KeyCode::Char(c)).set, None);
        }
        assert_eq!(p.mode, ScaleMode::Custom);
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: Some(Some(250.0)),
                close: true
            }
        );

        let mut p = ScalePicker::new(None, 100.0);
        p.handle_key(KeyCode::Char('0'));
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: None,
                close: false
            }
        );
        assert!(p.invalid);
        p.handle_key(KeyCode::Backspace);
        p.handle_key(KeyCode::Char('9'));
        assert!(!p.invalid);
        assert_eq!(p.handle_key(KeyCode::Enter).set, Some(Some(9.0)));
        assert_eq!(parse_scale_input("70000"), None);
        assert_eq!(parse_scale_input("12.5"), Some(12.5));
    }

    #[test]
    fn first_digit_replaces_the_prefilled_value() {
        let mut p = ScalePicker::new(Some(250.0), 50.0);
        p.handle_key(KeyCode::Char('4'));
        p.handle_key(KeyCode::Char('0'));
        assert_eq!(p.input, "40");
    }

    #[test]
    fn esc_restores_the_setting_from_before() {
        let mut p = ScalePicker::new(Some(300.0), 50.0);
        p.handle_key(KeyCode::Up);
        p.handle_key(KeyCode::Char('a'));
        assert_eq!(
            p.handle_key(KeyCode::Esc),
            PickerOutcome {
                set: Some(Some(300.0)),
                close: true
            }
        );
    }

    fn render(p: &ScalePicker, w: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
        term.draw(|f| draw_scale_picker_dialog(f, f.area(), false, &Theme::default(), p))
            .unwrap();
        let buf = term.backend().buffer();
        (0..20)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn draws_the_wheel_and_the_custom_field_at_one_height() {
        let mut p = ScalePicker::new(Some(200.0), 100.0);
        let wheel = render(&p, 70);
        for v in ["100", "150", "200 ms", "300", "400"] {
            assert!(wheel.contains(v), "{v:?} missing:\n{wheel}");
        }
        assert!(wheel.contains("auto would use 100ms"));
        p.handle_key(KeyCode::Char('7'));
        let custom = render(&p, 70);
        assert!(custom.contains("max: 7_ ms"), "{custom}");
        let rows = |s: &str| s.lines().filter(|l| l.contains('\u{2502}')).count();
        assert_eq!(
            rows(&wheel),
            rows(&custom),
            "dialog height must not jump between modes"
        );
        // Narrow terminals don't panic.
        render(&p, 10);
    }
}

// ── Graph time-axis picker ('x') ──────────────────────────────────────────────

/// Rows the time-axis picker needs (inline mode grows the viewport to fit).
pub const SPAN_PICKER_H: u16 = 13;
/// Preset graph spans and stats windows (seconds), up to the 24h limit both
/// share. The span dial stops at the picker's `max` (see `SpanPicker::new`).
const DURATION_PRESETS: &[u64] = &[
    10, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 21_600, 43_200, 86_400,
];

/// The presets below `max`, then `max` itself.
fn span_presets(max: u64) -> Vec<u64> {
    DURATION_PRESETS
        .iter()
        .copied()
        .filter(|&p| p < max)
        .chain([max])
        .collect()
}

/// Text for a `--span` setting: "auto" or e.g. "15m".
pub fn span_setting_str(span: Option<u64>) -> String {
    span.map_or_else(|| "auto".to_string(), crate::cli::format_window_hms)
}

/// What an unset span means in a view, with the seconds it covers there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AutoSpan {
    /// Graph: 5m, or the window if shorter.
    Window(u64),
    /// EKG: one point per probe, so it depends on the width and the interval.
    PerProbe(u64),
}

impl AutoSpan {
    pub fn new(view: &str, args: &crate::cli::Args, term_w: u16) -> Self {
        if view == "ekg" {
            let points = term_w as u64 * if args.ascii { 1 } else { 2 };
            AutoSpan::PerProbe((points * args.interval / 1000).max(1))
        } else {
            AutoSpan::Window(args.auto_span_secs())
        }
    }

    fn secs(self) -> u64 {
        match self {
            AutoSpan::Window(s) | AutoSpan::PerProbe(s) => s,
        }
    }
}

// ── Arrow keys in the chart views ──────────────────────────────────────────────

/// The nearest preset strictly above (or below) `cur`, if any.
fn next_preset<T: Copy + PartialOrd>(presets: &[T], cur: T, up: bool) -> Option<T> {
    if up {
        presets.iter().copied().find(|&p| p > cur)
    } else {
        presets.iter().rev().copied().find(|&p| p < cur)
    }
}

/// What the notice shows after an arrow key steps an axis.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisNotice {
    title: &'static str,
    name: &'static str,
    value: String,
    /// Set when the axis can't go any further that way.
    limit: &'static str,
    /// Hotkey of the axis's full dialog.
    key: &'static str,
}

/// Move the chart scale one preset up or down. Auto starts from `drawn`, the
/// scale on screen. Returns whether it changed (not at the end), and the notice.
pub fn step_scale(args: &mut crate::cli::Args, drawn: f64, up: bool) -> (bool, AxisNotice) {
    let next = next_preset(SCALE_PRESETS, args.max_range.unwrap_or(drawn), up);
    if next.is_some() {
        args.max_range = next;
    }
    let at_end = next_preset(SCALE_PRESETS, args.max_range.unwrap_or(drawn), up).is_none();
    let limit = match (at_end, up) {
        (false, _) => "",
        (_, true) => "(max)",
        (_, false) => "(min)",
    };
    let value = scale_setting_str(args.max_range);
    (
        next.is_some(),
        AxisNotice {
            title: " y \u{2014} chart scale ",
            name: "scale",
            value,
            limit,
            key: "y",
        },
    )
}

/// Same as `step_scale` for the time axis, up to the stats window. Auto starts
/// from what it covers in `view`.
pub fn step_span(args: &mut crate::cli::Args, view: &str, term_w: u16, longer: bool) -> AxisNotice {
    let presets = span_presets(args.max_span_secs());
    let auto = AutoSpan::new(view, args, term_w).secs();
    let next = next_preset(&presets, args.span.unwrap_or(auto), longer);
    if next.is_some() {
        args.span = next;
    }
    let at_end = next_preset(&presets, args.span.unwrap_or(auto), longer).is_none();
    let limit = match (at_end, longer) {
        (false, _) => "",
        // A startup --span (or auto in the ekg view) can be longer than the window.
        (_, true) if args.window > 0 && args.span.unwrap_or(auto) > args.max_span_secs() => {
            "(longer than the current window)"
        }
        (_, true) if args.window > 0 => "(max: the current window setting)",
        (_, true) => "(max)",
        (_, false) => "(min)",
    };
    AxisNotice {
        title: " x \u{2014} time axis ",
        name: "span",
        value: span_setting_str(args.span),
        limit,
        key: "x",
    }
}

#[cfg(test)]
mod axis_step_tests {
    use super::*;
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn scale_steps_from_what_is_shown_to_the_next_preset() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1"]);
        let (changed, n) = step_scale(&mut a, 100.0, true);
        assert_eq!(
            (changed, a.max_range, n.value.as_str(), n.limit),
            (true, Some(150.0), "150ms", "")
        );
        // From a custom value, neither direction skips a preset.
        a.max_range = Some(250.0);
        step_scale(&mut a, 100.0, true);
        assert_eq!(a.max_range, Some(300.0));
        a.max_range = Some(250.0);
        step_scale(&mut a, 100.0, false);
        assert_eq!(a.max_range, Some(200.0));
        // Nothing below the smallest preset: auto stays auto.
        a.max_range = None;
        let (changed, n) = step_scale(&mut a, 10.0, false);
        assert_eq!(
            (changed, a.max_range, n.value.as_str(), n.limit),
            (false, None, "auto", "(min)")
        );
    }

    #[test]
    fn views_that_step_the_scale_also_have_its_dialog() {
        let steps: Vec<&str> = [
            "list", "single", "graph", "ekg", "bars", "cards", "scatter", "radar", "worm",
            "bubble", "pong",
        ]
        .into_iter()
        .filter(|v| view_steps_scale(v))
        .collect();
        assert_eq!(steps, ["graph", "ekg", "bars"]);
        assert!(view_auto_scale_only("cards") && !view_uses_scale("cards"));
        assert!(steps.iter().all(|v| view_uses_scale(v)));
    }

    #[test]
    fn span_steps_up_to_the_window() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1", "-w", "12m"]);
        let n = step_span(&mut a, "graph", 80, true);
        assert_eq!((a.span, n.value.as_str(), n.limit), (Some(600), "10m", ""));
        for _ in 0..2 {
            let n = step_span(&mut a, "graph", 80, true);
            assert_eq!(
                (a.span, n.value.as_str(), n.limit),
                (Some(720), "12m", "(max: the current window setting)")
            );
        }
        // A startup span above the window isn't shortened by asking for more.
        a.span = Some(7200);
        let n = step_span(&mut a, "graph", 80, true);
        assert_eq!(
            (a.span, n.limit),
            (Some(7200), "(longer than the current window)")
        );
        step_span(&mut a, "graph", 80, false);
        assert_eq!(a.span, Some(720));
    }

    #[test]
    fn ekg_auto_starts_from_what_is_on_screen() {
        let ekg = |argv: &[&str], longer: bool| {
            let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1"].iter().chain(argv));
            let n = step_span(&mut a, "ekg", 80, longer);
            (a.span, n.limit)
        };
        // 160 points, 1s apart: 2m40s (80 points in ASCII: 1m20s).
        assert_eq!(ekg(&[], true), (Some(300), ""));
        assert_eq!(ekg(&[], false), (Some(120), ""));
        assert_eq!(ekg(&["--ascii"], true), (Some(120), ""));
        // Slow probing can put more on screen than the window covers.
        assert_eq!(
            ekg(&["-i", "10s", "-w", "10m"], true),
            (None, "(longer than the current window)")
        );
        assert_eq!(ekg(&["-i", "10s", "-w", "10m"], false), (Some(600), ""));
        // Fast probing: less than the shortest preset.
        assert_eq!(ekg(&["-i", "20ms"], false), (None, "(min)"));
        assert_eq!(ekg(&["-i", "20ms"], true), (Some(10), ""));
    }

    #[test]
    fn notice_is_centered_and_shows_the_limit() {
        let mut a = crate::cli::Args::parse_from(["vlat", "127.0.0.1", "-w", "10m"]);
        let n = step_span(&mut a, "graph", 80, true);
        let mut term = Terminal::new(TestBackend::new(80, 22)).unwrap();
        term.draw(|f| draw_axis_notice_dialog(f, f.area(), &Theme::default(), &n, 4))
            .unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(
            row(8).contains("x \u{2014} time axis") && row(8).contains("4s"),
            "{}",
            row(8)
        );
        assert!(
            row(10).contains("span: 10m  (max: the current window setting)"),
            "{}",
            row(10)
        );
        assert!(row(11).contains("press x for full settings"), "{}", row(11));
        assert_eq!(step_scale(&mut a, 100.0, true).1.key, "y");
    }
}

// ── Duration dial shared by the 'x' and 'w' pickers ───────────────────────────

/// Dial steps shown to the left and right of the selected preset.
const DIAL_REACH: isize = 2;

/// What a key did to a `DurationDial`.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
enum DialKey {
    Cancel,
    Accept,
    /** A different mode or preset is selected. */
    Moved,
    Stay,
}

/// Mode, horizontal preset dial and typed duration. Up/Down picks the mode,
/// Left/Right turns the dial. The first mode (`ScaleMode::Auto`) is whatever
/// the picker makes of it: auto for the span, lifetime for the window.
#[derive(Clone, Debug, PartialEq)]
struct DurationDial {
    mode: ScaleMode,
    presets: Vec<u64>,
    /// Index into `presets`.
    wheel: usize,
    /// Custom text field: seconds, or a duration like "1h30m".
    input: String,
    /// The field still holds its prefilled text: the first digit typed replaces it.
    input_fresh: bool,
    /// The last Enter on the custom field was rejected.
    invalid: bool,
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl DurationDial {
    /// `current` is the setting (`None` = the first mode); the dial then opens
    /// on `fallback`.
    fn new(presets: Vec<u64>, current: Option<u64>, fallback: u64) -> Self {
        let shown = current.unwrap_or(fallback);
        let wheel = presets
            .iter()
            .position(|&p| p >= shown)
            .unwrap_or(presets.len() - 1);
        let mode = match current {
            None => ScaleMode::Auto,
            Some(v) if presets[wheel] == v => ScaleMode::Preset,
            Some(_) => ScaleMode::Custom,
        };
        let input = current
            .map(crate::cli::format_window_hms)
            .unwrap_or_default();
        DurationDial {
            mode,
            presets,
            wheel,
            input,
            input_fresh: true,
            invalid: false,
        }
    }

    fn preset(&self) -> u64 {
        self.presets[self.wheel]
    }

    /// The selected value (`Some(None)` = the first mode; `None` = the custom
    /// field doesn't parse). The picker checks its own limits.
    fn choice(&self) -> Option<Option<u64>> {
        match self.mode {
            ScaleMode::Auto => Some(None),
            ScaleMode::Preset => Some(Some(self.preset())),
            ScaleMode::Custom => crate::cli::parse_window_input_secs(&self.input).map(Some),
        }
    }

    fn set_mode(&mut self, mode: ScaleMode) -> DialKey {
        self.mode = mode;
        self.invalid = false;
        if mode == ScaleMode::Custom && self.input.is_empty() {
            self.input = crate::cli::format_window_hms(self.preset());
            self.input_fresh = true;
        }
        DialKey::Moved
    }

    /// Turn the wheel by `delta` steps (positive = longer). Turning from any
    /// mode switches to preset.
    fn turn(&mut self, delta: isize) -> DialKey {
        let last = self.presets.len() as isize - 1;
        self.wheel = (self.wheel as isize + delta).clamp(0, last) as usize;
        self.set_mode(ScaleMode::Preset)
    }

    /// `hotkey` (the key that opens the dialog) accepts, like Enter.
    #[cfg(feature = "native")]
    fn handle_key(&mut self, code: crossterm::event::KeyCode, hotkey: char) -> DialKey {
        use crossterm::event::KeyCode;
        let typing = self.mode == ScaleMode::Custom && !self.input_fresh && !self.input.is_empty();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => DialKey::Cancel,
            KeyCode::Enter => DialKey::Accept,
            KeyCode::Char(c) if c == hotkey => DialKey::Accept,
            // Unit letters, once a number is being typed ('h' otherwise turns the dial).
            KeyCode::Char(c @ ('h' | 'm' | 's')) if typing => {
                self.invalid = false;
                if self.input.len() < 9 {
                    self.input.push(c);
                }
                DialKey::Stay
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.set_mode(ScaleMode::ALL[self.mode.idx().saturating_sub(1)])
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.set_mode(ScaleMode::ALL[(self.mode.idx() + 1).min(ScaleMode::ALL.len() - 1)])
            }
            KeyCode::Char('a') => self.set_mode(ScaleMode::Auto),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') => self.turn(1),
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => self.turn(-1),
            KeyCode::PageUp => self.turn(3),
            KeyCode::PageDown => self.turn(-3),
            KeyCode::Home => self.turn(-(self.presets.len() as isize)),
            KeyCode::End => self.turn(self.presets.len() as isize),
            KeyCode::Char(c) if c.is_ascii_digit() => {
                if self.mode != ScaleMode::Custom || self.input_fresh {
                    self.input.clear();
                }
                self.mode = ScaleMode::Custom;
                self.input_fresh = false;
                self.invalid = false;
                if self.input.len() < 9 {
                    self.input.push(c);
                }
                DialKey::Stay // applies on Enter, like the scale picker
            }
            KeyCode::Backspace if self.mode == ScaleMode::Custom => {
                if self.input_fresh {
                    self.input.clear();
                } else {
                    self.input.pop();
                }
                self.input_fresh = false;
                self.invalid = false;
                DialKey::Stay
            }
            _ => DialKey::Stay,
        }
    }
}

/// The three modes, one per row: (label, what it stands for).
fn dial_mode_lines(
    theme: &Theme,
    mode: ScaleMode,
    rows: [(&'static str, String); 3],
) -> Vec<Line<'static>> {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let sel = Style::default()
        .fg(Color::Black)
        .bg(theme.dlg_help_title)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = label.add_modifier(Modifier::DIM);
    let w = rows.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    ScaleMode::ALL
        .into_iter()
        .zip(rows)
        .map(|(m, (name, desc))| {
            let on = m == mode;
            Line::from(vec![
                Span::raw("   "),
                Span::styled(format!(" {name:<w$} "), if on { sel } else { key }),
                Span::styled(format!("  {desc}"), if on { label } else { hint }),
            ])
        })
        .collect()
}

/// The dial (longer to the right) and the caption row under it. `tag` gives
/// the caption for a preset, by index.
fn dial_lines(
    theme: &Theme,
    ascii: bool,
    d: &DurationDial,
    tag: impl Fn(usize) -> &'static str,
) -> [Line<'static>; 2] {
    let key = Style::default()
        .fg(theme.dlg_help_key)
        .add_modifier(Modifier::BOLD);
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let hint = label.add_modifier(Modifier::DIM);
    let live = d.mode == ScaleMode::Preset;
    let (l_mark, r_mark) = if ascii {
        (">", "<")
    } else {
        ("\u{25b8}", "\u{25c2}")
    };
    let mut dial = vec![Span::raw("   ")];
    let mut caption = vec![Span::raw("   ")];
    for off in -DIAL_REACH..=DIAL_REACH {
        let i = usize::try_from(d.wheel as isize + off)
            .ok()
            .filter(|&i| i < d.presets.len());
        let text = i.map_or_else(String::new, |i| crate::cli::format_window_hms(d.presets[i]));
        let tag = i.map_or("", &tag);
        if off == 0 {
            let (marks, style) = if live { (label, key) } else { (hint, hint) };
            dial.extend([
                Span::styled(format!("{l_mark} "), marks),
                Span::styled(format!("{text:^9}"), style),
                Span::styled(format!(" {r_mark}"), marks),
            ]);
            caption.push(Span::styled(format!("{tag:^13}"), label));
        } else {
            // Fade with distance from the selection, like a drum turning away.
            let style = if off.abs() == 1 && live { label } else { hint };
            dial.push(Span::styled(format!("{text:^10}"), style));
            caption.push(Span::styled(format!("{tag:^10}"), hint));
        }
    }
    [Line::from(dial), Line::from(caption)]
}

fn dial_nav_line(theme: &Theme, ascii: bool) -> Line<'static> {
    let nav = if ascii {
        "  Up/Down mode  </> turn  0-9 type  Enter ok  Esc cancel"
    } else {
        "  \u{2191}\u{2193} mode  \u{2190}\u{2192} turn  0-9 type  \u{23ce} ok  Esc cancel"
    };
    Line::from(Span::styled(
        nav,
        Style::default()
            .fg(theme.c(theme.dlg_help_label))
            .add_modifier(Modifier::DIM),
    ))
}

/// State of the time-axis dialog. Works like `ScalePicker` turned on its side
/// to match the axis (see `DurationDial`). The mode and dial apply live, a
/// typed span applies on Enter, Esc restores `prev`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpanPicker {
    /// Presets up to `max`, ending with `max` itself.
    dial: DurationDial,
    /// `--span` when the dialog opened (restored on Esc). May be above `max`
    /// when set on the command line; it stays valid until changed.
    prev: Option<u64>,
    /// What auto mode means in the view the dialog opened over.
    auto: AutoSpan,
    /// Longest span that can be picked: the stats window, or the `--span`
    /// limit when the window is lifetime.
    max: u64,
    /// The stats window is lifetime, so `max` isn't the window.
    lifetime: bool,
}

// Only reached through `handle_key`, which needs crossterm (native feature).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl SpanPicker {
    pub fn new(current: Option<u64>, auto: AutoSpan, max: u64, lifetime: bool) -> Self {
        let dial = DurationDial::new(span_presets(max), current, auto.secs());
        SpanPicker {
            dial,
            prev: current,
            auto,
            max,
            lifetime,
        }
    }

    /// Same meaning as `ScalePicker::value`.
    fn value(&self) -> Option<Option<u64>> {
        self.dial.choice().filter(|v| {
            v.is_none_or(|secs| {
                (crate::constants::WINDOW_MIN_SECS..=self.max).contains(&secs) || *v == self.prev
            })
        })
    }

    #[cfg(feature = "native")]
    pub fn handle_key(&mut self, code: crossterm::event::KeyCode) -> PickerOutcome<u64> {
        match self.dial.handle_key(code, 'x') {
            DialKey::Cancel => PickerOutcome {
                set: Some(self.prev),
                close: true,
            },
            DialKey::Accept => {
                let set = self.value();
                self.dial.invalid = set.is_none();
                PickerOutcome {
                    set,
                    close: set.is_some(),
                }
            }
            DialKey::Moved => PickerOutcome {
                set: self.value(),
                close: false,
            },
            DialKey::Stay => PickerOutcome {
                set: None,
                close: false,
            },
        }
    }
}

pub fn draw_span_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    p: &SpanPicker,
) {
    let hms = crate::cli::format_window_hms;
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let d = &p.dial;

    let mut body: Vec<Line> = vec![Line::raw("")];
    body.extend(dial_mode_lines(
        theme,
        d.mode,
        [
            (
                "auto",
                match p.auto {
                    AutoSpan::Window(s) => format!("{} (5m, or the window if shorter)", hms(s)),
                    AutoSpan::PerProbe(s) => format!("one point per probe ({} here)", hms(s)),
                },
            ),
            ("preset", hms(d.preset())),
            ("custom", "type a span".to_string()),
        ],
    ));
    body.push(Line::raw(""));

    // Dial with its end stop captioned, or the custom field in its place: two
    // rows either way.
    if d.mode == ScaleMode::Custom {
        let error = d.invalid.then(|| {
            let why = if p.lifetime {
                ""
            } else {
                " (the current window)"
            };
            format!(
                "enter {} to {}{}",
                hms(crate::constants::WINDOW_MIN_SECS),
                hms(p.max),
                why
            )
        });
        body.extend(custom_field_lines(
            theme,
            "span",
            &d.input,
            "",
            d.input_fresh,
            error,
            "type e.g. 90s or 1h30m, Enter to apply",
        ));
    } else {
        let end_tag = if p.lifetime { "limit" } else { "window" };
        body.extend(dial_lines(theme, ascii, d, |i| {
            if i == d.presets.len() - 1 {
                end_tag
            } else {
                ""
            }
        }));
    }

    body.push(Line::raw(""));
    let limit = if p.lifetime {
        format!("   max: {} (the window setting is lifetime)", hms(p.max))
    } else {
        format!("   max: {} (the current window setting)", hms(p.max))
    };
    body.push(Line::from(Span::styled(limit, label)));
    body.push(Line::raw(""));
    body.push(dial_nav_line(theme, ascii));

    draw_picker_frame(f, area, theme, " x \u{2014} time axis ", body);
}

#[cfg(all(test, feature = "native"))]
mod span_picker_tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    fn type_str(p: &mut SpanPicker, s: &str) {
        for c in s.chars() {
            assert_eq!(p.handle_key(KeyCode::Char(c)).set, None, "{c}");
        }
    }

    #[test]
    fn opens_on_the_current_setting() {
        let p = SpanPicker::new(None, AutoSpan::Window(300), 3600, false);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Auto, 300));
        let p = SpanPicker::new(Some(900), AutoSpan::Window(300), 3600, false);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Preset, 900));
        let p = SpanPicker::new(Some(450), AutoSpan::Window(300), 3600, false);
        assert_eq!(
            (p.dial.mode, p.dial.input.as_str()),
            (ScaleMode::Custom, "7m30s")
        );
    }

    #[test]
    fn wheel_applies_live_and_stops_at_the_window() {
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 2700, false);
        assert_eq!(
            p.handle_key(KeyCode::Right),
            PickerOutcome {
                set: Some(Some(600)),
                close: false
            }
        );
        // 45m isn't a preset, but the full window is always the last step.
        assert_eq!(p.handle_key(KeyCode::End).set, Some(Some(2700)));
        assert_eq!(p.handle_key(KeyCode::Right).set, Some(Some(2700)));
        assert_eq!(p.handle_key(KeyCode::Left).set, Some(Some(1800)));
        // Up/Down moves through the modes instead.
        assert_eq!(p.handle_key(KeyCode::Up).set, Some(None));
        assert_eq!(p.handle_key(KeyCode::Down).set, Some(Some(1800)));
        assert_eq!(p.handle_key(KeyCode::Home).set, Some(Some(10)));
        assert_eq!(p.handle_key(KeyCode::Char('a')).set, Some(None));
        // The smallest window leaves exactly one step.
        assert_eq!(
            SpanPicker::new(None, AutoSpan::Window(10), 10, false)
                .dial
                .presets,
            [10]
        );
    }

    #[test]
    fn typed_span_takes_units_and_is_limited_to_the_window() {
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 7200, false);
        type_str(&mut p, "1h30m");
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: Some(Some(5400)),
                close: true
            }
        );
        for bad in ["2h1s", "9", "1m1h"] {
            let mut p = SpanPicker::new(None, AutoSpan::Window(300), 7200, false);
            type_str(&mut p, bad);
            assert_eq!(
                p.handle_key(KeyCode::Enter),
                PickerOutcome {
                    set: None,
                    close: false
                },
                "{bad}"
            );
            assert!(p.dial.invalid);
        }
        // Before anything is typed, 'h' still turns the dial.
        let mut p = SpanPicker::new(Some(450), AutoSpan::Window(300), 3600, false);
        p.handle_key(KeyCode::Char('h'));
        assert_eq!(p.dial.mode, ScaleMode::Preset);
    }

    #[test]
    fn a_startup_span_above_the_window_is_kept_until_changed() {
        let mut p = SpanPicker::new(Some(7200), AutoSpan::Window(300), 3600, false);
        assert_eq!(
            (p.dial.mode, p.value()),
            (ScaleMode::Custom, Some(Some(7200)))
        );
        assert_eq!(p.handle_key(KeyCode::End).set, Some(Some(3600)));
        assert_eq!(
            p.handle_key(KeyCode::Esc),
            PickerOutcome {
                set: Some(Some(7200)),
                close: true
            }
        );
    }

    fn render(p: &SpanPicker, w: u16, ascii: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
        term.draw(|f| draw_span_picker_dialog(f, f.area(), ascii, &Theme::default(), p))
            .unwrap();
        let buf = term.backend().buffer();
        (0..20)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn modes_are_stacked_and_the_dial_is_one_row() {
        for ascii in [true, false] {
            let p = SpanPicker::new(Some(900), AutoSpan::Window(300), 3600, false);
            let out = render(&p, 80, ascii);
            let row = |needle: &str| {
                out.lines()
                    .position(|l| l.contains(needle))
                    .unwrap_or_else(|| panic!("{needle:?} missing:\n{out}"))
            };
            assert_eq!(
                (row(" preset "), row(" custom ")),
                (row(" auto ") + 1, row(" auto ") + 2),
                "{out}"
            );
            let dial = out.lines().nth(row("30m")).unwrap();
            let at = |v: &str| {
                dial.find(v)
                    .unwrap_or_else(|| panic!("{v:?} not on the dial: {dial}"))
            };
            assert!(
                at(" 5m") < at("10m")
                    && at("10m") < at("15m")
                    && at("15m") < at("30m")
                    && at("30m") < at("1h"),
                "{dial}"
            );
            assert!(
                out.contains("max: 1h (the current window setting)"),
                "{out}"
            );
            assert!(out.contains("Esc cancel"), "{out}");
            // The dial's end stop is tagged as the window, under its value.
            let tag = out.lines().nth(row("30m") + 1).unwrap();
            assert!(tag.contains("window"), "{out}");
            assert_eq!(
                out.lines().filter(|l| l.contains('\u{2502}')).count() as u16 + 2,
                SPAN_PICKER_H
            );
        }
    }

    #[test]
    fn says_what_auto_means_in_each_view() {
        let out = render(
            &SpanPicker::new(None, AutoSpan::Window(300), 3600, false),
            80,
            false,
        );
        assert!(out.contains("5m (5m, or the window if shorter)"), "{out}");
        let out = render(
            &SpanPicker::new(None, AutoSpan::PerProbe(86_399), 3600, false),
            80,
            false,
        );
        assert!(
            out.contains("one point per probe (23h59m59s here)"),
            "{out}"
        );
    }

    #[test]
    fn keeps_one_height_and_explains_the_limit_in_every_mode() {
        let rows = |s: &str| s.lines().filter(|l| l.contains('\u{2502}')).count();
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 3600, false);
        let auto = render(&p, 80, false);
        type_str(&mut p, "2h");
        p.handle_key(KeyCode::Enter);
        let custom = render(&p, 80, false);
        assert!(
            custom.contains("span: 2h_") && custom.contains("enter 10s to 1h (the current window)"),
            "{custom}"
        );
        assert!(
            custom.contains("max: 1h (the current window setting)"),
            "{custom}"
        );
        assert_eq!(
            rows(&auto),
            rows(&custom),
            "dialog height must not jump between modes"
        );

        // A lifetime window has no length to be the limit.
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 86_400, true);
        p.handle_key(KeyCode::End);
        let out = render(&p, 80, false);
        assert!(
            out.contains("max: 24h (the window setting is lifetime)") && out.contains(" limit "),
            "{out}"
        );
        assert!(!out.contains("current window"), "{out}");

        // The longest labels still fit, and narrow terminals don't panic.
        let mut p = SpanPicker::new(None, AutoSpan::Window(300), 86_399, false);
        p.handle_key(KeyCode::End);
        assert!(render(&p, 80, false).contains("\u{25b8} 23h59m59s \u{25c2}"));
        render(&p, 10, false);
    }
}

// ── Stats-window picker ('w') ─────────────────────────────────────────────────

/// Rows the window picker needs (inline mode grows the viewport to fit).
pub const WINDOW_PICKER_H: u16 = 15;

/// State of the stats-window dialog. Same controls as `SpanPicker`, but nothing
/// applies until Enter: a shorter window (or lifetime) throws samples away, so
/// previewing one live couldn't be undone with Esc. The dialog says what Enter
/// will do instead.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowPicker {
    dial: DurationDial,
    /// `--window` when the dialog opened (0 = lifetime).
    current: u64,
    /// `--span` when the dialog opened; a shorter window shortens it too.
    span: Option<u64>,
}

impl WindowPicker {
    pub fn new(current: u64, span: Option<u64>) -> Self {
        let set = (current > 0).then_some(current);
        let dial = DurationDial::new(
            DURATION_PRESETS.to_vec(),
            set,
            crate::constants::DEFAULT_WINDOW_SECS,
        );
        WindowPicker {
            dial,
            current,
            span,
        }
    }

    /// The selected window in seconds (0 = lifetime, which can also be typed),
    /// or `None` if the custom field isn't valid. Same limits as `--window`.
    fn value(&self) -> Option<u64> {
        use crate::constants::{WINDOW_MAX_SECS, WINDOW_MIN_SECS};
        self.dial
            .choice()
            .map(Option::unwrap_or_default)
            .filter(|s| *s == 0 || (WINDOW_MIN_SECS..=WINDOW_MAX_SECS).contains(s))
    }

    /// What Enter will do: to the stats, and to the graph span ("" = nothing).
    fn effects(&self) -> [String; 2] {
        let hms = crate::cli::format_window_hms;
        let Some(new) = self.value().filter(|&v| v != self.current) else {
            return Default::default();
        };
        // A lifetime window only keeps this much to start a new window from.
        let kept = crate::constants::GRADE_SPAN_SECS;
        let stats = match (self.current, new) {
            (cur, 0) if cur > kept => format!(
                "covers the whole run; going back starts from only {}",
                hms(kept)
            ),
            (_, 0) => "covers the whole run".to_string(),
            (0, n) if n > kept => format!(
                "starts from the last {}, then fills up to {}",
                hms(kept),
                hms(n)
            ),
            (0, n) => format!("stats will cover the last {}", hms(n)),
            (cur, n) if n < cur => format!("drops results older than {} (can't be undone)", hms(n)),
            (_, n) => format!("fills up to {} as results arrive", hms(n)),
        };
        let span = match self.span {
            Some(s) if new > 0 && s > new => {
                format!("shortens the graph span from {} to {}", hms(s), hms(new))
            }
            _ => String::new(),
        };
        [stats, span]
    }

    /// `set` is only ever filled in when a different window is accepted
    /// (`None` inside = lifetime).
    #[cfg(feature = "native")]
    pub fn handle_key(&mut self, code: crossterm::event::KeyCode) -> PickerOutcome<u64> {
        match self.dial.handle_key(code, 'w') {
            DialKey::Cancel => PickerOutcome {
                set: None,
                close: true,
            },
            DialKey::Accept => {
                let value = self.value();
                self.dial.invalid = value.is_none();
                let set = value
                    .filter(|&v| v != self.current)
                    .map(|v| (v > 0).then_some(v));
                PickerOutcome {
                    set,
                    close: value.is_some(),
                }
            }
            DialKey::Moved | DialKey::Stay => PickerOutcome {
                set: None,
                close: false,
            },
        }
    }
}

pub fn draw_window_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    p: &WindowPicker,
) {
    use crate::constants::{DEFAULT_WINDOW_SECS, WINDOW_MAX_SECS, WINDOW_MIN_SECS};
    let hms = crate::cli::format_window_hms;
    let label = Style::default().fg(theme.c(theme.dlg_help_label));
    let d = &p.dial;

    let mut body: Vec<Line> = vec![Line::raw("")];
    body.extend(dial_mode_lines(
        theme,
        d.mode,
        [
            ("lifetime", "the whole run, nothing expires".to_string()),
            ("preset", hms(d.preset())),
            ("custom", "type a window".to_string()),
        ],
    ));
    body.push(Line::raw(""));

    // Two rows either way, like the time-axis picker.
    if d.mode == ScaleMode::Custom {
        let error = d.invalid.then(|| {
            format!(
                "enter {} to {}, or 0 for lifetime",
                hms(WINDOW_MIN_SECS),
                hms(WINDOW_MAX_SECS)
            )
        });
        body.extend(custom_field_lines(
            theme,
            "window",
            &d.input,
            "",
            d.input_fresh,
            error,
            "type e.g. 90s or 1h30m, Enter to apply",
        ));
    } else {
        body.extend(dial_lines(theme, ascii, d, |i| match d.presets[i] {
            v if v == p.current => "current",
            DEFAULT_WINDOW_SECS => "default",
            WINDOW_MAX_SECS => "limit",
            _ => "",
        }));
    }

    body.push(Line::raw(""));
    let current = if p.current == 0 {
        "lifetime".to_string()
    } else {
        hms(p.current)
    };
    body.push(Line::from(Span::styled(
        format!("   current: {current}"),
        label,
    )));
    for effect in p.effects() {
        body.push(Line::from(Span::styled(format!("   {effect}"), label)));
    }
    body.push(Line::raw(""));
    body.push(dial_nav_line(theme, ascii));

    draw_picker_frame(f, area, theme, " w \u{2014} stats window ", body);
}

#[cfg(all(test, feature = "native"))]
mod window_picker_tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::{backend::TestBackend, Terminal};

    const STAY: PickerOutcome<u64> = PickerOutcome {
        set: None,
        close: false,
    };
    const CLOSE: PickerOutcome<u64> = PickerOutcome {
        set: None,
        close: true,
    };

    fn type_str(p: &mut WindowPicker, s: &str) {
        for c in s.chars() {
            assert_eq!(p.handle_key(KeyCode::Char(c)), STAY, "{c}");
        }
    }

    #[test]
    fn opens_on_the_current_setting() {
        let p = WindowPicker::new(0, None);
        assert_eq!(
            (p.dial.mode, p.dial.preset()),
            (ScaleMode::Auto, crate::constants::DEFAULT_WINDOW_SECS)
        );
        let p = WindowPicker::new(900, None);
        assert_eq!((p.dial.mode, p.dial.preset()), (ScaleMode::Preset, 900));
        let p = WindowPicker::new(5400, None);
        assert_eq!(
            (p.dial.mode, p.dial.input.as_str()),
            (ScaleMode::Custom, "1h30m")
        );
    }

    #[test]
    fn nothing_applies_until_enter() {
        // Trying out short windows, or lifetime, would throw samples away.
        let keys = [
            KeyCode::Left,
            KeyCode::Home,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::End,
            KeyCode::Char('a'),
        ];
        let mut p = WindowPicker::new(3600, None);
        for k in keys {
            assert_eq!(p.handle_key(k), STAY, "{k:?}");
        }
        assert_eq!(p.handle_key(KeyCode::Esc), CLOSE);
        // Accepting the window already in use changes nothing either.
        assert_eq!(
            WindowPicker::new(3600, None).handle_key(KeyCode::Enter),
            CLOSE
        );
        assert_eq!(
            WindowPicker::new(0, None).handle_key(KeyCode::Char('w')),
            CLOSE
        );

        let mut p = WindowPicker::new(3600, None);
        p.handle_key(KeyCode::Left);
        assert_eq!(
            p.handle_key(KeyCode::Enter),
            PickerOutcome {
                set: Some(Some(1800)),
                close: true
            }
        );
        let mut p = WindowPicker::new(3600, None);
        p.handle_key(KeyCode::Up);
        assert_eq!(
            p.handle_key(KeyCode::Char('w')),
            PickerOutcome {
                set: Some(None),
                close: true
            }
        );
    }

    #[test]
    fn typed_window_has_the_cli_limits_and_0_is_lifetime() {
        for (text, want) in [
            ("1h30m", Some(5400)),
            ("300", Some(300)),
            ("24h", Some(86_400)),
            ("0", None),
        ] {
            let mut p = WindowPicker::new(3600, None);
            type_str(&mut p, text);
            assert_eq!(
                p.handle_key(KeyCode::Enter),
                PickerOutcome {
                    set: Some(want),
                    close: true
                },
                "{text}"
            );
        }
        for bad in ["9", "24h1s", "1m1h"] {
            let mut p = WindowPicker::new(3600, None);
            type_str(&mut p, bad);
            assert_eq!(p.handle_key(KeyCode::Enter), STAY, "{bad}");
            assert!(p.dial.invalid);
        }
    }

    #[test]
    fn says_what_enter_will_do() {
        let effects = |current, span, typed: &str| {
            let mut p = WindowPicker::new(current, span);
            type_str(&mut p, typed);
            p.effects()
        };
        assert_eq!(
            effects(3600, Some(1800), "10m"),
            [
                "drops results older than 10m (can't be undone)",
                "shortens the graph span from 30m to 10m"
            ]
        );
        assert_eq!(
            effects(3600, Some(1800), "2h"),
            ["fills up to 2h as results arrive", ""]
        );
        assert_eq!(
            effects(3600, Some(1800), "0"),
            ["covers the whole run; going back starts from only 5m", ""]
        );
        assert_eq!(effects(300, None, "0"), ["covers the whole run", ""]);
        assert_eq!(
            effects(0, None, "1h"),
            ["starts from the last 5m, then fills up to 1h", ""]
        );
        assert_eq!(effects(0, None, "1m"), ["stats will cover the last 1m", ""]);
        // Unchanged or invalid: nothing to say.
        assert_eq!(effects(3600, Some(7200), "1h"), ["", ""]);
        assert_eq!(effects(3600, Some(1800), "9"), ["", ""]);
    }

    fn render(p: &WindowPicker, w: u16, ascii: bool) -> String {
        let mut term = Terminal::new(TestBackend::new(w, 20)).unwrap();
        term.draw(|f| draw_window_picker_dialog(f, f.area(), ascii, &Theme::default(), p))
            .unwrap();
        let buf = term.backend().buffer();
        (0..20)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn keeps_one_height_and_fits_in_every_mode() {
        let rows = |s: &str| s.lines().filter(|l| l.contains('\u{2502}')).count() as u16 + 2;
        for ascii in [true, false] {
            let mut p = WindowPicker::new(7200, Some(86_399));
            let preset = render(&p, 80, ascii);
            for text in [
                " lifetime ",
                " preset ",
                " custom ",
                "current: 2h",
                "default",
                "Esc cancel",
            ] {
                assert!(preset.contains(text), "{text:?} missing:\n{preset}");
            }
            assert_eq!(rows(&preset), WINDOW_PICKER_H);
            p.handle_key(KeyCode::Up);
            let lifetime = render(&p, 80, ascii);
            assert!(
                lifetime.contains("going back starts from only 5m"),
                "{lifetime}"
            );
            assert_eq!(rows(&lifetime), WINDOW_PICKER_H);
            type_str(&mut p, "1h59m59s");
            let custom = render(&p, 80, ascii);
            assert!(custom.contains("window: 1h59m59s_"), "{custom}");
            assert!(
                custom.contains("older than 1h59m59s (can't be undone)"),
                "{custom}"
            );
            assert!(custom.contains("from 23h59m59s to 1h59m59s"), "{custom}");
            assert_eq!(rows(&custom), WINDOW_PICKER_H);
            let mut p = WindowPicker::new(7200, None);
            type_str(&mut p, "9");
            p.handle_key(KeyCode::Enter);
            assert!(render(&p, 80, ascii).contains("enter 10s to 24h, or 0 for lifetime"));
            render(&p, 10, ascii);
        }
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn row_text(width: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(width, 3)).unwrap();
        term.draw(|f| render_version(f, f.area(), 1, &Theme::default()))
            .unwrap();
        let buf = term.backend().buffer();
        (0..width)
            .map(|x| buf[(x, 1)].symbol().to_string())
            .collect()
    }

    #[test]
    fn version_shows_build_info_centered() {
        let ver = format!("v{}", crate::cli::VERSION);
        assert!(ver.contains(env!("GIT_DESCRIBE")));
        let row = row_text(80);
        let start = row
            .find(&ver)
            .unwrap_or_else(|| panic!("{ver:?} not in {row:?}"));
        let end_pad = 80 - start - ver.len();
        assert!(start.abs_diff(end_pad) <= 1, "not centered: {row:?}");
    }

    #[test]
    fn version_clips_on_narrow_terminal() {
        let row = row_text(10);
        let ver = format!("v{}", crate::cli::VERSION);
        assert_eq!(
            row,
            ver.chars().take(10).collect::<String>(),
            "should be the clipped prefix"
        );
        // Zero-width must not panic.
        let mut term = Terminal::new(TestBackend::new(1, 3)).unwrap();
        term.draw(|f| render_version(f, Rect::new(0, 0, 0, 3), 1, &Theme::default()))
            .unwrap();
    }
}

#[cfg(test)]
mod about_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn screen(w: u16, h: u16, command: &str, ascii: bool) -> Vec<String> {
        screen_with_files(w, h, command, &[], ascii)
    }

    fn screen_with_files(
        w: u16,
        h: u16,
        command: &str,
        files: &[crate::cli::InputFile],
        ascii: bool,
    ) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let logo = LogoAnim::new();
        term.draw(|f| {
            draw_about_dialog(f, f.area(), &logo, command, files, ascii, &Theme::default())
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect()
    }

    const CMD: &str = "vlat --view list --interval 500ms 1.1.1.1 www.example.com:tcp:443 https://a-rather-long-hostname.example.org/some/very/long/health/check/path";

    /// Text inside the box borders, all rows joined, whitespace removed - so
    /// wrapped values can be checked for completeness.
    fn boxed_text(rows: &[String]) -> String {
        rows.iter()
            .filter_map(|r| {
                let a = r.find('│')?;
                let b = r.rfind('│')?;
                (b > a).then(|| r[a + '│'.len_utf8()..b].to_string())
            })
            .collect::<String>()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    }

    #[test]
    fn lists_input_files_with_notes_unclipped() {
        use crate::cli::InputFile;
        let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let files = vec![
            InputFile {
                role: "defaults",
                path: "~/.config/vlat/defaults".into(),
                note: Some("skipped: session restored"),
            },
            InputFile {
                role: "args file",
                path: "/srv/monitoring/vlat/targets-for-the-east-coast-datacenter.args".into(),
                note: None,
            },
            InputFile {
                role: "session",
                path: "~/.local/state/vlat/sessions/home.json".into(),
                note: None,
            },
        ];
        for w in [100u16, 60, 34] {
            let rows = screen_with_files(w, 60, "vlat 1.1.1.1", &files, false);
            let all = rows.join("\n");
            let text = boxed_text(&rows);
            assert!(text.contains("files"), "w={w}:\n{all}");
            for f in &files {
                assert!(
                    text.contains(&squash(f.role)),
                    "w={w}: role {} missing\n{all}",
                    f.role
                );
                assert!(
                    text.contains(&squash(&f.path)),
                    "w={w}: path clipped\n{all}"
                );
                if let Some(n) = f.note {
                    assert!(text.contains(&squash(n)), "w={w}: note clipped\n{all}");
                }
            }
            for r in rows.iter().filter(|r| r.matches('│').count() == 2) {
                let b = r.rfind('│').unwrap();
                assert!(r[..b].ends_with(' '), "w={w}: text touches border: {r:?}");
            }
            // The height used to grow the inline viewport matches what's drawn.
            let drawn = rows
                .iter()
                .filter(|r| r.contains('│') || r.contains('┌') || r.contains('└'))
                .count() as u16;
            assert_eq!(
                about_dialog_height("vlat 1.1.1.1", &files, w, false, &Theme::default()),
                drawn,
                "w={w}"
            );
        }
    }

    #[test]
    fn shows_title_version_and_full_command() {
        let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        for (w, ascii) in [(100u16, false), (34, false), (24, true)] {
            let rows = screen(w, 40, CMD, ascii);
            let all = rows.join("\n");
            assert!(all.contains(" about "), "w={w}:\n{all}");
            let text = boxed_text(&rows);
            assert!(
                text.contains("modernterminallatencymonitor"),
                "w={w}: tagline clipped\n{all}"
            );
            assert!(
                text.contains(&squash(&format!("version v{}", crate::cli::VERSION))),
                "w={w}: version clipped\n{all}"
            );
            assert!(text.contains(&squash(CMD)), "w={w}: command clipped\n{all}");
            // Nothing touches the right border: last col before it is padding.
            for r in rows.iter().filter(|r| r.matches('│').count() == 2) {
                let b = r.rfind('│').unwrap();
                assert!(r[..b].ends_with(' '), "w={w}: text touches border: {r:?}");
            }
        }
    }

    #[test]
    fn height_matches_rendered_body() {
        let h = about_dialog_height(CMD, &[], 100, false, &Theme::default());
        let rows = screen(100, 40, CMD, false);
        let border_rows = rows.iter().filter(|r| r.contains('│')).count() as u16 + 2;
        assert_eq!(h, border_rows);
    }

    #[test]
    fn tiny_terminal_does_not_panic() {
        screen(5, 3, CMD, false);
        screen(1, 1, CMD, true);
    }
}

#[cfg(test)]
mod stat_toggle_order_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn row_order_is_a_permutation_of_column_ids() {
        let mut seen = [false; STAT_TOGGLE_COUNT];
        for &id in &STAT_TOGGLE_ROW_ORDER {
            assert!(!seen[id], "id {id} listed twice");
            seen[id] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert!(STAT_TOGGLE_SECTIONS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn extras_rows_follow_the_display_order() {
        // Dialog ids 9-26 are EXTRA_STAT_ALL positions; the extras section must
        // list them in EXTRA_STAT_DISPLAY_ORDER (minus the fixed-slot ones in "row").
        let extras: Vec<_> = STAT_TOGGLE_ROW_ORDER[STAT_TOGGLE_SECTIONS[2].0..]
            .iter()
            .map(|&id| crate::cli::EXTRA_STAT_ALL[id - 9].clone())
            .collect();
        let want: Vec<_> = crate::cli::EXTRA_STAT_DISPLAY_ORDER
            .iter()
            .filter(|s| !matches!(s, ExtraStat::Recent | ExtraStat::Bar | ExtraStat::Events))
            .cloned()
            .collect();
        assert_eq!(extras, want);
    }

    #[test]
    fn dialog_draws_rows_in_screen_order() {
        let mut term = Terminal::new(TestBackend::new(80, 50)).unwrap();
        let theme = Theme::default();
        term.draw(|f| {
            let on = ColumnsOn {
                identity: &[true; 5],
                extra_stats: &crate::cli::default_extra_stats(),
                hidden_base: &[],
            };
            let hidden = ColumnsHidden {
                space: 0,
                no_data: 0,
                not_in_view: 0,
                by_headers: false,
            };
            draw_stat_column_toggle_dialog(f, f.area(), 5, &on, hidden, false, &theme)
        })
        .unwrap();
        let buf = term.backend().buffer();
        let lines: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let row_of = |needle: &str| {
            lines
                .iter()
                .position(|l| l.contains(needle))
                .unwrap_or_else(|| panic!("{needle} missing"))
        };
        // Match the name column ("] name    ") so words in descriptions don't hit.
        let order: Vec<String> = [
            "mode", "res", "", "events", "recent", "bar", "avg", "range", "jitter", "drops", "",
            "loss", "quality", "p01", "p99", "mtr", "srtt", "std", "jitpct", "seen", "lost",
            "status",
        ]
        .iter()
        .enumerate()
        .map(|(i, n)| {
            if n.is_empty() {
                if i == 2 {
                    "\u{2500} row ".into()
                } else {
                    "\u{2500} extras".into()
                }
            } else {
                format!("] {n:<7} ")
            }
        })
        .collect();
        let rows: Vec<usize> = order.iter().map(|n| row_of(n)).collect();
        assert!(
            rows.windows(2).all(|w| w[0] < w[1]),
            "{:?}",
            order.iter().zip(&rows).collect::<Vec<_>>()
        );
        // cursor 5 = first row of the "row" section = events (id 26)
        assert_eq!(stat_toggle_id(5), 26);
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
