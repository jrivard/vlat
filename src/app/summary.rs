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

//! Exit output: the end-of-session summary, and replaying the last TUI frame
//! as ANSI text once the terminal has been restored.

use std::io;

use crossterm::terminal;

use crate::cli::Args;
use crate::state::TargetState;

/// Return the number of rows from the top of `buf` up to and including the last row
/// that contains a non-blank cell.  On exit this lets us place the summary directly
/// below the visible content instead of below an over-tall viewport (the inline list
/// viewport is permanently expanded by ensure_dialog_space the first time a dialog
/// opens and never shrinks back).  Returns 0 for a completely blank buffer.
pub(super) fn buffer_content_rows(buf: &ratatui::buffer::Buffer) -> u16 {
    let area = buf.area;
    let mut rows = 0u16;
    for y in area.top()..area.bottom() {
        let has_content = (area.left()..area.right()).any(|x| {
            buf.cell((x, y)).is_some_and(|c| {
                let s = c.symbol();
                !s.is_empty() && s != " "
            })
        });
        if has_content {
            rows = y - area.top() + 1;
        }
    }
    rows
}

/// Replay a ratatui buffer to stdout using raw ANSI escape codes.
/// Used by the Ctrl-C / Ctrl-Q "quit keeping display" path to print the last TUI frame
/// to the main screen buffer after leaving the alternate screen.
pub(super) fn dump_buffer_ansi(buf: &ratatui::buffer::Buffer) {
    // Trim trailing blank rows so the summary prints immediately below the visible
    // content rather than after a band of empty lines (and so a short frame doesn't
    // needlessly scroll the whole terminal on exit).
    let bottom = buf.area.top() + buffer_content_rows(buf);
    dump_buffer_ansi_rows(buf, buf.area.top(), bottom, buf.area.left());
}

/// Replay rows `[top, bottom)`, columns from `left` onward, of a ratatui buffer to
/// stdout using raw ANSI escape codes, preserving each cell's exact fg/bg/style.
/// Shared by `dump_buffer_ansi` (the whole frame, from its leftmost column) and the
/// single-view-only exit path (just its last row, skipping the border glyph column
/// so a colorful "vlat:" wordmark can take its place instead).
fn dump_buffer_ansi_rows(buf: &ratatui::buffer::Buffer, top: u16, bottom: u16, left: u16) {
    use std::io::Write;
    let mut out = io::stdout();

    let area = buf.area;
    let mut line = String::with_capacity(area.width as usize * 20);

    for y in top..bottom {
        line.clear();
        for x in left..area.right() {
            let Some(cell) = buf.cell((x, y)) else {
                continue;
            };
            if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                continue;
            }
            line.push_str("\x1b[0m");
            push_sgr(&mut line, cell.fg, cell.bg, cell.modifier);
            line.push_str(cell.symbol());
        }
        line.push_str("\x1b[0m\r\n");
        out.write_all(line.as_bytes()).ok();
    }
    out.flush().ok();
}

/// Append the SGR escapes for a ratatui fg/bg/modifier set to `line`.
fn push_sgr(
    line: &mut String,
    fg: ratatui::style::Color,
    bg: ratatui::style::Color,
    modifier: ratatui::style::Modifier,
) {
    use ratatui::style::{Color, Modifier};
    use std::fmt::Write as FmtWrite;
    match fg {
        Color::Reset => {}
        Color::Black => line.push_str("\x1b[30m"),
        Color::Red => line.push_str("\x1b[31m"),
        Color::Green => line.push_str("\x1b[32m"),
        Color::Yellow => line.push_str("\x1b[33m"),
        Color::Blue => line.push_str("\x1b[34m"),
        Color::Magenta => line.push_str("\x1b[35m"),
        Color::Cyan => line.push_str("\x1b[36m"),
        Color::Gray => line.push_str("\x1b[37m"),
        Color::DarkGray => line.push_str("\x1b[90m"),
        Color::LightRed => line.push_str("\x1b[91m"),
        Color::LightGreen => line.push_str("\x1b[92m"),
        Color::LightYellow => line.push_str("\x1b[93m"),
        Color::LightBlue => line.push_str("\x1b[94m"),
        Color::LightMagenta => line.push_str("\x1b[95m"),
        Color::LightCyan => line.push_str("\x1b[96m"),
        Color::White => line.push_str("\x1b[97m"),
        Color::Rgb(r, g, b) => {
            let _ = write!(line, "\x1b[38;2;{r};{g};{b}m");
        }
        Color::Indexed(n) => {
            let _ = write!(line, "\x1b[38;5;{n}m");
        }
    }
    match bg {
        Color::Reset => {}
        Color::Black => line.push_str("\x1b[40m"),
        Color::Red => line.push_str("\x1b[41m"),
        Color::Green => line.push_str("\x1b[42m"),
        Color::Yellow => line.push_str("\x1b[43m"),
        Color::Blue => line.push_str("\x1b[44m"),
        Color::Magenta => line.push_str("\x1b[45m"),
        Color::Cyan => line.push_str("\x1b[46m"),
        Color::Gray => line.push_str("\x1b[47m"),
        Color::DarkGray => line.push_str("\x1b[100m"),
        Color::LightRed => line.push_str("\x1b[101m"),
        Color::LightGreen => line.push_str("\x1b[102m"),
        Color::LightYellow => line.push_str("\x1b[103m"),
        Color::LightBlue => line.push_str("\x1b[104m"),
        Color::LightMagenta => line.push_str("\x1b[105m"),
        Color::LightCyan => line.push_str("\x1b[106m"),
        Color::White => line.push_str("\x1b[107m"),
        Color::Rgb(r, g, b) => {
            let _ = write!(line, "\x1b[48;2;{r};{g};{b}m");
        }
        Color::Indexed(n) => {
            let _ = write!(line, "\x1b[48;5;{n}m");
        }
    }
    let m = modifier;
    if m.contains(Modifier::BOLD) {
        line.push_str("\x1b[1m");
    }
    if m.contains(Modifier::DIM) {
        line.push_str("\x1b[2m");
    }
    if m.contains(Modifier::ITALIC) {
        line.push_str("\x1b[3m");
    }
    if m.contains(Modifier::UNDERLINED) {
        line.push_str("\x1b[4m");
    }
    if m.contains(Modifier::SLOW_BLINK) {
        line.push_str("\x1b[5m");
    }
    if m.contains(Modifier::RAPID_BLINK) {
        line.push_str("\x1b[6m");
    }
    if m.contains(Modifier::REVERSED) {
        line.push_str("\x1b[7m");
    }
    if m.contains(Modifier::HIDDEN) {
        line.push_str("\x1b[8m");
    }
    if m.contains(Modifier::CROSSED_OUT) {
        line.push_str("\x1b[9m");
    }
}

/// A styled line as ANSI text (plain text when `nc`), for printing after the TUI is gone.
fn line_to_ansi(line: &ratatui::text::Line, nc: bool) -> String {
    let mut out = String::new();
    for span in &line.spans {
        let st = line.style.patch(span.style);
        if nc || st == ratatui::style::Style::default() {
            out.push_str(&span.content);
            continue;
        }
        push_sgr(
            &mut out,
            st.fg.unwrap_or(ratatui::style::Color::Reset),
            st.bg.unwrap_or(ratatui::style::Color::Reset),
            st.add_modifier,
        );
        out.push_str(&span.content);
        out.push_str("\x1b[0m");
    }
    out
}

fn fmt_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Print the end-of-session summary for a saved session file - the welcome dialog's
/// "summary & exit" action.  Rebuilds minimal TargetStates from the saved
/// aggregates so the output matches what quitting the live run printed.
pub fn print_saved_summary(sess: &crate::session::SessionFile, args: &Args) {
    if sess.target_data.is_empty() {
        println!("vlat: session has no recorded probe data");
        return;
    }
    let mut states = Vec::with_capacity(sess.target_data.len());
    let mut mode_labels = Vec::with_capacity(sess.target_data.len());
    let mut exec_cmds = Vec::with_capacity(sess.target_data.len());
    for d in &sess.target_data {
        let mut s = TargetState::new(d.label.clone());
        s.custom_label = d.custom_label;
        s.exec_cmd = d.exec_cmd.clone();
        s.total_sent = d.total_sent;
        s.drops = d.drops;
        s.dups = d.dups;
        s.latency_sum = d.latency_sum;
        s.latency_sq_sum = d.latency_sq_sum;
        s.jitter_sum = d.jitter_sum;
        s.jitter_count = d.jitter_count;
        s.lifetime_min = d.lifetime_min;
        s.lifetime_max = d.lifetime_max;
        s.max_drop_streak = d.max_drop_streak;
        s.ip_changes = d.ip_changes;
        s.srtt = d.srtt;
        s.life_rtt_hist = d.rtt_hist.clone();
        s.life_jitter_hist = d.jitter_hist.clone();
        s.current_ip = d.addr.as_deref().and_then(|a| a.parse().ok());
        // Saved labels can carry an " (ip)" suffix (the table strips it the same way).
        if !d.custom_label {
            if let Some(i) = d.label.rfind(" (") {
                s.host = d.label[..i].to_string();
            }
        }
        mode_labels.push(if d.mode_label.is_empty() {
            "?".to_string()
        } else {
            d.mode_label.clone()
        });
        exec_cmds.push(d.exec_cmd.clone());
        states.push(s);
    }
    let nc = args.colorless();
    let dim = |s: &str| -> String {
        if nc {
            s.to_string()
        } else {
            format!("\x1b[2m{}\x1b[0m", s)
        }
    };
    let name = sess.name.as_deref().unwrap_or("(unnamed)");
    println!(
        "{}",
        dim(&format!("  session {} - saved {}", name, sess.saved_at))
    );
    let elapsed_secs = sess.saved_at_ms().saturating_sub(sess.started_at_ms()) / 1000;
    // A saved session's summary (`vlat --summary`, the welcome dialog's "summary &
    // exit") is where the live exit summary sends people for what it had to
    // leave out, so it never leaves anything out: every column, full width.
    let widest = print_summary(
        SummaryTargets {
            states: &states,
            mode_labels: &mode_labels,
            exec_cmds: &exec_cmds,
        },
        SummaryTargets::default(),
        args,
        elapsed_secs,
        &SummaryOpts {
            width: None,
            more_cmd: None,
        },
    );
    // Wider than the terminal: its rows soft-wrap, so point to a pager that
    // keeps them whole. Only in a terminal - piped output has no width.
    if let Some(term_w) = summary_width() {
        if widest > term_w {
            let cmd = match &sess.name {
                Some(n) => format!(
                    "vlat --summary {} | less -S",
                    crate::session::shell_quote(n)
                ),
                None => "vlat --summary | less -S".to_string(),
            };
            let bold = |s: &str| -> String {
                if nc {
                    s.to_string()
                } else {
                    format!("\x1b[1m{}\x1b[0m", s)
                }
            };
            // The command gets a line of its own so it never breaks mid-way.
            println!(
                "  {}",
                dim("wider than the terminal; to keep rows unwrapped, run:")
            );
            println!("    {}", bold(&cmd));
        }
    }
}

/// A single wrapped-table column. Most items are a single sub-column (e.g.
/// "avg"); a few are an atomic multi-column unit that must never be split
/// across a wrap boundary (e.g. "min"+"max", which read as one "range").
struct Item {
    labels: Vec<String>,
    widths: Vec<usize>,
    /// cells[sub][row] - already right-padded to widths[sub] and colored.
    cells: Vec<Vec<String>>,
    /// totals[sub] - already right-padded to widths[sub] and colored, or
    /// None where a total isn't meaningful for this column.
    totals: Vec<Option<String>>,
    /// Drop priority when the table is too wide (higher drops first; `None` never).
    prio: Option<u32>,
}

impl Item {
    fn width(&self) -> usize {
        self.widths.iter().sum::<usize>() + 2 * self.widths.len().saturating_sub(1)
    }
}

/// Renders one physical line for a group of items: every sub-column of every
/// item in the group, joined by two-space gaps. `cell` supplies the already
/// padded/colored text for a given (item index, sub-column index).
fn render_group(items: &[Item], group: &[usize], cell: &dyn Fn(usize, usize) -> String) -> String {
    let mut line = String::new();
    for &gi in group {
        if !line.is_empty() {
            line.push_str("  ");
        }
        for si in 0..items[gi].widths.len() {
            if si > 0 {
                line.push_str("  ");
            }
            line.push_str(&cell(gi, si));
        }
    }
    line
}

/// Human-readable elapsed time, e.g. "3s", "12m 04s", "1h 03m 12s", "2d 01h 00m 09s".
fn fmt_duration(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{}d {:02}h {:02}m {:02}s", days, hours, mins, secs)
    } else if hours > 0 {
        format!("{}h {:02}m {:02}s", hours, mins, secs)
    } else if mins > 0 {
        format!("{}m {:02}s", mins, secs)
    } else {
        format!("{}s", secs)
    }
}

/// How `print_summary` fits its output, and what it can point to for more.
pub(super) struct SummaryOpts<'a> {
    /// Width to fit to; `None` prints every column at full width.
    pub(super) width: Option<usize>,
    /// A command that shows the whole summary, suggested when columns had to be
    /// left out to fit (`None`: just suggest widening the terminal).
    pub(super) more_cmd: Option<&'a str>,
}

/// Targets for the summary, with each one's mode label and exec command.
/// Deleted targets may have fewer exec commands than states (missing = none).
#[derive(Clone, Copy, Default)]
pub(super) struct SummaryTargets<'a> {
    pub(super) states: &'a [TargetState],
    pub(super) mode_labels: &'a [String],
    pub(super) exec_cmds: &'a [String],
}

/// Prints the end-of-session summary: one target as three lines shaped like
/// the single view, otherwise a table of the identity + delivery columns plus
/// the number columns the user enabled (widgets like `bar`/`recent` and the
/// live status make no sense in a console dump). A table too wide for
/// `opts.width` leaves columns out and says which. Returns the width of the
/// widest row printed.
pub(super) fn print_summary(
    live: SummaryTargets,
    deleted: SummaryTargets,
    args: &Args,
    elapsed_secs: u64,
    opts: &SummaryOpts,
) -> usize {
    let SummaryTargets {
        states,
        mode_labels,
        ..
    } = live;
    let any_deleted = !deleted.states.is_empty();
    // One target (and none deleted along the way), in any view: three lines
    // shaped like the single view instead of a one-row table. These leave
    // nothing out - they only flow onto more lines - so they fit the terminal
    // even when `opts.width` asks for full width.
    if states.len() == 1 && !any_deleted {
        return print_single_summary(&states[0], mode_labels, args, elapsed_secs, opts);
    }
    let ansi = Ansi(args.colorless());

    let all = summary_rows(live, deleted);

    if all.is_empty() {
        return 0;
    }

    let term_w = opts.width.unwrap_or(usize::MAX);
    let rule_char = if args.ascii { "-" } else { "\u{2500}" };

    // ── Stat columns ────────────────────────────────────────────────────────
    // The live views' columns, over the whole run: avg, range, jitter and loss
    // (base stats hidden with `x` stay hidden), dup and address changes when
    // any target had some, the number columns that are on (p95 by default),
    // then sent and received. No units on the values (times are all ms); each
    // column is as wide as its widest value; one line per target, never wrapped.
    let mut items: Vec<Item> = Vec::new();
    push_rtt_columns(&mut items, &all, args, ansi);
    push_delivery_columns(&mut items, &all, args, ansi);
    push_extra_columns(&mut items, &all, args, ansi);
    push_count_columns(&mut items, &all, args, ansi);

    // ── Identity columns ─────────────────────────────────────────────────────
    let ident = SummaryIdent::new(&all, args, any_deleted);

    // ── Fit to the terminal ──────────────────────────────────────────────────
    let widths: Vec<usize> = items.iter().map(|it| it.width()).collect();
    let prios: Vec<Option<u32>> = items.iter().map(|it| it.prio).collect();
    let fit = fit_summary_columns(
        term_w,
        &widths,
        &prios,
        ident.del_w,
        ident.full_label_w,
        &|label_w, addr_on| ident.width(label_w, addr_on),
    );
    let SummaryFit {
        keep,
        label_w: label_width,
        addr_on,
    } = fit;
    let group: Vec<usize> = (0..items.len()).filter(|&i| keep[i]).collect();
    let stats_w = summary_stats_width(&widths, &keep);
    let line_w = ident.width(label_width, addr_on)
        + if group.is_empty() { 0 } else { 2 + stats_w }
        + ident.del_w;

    let table = SummaryTable {
        all: &all,
        items: &items,
        group: &group,
        ident: &ident,
        label_width,
        addr_on,
        args,
        ansi,
    };
    println!("{}", ansi.dim(&table.header()));
    let rule = format!(
        "  {}",
        ansi.dim(&rule_char.repeat(line_w.saturating_sub(2)))
    );
    println!("{}", rule);
    for row_idx in 0..all.len() {
        println!("{}", table.row(row_idx));
    }

    // ── Totals: sums the delivery columns so a multi-target run has an
    // at-a-glance health check without adding up rows by eye.
    if all.len() > 1 {
        println!("{}", rule);
        println!("{}", table.totals().trim_end());
    }

    // ── What didn't fit, so nothing vanishes silently ───────────────────────
    let mut left_out: Vec<&str> = (0..items.len())
        .filter(|&i| !keep[i])
        .map(|i| items[i].labels[0].as_str())
        .collect();
    if !addr_on {
        left_out.push("addr");
    }
    println!();
    if !left_out.is_empty() {
        print_left_out(&left_out, opts.more_cmd, term_w, ansi);
    }
    println!(
        "  {}",
        ansi.dim(&format!(
            "total time running: {}",
            fmt_duration(elapsed_secs)
        ))
    );
    line_w
}

/// The one-target summary: three lines shaped like the single view. Returns
/// the widest line's width.
fn print_single_summary(
    state: &TargetState,
    mode_labels: &[String],
    args: &Args,
    elapsed_secs: u64,
    opts: &SummaryOpts,
) -> usize {
    let term_w = opts.width.or_else(summary_width).unwrap_or(usize::MAX);
    let mode = mode_labels.first().map(String::as_str).unwrap_or("");
    let mut widest = 0;
    for line in crate::ui::exit_summary::single_exit_lines(
        state,
        mode,
        args,
        &fmt_duration(elapsed_secs),
        term_w,
    ) {
        widest = widest.max(line.width());
        println!("{}", line_to_ansi(&line, args.colorless()));
    }
    widest
}

/// One summary row: (state, mode label, was deleted, exec command).
type SummaryRow<'a> = (&'a TargetState, &'a str, bool, &'a str);

/// The summary's rows, live targets then deleted ones: (state, mode label,
/// was deleted, exec command).
fn summary_rows<'a>(live: SummaryTargets<'a>, deleted: SummaryTargets<'a>) -> Vec<SummaryRow<'a>> {
    let live_rows = live
        .states
        .iter()
        .zip(live.mode_labels)
        .zip(live.exec_cmds)
        .map(|((s, m), ec)| (s, m.as_str(), false, ec.as_str()));
    // Deleted targets missing an exec command get an empty one.
    let deleted_execs = deleted
        .exec_cmds
        .iter()
        .map(String::as_str)
        .chain(std::iter::repeat(""));
    let deleted_rows = deleted
        .states
        .iter()
        .zip(deleted.mode_labels)
        .zip(deleted_execs)
        .map(|((s, m), ec)| (s, m.as_str(), true, ec));
    live_rows.chain(deleted_rows).collect()
}

/// ANSI styling for the summary; every method returns the text unstyled when
/// colour is off (the flag).
#[derive(Clone, Copy)]
struct Ansi(bool);

impl Ansi {
    fn dim(self, s: &str) -> String {
        if self.0 {
            s.to_string()
        } else {
            format!("\x1b[2m{}\x1b[0m", s)
        }
    }

    fn bold(self, s: &str) -> String {
        if self.0 {
            s.to_string()
        } else {
            format!("\x1b[1m{}\x1b[0m", s)
        }
    }

    fn rgb(self, r: u8, g: u8, b: u8, s: &str) -> String {
        if self.0 {
            s.to_string()
        } else {
            format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, s)
        }
    }

    /// A ratatui Color as an ANSI foreground escape.
    fn color(self, c: ratatui::style::Color, s: &str) -> String {
        use ratatui::style::Color;
        if self.0 {
            return s.to_string();
        }
        match c {
            Color::Rgb(r, g, b) => format!("\x1b[38;2;{};{};{}m{}\x1b[0m", r, g, b, s),
            Color::Red => format!("\x1b[31m{}\x1b[0m", s),
            Color::Yellow => format!("\x1b[33m{}\x1b[0m", s),
            Color::Green => format!("\x1b[32m{}\x1b[0m", s),
            Color::Cyan => format!("\x1b[36m{}\x1b[0m", s),
            Color::White => format!("\x1b[97m{}\x1b[0m", s),
            _ => format!("\x1b[37m{}\x1b[0m", s),
        }
    }

    /// Same, but bold - matches the live stats view's name-column style
    /// (`Style::default().fg(color).add_modifier(Modifier::BOLD)`).
    fn bold_color(self, c: ratatui::style::Color, s: &str) -> String {
        use ratatui::style::Color;
        if self.0 {
            return s.to_string();
        }
        match c {
            Color::Rgb(r, g, b) => format!("\x1b[1;38;2;{};{};{}m{}\x1b[0m", r, g, b, s),
            Color::Red => format!("\x1b[1;31m{}\x1b[0m", s),
            Color::Yellow => format!("\x1b[1;33m{}\x1b[0m", s),
            Color::Green => format!("\x1b[1;32m{}\x1b[0m", s),
            Color::Cyan => format!("\x1b[1;36m{}\x1b[0m", s),
            Color::White => format!("\x1b[1;97m{}\x1b[0m", s),
            _ => format!("\x1b[1;37m{}\x1b[0m", s),
        }
    }
}

const SUMMARY_DASH: &str = "\u{2014}";

// Drop priority when the table is too wide: higher goes first, `None`
// never goes. Extra columns go right to left, then dup/changes, then
// received, sent, jitter and range; avg and loss always stay.
const P_RANGE: u32 = 10;
const P_JITTER: u32 = 20;
const P_SENT: u32 = 30;
const P_RECV: u32 = 40;
const P_DUP: u32 = 50;
const P_CHANGES: u32 = 60;
const P_EXTRA: u32 = 100;

fn answered(s: &TargetState) -> bool {
    s.life_replies() > 0
}

fn is_dash(v: &str) -> bool {
    v.trim() == SUMMARY_DASH || v.trim() == "~"
}

fn count_pct(n: u64, of: u64) -> String {
    if n == 0 {
        "0".to_string()
    } else {
        format!(
            "{} ({:.1}%)",
            fmt_thousands(n),
            n as f64 / of.max(1) as f64 * 100.0
        )
    }
}

/// One column from plain per-row values (right-aligned to the widest of
/// value, label and total), each cell colored by `paint(row, padded)`.
fn push_column(
    items: &mut Vec<Item>,
    label: &str,
    prio: Option<u32>,
    vals: Vec<String>,
    total: Option<String>,
    paint: &dyn Fn(usize, &str) -> String,
    paint_total: &dyn Fn(&str) -> String,
) {
    let w = vals
        .iter()
        .chain(total.iter())
        .map(|v| v.chars().count())
        .max()
        .unwrap_or(0)
        .max(label.chars().count());
    let cells = vals
        .iter()
        .enumerate()
        .map(|(i, v)| paint(i, &format!("{:>w$}", v)))
        .collect();
    let total = total.map(|t| paint_total(&format!("{:>w$}", t)));
    items.push(Item {
        labels: vec![label.to_string()],
        widths: vec![w],
        cells: vec![cells],
        totals: vec![total],
        prio,
    });
}

fn plain_total(v: &str) -> String {
    v.to_string()
}

/// avg, range and jitter, unless hidden.
fn push_rtt_columns(items: &mut Vec<Item>, all: &[SummaryRow], args: &Args, ansi: Ansi) {
    use crate::cli::BaseStat;
    use crate::ui::{fmt_rtt, fmt_rtt_nodec};
    let hidden = |b: BaseStat| args.hidden_base_stats.contains(&b);
    let dash = SUMMARY_DASH;
    let dim_dash = |_: usize, v: &str| {
        if is_dash(v) {
            ansi.dim(v)
        } else {
            v.to_string()
        }
    };
    if !hidden(BaseStat::Avg) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if answered(s) {
                    fmt_rtt(s.avg_latency())
                } else {
                    dash.into()
                }
            })
            .collect();
        // Color an avg-latency value using the theme gradient.
        let latency_color = |ms: f64, text: &str| -> String {
            if ansi.0 || text == "—" {
                return text.to_string();
            }
            ansi.color(args.theme.latency_threshold_color(ms), text)
        };
        push_column(
            items,
            "avg",
            None,
            vals,
            None,
            &|i, v| {
                if is_dash(v) {
                    ansi.dim(v)
                } else {
                    latency_color(all[i].0.avg_latency(), v)
                }
            },
            &plain_total,
        );
    }
    if !hidden(BaseStat::Range) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if answered(s) {
                    format!(
                        "{}-{}",
                        fmt_rtt_nodec(s.life_min()),
                        fmt_rtt_nodec(s.life_max())
                    )
                } else {
                    dash.into()
                }
            })
            .collect();
        push_column(
            items,
            "range",
            Some(P_RANGE),
            vals,
            None,
            &dim_dash,
            &plain_total,
        );
    }
    if !hidden(BaseStat::Jitter) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                let j = s.avg_jitter();
                if answered(s) && j > 0.0 {
                    fmt_rtt(j)
                } else {
                    dash.into()
                }
            })
            .collect();
        push_column(
            items,
            "jitter",
            Some(P_JITTER),
            vals,
            None,
            &dim_dash,
            &plain_total,
        );
    }
}

/// loss (unless hidden), then dup and address changes when any target had
/// some.
fn push_delivery_columns(items: &mut Vec<Item>, all: &[SummaryRow], args: &Args, ansi: Ansi) {
    use crate::cli::BaseStat;
    let theme = &args.theme;
    let show_totals = all.len() > 1;
    let total_sent: u64 = all.iter().map(|(s, _, _, _)| s.total_sent).sum();
    let total_drops: u64 = all.iter().map(|(s, _, _, _)| s.drops as u64).sum();
    let total_dups: u64 = all.iter().map(|(s, _, _, _)| s.dups as u64).sum();
    let drop_paint = |v: &str, n: u64| {
        if n > 0 {
            let (r, g, b) = theme.drop_marker;
            ansi.rgb(r, g, b, v)
        } else {
            ansi.dim(v)
        }
    };
    if !args.hidden_base_stats.contains(&BaseStat::Drops) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| count_pct(s.drops as u64, s.total_sent))
            .collect();
        push_column(
            items,
            "loss",
            None,
            vals,
            show_totals.then(|| count_pct(total_drops, total_sent)),
            &|i, v| drop_paint(v, all[i].0.drops as u64),
            &|v| drop_paint(v, total_drops),
        );
    }
    if all.iter().any(|(s, _, _, _)| s.dups > 0) {
        let dup_paint = |v: &str, n: u64| {
            if n > 0 {
                ansi.color(theme.rtt_warn, v)
            } else {
                ansi.dim(v)
            }
        };
        let vals = all
            .iter()
            .map(|(s, _, _, _)| count_pct(s.dups as u64, s.total_sent))
            .collect();
        push_column(
            items,
            "dup",
            Some(P_DUP),
            vals,
            show_totals.then(|| count_pct(total_dups, total_sent)),
            &|i, v| dup_paint(v, all[i].0.dups as u64),
            &|v| dup_paint(v, total_dups),
        );
    }
    if all.iter().any(|(s, _, _, _)| s.ip_changes > 0) {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| {
                if s.ip_changes > 0 {
                    s.ip_changes.to_string()
                } else {
                    "-".into()
                }
            })
            .collect();
        push_column(
            items,
            "changes",
            Some(P_CHANGES),
            vals,
            None,
            &|i, v| {
                if all[i].0.ip_changes > 0 {
                    ansi.color(theme.ip_change, v)
                } else {
                    ansi.dim(v)
                }
            },
            &plain_total,
        );
    }
}

/// The number columns that are on (p95 by default), in `--columns` order.
fn push_extra_columns(items: &mut Vec<Item>, all: &[SummaryRow], args: &Args, ansi: Ansi) {
    let dim_dash = |_: usize, v: &str| {
        if is_dash(v) {
            ansi.dim(v)
        } else {
            v.to_string()
        }
    };
    let mut extra_rank = 0u32;
    for stat in &args.extra_stats {
        let Some((label, val)) = extra_stat_value(stat) else {
            // Widgets, live-only text and ages: nothing to tabulate after the run.
            continue;
        };
        let vals = all.iter().map(|(s, _, _, _)| val(s)).collect();
        push_column(
            items,
            label,
            Some(P_EXTRA + extra_rank),
            vals,
            None,
            &dim_dash,
            &plain_total,
        );
        extra_rank += 1;
    }
}

/// A number column's label and its whole-run value for one target, or None
/// for columns with nothing to tabulate after the run.
#[allow(clippy::type_complexity)]
fn extra_stat_value(
    stat: &crate::cli::ExtraStat,
) -> Option<(&'static str, &'static dyn Fn(&TargetState) -> String)> {
    use crate::cli::ExtraStat;
    use crate::ui::{fmt_cv, fmt_jitpct, fmt_rtt};
    Some(match stat {
        ExtraStat::Mtr => ("mtr", &|s: &TargetState| {
            s.life_mtr().map_or_else(
                || {
                    if s.total_sent > 0 && !answered(s) {
                        "\u{221e}".to_string()
                    } else {
                        SUMMARY_DASH.to_string()
                    }
                },
                fmt_rtt,
            )
        }),
        ExtraStat::Std => ("std", &|s: &TargetState| {
            if answered(s) {
                fmt_rtt(s.life_stddev())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::P01 => ("p01", &|s: &TargetState| {
            if s.has_life_rtts() {
                fmt_rtt(s.life_p01())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::P10 => ("p10", &|s: &TargetState| {
            if s.has_life_rtts() {
                fmt_rtt(s.life_p10())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::P50 => ("p50", &|s: &TargetState| {
            if s.has_life_rtts() {
                fmt_rtt(s.life_median())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::P95 => ("p95", &|s: &TargetState| {
            if s.has_life_rtts() {
                fmt_rtt(s.life_p95())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::P99 => ("p99", &|s: &TargetState| {
            if s.has_life_rtts() {
                fmt_rtt(s.life_p99())
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::Cv => ("cv", &|s: &TargetState| {
            let cv = s.life_cv();
            if cv > 0.0 {
                fmt_cv(cv)
            } else {
                SUMMARY_DASH.into()
            }
        }),
        ExtraStat::Jitpct => ("jitpct", &|s: &TargetState| fmt_jitpct(s.life_jitter_pct())),
        ExtraStat::Srtt => ("srtt", &|s: &TargetState| {
            if s.srtt > 0.0 {
                fmt_rtt(s.srtt)
            } else {
                SUMMARY_DASH.into()
            }
        }),
        _ => return None,
    })
}

/// sent and received.
fn push_count_columns(items: &mut Vec<Item>, all: &[SummaryRow], args: &Args, ansi: Ansi) {
    let show_totals = all.len() > 1;
    let total_sent: u64 = all.iter().map(|(s, _, _, _)| s.total_sent).sum();
    let total_drops: u64 = all.iter().map(|(s, _, _, _)| s.drops as u64).sum();
    let plain = |_: usize, v: &str| v.to_string();
    {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| fmt_thousands(s.total_sent))
            .collect();
        push_column(
            items,
            "sent",
            Some(P_SENT),
            vals,
            show_totals.then(|| fmt_thousands(total_sent)),
            &plain,
            &plain_total,
        );
    }
    {
        let vals = all
            .iter()
            .map(|(s, _, _, _)| fmt_thousands(s.total_sent.saturating_sub(s.drops as u64)))
            .collect();
        let none_back = |s: &TargetState| s.total_sent > 0 && s.drops as u64 == s.total_sent;
        push_column(
            items,
            "received",
            Some(P_RECV),
            vals,
            show_totals.then(|| fmt_thousands(total_sent.saturating_sub(total_drops))),
            &|i, v| {
                if none_back(all[i].0) {
                    let (r, g, b) = args.theme.drop_marker;
                    ansi.rgb(r, g, b, v)
                } else {
                    v.to_string()
                }
            },
            &plain_total,
        );
    }
}

/// Widths of the summary's identity columns: mode, name, address and port,
/// and the "[deleted]" status.
struct SummaryIdent {
    show_mode: bool,
    type_w: usize,
    full_label_w: usize,
    show_port: bool,
    port_w: usize,
    addr_w: usize,
    del_w: usize,
}

const DEL_TAG: &str = "  [deleted]";

impl SummaryIdent {
    fn new(all: &[SummaryRow], args: &Args, any_deleted: bool) -> Self {
        let protos: Vec<String> = all
            .iter()
            .map(|(_, m, _, _)| m.split(':').next().unwrap_or(m).to_string())
            .collect();
        let show_mode = crate::ui::mode_badge_visible(args.column_vis.mode, &protos);
        let type_w = if show_mode {
            protos
                .iter()
                .map(|p| p.len())
                .max()
                .unwrap_or(0)
                .max("mode".len())
        } else {
            0
        };
        let full_label_w = all
            .iter()
            .map(|(s, _, _, _)| summary_label(s).chars().count())
            .max()
            .unwrap_or(0)
            .max("name".len());
        let show_port = all.iter().any(|(_, m, _, _)| m.contains(':'));
        let port_w = if show_port {
            all.iter()
                .map(|(_, m, _, _)| m.find(':').map_or(0, |i| m[i + 1..].len()))
                .max()
                .unwrap_or(0)
                .max("port".len())
        } else {
            0
        };
        let addr_w = all
            .iter()
            .filter(|(_, m, _, _)| *m != "exec")
            .map(|(s, _, _, _)| summary_addr(s).len())
            .max()
            .unwrap_or(0)
            .max("addr".len());
        let del_w = if any_deleted { DEL_TAG.len() } else { 0 };
        SummaryIdent {
            show_mode,
            type_w,
            full_label_w,
            show_port,
            port_w,
            addr_w,
            del_w,
        }
    }

    /// Width of the identity columns with the name `label_w` wide.
    fn width(&self, label_w: usize, addr_on: bool) -> usize {
        2 + if self.show_mode { self.type_w + 2 } else { 0 }
            + label_w
            + if addr_on {
                2 + self.addr_w + if self.show_port { 2 + self.port_w } else { 0 }
            } else {
                0
            }
    }
}

/// A target's name without the " (ip)" suffix a resolved hostname carries.
fn summary_label(s: &TargetState) -> String {
    if !s.custom_label {
        if let Some(i) = s.label.rfind(" (") {
            return s.label[..i].to_string();
        }
    }
    s.label.clone()
}

fn summary_addr(s: &TargetState) -> String {
    s.current_ip.map(|ip| ip.to_string()).unwrap_or_default()
}

/// The fitted summary table, ready to print line by line.
struct SummaryTable<'a> {
    all: &'a [SummaryRow<'a>],
    items: &'a [Item],
    /// The stat columns kept.
    group: &'a [usize],
    ident: &'a SummaryIdent,
    label_width: usize,
    addr_on: bool,
    args: &'a Args,
    ansi: Ansi,
}

impl SummaryTable<'_> {
    fn ell(&self) -> &'static str {
        if self.args.ascii {
            "..."
        } else {
            "\u{2026}"
        }
    }

    /// The column labels (printed dim).
    fn header(&self) -> String {
        let (ident, items) = (self.ident, self.items);
        let mut header = String::from("  ");
        if ident.show_mode {
            header.push_str(&format!("{:<tw$}  ", "mode", tw = ident.type_w));
        }
        header.push_str(&format!("{:<lw$}", "name", lw = self.label_width));
        if self.addr_on {
            header.push_str(&format!("  {:>aw$}", "addr", aw = ident.addr_w));
            if ident.show_port {
                header.push_str(&format!("  {:>pw$}", "port", pw = ident.port_w));
            }
        }
        if !self.group.is_empty() {
            header.push_str("  ");
            header.push_str(&render_group(items, self.group, &|gi, si| {
                format!("{:>w$}", items[gi].labels[si], w = items[gi].widths[si])
            }));
        }
        if ident.del_w > 0 {
            header.push_str("  status");
        }
        header
    }

    /// One target's line.
    fn row(&self, row_idx: usize) -> String {
        let (ident, items, ansi) = (self.ident, self.items, self.ansi);
        let (s, mode, was_deleted, exec_cmd) = self.all[row_idx];
        let ell = self.ell();
        let ell_w = ell.chars().count();
        let (mode_proto, mode_port) = mode.split_once(':').unwrap_or((mode, ""));
        let mut line = String::from("  ");
        if ident.show_mode {
            line.push_str(&self.fmt_type(mode_proto));
            line.push_str("  ");
        }
        let (label_str, label_vis) = self.fmt_label(s);
        line.push_str(&ansi.bold_color(self.ident_color(row_idx), &label_str));
        line.push_str(&" ".repeat(self.label_width.saturating_sub(label_vis)));
        if self.addr_on {
            if mode_proto == "exec" {
                // exec rows show the command across the address and port columns.
                let merge_w = ident.addr_w + if ident.show_port { 2 + ident.port_w } else { 0 };
                let chars: Vec<char> = exec_cmd.chars().collect();
                let shown = if chars.len() <= merge_w {
                    format!("{:<merge_w$}", exec_cmd)
                } else {
                    format!(
                        "{}{}",
                        chars[..merge_w.saturating_sub(ell_w)]
                            .iter()
                            .collect::<String>(),
                        ell
                    )
                };
                line.push_str(&format!("  {}", ansi.dim(&shown)));
            } else {
                line.push_str(&format!(
                    "  {}",
                    ansi.dim(&format!("{:>aw$}", summary_addr(s), aw = ident.addr_w))
                ));
                if ident.show_port {
                    line.push_str(&format!("  {:>pw$}", mode_port, pw = ident.port_w));
                }
            }
        }
        if !self.group.is_empty() {
            line.push_str("  ");
            line.push_str(&render_group(items, self.group, &|gi, si| {
                items[gi].cells[si][row_idx].clone()
            }));
        }
        if was_deleted {
            line.push_str(&ansi.dim(DEL_TAG));
        }
        line
    }

    /// The totals line (before trimming).
    fn totals(&self) -> String {
        let (ident, items) = (self.ident, self.items);
        let mut trow = String::from("  ");
        if ident.show_mode {
            trow.push_str(&" ".repeat(ident.type_w + 2));
        }
        trow.push_str(&self.ansi.bold("totals"));
        trow.push_str(&" ".repeat(self.label_width.saturating_sub("totals".len())));
        if self.addr_on {
            trow.push_str(
                &" ".repeat(2 + ident.addr_w + if ident.show_port { 2 + ident.port_w } else { 0 }),
            );
        }
        if !self.group.is_empty() {
            trow.push_str("  ");
            trow.push_str(&render_group(items, self.group, &|gi, si| {
                items[gi].totals[si]
                    .clone()
                    .unwrap_or_else(|| " ".repeat(items[gi].widths[si]))
            }));
        }
        trow
    }

    /// The name, cut with an ellipsis to the name column, and its width.
    fn fmt_label(&self, s: &TargetState) -> (String, usize) {
        let ell = self.ell();
        let l = summary_label(s);
        let n = l.chars().count();
        if n > self.label_width {
            let cut: String = l
                .chars()
                .take(self.label_width.saturating_sub(ell.chars().count()))
                .collect();
            (format!("{}{}", cut, ell), self.label_width)
        } else {
            (l, n)
        }
    }

    /// Per-target identity color for the name column - matches the live stats
    /// view: a cycling palette color per target when multiple targets are
    /// shown, or the single-target hostname color otherwise.
    fn ident_color(&self, idx: usize) -> ratatui::style::Color {
        let theme = &self.args.theme;
        if self.all.len() > 1 {
            let (r, g, b) = theme.target_color(idx);
            ratatui::style::Color::Rgb(r, g, b)
        } else {
            theme.hostname
        }
    }

    /// A protocol mode padded to the mode column and colored with the theme's
    /// mode colors - matches the live stats view's mode badge
    /// (`Style::default().fg(mode_color).add_modifier(Modifier::DIM)`).
    fn fmt_type(&self, proto: &str) -> String {
        let theme = &self.args.theme;
        let padded = format!("{:<width$}", proto, width = self.ident.type_w);
        if self.ansi.0 {
            return padded;
        }
        let (r, g, b) = match proto {
            "icmp" => theme.mode_icmp,
            "udp" => theme.mode_udp,
            "tcp" => theme.mode_tcp,
            "http" => theme.mode_http,
            "https" => theme.mode_https,
            "dns" => theme.mode_dns,
            "tls" => theme.mode_tls,
            _ => theme.mode_other,
        };
        format!("\x1b[2;38;2;{};{};{}m{}\x1b[0m", r, g, b, padded)
    }
}

/// The note naming the columns that didn't fit, pointing to `more_cmd` (or
/// suggesting a wider terminal), wrapped to `term_w`.
fn print_left_out(left_out: &[&str], more_cmd: Option<&str>, term_w: usize, ansi: Ansi) {
    // The command stays on one line (non-breaking spaces while wrapping)
    // and stands out from the dim note around it.
    let cmd_token = more_cmd.map(|c| c.replace(' ', "\u{a0}"));
    let note = match &cmd_token {
        Some(t) => format!(
            "left out to fit: {}. To see everything, run {}",
            left_out.join(", "),
            t
        ),
        None => format!(
            "left out to fit: {} (widen the terminal to see them)",
            left_out.join(", ")
        ),
    };
    for (i, l) in wrap_words(&note, term_w.saturating_sub(4))
        .iter()
        .enumerate()
    {
        let styled = match (&cmd_token, more_cmd) {
            (Some(t), Some(cmd)) if l.contains(t.as_str()) => {
                let (before, after) = l.split_once(t.as_str()).unwrap_or((l, ""));
                format!("{}{}{}", ansi.dim(before), ansi.bold(cmd), ansi.dim(after))
            }
            _ => ansi.dim(l),
        };
        println!("{}{}", if i == 0 { "  " } else { "    " }, styled);
    }
}

/// Split `text` into lines of at most `width` columns at spaces (a word
/// longer than `width` gets a line of its own).
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= width.max(1) => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Width the exit summary fits to: the terminal's, or `None` (no fitting,
/// full width) when stdout isn't a terminal - piped or redirected output, e.g.
/// `vlat --summary > file`, gets every column.
pub(super) fn summary_width() -> Option<usize> {
    use std::io::IsTerminal;
    if !io::stdout().is_terminal() {
        return None;
    }
    terminal::size().ok().map(|(w, _)| w as usize)
}

/// How the multi-target summary table fits the terminal (see `fit_summary_columns`).
#[derive(Debug, PartialEq)]
struct SummaryFit {
    /// Per stat column: still shown.
    keep: Vec<bool>,
    /// Name column width (shortened with an ellipsis if below the longest name).
    label_w: usize,
    /// Address (and port) columns still shown.
    addr_on: bool,
}

/// Width of the kept stat columns, two-space gaps between them.
fn summary_stats_width(widths: &[usize], keep: &[bool]) -> usize {
    let kept: Vec<usize> = widths
        .iter()
        .zip(keep)
        .filter(|(_, &k)| k)
        .map(|(&w, _)| w)
        .collect();
    kept.iter().sum::<usize>() + 2 * kept.len().saturating_sub(1)
}

/// Fit the summary table to `term_w` without ever wrapping a row: drop stat
/// columns by priority (highest `prios` first; `None` never drops), then
/// shorten names to 8 columns, then drop the address, then shorten names to 4.
/// `ident_w(label_w, addr_on)` is the identity columns' width; `extra_w` the
/// trailing `[deleted]` tag's. Past all that, the row just runs long.
fn fit_summary_columns(
    term_w: usize,
    widths: &[usize],
    prios: &[Option<u32>],
    extra_w: usize,
    full_label_w: usize,
    ident_w: &dyn Fn(usize, bool) -> usize,
) -> SummaryFit {
    let mut fit = SummaryFit {
        keep: vec![true; widths.len()],
        label_w: full_label_w,
        addr_on: true,
    };
    let width = |f: &SummaryFit| {
        let stats = if f.keep.iter().any(|&k| k) {
            2 + summary_stats_width(widths, &f.keep)
        } else {
            0
        };
        ident_w(f.label_w, f.addr_on) + stats + extra_w
    };
    if term_w == usize::MAX {
        return fit;
    }
    while width(&fit) > term_w {
        let next = (0..widths.len())
            .filter(|&i| fit.keep[i])
            .filter_map(|i| prios[i].map(|p| (p, i)))
            .max();
        match next {
            Some((_, i)) => fit.keep[i] = false,
            None => break,
        }
    }
    let shorten = |f: &mut SummaryFit, floor: usize| {
        let over = width(f).saturating_sub(term_w);
        f.label_w = f.label_w.saturating_sub(over).max(floor.min(full_label_w));
    };
    if width(&fit) > term_w {
        shorten(&mut fit, 8);
    }
    if width(&fit) > term_w {
        fit.addr_on = false;
        fit.label_w = full_label_w;
        shorten(&mut fit, 8);
    }
    if width(&fit) > term_w {
        shorten(&mut fit, 4);
    }
    fit
}

#[cfg(test)]
mod summary_fit_tests {
    use super::*;

    // Identity: 2 + label + (2 + 12 addr when shown).
    fn ident(label_w: usize, addr_on: bool) -> usize {
        2 + label_w + if addr_on { 14 } else { 0 }
    }
    // avg(never), range(10), loss(never), p95(100), p99(101), sent(30), received(40)
    const W: [usize; 7] = [5, 7, 9, 5, 5, 4, 8];
    const P: [Option<u32>; 7] = [
        None,
        Some(10),
        None,
        Some(100),
        Some(101),
        Some(30),
        Some(40),
    ];

    fn fit(term_w: usize) -> SummaryFit {
        fit_summary_columns(term_w, &W, &P, 0, 12, &ident)
    }
    fn full_w() -> usize {
        ident(12, true) + 2 + summary_stats_width(&W, &[true; 7])
    }

    #[test]
    fn everything_fits_wide_enough() {
        let f = fit(full_w());
        assert_eq!(
            f,
            SummaryFit {
                keep: vec![true; 7],
                label_w: 12,
                addr_on: true
            }
        );
        // Not a terminal: no fitting at all.
        assert_eq!(
            fit_summary_columns(usize::MAX, &W, &P, 0, 12, &ident).keep,
            vec![true; 7]
        );
    }

    #[test]
    fn drops_extras_right_to_left_then_received_sent_range() {
        assert_eq!(
            fit(full_w() - 1).keep,
            vec![true, true, true, true, false, true, true],
            "p99 first"
        );
        assert_eq!(
            fit(full_w() - 8).keep,
            vec![true, true, true, false, false, true, true],
            "then p95"
        );
        assert_eq!(
            fit(full_w() - 15).keep,
            vec![true, true, true, false, false, true, false],
            "then received"
        );
        assert_eq!(
            fit(full_w() - 25).keep,
            vec![true, true, true, false, false, false, false],
            "then sent"
        );
        let f = fit(full_w() - 31);
        assert_eq!(
            f.keep,
            vec![true, false, true, false, false, false, false],
            "then range; avg and loss stay"
        );
        assert_eq!(
            (f.label_w, f.addr_on),
            (12, true),
            "identity untouched while stats could still go"
        );
    }

    #[test]
    fn then_names_then_address_then_names_again() {
        let avg_loss = 2 + 5 + 2 + 9;
        // Names shrink first (to 8)...
        let f = fit(ident(10, true) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (10, true));
        // ...then the address goes (names back to full if that's enough)...
        let f = fit(ident(12, false) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (12, false));
        // ...then names shrink down to 4.
        let f = fit(ident(5, false) + avg_loss);
        assert_eq!((f.label_w, f.addr_on), (5, false));
        assert_eq!(fit(10).label_w, 4, "never below 4");
    }

    #[test]
    fn deleted_tag_counts_toward_the_width() {
        let f = fit_summary_columns(full_w(), &W, &P, 11, 12, &ident);
        assert!(!f.keep[4], "the [deleted] tag needs room too: {f:?}");
    }

    #[test]
    fn note_wraps_at_spaces() {
        assert_eq!(
            wrap_words("left out to fit: p95, sent", 12),
            vec!["left out to", "fit: p95,", "sent"]
        );
        assert_eq!(wrap_words("short", 40), vec!["short"]);
        assert_eq!(
            wrap_words("averyveryverylongword x", 5),
            vec!["averyveryverylongword", "x"]
        );
    }
}

#[cfg(test)]
mod exit_summary_ansi_tests {
    use super::*;
    use ratatui::style::{Color, Modifier, Style};
    use ratatui::text::{Line, Span};

    fn line() -> Line<'static> {
        Line::from(vec![
            Span::raw("sent "),
            Span::styled(
                "9",
                Style::default()
                    .fg(Color::Rgb(255, 0, 0))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ms", Style::default().add_modifier(Modifier::DIM)),
        ])
    }

    #[test]
    fn no_color_is_plain_text() {
        assert_eq!(line_to_ansi(&line(), true), "sent 9 ms");
    }

    #[test]
    fn colors_and_modifiers_become_sgr_and_reset() {
        let s = line_to_ansi(&line(), false);
        assert!(
            s.starts_with("sent "),
            "unstyled spans carry no escapes: {s:?}"
        );
        assert!(s.contains("\x1b[38;2;255;0;0m\x1b[1m9\x1b[0m"), "{s:?}");
        assert!(s.contains("\x1b[2m ms\x1b[0m"), "{s:?}");
    }
}
