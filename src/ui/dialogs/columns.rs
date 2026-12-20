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

//! The column toggle dialog ('c').

use super::*;
use crate::cli::{BaseStat, ExtraStat, ViewMode};
use crate::ui::Theme;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};

/// Number of items in the column toggle dialog (5 identity + 4 base + 20 extra).
pub const STAT_TOGGLE_COUNT: usize = 29;

/// Full rendered height of the column toggle dialog: 3 header lines, the items,
/// one separator per section, 1 trailing blank, plus 2 border rows.
pub const STAT_TOGGLE_DIALOG_H: u16 =
    3 + STAT_TOGGLE_COUNT as u16 + STAT_TOGGLE_SECTIONS.len() as u16 + 1 + 2;

/// Column id of `bar` (its bit in the space-hidden / no-data / not-in-view
/// masks) - the single view never draws the range bar.
pub const STAT_TOGGLE_BAR_ROW: usize = 21;

/// Column id of `events`, which the single view doesn't draw either.
pub const STAT_TOGGLE_EVENTS_ROW: usize = 26;

/// Column id of `gauge`, which only compares targets, so not in the single view.
pub const STAT_TOGGLE_GAUGE_ROW: usize = 28;

/// Dialog row order, as column ids. Ids are stable (they index the masks,
/// `symbols`/`rows` below and `EXTRA_STAT_ALL`: 0-4 identity, 5-8 base stats,
/// 9-28 extras); this table only decides where each one is drawn. Rows follow
/// a target row left to right, and the extras follow `EXTRA_STAT_DISPLAY_ORDER`,
/// so a lower row is dropped sooner on a narrow terminal.
pub const STAT_TOGGLE_ROW_ORDER: [usize; STAT_TOGGLE_COUNT] = [
    0, 1, 2, 3, 4, // identity: mode name port addr res
    26, 20, 28, 21, 5, 6, 7, 8, // row: events recent gauge bar avg range jitter drops
    25, 27, 23, // extras: loss lately quality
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
    (13, "extras \u{00b7} narrow screens drop from the bottom"),
];

/// Column id shown at dialog row `cursor`.
pub fn stat_toggle_id(cursor: usize) -> usize {
    STAT_TOGGLE_ROW_ORDER[cursor]
}

/// Rows of the column dialog that `view` can't display (bit i = row i).
pub fn stat_toggles_not_in_view(view: ViewMode) -> u32 {
    if view == ViewMode::Single {
        1 << STAT_TOGGLE_BAR_ROW | 1 << STAT_TOGGLE_EVENTS_ROW | 1 << STAT_TOGGLE_GAUGE_ROW
    } else {
        0
    }
}

/// True when `view` puts its columns in per-target header rows that 'i' can hide.
/// List and single always show theirs; cards keep their stats inside each card.
pub fn columns_hidden_by_headers(view: ViewMode, show_headers: bool) -> bool {
    !show_headers && !matches!(view, ViewMode::List | ViewMode::Single | ViewMode::Cards)
}

/// Named section-header separator shared by dialogs that group their rows, e.g.
/// "  ─ identity ──────────────────────────────────". Rule chars use `col_key_rule`
/// (the same accent used for the column-key rule in the main display); the label
/// itself stays plain DIM rather than picking up that color, so it reads as text
/// sitting on the rule instead of part of it.
pub(super) fn dialog_section_sep(label: &str, ascii: bool, theme: &Theme) -> Line<'static> {
    let mut line = dialog_section_rule(label, 57, ascii, theme);
    line.spans.insert(0, Span::raw(" "));
    line
}

/// `dialog_section_sep` for rows that start in the second column, with a margin
/// on both sides: `w` columns wide in all.
pub(crate) fn dialog_section_rule(
    label: &str,
    w: usize,
    ascii: bool,
    theme: &Theme,
) -> Line<'static> {
    let rule_sty = Style::default().fg(theme.c(theme.col_key_rule));
    let label_sty = Style::default().add_modifier(Modifier::DIM);
    let n = w.saturating_sub(5 + label.chars().count());
    let (lead, fill): (String, String) = if ascii {
        (" - ".into(), "-".repeat(n))
    } else {
        (" \u{2500} ".into(), "\u{2500}".repeat(n))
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
    "d", "o", "|", "i", "q", "J", "L", "e", "l", "#",
];
const STAT_TOGGLE_SYMBOLS: [&str; STAT_TOGGLE_COUNT] = [
    " ", " ", ":", " ", "\u{21bb}", "\u{2248}", "\u{21d5}", "\u{03b4}", "\u{21e3}", "\u{03a9}",
    "\u{00b1}", "\u{2080}", "\u{2081}", "\u{00bd}", "\u{2085}", "\u{2089}", "%", "\u{03c4}",
    "\u{2191}", "\u{2193}", "\u{25cb}", "\u{258f}", "\u{2139}", "\u{25c7}", "\u{0394}", "\u{2113}",
    "\u{2301}", "\u{25c6}", "\u{258c}",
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
    ("quality", "how well it answered over the window"),
    ("jitpct", "relative jitter: median jitter / median RTT"),
    ("loss  ", "packet loss %"),
    ("events", "recent drops / recovery / new IP, or trend"),
    ("lately", "how well it answers now, e.g. jittery, lossy"),
    ("gauge ", "current RTT bar to compare targets, max tick"),
];

/// Whether column `id` is on:
/// Ids 0-4:  identity columns (effective state from `identity`)
/// Ids 5-8:  base stats (NOT in hidden_base)
/// Ids 9-28: extra stats (in extra_stats; EXTRA_STAT_ALL order)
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
    pub(super) dim: Style,
    pub(super) sel_fg: Style,
    pub(super) sel_bg: Style,
    pub(super) hint: Style,
    /// Warning-colored DIM, shared by the narrow, no-data and not-in-view marks.
    pub(super) warn: Style,
    narrow_sym: &'static str,
    no_data_sym: &'static str,
    not_in_view_sym: &'static str,
    // enabled row: green check, bright bold name, normal-weight description
    pub(super) check_on: Style,
    name_on: Style,
    pub(super) mark_on: &'static str,
    pub(super) sym: Style,
    warning: Color,
}

impl ColToggleStyles {
    pub(super) fn new(ascii: bool, theme: &Theme) -> Self {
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

    let mut focus = Focus::line(0);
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
        if pos == cursor {
            let starts_section = STAT_TOGGLE_SECTIONS.iter().any(|&(s, _)| s == pos);
            let last = pos + 1 == STAT_TOGGLE_COUNT;
            focus = Focus::cursor(body.len(), starts_section, pos == 0, last);
        }
        let enabled = stat_toggle_enabled(i, identity, extra_stats, hidden_base);
        let flags = ColToggleFlags {
            narrow: enabled && (space_hidden >> i) & 1 == 1,
            no_data: enabled && (no_data >> i) & 1 == 1,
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

    render_dialog_box(f, area, body, 62, title, focus, theme);
}

/// Why an enabled column dialog row may still not be on screen.
#[derive(Clone, Copy)]
struct ColToggleFlags {
    pub(super) narrow: bool,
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
        // Dialog ids 9-28 are EXTRA_STAT_ALL positions; the extras section must
        // list them in EXTRA_STAT_DISPLAY_ORDER (minus the fixed-slot ones in "row").
        let extras: Vec<_> = STAT_TOGGLE_ROW_ORDER[STAT_TOGGLE_SECTIONS[2].0..]
            .iter()
            .map(|&id| crate::cli::EXTRA_STAT_ALL[id - 9].clone())
            .collect();
        let want: Vec<_> = crate::cli::EXTRA_STAT_DISPLAY_ORDER
            .iter()
            .filter(|s| {
                use ExtraStat::{Bar, Events, Gauge, Recent};
                !matches!(s, Recent | Gauge | Bar | Events)
            })
            .cloned()
            .collect();
        assert_eq!(extras, want);
    }

    /// The dialog in a terminal `h` rows tall, cursor on dialog row `cursor`.
    fn dialog_lines(h: u16, cursor: usize) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(80, h)).unwrap();
        let theme = Theme::default();
        term.draw(|f| {
            let on = ColumnsOn {
                identity: &[true; 5],
                extra_stats: &crate::cli::default_extra_stats(),
                hidden_base: &[],
            };
            let hidden = ColumnsHidden {
                space: 1 << 9,
                no_data: 0,
                not_in_view: 0,
                by_headers: false,
            };
            draw_stat_column_toggle_dialog(f, f.area(), cursor, &on, hidden, false, &theme)
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn a_short_terminal_scrolls_to_keep_the_cursor_in_view() {
        let shows = |lines: &[String], s: &str| lines.iter().any(|l| l.contains(s));
        let name = |cursor: usize| {
            format!(
                "] {:<7} ",
                STAT_TOGGLE_LABELS[stat_toggle_id(cursor)].0.trim()
            )
        };
        // Tall enough: everything, no scrolling.
        let tall = dialog_lines(60, 0);
        assert!(shows(&tall, "navigate") && shows(&tall, "too narrow"));
        for cursor in 0..STAT_TOGGLE_COUNT {
            let lines = dialog_lines(16, cursor);
            assert!(shows(&lines, &name(cursor)), "cursor {cursor} off screen");
        }
        let top = dialog_lines(16, 0);
        assert!(shows(&top, "navigate"), "starts at the top");
        assert!(!shows(&top, "] status "));
        // A section's first row brings its header along.
        let extras = dialog_lines(16, STAT_TOGGLE_SECTIONS[2].0);
        assert!(shows(&extras, "\u{2500} extras"));
        // The last row brings the legend under it.
        let last = dialog_lines(16, STAT_TOGGLE_COUNT - 1);
        assert!(shows(&last, "too narrow") && !shows(&last, "navigate"));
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
            "mode", "res", "", "events", "recent", "gauge", "bar", "avg", "range", "jitter",
            "drops", "", "loss", "lately", "quality", "p01", "p99", "mtr", "srtt", "std", "jitpct",
            "seen", "lost", "status",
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
