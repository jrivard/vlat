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

//! Notices and toasts: freeze, sort, theme, axis and view changes, warnings, and the filename prompt.

use super::*;
use crate::cli::{OutputFormat, SortMode, ViewMode};
use crate::ui::Theme;
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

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

pub fn draw_ascii_notice_dialog(
    f: &mut Frame,
    area: Rect,
    theme: &Theme,
    now_ascii: bool,
    secs_left: u64,
) {
    let notice = ValueNotice {
        title: if now_ascii {
            " ^A -- ascii mode changed "
        } else {
            " ^A \u{2014} ascii mode changed "
        },
        name: "ascii",
        value: if now_ascii { "on" } else { "off" },
        note: "",
        key: None,
    };
    draw_value_notice(f, area, theme, &notice, secs_left);
}

pub fn draw_dns_notice_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    lookup: DnsLookup,
    secs_left: u64,
) {
    let hosts;
    let (value, note) = match lookup {
        DnsLookup::Off => ("off", "(--no-dns-refresh)"),
        DnsLookup::Hosts(0) => ("nothing to look up", ""),
        DnsLookup::Hosts(n) => {
            hosts = format!("{n} hostname{}", if n == 1 { "" } else { "s" });
            (hosts.as_str(), "looking up now")
        }
    };
    let notice = ValueNotice {
        title: if ascii {
            " r -- re-resolve DNS "
        } else {
            " r \u{2014} re-resolve DNS "
        },
        name: "dns",
        value,
        note,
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
    pub(super) title: &'static str,
    pub(super) name: &'a str,
    pub(super) value: &'a str,
    pub(super) note: &'static str,
    pub(super) key: Option<&'static str>,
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

pub fn draw_view_notice_dialog(
    f: &mut Frame,
    area: Rect,
    _ascii: bool,
    theme: &Theme,
    view: ViewMode,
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
                view.cli_name(),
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

    // The filename being typed is the last line.
    let focus = body.len() as u16 - 1;
    let title = Line::from(Span::styled(title, dialog_title_style(theme)));
    render_dialog_box(f, area, body, 54, title, Focus::line(focus.into()), theme);
}
