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

//! The about and version screens.

use super::*;
use crate::ui::{logo::LogoAnim, Theme};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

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

/// Draw "v<version> (<git describe>)" on row `y`, centered across `area` (the
/// logo above it is centered the same way).  The string is wider than the logo,
/// so it is centered on the screen rather than the logo, and clipped on very
/// narrow terminals.
pub(super) fn render_version(f: &mut Frame, area: Rect, y: u16, theme: &Theme) {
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
