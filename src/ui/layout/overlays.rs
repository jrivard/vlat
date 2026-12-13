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

//! The dialogs, notices and "terminal too small" screen drawn over a view.

use crate::cli::{Args, ExtraStat, SortMode, ViewMode};
use crate::state::TargetState;
use crate::ui::ViewCtx;
use crate::ui::{
    compute_no_data,
    dialogs::{
        draw_about_dialog, draw_explain_dialog, draw_filename_dialog, draw_freeze_notice_dialog,
        draw_frozen_notice, draw_help_dialog, draw_save_defaults_dialog, draw_sort_notice_dialog,
        draw_sort_picker_dialog, draw_stat_column_toggle_dialog, draw_theme_notice_dialog,
        draw_theme_picker_dialog, draw_view_notice_dialog, draw_view_picker_dialog,
        draw_warning_dialog, DialogMode, HelpDialog,
    },
};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

/// What the dialogs drawn over a view need to know about it.
pub struct DialogCtx<'a> {
    pub args: &'a Args,
    pub dialog: &'a DialogMode,
    pub frozen: bool,
    pub sort_mode: &'a SortMode,
    pub tick: u64,
    pub is_logging: bool,
    /// The view, as the help and column dialogs know it.
    pub view: ViewMode,
    pub target_count: usize,
    /// Columns the view had no room for.
    pub space_hidden: u32,
    /// Columns hidden for having no data yet.
    pub no_data: u32,
    pub show_col_keys: bool,
    pub show_headers: bool,
}

impl<'a> DialogCtx<'a> {
    /// The dialog context for `view` showing `states`, as `ctx` has it.
    pub fn for_view(
        ctx: &ViewCtx<'a>,
        states: &[TargetState],
        view: ViewMode,
        space_hidden: u32,
    ) -> Self {
        let args = ctx.args;
        DialogCtx {
            args,
            dialog: ctx.dialog,
            frozen: ctx.frozen,
            sort_mode: ctx.sort_mode,
            tick: ctx.tick,
            is_logging: !ctx.log_fmt.is_empty(),
            view,
            target_count: states.len(),
            space_hidden,
            no_data: compute_no_data(states, &args.extra_stats, &args.hidden_base_stats),
            show_col_keys: ctx.show_col_keys,
            show_headers: ctx.show_headers,
        }
    }
}

/// Helper to render floating dialogs (warning, help, explain, filename, freeze notice).
pub fn render_dialogs(f: &mut Frame, area: Rect, dc: &DialogCtx) {
    let &DialogCtx {
        args,
        dialog,
        frozen,
        tick,
        target_count,
        ..
    } = dc;
    match dialog {
        DialogMode::None => {}
        DialogMode::Warning { .. }
        | DialogMode::FreezeNotice { .. }
        | DialogMode::SortNotice { .. }
        | DialogMode::AxisNotice { .. }
        | DialogMode::ThemeNotice { .. }
        | DialogMode::ViewNotice { .. }
        | DialogMode::AsciiNotice { .. }
        | DialogMode::DnsNotice { .. } => render_notice(f, area, args, dialog),
        DialogMode::Help { .. } => render_help(f, area, dc),
        DialogMode::Explain { scroll } => {
            draw_explain_dialog(f, area, *scroll, args.ascii, &args.theme);
        }
        DialogMode::About { logo, command } => {
            draw_about_dialog(
                f,
                area,
                logo,
                command,
                &args.input_files,
                args.ascii,
                &args.theme,
            );
        }
        DialogMode::FilenameInput { format, input } => {
            draw_filename_dialog(f, area, format, input, &args.theme);
        }
        DialogMode::WindowPicker(p) => {
            crate::ui::dialogs::draw_window_picker_dialog(f, area, args.ascii, &args.theme, p);
        }
        DialogMode::ScalePicker(p) => {
            crate::ui::dialogs::draw_scale_picker_dialog(f, area, args.ascii, &args.theme, p);
        }
        DialogMode::SpanPicker(p) => {
            crate::ui::dialogs::draw_span_picker_dialog(f, area, args.ascii, &args.theme, p);
        }
        DialogMode::SaveDefaults(d) => {
            draw_save_defaults_dialog(f, area, args.ascii, &args.theme, d);
        }
        DialogMode::StatColumnToggle { cursor, identity } => {
            render_stat_toggle(f, area, dc, *cursor, identity);
        }
        DialogMode::SortPicker { cursor, .. } => {
            draw_sort_picker_dialog(f, area, args.ascii, &args.theme, *cursor, args.reverse_sort);
        }
        DialogMode::ThemePicker { cursor, .. } => {
            draw_theme_picker_dialog(f, area, args.ascii, &args.theme, *cursor);
        }
        DialogMode::ViewPicker { cursor, .. } => {
            draw_view_picker_dialog(f, area, args.ascii, &args.theme, *cursor, target_count);
        }
        // The scatter view draws this one itself (it needs live ScatterState,
        // which this shared helper doesn't have access to) - unreachable from
        // every other view, kept only for exhaustiveness.
        DialogMode::AxisPicker { .. } => {}
        // Likewise the worm/radar metric picker needs live WormState /
        // RadarState and draws itself - unreachable from every other view,
        // kept only for exhaustiveness.
        DialogMode::MetricPicker { .. } => {}
    }
    if frozen {
        draw_frozen_notice(f, area, args.ascii, &args.theme, tick);
    }
}

/// The auto-dismissing notices, with their countdowns.
fn render_notice(f: &mut Frame, area: Rect, args: &Args, dialog: &DialogMode) {
    match dialog {
        DialogMode::Warning {
            message,
            dismiss_at,
        } => {
            let secs_left = secs_left(dismiss_at);
            draw_warning_dialog(f, area, message, secs_left, args.ascii, &args.theme);
        }
        DialogMode::FreezeNotice {
            dismiss_at,
            now_frozen,
        } => {
            let secs_left = secs_left(dismiss_at);
            draw_freeze_notice_dialog(f, area, args.ascii, &args.theme, *now_frozen, secs_left);
        }
        DialogMode::SortNotice {
            dismiss_at,
            sort_mode: mode,
        } => {
            let secs_left = secs_left(dismiss_at);
            draw_sort_notice_dialog(f, area, args.ascii, &args.theme, mode, secs_left);
        }
        DialogMode::AxisNotice { dismiss_at, notice } => {
            let secs_left = secs_left(dismiss_at);
            crate::ui::dialogs::draw_axis_notice_dialog(f, area, &args.theme, notice, secs_left);
        }
        DialogMode::ThemeNotice {
            dismiss_at,
            theme_name,
        } => {
            let secs_left = secs_left(dismiss_at);
            draw_theme_notice_dialog(f, area, args.ascii, &args.theme, theme_name, secs_left);
        }
        DialogMode::AsciiNotice {
            dismiss_at,
            now_ascii,
        } => {
            let secs_left = secs_left(dismiss_at);
            crate::ui::dialogs::draw_ascii_notice_dialog(
                f,
                area,
                &args.theme,
                *now_ascii,
                secs_left,
            );
        }
        DialogMode::ViewNotice { dismiss_at, view } => {
            let secs_left = secs_left(dismiss_at);
            draw_view_notice_dialog(f, area, args.ascii, &args.theme, *view, secs_left);
        }
        DialogMode::DnsNotice { dismiss_at, lookup } => {
            let secs_left = secs_left(dismiss_at);
            crate::ui::dialogs::draw_dns_notice_dialog(
                f,
                area,
                args.ascii,
                &args.theme,
                *lookup,
                secs_left,
            );
        }
        _ => {}
    }
}

/// Seconds until an auto-dismissing dialog closes.
fn secs_left(dismiss_at: &crate::time::Instant) -> u64 {
    dismiss_at
        .saturating_duration_since(crate::time::Instant::now())
        .as_secs()
}

fn render_help(f: &mut Frame, area: Rect, dc: &DialogCtx) {
    let &DialogCtx {
        args,
        dialog,
        frozen,
        sort_mode,
        is_logging,
        view: current_view,
        target_count,
        show_col_keys,
        show_headers,
        ..
    } = dc;
    let DialogMode::Help { logo, cursor } = dialog else {
        return;
    };
    let help = HelpDialog {
        logo,
        cursor: *cursor,
        view: current_view,
        sort_name: (target_count > 1).then(|| sort_mode.as_str()),
        frozen,
        window_secs: args.window,
        is_logging,
        show_col_keys,
        show_headers,
        max_range: args.max_range,
        span_secs: args.span,
    };
    draw_help_dialog(f, area, args.ascii, &args.theme, &help);
}

/// The column toggle dialog; the single view's 'status' row reflects its own
/// flag, not the list column.
fn render_stat_toggle(
    f: &mut Frame,
    area: Rect,
    dc: &DialogCtx,
    cursor: usize,
    identity: &[bool; 5],
) {
    let &DialogCtx {
        args,
        view: current_view,
        space_hidden,
        no_data,
        show_headers,
        ..
    } = dc;
    // The single view's 'status' row reflects its own flag, not the list column.
    let single_extra: Vec<ExtraStat>;
    let extra_stats: &[ExtraStat] = if current_view == ViewMode::Single {
        single_extra = args
            .extra_stats
            .iter()
            .filter(|s| **s != ExtraStat::Status)
            .cloned()
            .chain(args.single_status.then_some(ExtraStat::Status))
            .collect();
        &single_extra
    } else {
        &args.extra_stats
    };
    let on = crate::ui::dialogs::ColumnsOn {
        identity,
        extra_stats,
        hidden_base: &args.hidden_base_stats,
    };
    let hidden = crate::ui::dialogs::ColumnsHidden {
        space: space_hidden,
        no_data,
        not_in_view: crate::ui::dialogs::stat_toggles_not_in_view(current_view),
        by_headers: crate::ui::dialogs::columns_hidden_by_headers(current_view, show_headers),
    };
    draw_stat_column_toggle_dialog(f, area, cursor, &on, hidden, args.ascii, &args.theme);
}

/// The dialog (if any) and freeze notice over a full-screen view, with
/// `space_hidden` columns the view had no room for.
pub fn render_view_dialogs(
    frame: &mut Frame,
    states: &[TargetState],
    ctx: &ViewCtx,
    view: ViewMode,
    space_hidden: u32,
) {
    let dc = DialogCtx::for_view(ctx, states, view, space_hidden);
    render_dialogs(frame, frame.area(), &dc);
}

/// Draws the "terminal too small" notice when the frame is smaller than
/// `view` needs for `n` targets (with column keys and headers as given), and
/// says whether it did.
pub fn too_small_for(
    f: &mut Frame,
    view: ViewMode,
    n: usize,
    (show_col_keys, show_headers): (bool, bool),
    mode_labels: &[String],
    ctx: &ViewCtx,
) -> bool {
    let args = ctx.args;
    let area = f.area();
    let (min_w, min_h) = crate::ui::min_size(
        view,
        n,
        show_col_keys,
        show_headers,
        ctx.col_widths,
        mode_labels,
        args.column_vis.mode,
    );
    let small = area.width < min_w || area.height < min_h;
    if small {
        draw_too_small(f, area.width, area.height, min_w, min_h, &args.theme);
    }
    small
}

/// Full-screen "terminal too small" replacement overlay — btop-style.
/// Fills the frame with the background colour and shows a centered box with
/// the current vs. needed dimensions, highlighting whichever axis is too small.
pub fn draw_too_small(
    f: &mut Frame,
    curr_w: u16,
    curr_h: u16,
    min_w: u16,
    min_h: u16,
    theme: &crate::ui::Theme,
) {
    use ratatui::widgets::{Block, Clear};
    let area = f.area();

    // Clear / fill background
    f.render_widget(Clear, area);
    f.render_widget(
        Block::default().style(Style::default().bg(Color::Black)),
        area,
    );

    let warn = Style::default()
        .fg(theme.rtt_warn)
        .add_modifier(Modifier::BOLD);
    let ok = Style::default().fg(theme.rtt_good);
    let plain = Style::default().fg(Color::Gray);
    let title = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);

    let w_ok = curr_w >= min_w;
    let h_ok = curr_h >= min_h;

    // Build the lines of the centered message
    let lines: Vec<Line> = vec![
        Line::from(Span::styled("Terminal size too small", title)),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Current:  ", plain),
            Span::styled(format!("{}", curr_w), if w_ok { ok } else { warn }),
            Span::styled(" × ", plain),
            Span::styled(format!("{}", curr_h), if h_ok { ok } else { warn }),
        ]),
        Line::from(vec![
            Span::styled("  Needed:   ", plain),
            Span::styled(format!("{}", min_w), if w_ok { ok } else { warn }),
            Span::styled(" × ", plain),
            Span::styled(format!("{}", min_h), if h_ok { ok } else { warn }),
        ]),
        Line::from(""),
        Line::from(Span::styled("  Resize the terminal to continue.", plain)),
        Line::from(vec![
            Span::styled("  h", title),
            Span::styled(" help   ", plain),
            Span::styled("q", title),
            Span::styled(" quit", plain),
        ]),
    ];

    // Find the widest line (in characters) to center the block
    let box_w: u16 = lines
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum::<usize>()
        })
        .max()
        .unwrap_or(40) as u16
        + 4;

    let box_h: u16 = lines.len() as u16 + 2;

    let x = area.x + area.width.saturating_sub(box_w) / 2;
    let y = area.y + area.height.saturating_sub(box_h) / 2;
    let msg_area = Rect::new(x, y, box_w.min(area.width), box_h.min(area.height));

    let para = Paragraph::new(lines)
        .block(
            Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .style(Style::default().bg(Color::Black));
    f.render_widget(para, msg_area);
}
