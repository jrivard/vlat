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

//! The help dialog: its main menu and sub-menus.

use super::*;
use crate::cli::ViewMode;
use crate::ui::{logo::LogoAnim, Theme};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};

/// Styles and glyphs shared by the help dialog's main menu and sub-menus.
#[derive(Clone, Copy)]
struct HelpStyles {
    pub(super) key: Style,
    pub(super) label: Style,
    pub(super) sel: Style,
    pub(super) sel_bg: Style,
    pub(super) hint: Style,
    /// Matches the column dialog's "on" check color exactly.
    pub(super) check_on: Style,
    /// Row prefix when unselected / selected.
    pub(super) pref_n: &'static str,
    pub(super) pref_s: &'static str,
    /// "Opens a sub-dialog" chevron.
    sub_m: &'static str,
    pub(super) mark_on: &'static str,
}

impl HelpStyles {
    pub(super) fn new(ascii: bool, theme: &Theme) -> Self {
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
    pub(super) fn row(&self, is_sel: bool, row: HelpRow) -> Line<'static> {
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
    pub(super) key: &'static str,
    pub(super) checkbox: Option<bool>,
    chevron: bool,
    pub(super) desc: String,
    forced_dim: bool,
}

impl HelpRow {
    pub(super) fn new(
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
    pub(super) current_view: ViewMode,
    sort_name: &'a str,
    pub(super) theme_name: &'a str,
    has_sort: bool,
    pub(super) frozen: bool,
    pub(super) show_col_keys: bool,
    pub(super) show_headers: bool,
    extra_cols_on: bool,
    is_logging: bool,
    window_secs: u64,
    pub(super) max_range: Option<f64>,
    span_secs: Option<u64>,
}

/// What the help dialog shows: its own state, then the live settings its
/// main menu reports.
pub struct HelpDialog<'a> {
    pub logo: &'a LogoAnim,
    pub cursor: usize,
    pub sub_menu: Option<&'a HelpSubMenu>,
    pub secs_left: u64,
    pub current_view: ViewMode,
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
    let has_headers = view_has_header_rows(current_view);
    let show_axis_menu = view_has_axis_menu(current_view);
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
    let body = help_menu_body(&items, cursor, &menu, ascii, theme, st);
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
    let (title, width, focus) = if let HelpSubMenu::View { cursor: sc } = sub {
        // View sub-menu: sectioned layout (compact / graph / compare)
        let focus = push_help_view_rows(&mut body, *sc, target_count, ascii, theme, st);
        (" keys \u{203a} view ", 62u16, focus)
    } else {
        let (title, items, sub_cursor) = help_submenu_items(sub, is_logging);
        let focus = push_help_list_rows(&mut body, &items, sub_cursor, st);
        (title, 60, focus)
    };
    body.push(Line::raw(""));

    let title = Line::from(Span::styled(title, dialog_title_style(theme)));
    let dialog_area = render_dialog_box(f, area, body, width, title, focus, theme);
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
) -> Focus {
    let mut focus = Focus::line(0);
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
                let last = display_idx + 1 == VIEW_PICKER_ORDER.len();
                focus = Focus::cursor(body.len(), display_idx == start, display_idx == 0, last);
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
    focus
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
) -> Focus {
    let mut focus = Focus::line(0);
    let sc = cursor.min(items.len().saturating_sub(1));
    for (i, (name, desc)) in items.iter().enumerate() {
        if i == sc {
            focus = Focus::cursor(body.len(), false, i == 0, i + 1 == items.len());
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
    focus
}

/// The main menu's rows, and the row index the cursor lands on so the dialog
/// can scroll to keep it in view - `cursor` is an index into `items`, which
/// counts separators, so this is tracked as rows are emitted.
fn help_menu_body(
    items: &[HelpItem],
    cursor: usize,
    menu: &HelpMenuState,
    ascii: bool,
    theme: &Theme,
    st: HelpStyles,
) -> HelpMenuBody {
    let mut focus = Focus::line(0);
    let mut body: Vec<Line<'static>> = Vec::new();
    let mut first = true;
    for (i, item) in items.iter().enumerate() {
        if let HelpItem::Separator { label } = item {
            body.push(help_separator_line(label, ascii, theme));
            continue;
        }
        let is_sel = i == cursor;
        if is_sel {
            let after_sep = i > 0 && matches!(items[i - 1], HelpItem::Separator { .. });
            focus = Focus::cursor(body.len(), after_sep, first, i + 1 == items.len());
        }
        first = false;
        let line = st.row(is_sel, help_item_row(item, menu, ascii));
        body.push(if is_sel { line.style(st.sel_bg) } else { line });
    }
    HelpMenuBody { lines: body, focus }
}

/// The help main menu's rows, and the row the cursor is on (if any is).
struct HelpMenuBody {
    pub(super) lines: Vec<Line<'static>>,
    focus: Focus,
}

/// A separator row of the main menu: a section header, or a plain divider
/// when `label` is empty.
fn help_separator_line(label: &str, ascii: bool, theme: &Theme) -> Line<'static> {
    if !label.is_empty() {
        return dialog_section_sep(label, ascii, theme);
    }
    // Same rule color and full width as the named section separators, so it
    // reads as part of the same visual family instead of a stray mark.
    let rule_sty = Style::default().fg(theme.c(theme.col_key_rule));
    let fill = if ascii {
        "-".repeat(55)
    } else {
        "\u{2500}".repeat(55)
    };
    Line::from(Span::styled(format!("  {}", fill), rule_sty))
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
            ViewMode::Worm => HelpRow::new("a", None, true, "pick worm metric"),
            ViewMode::Radar => HelpRow::new("a", None, true, "pick radar metric"),
            _ => HelpRow::new("a", None, true, "pick scatter axes / log scale"),
        },
        HelpItem::ToggleHeaders => {
            HelpRow::new("i", Some(menu.show_headers), false, "per-target statistics")
        }
        HelpItem::FreezeToggle => HelpRow::new("Space", Some(menu.frozen), false, "freeze display"),
        HelpItem::ViewMenu => HelpRow::new(
            "v",
            None,
            true,
            value_desc("view", menu.current_view.cli_name()),
        ),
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
/// body scrolled to keep `sel_row` in view, with a scrollbar when it doesn't fit.
fn render_help_menu(
    f: &mut Frame,
    area: Rect,
    body: HelpMenuBody,
    help: &HelpDialog,
    ascii: bool,
    theme: &Theme,
    hint: Style,
) {
    let HelpMenuBody { lines: body, focus } = body;
    let &HelpDialog {
        logo, secs_left, ..
    } = help;
    let nav_hint_str = if ascii {
        "  Up/Down   Enter"
    } else {
        "  \u{2191}\u{2193}   Enter"
    };
    let title = Line::from(vec![
        Span::styled(" keys ", dialog_title_style(theme)),
        Span::styled(
            format!(" {}s ", secs_left),
            Style::default().fg(theme.c(theme.dlg_timer)),
        ),
        Span::styled(nav_hint_str.to_owned(), hint),
    ]);
    let dialog_area = render_dialog_box(f, area, body, 60, title, focus, theme);
    render_help_logo(f, area, dialog_area, ascii, logo, theme);
}
