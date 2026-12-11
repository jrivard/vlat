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

//! The save-defaults dialog ('d').

use super::*;
use crate::ui::Theme;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};

/// Full rendered height of the save-defaults dialog: nav hint, legend,
/// config path, header, 9 setting rows, spacer and save button, plus
/// surrounding blank lines and 2 border rows. Kept in sync with the body
/// built in `draw_save_defaults_dialog` below - callers use this (instead of
/// the generic `DIALOG_ROWS`) to reserve enough inline-viewport space before
/// opening the dialog, so it isn't clipped in non-fullscreen views.
pub const SAVE_DEFAULTS_DIALOG_H: u16 = 21;

/// Cursor row of the save-defaults dialog's Save button, after the setting rows.
pub const SAVE_DEFAULTS_SAVE_ROW: usize = 9;

/// Width of the save-defaults dialog's "current" column.
const SAVE_DEFAULTS_CURR_W: usize = 16;

/// Styles and glyphs of the save-defaults dialog.
struct SaveDefaultsStyles {
    pub(super) key: Style,
    pub(super) val: Style,
    pub(super) dim: Style,
    /// Column headers, hints and the legend's tail.
    pub(super) hint: Style,
    pub(super) sel_fg: Style,
    pub(super) sel_bg: Style,
    clr: Style,
    pub(super) check_on: &'static str,
    check_off: &'static str,
    check_clear: &'static str,
    check_dis: &'static str,
    ellipsis: &'static str,
    ell_w: usize,
}

impl SaveDefaultsStyles {
    pub(super) fn new(ascii: bool, theme: &Theme) -> Self {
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
    pub(super) fn row(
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
    let history_str = format!("{} rows", current.history_rows);
    let file_span = file.span.map(|v| span_setting_str(Some(v)));
    let file_scale = file.scale.map(|v| scale_setting_str(Some(v)));

    let mut body = save_defaults_header(config_path, ascii, &st);
    let first_row = body.len();
    body.push(view_row(
        &st,
        current.view,
        save.view,
        file.view.as_deref(),
        cursor == 0,
    ));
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
            current.sort.as_str(),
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
        st.row(
            "history",
            save.history_rows,
            &history_str,
            file.history_rows.as_deref(),
            cursor == 8,
        ),
    ]);
    push_save_defaults_footer(
        &mut body,
        cursor == SAVE_DEFAULTS_SAVE_ROW,
        ascii,
        theme,
        &st,
    );

    let title = dialog_title(" d \u{2014} save defaults ", theme);
    let save = cursor == SAVE_DEFAULTS_SAVE_ROW;
    let row = if save {
        body.len() - 2 // above the closing blank
    } else {
        first_row + cursor
    };
    let focus = Focus::cursor(row, false, cursor == 0, save);
    render_dialog_box(f, area, body, 72, title, focus, theme);
}

/// The view row: a toggle, or greyed out when the current view (pong) has no
/// --view value to save.
fn view_row(
    st: &SaveDefaultsStyles,
    view: Option<ViewMode>,
    save: Option<bool>,
    file_view: Option<&str>,
    is_sel: bool,
) -> Line<'static> {
    if let Some(vn) = view {
        st.row("view", save, vn.cli_name(), file_view, is_sel)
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
                file_view.unwrap_or(SAVE_DEFAULTS_NOT_SET).to_owned(),
                st.dim,
            ),
        ])
    }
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
