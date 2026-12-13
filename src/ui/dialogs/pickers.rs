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

//! The sort, theme, view, scatter-axis and metric pickers.

use super::*;
use crate::cli::ViewMode;
use crate::ui::output_colors::{paper_swatch, shows_light};
use crate::ui::{scatter::AxisMetric, Theme};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    Frame,
};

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

    let mut focus = Focus::line(0);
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
            if i == cursor {
                let last = i + 1 == HELP_SORTS.len();
                focus = Focus::cursor(body.len(), i == start, i == 0, last);
            }
            body.push(st.row(name, sym, desc, i == cursor));
        }
    }
    body.push(Line::raw(""));

    let title = dialog_title(" s \u{2014} select sort order ", theme);
    render_dialog_box(f, area, body, 66, title, focus, theme);
}

/// Styles and glyphs of the sort picker.
struct SortPickerStyles {
    pub(super) key: Style,
    pub(super) label: Style,
    pub(super) sel_fg: Style,
    pub(super) sel_bg: Style,
    pub(super) hint: Style,
    // Matches the 'c' column dialog's checkbox/symbol palette exactly.
    pub(super) check: Style,
    pub(super) sym: Style,
    /// The metric list is single-select: only the active row gets a mark, so it
    /// doesn't read as a checkbox list. The selection bar itself marks the rest.
    radio_on: &'static str,
    /// Width of the longest sort name.
    name_w: usize,
}

impl SortPickerStyles {
    pub(super) fn new(ascii: bool, theme: &Theme) -> Self {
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
    pub(super) fn row(
        &self,
        name: &str,
        sym: &'static str,
        desc: &str,
        is_sel: bool,
    ) -> Line<'static> {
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

/// Room for the longest theme name in the theme picker, and a gap.
const THEME_NAME_W: usize = 14;

/// How many colors a theme's swatch shows.
const SWATCH_COLORS: usize = 7;

/// A sample of a theme's palette: the colors it gives targets, which differ
/// most between themes, then its latency colors, low to high, leaving out
/// repeats (most themes reuse those for targets too).
fn swatch_colors(t: &Theme) -> Vec<(u8, u8, u8)> {
    let mut colors: Vec<(u8, u8, u8)> = Vec::with_capacity(SWATCH_COLORS);
    for rgb in t
        .targets
        .iter()
        .chain(&[t.grad_low, t.grad_mid, t.grad_high])
    {
        if colors.len() < SWATCH_COLORS && !colors.contains(rgb) {
            colors.push(*rgb);
        }
    }
    colors
}

/// A theme's swatch: a bar per color, with a gap between.  A theme with no
/// colors says so instead.  `current` is the theme it's shown in.
fn theme_swatches(t: &Theme, current: &Theme, ascii: bool) -> Vec<Span<'static>> {
    if t.plain {
        return vec![Span::raw("terminal colors")];
    }
    let mark = if ascii { "=" } else { "\u{25ac}" };
    swatch_colors(t)
        .into_iter()
        .flat_map(|rgb| {
            // The light theme's colors as it shows them, on its own background,
            // unless the whole frame is about to be turned light anyway.
            let (style, gap) = if t.light && !shows_light(current) {
                let (fg, bg) = paper_swatch(rgb);
                (Style::default().fg(fg).bg(bg), Style::default().bg(bg))
            } else {
                (Style::default().fg(t.c(rgb)), Style::default())
            };
            [Span::styled(mark, style), Span::styled(" ", gap)]
        })
        .collect()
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

    let pref_n: &str = "  ";
    let pref_s: &str = if ascii { "> " } else { "\u{25b8} " };

    let cursor = cursor.min(HELP_THEMES.len().saturating_sub(1));

    let mut focus = Focus::line(0);
    let mut body: Vec<Line> = vec![Line::raw("")];

    for (i, &name) in HELP_THEMES.iter().enumerate() {
        let is_sel = i == cursor;
        let swatches = theme_swatches(&crate::cli::ThemeName::at_idx(i).to_theme(), theme, ascii);
        if is_sel {
            focus = Focus::cursor(body.len(), false, i == 0, i + 1 == HELP_THEMES.len());
            let mut spans = vec![Span::styled(
                format!("{pref_s}{name:<w$}", w = THEME_NAME_W),
                sel_fg,
            )];
            if shows_light(theme) {
                // Its selection bar is as dark as the colors: keep them on paper.
                spans.extend(swatches.into_iter().map(|s| s.bg(Color::Black)));
            } else {
                spans.extend(swatches);
            }
            spans.push(Span::raw("  "));
            body.push(Line::from(spans).style(sel_bg));
        } else {
            let mut spans = vec![
                Span::raw(pref_n),
                Span::styled(format!("{name:<w$}", w = THEME_NAME_W), key),
            ];
            spans.extend(swatches);
            body.push(Line::from(spans));
        }
    }
    body.push(Line::raw(""));

    let title = Line::from(Span::styled(
        " t \u{2014} select theme ",
        dialog_title_style(theme),
    ));
    render_dialog_box(f, area, body, 36, title, focus, theme);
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

    let mut focus = Focus::line(0);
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
                let last = display_idx + 1 == VIEW_PICKER_ORDER.len();
                focus = Focus::cursor(body.len(), display_idx == start, display_idx == 0, last);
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

    let title = Line::from(Span::styled(
        " v \u{2014} select view ",
        dialog_title_style(theme),
    ));
    render_dialog_box(f, area, body, 62, title, focus, theme);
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
    // Below the nav hint and the column headings.
    let row = if field == AxisField::X { x_row } else { y_row };
    let last = row + 1 == AxisMetric::ALL.len();
    let focus = Focus::cursor(4 + row, false, row == 0, last);
    render_dialog_box(f, area, body, 56, title, focus, theme);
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
/// `metric_key` in app/input/pickers.rs. `view` names the
/// active view in the dialog title (e.g. "worm", "radar").
pub fn draw_metric_picker_dialog(
    f: &mut Frame,
    area: Rect,
    ascii: bool,
    theme: &Theme,
    cursor: usize,
    view: ViewMode,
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

    let mut focus = Focus::line(0);
    let mut body: Vec<Line> = vec![
        Line::raw(""),
        Line::from(Span::styled(nav_str.to_owned(), hint)),
        Line::raw(""),
    ];

    for (i, &m) in AxisMetric::ALL.iter().enumerate() {
        let is_sel = i == cursor;
        if is_sel {
            let last = i + 1 == AxisMetric::ALL.len();
            focus = Focus::cursor(body.len(), false, i == 0, last);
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

    let title = Line::from(Span::styled(
        format!(" a \u{2014} select {} metric ", view),
        dialog_title_style(theme),
    ));
    render_dialog_box(f, area, body, 30, title, focus, theme);
}

#[cfg(all(test, feature = "native"))]
mod scroll_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn scrolls_only_as_far_as_the_focus_needs() {
        let at = Focus::line;
        // 10 lines, 4 in view, from the top.
        assert_eq!(scroll_to_show(at(0), 0, 10, 4), 0);
        assert_eq!(scroll_to_show(at(3), 0, 10, 4), 0);
        assert_eq!(scroll_to_show(at(4), 0, 10, 4), 1);
        assert_eq!(scroll_to_show(at(9), 0, 10, 4), 6);
        assert_eq!(scroll_to_show(at(9), 0, 3, 4), 0, "fits: no scrolling");
        // Stays put while the focus is in view, else moves just enough.
        assert_eq!(scroll_to_show(at(7), 6, 10, 4), 6);
        assert_eq!(scroll_to_show(at(5), 6, 10, 4), 5);
        // What goes with it: the top wins when it can't all fit.
        let span = Focus { top: 2, bottom: 7 };
        assert_eq!(scroll_to_show(span, 0, 10, 4), 2);
        let to_end = Focus {
            top: 8,
            bottom: usize::MAX,
        };
        assert_eq!(scroll_to_show(to_end, 0, 10, 4), 6);
    }

    #[test]
    fn each_theme_row_shows_that_themes_palette() {
        for (i, &name) in HELP_THEMES.iter().enumerate() {
            let t = crate::cli::ThemeName::at_idx(i).to_theme();
            assert_eq!(t.name, name, "swatch for row {i} from the wrong theme");
            let colors = swatch_colors(&t);
            assert_eq!(colors.len(), SWATCH_COLORS, "{name}");
            assert_eq!(colors[0], t.targets[0], "{name}");
            for (j, c) in colors.iter().enumerate() {
                assert!(!colors[..j].contains(c), "{name}: {c:?} twice");
            }
            let cells = theme_swatches(&t, &t, false);
            if t.plain {
                assert_eq!(cells[0].content, "terminal colors");
                continue;
            }
            assert_eq!(cells[0].style.fg, Some(t.c(t.targets[0])), "{name}");
        }
    }

    #[test]
    fn moving_up_from_the_bottom_keeps_the_footer_until_it_must_go() {
        let draw = |cursor: usize| {
            let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
            term.draw(|f| draw_theme_picker_dialog(f, f.area(), false, &Theme::default(), cursor))
                .unwrap();
            let buf = term.backend().buffer();
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let last = HELP_THEMES.len() - 1;
        let bottom = draw(last);
        // One up: not scrolled, so the blank under the list stays.
        assert_eq!(draw(last - 1)[1], bottom[1]);
        // Far enough up that it has to scroll.
        let top = draw(0);
        assert!(top.iter().any(|l| l.contains(HELP_THEMES[0])));
    }

    #[test]
    fn a_short_terminal_keeps_the_sort_cursor_in_view() {
        for (cursor, &(name, desc)) in HELP_SORTS.iter().enumerate() {
            let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
            term.draw(|f| {
                draw_sort_picker_dialog(f, f.area(), false, &Theme::default(), cursor, false)
            })
            .unwrap();
            let buf = term.backend().buffer();
            let screen: String = (0..buf.area.height)
                .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
                .map(|p| buf[p].symbol())
                .collect();
            assert!(screen.contains(desc), "cursor {cursor} ({name}) off screen");
        }
    }
}
