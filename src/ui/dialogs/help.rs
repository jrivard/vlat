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

//! The main menu ('h'): settings with their current values, switches and
//! actions, each with the key that does it from the normal view.

use super::*;
use crate::cli::ViewMode;
use crate::ui::{logo::LogoAnim, Theme};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};

/// The widest the menu gets, however wide the terminal.
const MENU_MAX_W: u16 = 72;

/// Room the value column always has, so the menu doesn't change width as
/// Left/Right step through values of different lengths.
const MENU_VALUE_MIN_W: usize = 12;

/// What the main menu shows: where its cursor is, and the live settings its
/// rows report.
pub struct HelpDialog<'a> {
    pub logo: &'a LogoAnim,
    pub cursor: HelpItem,
    pub view: ViewMode,
    /// None when there's nothing to sort (one target).
    pub sort_name: Option<&'a str>,
    pub frozen: bool,
    pub window_secs: u64,
    pub is_logging: bool,
    pub show_col_keys: bool,
    pub show_headers: bool,
    pub max_range: Option<f64>,
    pub span_secs: Option<u64>,
}

/// A menu row's value column.
enum MenuValue {
    None,
    Text(String),
    Switch(bool),
}

/// What one menu row shows.
struct MenuRow {
    label: &'static str,
    value: MenuValue,
    /// Left/Right change the value in place.
    adjustable: bool,
    /// Opens a dialog of its own: its label ends in an ellipsis.
    opens: bool,
    /// Greyed out, with the value saying why.
    disabled: bool,
}

impl MenuRow {
    fn new(label: &'static str, value: MenuValue, adjustable: bool, opens: bool) -> Self {
        Self {
            label,
            value,
            adjustable,
            opens,
            disabled: false,
        }
    }

    fn label_text(&self, st: &MenuStyles) -> String {
        let ellipsis = if self.opens { st.ellipsis } else { "" };
        format!("{}{ellipsis}", self.label)
    }

    fn value_text(&self) -> String {
        match &self.value {
            MenuValue::None => String::new(),
            MenuValue::Text(t) => t.clone(),
            MenuValue::Switch(true) => "on".into(),
            MenuValue::Switch(false) => "off".into(),
        }
    }
}

/// What `item` shows, given the settings in `help`.
fn menu_row(item: HelpItem, help: &HelpDialog, theme: &Theme) -> MenuRow {
    use MenuValue::{Switch, Text};
    let text = |s: &str| Text(s.to_string());
    match item {
        HelpItem::ViewMenu => MenuRow::new("View", text(help.view.cli_name()), true, true),
        HelpItem::AxisMenu => {
            let label = match help.view {
                ViewMode::Worm => "Worm metric",
                ViewMode::Radar => "Radar metric",
                _ => "Scatter axes",
            };
            MenuRow::new(label, MenuValue::None, false, true)
        }
        HelpItem::SortMenu => match help.sort_name {
            Some(name) => MenuRow::new("Sort", text(name), true, true),
            None => MenuRow {
                disabled: true,
                ..MenuRow::new("Sort", text("one target"), false, false)
            },
        },
        HelpItem::ThemeMenu => MenuRow::new("Theme", text(theme.name), true, true),
        HelpItem::SetWindow => {
            let window = crate::cli::format_window_hms(help.window_secs);
            MenuRow::new("Stats window", Text(window), false, true)
        }
        HelpItem::SetScale => {
            let scale = scale_setting_str(help.max_range);
            MenuRow::new("Chart scale", Text(scale), true, true)
        }
        HelpItem::SetSpan => {
            let span = span_setting_str(help.span_secs);
            MenuRow::new("Time axis", Text(span), true, true)
        }
        HelpItem::ToggleExtraStats => MenuRow::new("Columns", MenuValue::None, false, true),
        HelpItem::ToggleColKeys => {
            MenuRow::new("Column keys", Switch(help.show_col_keys), true, false)
        }
        HelpItem::ToggleHeaders => {
            MenuRow::new("Target stats", Switch(help.show_headers), true, false)
        }
        HelpItem::FreezeToggle => MenuRow::new("Freeze", Switch(help.frozen), true, false),
        // Turning it on asks for a file name; off just stops.
        HelpItem::LoggingMenu => MenuRow::new(
            "Log to file",
            Switch(help.is_logging),
            false,
            !help.is_logging,
        ),
        HelpItem::ReResolve => MenuRow::new("Re-resolve DNS", MenuValue::None, false, false),
        HelpItem::SaveDefaults => MenuRow::new("Save as defaults", MenuValue::None, false, true),
        HelpItem::Explain => MenuRow::new("Explain the display", MenuValue::None, false, true),
        HelpItem::Quit => MenuRow::new("Quit", MenuValue::None, false, false),
        HelpItem::Separator => unreachable!(),
    }
}

/// The text the key column shows for `item`.
fn key_label(item: HelpItem) -> String {
    match item.hotkey() {
        Some(' ') => "Space".into(),
        Some(c) => c.to_string(),
        None => String::new(),
    }
}

/// Styles and glyphs of the menu.
pub(crate) struct MenuStyles {
    pub(crate) label: Style,
    pub(crate) value: Style,
    pub(crate) on: Style,
    pub(crate) dim: Style,
    pub(crate) rule: Style,
    pub(crate) sel: Style,
    pub(crate) sel_dim: Style,
    pub(crate) sel_bg: Style,
    /// After the label of a row that opens a dialog.
    pub(crate) ellipsis: &'static str,
    /// Around a value Left/Right change, on the selected row.
    pub(crate) arrows: (&'static str, &'static str),
    pub(crate) rule_char: &'static str,
}

impl MenuStyles {
    pub(crate) fn new(ascii: bool, theme: &Theme) -> Self {
        let label_fg = theme.c(theme.dlg_help_label);
        let sel = Style::default()
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD);
        Self {
            label: Style::default().fg(label_fg),
            value: Style::default().fg(theme.dlg_help_key),
            on: Style::default()
                .fg(theme.rtt_good)
                .add_modifier(Modifier::BOLD),
            dim: Style::default().fg(label_fg).add_modifier(Modifier::DIM),
            rule: Style::default().fg(theme.c(theme.col_key_rule)),
            sel,
            sel_dim: Style::default()
                .fg(Color::Black)
                .add_modifier(Modifier::DIM),
            sel_bg: Style::default().bg(theme.dlg_help_title),
            ellipsis: if ascii { "..." } else { "\u{2026}" },
            arrows: if ascii {
                ("< ", " >")
            } else {
                ("\u{2039} ", " \u{203a}")
            },
            rule_char: if ascii { "-" } else { "\u{2500}" },
        }
    }
}

/// Column widths shared by every row.
struct MenuCols {
    label: usize,
    value: usize,
    key: usize,
}

impl MenuCols {
    /// Inside the borders: margin, label, gap, value with room for its
    /// arrows, gap, key (if any), margin.
    fn inner_w(&self) -> usize {
        let key = if self.key > 0 { 1 + self.key } else { 0 };
        1 + self.label + 2 + (self.value + 4) + key + 1
    }
}

fn menu_row_line(
    item: HelpItem,
    row: &MenuRow,
    is_sel: bool,
    cols: &MenuCols,
    st: &MenuStyles,
) -> Line<'static> {
    let value = row.value_text();
    let (l, r) = if is_sel && row.adjustable && !row.disabled {
        st.arrows
    } else {
        ("  ", "  ")
    };
    let value_cell = format!("{l}{value}{r}");
    let value_pad = (cols.value + 4).saturating_sub(value_cell.chars().count());

    let (label_sty, value_sty, mark_sty) = match (is_sel, row.disabled) {
        (true, false) => (st.sel, st.sel, st.sel),
        (true, true) => (st.sel_dim, st.sel_dim, st.sel_dim),
        (false, true) => (st.dim, st.dim, st.dim),
        (false, false) => {
            let value_sty = match row.value {
                MenuValue::Switch(true) => st.on,
                MenuValue::Switch(false) => st.dim,
                _ => st.value,
            };
            (st.label, value_sty, st.dim)
        }
    };
    let key = if cols.key > 0 {
        format!(" {:>w$} ", key_label(item), w = cols.key)
    } else {
        " ".into()
    };
    let label = row.label_text(st);
    let label_pad = cols.label.saturating_sub(label.chars().count());
    let line = Line::from(vec![
        Span::styled(format!(" {label}{}  ", " ".repeat(label_pad)), label_sty),
        Span::styled(value_cell, value_sty),
        Span::styled(" ".repeat(value_pad), label_sty),
        Span::styled(key, mark_sty),
    ]);
    if is_sel {
        line.style(st.sel_bg)
    } else {
        line
    }
}

pub fn draw_help_dialog(f: &mut Frame, area: Rect, ascii: bool, theme: &Theme, help: &HelpDialog) {
    let st = MenuStyles::new(ascii, theme);
    let items = help_menu_items(help.view);
    let cursor = menu_cursor_pos(&items, help.cursor);
    let rows: Vec<Option<MenuRow>> = items
        .iter()
        .map(|&item| (item != HelpItem::Separator).then(|| menu_row(item, help, theme)))
        .collect();
    let cols = MenuCols {
        label: rows
            .iter()
            .flatten()
            .map(|r| r.label_text(&st).chars().count())
            .max()
            .unwrap_or(0),
        value: rows
            .iter()
            .flatten()
            .map(|r| r.value_text().chars().count())
            .max()
            .unwrap_or(0)
            .max(MENU_VALUE_MIN_W),
        key: items.iter().map(|&i| key_label(i).len()).max().unwrap_or(0),
    };
    let footer = if ascii {
        " Up/Dn move  L/R change  Enter select  Esc close "
    } else {
        " \u{2191}\u{2193} move  \u{2190}\u{2192} change  \u{23ce} select  Esc close "
    };
    // Wide enough for the footer too, the value column taking up the slack.
    // Narrower than that on a narrow screen, the value column gives up its
    // spare room first; never wider than MENU_MAX_W.
    let max_inner = (MENU_MAX_W as usize)
        .min(area.width.saturating_sub(4) as usize)
        .saturating_sub(2);
    let want = cols.inner_w().max(footer.chars().count() + 2);
    let longest_value = rows
        .iter()
        .flatten()
        .map(|r| r.value_text().chars().count())
        .max()
        .unwrap_or(0);
    let value = if want <= max_inner {
        cols.value + (want - cols.inner_w())
    } else {
        cols.value
            .saturating_sub(want - max_inner)
            .max(longest_value)
    };
    let mut cols = MenuCols { value, ..cols };
    if cols.inner_w() > max_inner {
        // Still too narrow: no key column, rather than half of one.
        cols.key = 0;
    }
    let inner_w = cols.inner_w();

    let mut body: Vec<Line<'static>> = Vec::with_capacity(items.len());
    let mut focus = Focus::line(0);
    for (i, (&item, row)) in items.iter().zip(&rows).enumerate() {
        let Some(row) = row else {
            let rule = st.rule_char.repeat(inner_w.saturating_sub(2));
            body.push(Line::from(Span::styled(format!(" {rule} "), st.rule)));
            continue;
        };
        let is_sel = i == cursor;
        if is_sel {
            let after_sep = i > 0 && items[i - 1] == HelpItem::Separator;
            focus = Focus::cursor(body.len(), after_sep, i == 0, i + 1 == items.len());
        }
        body.push(menu_row_line(item, row, is_sel, &cols, &st));
    }

    let width = (inner_w as u16 + 2).min(MENU_MAX_W);
    let title = Line::from(Span::styled(
        format!(" vlat v{} ", env!("CARGO_PKG_VERSION")),
        dialog_title_style(theme),
    ));
    let footer = Line::from(Span::styled(footer, st.dim));
    let menu_area = place_logo(f, area, body.len() as u16 + 2, ascii, help.logo, theme);
    render_dialog_box_with_footer(f, menu_area, body, width, title, Some(footer), focus, theme);
}

/// Rows the logo takes above the menu: itself and a gap.
pub const MENU_LOGO_ROWS: u16 = LogoAnim::HEIGHT + 1;

/// Where the cursor is among `items`: on `cursor`, or the first row when
/// this view doesn't have that one.
pub fn menu_cursor_pos(items: &[HelpItem], cursor: HelpItem) -> usize {
    items.iter().position(|&i| i == cursor).unwrap_or(0)
}

/// The animated logo above a `menu_h` row menu, the two centered together,
/// when there's room for both (and never under --ascii).  Returns the area
/// left for the menu.
fn place_logo(
    f: &mut Frame,
    area: Rect,
    menu_h: u16,
    ascii: bool,
    logo: &LogoAnim,
    theme: &Theme,
) -> Rect {
    if ascii || area.height < menu_h + MENU_LOGO_ROWS {
        return area;
    }
    let top = area.y + (area.height - menu_h - MENU_LOGO_ROWS) / 2;
    let logo_w = LogoAnim::WIDTH.min(area.width);
    let logo_area = Rect::new(
        area.x + (area.width - logo_w) / 2,
        top,
        logo_w,
        LogoAnim::HEIGHT,
    );
    // A blank margin around it, so it reads over a busy view.
    let margin = Rect::new(
        logo_area.x.saturating_sub(1).max(area.x),
        logo_area.y,
        (logo_w + 2).min(area.width),
        LogoAnim::HEIGHT,
    );
    f.render_widget(ratatui::widgets::Clear, margin);
    logo.render(f, logo_area, theme);
    Rect::new(area.x, top + MENU_LOGO_ROWS, area.width, menu_h)
}

#[cfg(all(test, feature = "native"))]
mod menu_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn draw(width: u16, cursor: HelpItem, sort_name: Option<&str>) -> Vec<String> {
        let logo = LogoAnim::new();
        let help = HelpDialog {
            logo: &logo,
            cursor,
            view: ViewMode::Graph,
            sort_name,
            frozen: true,
            window_secs: 120,
            is_logging: false,
            show_col_keys: true,
            show_headers: false,
            max_range: None,
            span_secs: None,
        };
        let mut term = Terminal::new(TestBackend::new(width, 40)).unwrap();
        term.draw(|f| draw_help_dialog(f, f.area(), false, &Theme::default(), &help))
            .unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn row<'a>(lines: &'a [String], label: &str) -> &'a str {
        lines
            .iter()
            .find(|l| l.contains(&format!("\u{2502} {label}")))
            .unwrap_or_else(|| panic!("no {label} row"))
    }

    #[test]
    fn rows_show_label_value_and_key() {
        let lines = draw(100, HelpItem::ThemeMenu, Some("avg"));
        let view = row(&lines, "View\u{2026}");
        assert!(view.contains(" graph ") && view.trim_end().ends_with("v \u{2502}"));
        assert!(row(&lines, "Freeze").contains(" on "));
        assert!(row(&lines, "Target stats").contains(" off "));
        assert!(row(&lines, "Quit").contains(" q "));
        // Only the selected row shows the Left/Right arrows.
        assert!(row(&lines, "Theme\u{2026}").contains("\u{2039} "));
        assert!(!view.contains('\u{2039}'));
        assert!(lines.iter().any(|l| l.contains("Esc close")));
    }

    #[test]
    fn titled_with_the_plain_version() {
        let lines = draw(100, HelpItem::ViewMenu, Some("avg"));
        let title = format!("\u{256d} vlat v{} \u{2500}", env!("CARGO_PKG_VERSION"));
        assert!(lines.iter().any(|l| l.contains(&title)), "{lines:#?}");
    }

    #[test]
    fn sort_with_one_target_is_greyed_with_why() {
        let lines = draw(100, HelpItem::ViewMenu, None);
        let sort = row(&lines, "Sort");
        assert!(sort.contains("one target") && !sort.contains('\u{2026}'));
    }

    #[test]
    fn width_fits_the_content_not_the_screen() {
        let narrow = draw(100, HelpItem::ViewMenu, Some("avg"));
        let wide = draw(240, HelpItem::ViewMenu, Some("avg"));
        let w = |lines: &[String]| row(lines, "Quit").trim().chars().count();
        assert_eq!(w(&narrow), w(&wide));
        assert!(w(&wide) <= MENU_MAX_W as usize);
    }
}
