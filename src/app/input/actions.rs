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

//! Carrying out what keys ask for.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use super::pickers::metric_idx;
use super::{theme_idx, Action};
use crate::app::defaults::{make_save_defaults_dialog, write_defaults_file};
use crate::app::events::Flow;
use crate::app::screensaver::Screensaver;
use crate::app::sorting::sort_idx;
use crate::app::tui::{inline_height, single_height, term_size};
use crate::app::views::view_idx;
use crate::app::{identity_column_states, mode_label_str, scale, App};
use crate::cli::{sort_extra_stats, BaseStat, OutputFormat, SortMode, ThemeName, EXTRA_STAT_ALL};
use crate::constants::{
    ASCII_NOTICE_SECS, AXIS_NOTICE_SECS, DIALOG_ROWS, DNS_NOTICE_SECS, FREEZE_NOTICE_SECS,
    SORT_NOTICE_SECS, THEME_NOTICE_SECS, VIEW_NOTICE_SECS, WARNING_DISMISS_SECS,
};
use crate::output::{open_csv, open_json, OutputFile};
use crate::session::effective_command;
use crate::ui::dialogs::{self, PickerOutcome};
use crate::ui::{
    auto_scale, compute_col_widths, help_dialog_ideal_height, single_history_avail, AxisField,
    AxisMetric, DialogMode, LogoAnim, HELP_SORTS, HELP_THEMES, HELP_VIEWS,
};

/// Room for the view picker.
const VIEW_PICKER_H: u16 = HELP_VIEWS.len() as u16 + 9;

/// The stat columns that are on by default, in the column dialog's order.
const BASE_STATS: [BaseStat; 4] = [
    BaseStat::Avg,
    BaseStat::Range,
    BaseStat::Jitter,
    BaseStat::Drops,
];

/// When something shown now for `secs` should close.
fn after(secs: u64) -> Instant {
    Instant::now() + Duration::from_secs(secs)
}

impl App {
    /// Do what `action` asks.  Whatever the main menu opens returns to the
    /// menu once it closes, there to carry on.
    pub(super) fn apply(&mut self, action: Action) -> io::Result<Flow> {
        let from_menu = match &self.dialog {
            DialogMode::Help { logo, cursor } => {
                self.menu_cursor = *cursor;
                Some(logo.clone())
            }
            // Closed some other way (a timeout): nothing to return to.
            DialogMode::None => {
                self.menu_return = None;
                None
            }
            _ => None,
        };
        let flow = self.apply_action(action)?;
        match &self.dialog {
            DialogMode::Help { .. } => {}
            DialogMode::None => {
                if let Some(logo) = self.menu_return.take() {
                    self.reopen_help(logo)?;
                }
            }
            // A toast replaces the menu, rather than coming back to it.
            dialog if dialog.is_toast() => {}
            _ => {
                if from_menu.is_some() {
                    self.menu_return = from_menu;
                }
            }
        }
        Ok(flow)
    }

    fn apply_action(&mut self, action: Action) -> io::Result<Flow> {
        match action {
            Action::None => {}
            Action::Close => self.dialog = DialogMode::None,
            Action::Quit => return Ok(Flow::Quit),

            Action::EnterView(id) => self.enter_view_id(id)?,
            Action::EnterViewWithToast(id) => {
                self.enter_view_id(id)?;
                self.show_view_toast();
            }
            Action::PreviewView(id) => self.preview_view(id)?,
            Action::PickView(id) => {
                self.preview_view(id)?;
                self.dialog = DialogMode::None;
            }
            Action::MenuEnterView(id) => {
                self.enter_view_id(id)?;
                // List and single are inline: make room for the menu again.
                self.tui.ensure_dialog_space(self.menu_height())?;
            }

            Action::SetSort(mode) => self.sorting.set_mode(mode, Instant::now()),
            Action::SetSortWithToast(mode) => self.set_sort_with_toast(mode),
            Action::ReverseSort => {
                self.args.reverse_sort = !self.args.reverse_sort;
                self.sorting.run_next_tick(Instant::now());
            }

            Action::PreviewTheme(idx) => self.set_theme(idx),
            Action::SetTheme(idx) => {
                self.set_theme(idx);
                self.args.theme_changed = Some(Instant::now());
            }

            Action::SetScale(outcome) => self.set_scale(outcome),
            Action::SetSpan(outcome) => self.set_span(outcome),
            Action::SetWindow(outcome) => self.set_window(outcome),
            Action::StepScale { .. }
            | Action::StepSpan { .. }
            | Action::MenuStepScale { .. }
            | Action::MenuStepSpan { .. } => self.step_axis(action),
            Action::StepHistory { more } => self.step_history(more)?,

            Action::SetIdentityColumn(idx, on) => self.set_identity_column(idx, on),
            Action::ToggleStatColumn(idx) => self.toggle_stat_column(idx),
            Action::WriteDefaults => self.write_defaults(),
            Action::StartLogging { path, format } => self.start_logging(&path, &format),
            Action::StopLogging => self.stop_logging(),
            Action::ToggleLogging if self.output_file.is_some() => self.stop_logging(),
            Action::ToggleLogging => self.open_filename_input(OutputFormat::Csv)?,

            Action::ToggleColKeys { resize } => self.toggle_col_keys(resize)?,
            Action::ToggleHeaders => self.show_headers = !self.show_headers,
            Action::ToggleAscii => self.toggle_ascii(),
            Action::ToggleFreezeWithToast { make_room } => {
                self.toggle_freeze();
                if make_room {
                    self.tui.ensure_dialog_space(3)?;
                }
                self.dialog = DialogMode::FreezeNotice {
                    dismiss_at: after(FREEZE_NOTICE_SECS),
                    now_frozen: self.frozen,
                };
            }
            Action::RefreshDns => self.refresh_dns(),

            Action::OpenAbout => self.open_about()?,
            Action::OpenAxisPicker => self.open_axis_picker()?,
            Action::OpenColumns => self.open_columns()?,
            Action::OpenExplain { make_room } => {
                if make_room {
                    self.tui.ensure_dialog_space(term_size().1)?;
                }
                self.dialog = DialogMode::Explain { scroll: 0 };
            }
            Action::OpenHelp => self.open_help()?,
            Action::OpenSaveDefaults => self.open_save_defaults()?,
            Action::OpenScalePicker => self.open_scale_picker()?,
            Action::OpenSortPicker => {
                let cursor = sort_idx(self.sorting.mode());
                let dialog = DialogMode::SortPicker { cursor };
                self.open_dialog(HELP_SORTS.len() as u16 + 5, dialog)?;
            }
            Action::OpenSpanPicker => self.open_span_picker()?,
            Action::OpenThemePicker => {
                let cursor = theme_idx(self.args.theme.name);
                let dialog = DialogMode::ThemePicker { cursor };
                self.open_dialog(HELP_THEMES.len() as u16 + 5, dialog)?;
            }
            Action::OpenViewPicker => {
                let cursor = view_idx(self.fullscreen_view);
                self.open_dialog(VIEW_PICKER_H, DialogMode::ViewPicker { cursor })?;
            }
            Action::OpenWindowPicker => {
                let picker = dialogs::WindowPicker::new(self.args.window, self.args.span)
                    .kept(self.shortest_grade_span());
                let dialog = DialogMode::WindowPicker(picker);
                self.open_dialog(dialogs::WINDOW_PICKER_H, dialog)?;
            }
            Action::ToggleFreeze => self.toggle_freeze(),
            Action::OpenFilenameInput(format) => self.open_filename_input(format)?,
        }
        Ok(Flow::Redraw)
    }

    /// How much a lifetime window keeps for every target: the shortest of
    /// their grading spans.
    fn shortest_grade_span(&self) -> u64 {
        let intervals = self.targets.iter().map(|t| t.interval);
        crate::state::grade_span_secs(intervals.min().unwrap_or(self.args.interval))
    }

    // ── Views, sorting and themes ────────────────────────────────────────────

    /// Enter a view with the view picker open over it.
    fn preview_view(&mut self, id: usize) -> io::Result<()> {
        self.enter_view_id(id)?;
        if id == 10 {
            // List and single are inline, so they need to make room for it.
            self.tui.ensure_dialog_space(VIEW_PICKER_H)?;
        }
        Ok(())
    }

    fn show_view_toast(&mut self) {
        self.dialog = DialogMode::ViewNotice {
            dismiss_at: after(VIEW_NOTICE_SECS),
            view: self.fullscreen_view,
        };
    }

    fn set_sort_with_toast(&mut self, mode: SortMode) {
        self.sorting.set_mode(mode, Instant::now());
        self.dialog = DialogMode::SortNotice {
            dismiss_at: after(SORT_NOTICE_SECS),
            sort_mode: mode,
        };
    }

    fn set_theme(&mut self, idx: usize) {
        self.args.theme_name = ThemeName::at_idx(idx);
        self.args.theme = self.args.theme_name.to_theme();
    }

    /// Switch to the next theme.
    pub(super) fn cycle_theme(&mut self) {
        let idx = (theme_idx(self.args.theme.name) + 1) % HELP_THEMES.len();
        self.set_theme(idx);
        self.args.theme_changed = Some(Instant::now());
        // Don't interrupt another dialog.
        if matches!(self.dialog, DialogMode::None) {
            self.show_theme_toast(idx);
        }
    }

    /// Flip ASCII mode, and repaint every cell at once.
    fn toggle_ascii(&mut self) {
        self.args.ascii = !self.args.ascii;
        self.tui.request_repaint();
        self.dialog = DialogMode::AsciiNotice {
            dismiss_at: after(ASCII_NOTICE_SECS),
            now_ascii: self.args.ascii,
        };
    }

    /// Look up every hostname again now, and say so.
    fn refresh_dns(&mut self) {
        let lookup = if self.args.no_dns_refresh {
            dialogs::DnsLookup::Off
        } else {
            let n = self.dns.refresh(true, &self.targets, &mut self.states);
            dialogs::DnsLookup::Hosts(n)
        };
        self.dialog = DialogMode::DnsNotice {
            dismiss_at: after(DNS_NOTICE_SECS),
            lookup,
        };
    }

    fn show_theme_toast(&mut self, idx: usize) {
        self.dialog = DialogMode::ThemeNotice {
            dismiss_at: after(THEME_NOTICE_SECS),
            theme_name: HELP_THEMES[idx],
        };
    }

    // ── Scale, span, window and history ──────────────────────────────────────

    fn set_scale(&mut self, outcome: PickerOutcome<f64>) {
        if let Some(max_range) = outcome.set {
            if self.args.max_range != max_range {
                self.args.max_range = max_range;
                self.scale.user_changed();
            }
        }
        self.close_if(outcome.close);
    }

    fn set_span(&mut self, outcome: PickerOutcome<u64>) {
        if let Some(span) = outcome.set {
            self.args.span = span;
            self.grow_graph_history();
        }
        self.close_if(outcome.close);
    }

    /// The picker only sets this on Enter, as resizing throws samples away.
    fn set_window(&mut self, outcome: PickerOutcome<u64>) {
        if let Some(window) = outcome.set {
            self.args.window = window.unwrap_or(0);
            // The graph span can't outlast the new window.
            let max_span = self.args.max_span_secs();
            self.args.span = self.args.span.map(|s| s.min(max_span));
            self.graph_max_entries = self.args.graph_history_cap();
            for s in &mut self.states {
                s.resize_window(self.args.window, self.graph_max_entries);
            }
            self.scale.jump_next();
            self.sorting
                .set_window(self.args.interval, self.args.window);
        }
        self.close_if(outcome.close);
    }

    fn close_if(&mut self, close: bool) {
        if close {
            self.dialog = DialogMode::None;
        }
    }

    /// Keep enough graph history for the current span.  It never shrinks
    /// here, so trying a shorter span doesn't throw samples away.
    fn grow_graph_history(&mut self) {
        self.graph_max_entries = self.graph_max_entries.max(self.args.graph_history_cap());
    }

    /// Step the chart scale or time axis: from the normal view with a toast
    /// saying what it is now, from the menu without (the menu shows it).
    fn step_axis(&mut self, action: Action) {
        let notice = match action {
            Action::StepScale { up } => self.step_scale(up),
            Action::StepSpan { longer } => self.step_span(longer),
            Action::MenuStepScale { up } => {
                self.step_scale(up);
                return;
            }
            Action::MenuStepSpan { longer } => {
                self.step_span(longer);
                return;
            }
            _ => return,
        };
        self.show_axis_toast(notice);
    }

    fn step_scale(&mut self, up: bool) -> dialogs::AxisNotice {
        let drawn = self.current_scale(&self.states);
        let (changed, notice) = dialogs::step_scale(&mut self.args, drawn, up);
        if changed {
            self.scale.user_changed();
        }
        notice
    }

    fn step_span(&mut self, longer: bool) -> dialogs::AxisNotice {
        let view = self.fullscreen_view;
        let notice = dialogs::step_span(&mut self.args, view, term_size().0, longer);
        self.grow_graph_history();
        notice
    }

    fn show_axis_toast(&mut self, notice: dialogs::AxisNotice) {
        self.dialog = DialogMode::AxisNotice {
            dismiss_at: after(AXIS_NOTICE_SECS),
            notice,
        };
    }

    fn step_history(&mut self, more: bool) -> io::Result<()> {
        let args = &self.args;
        let shown = if self.frozen {
            &self.states_snapshot
        } else {
            &self.states
        };
        let col_widths = compute_col_widths(
            shown,
            args.is_window(),
            &args.single_extra_stats(),
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let (w, h) = term_size();
        let area = Rect::new(0, 0, w, h);
        let max_rows = (single_history_avail(area, shown, args, &col_widths) as u16).max(1);
        self.args.history_rows = if more {
            (self.args.history_rows + 1).min(max_rows)
        } else {
            self.args.history_rows.saturating_sub(1)
        };
        self.request_scale_ruler();
        if self.args.single {
            self.tui
                .resize_inline(single_height(self.args.history_rows))?;
        }
        Ok(())
    }

    // ── Columns, defaults and logging ────────────────────────────────────────

    /// This pins the column on or off; the automatic rule no longer applies.
    fn set_identity_column(&mut self, idx: usize, on: bool) {
        let vis = &mut self.args.column_vis;
        match idx {
            0 => vis.mode = Some(on),
            1 => vis.name = Some(on),
            2 => {
                vis.port = Some(on);
                // The port is part of the mode labels, so rebuild them.
                for (label, target) in self.mode_labels.iter_mut().zip(&self.targets) {
                    *label = mode_label_str(&target.mode, target.port, &self.args);
                }
            }
            3 => vis.addr = Some(on),
            _ => vis.resolve = Some(on),
        }
    }

    fn toggle_stat_column(&mut self, idx: usize) {
        if let Some(stat) = BASE_STATS.get(idx) {
            toggle(&mut self.args.hidden_base_stats, stat);
            return;
        }
        let stat = &EXTRA_STAT_ALL[idx - BASE_STATS.len()];
        // As in `render`: single view shows only with no graph over it.
        let single_shown = self.args.single
            && !self.args.fullscreen
            && !self.fullscreen_all
            && self.fullscreen_target.is_none();
        // Its own switches, so that this doesn't change the other views' columns.
        let own = if single_shown {
            self.args.single_switch(stat)
        } else {
            None
        };
        if let Some(on) = own {
            *on = !*on;
        } else if toggle(&mut self.args.extra_stats, stat) {
            sort_extra_stats(&mut self.args.extra_stats);
        }
    }

    fn write_defaults(&mut self) {
        let DialogMode::SaveDefaults(dialog) = &self.dialog else {
            return;
        };
        let config_path = &dialog.config_path;
        let result = write_defaults_file(Path::new(config_path), &dialog.current, dialog.save);
        let message = match result {
            Ok(()) => format!("defaults saved \u{2014} {}", config_path),
            Err(e) => format!("error saving defaults: {}", e),
        };
        self.dialog = DialogMode::Warning {
            dismiss_at: after(WARNING_DISMISS_SECS),
            message,
        };
    }

    fn start_logging(&mut self, path: &str, format: &OutputFormat) {
        let result = match format {
            OutputFormat::Csv => open_csv(path).map(|w| OutputFile::Csv(Box::new(w))),
            OutputFormat::Json => open_json(path).map(OutputFile::Json),
        };
        match result {
            Ok(file) => {
                crate::logfile::write(&format!("output: logging started to '{}'", path));
                self.output_file = Some(file);
            }
            Err(e) => {
                crate::logfile::write(&format!("output: cannot open file '{}': {}", path, e));
            }
        }
        self.dialog = DialogMode::None;
    }

    fn stop_logging(&mut self) {
        let format = self.output_file.as_ref().map_or("", |f| f.format_name());
        crate::logfile::write(&format!("output: {} logging stopped", format));
        self.output_file = None;
    }

    // ── Other toggles ────────────────────────────────────────────────────────

    fn toggle_col_keys(&mut self, resize: bool) -> io::Result<()> {
        self.show_col_keys = !self.show_col_keys;
        if resize && self.args.list {
            let height = inline_height(self.target_count, self.show_col_keys);
            self.tui.resize_inline(height)?;
        }
        Ok(())
    }

    fn toggle_freeze(&mut self) {
        self.frozen = !self.frozen;
        if self.frozen {
            self.states_snapshot = self.states.clone();
            self.saver_snapshot = self.saver.clone();
        }
    }

    // ── Opening dialogs ──────────────────────────────────────────────────────

    /// Open a dialog, making room for its `height` rows.
    fn open_dialog(&mut self, height: u16, dialog: DialogMode) -> io::Result<()> {
        self.tui.ensure_dialog_space(height)?;
        self.dialog = dialog;
        Ok(())
    }

    fn open_about(&mut self) -> io::Result<()> {
        let command = effective_command(&self.args, &self.runtime_settings());
        let (w, h) = term_size();
        let files = &self.args.input_files;
        let dialog_h =
            dialogs::about_dialog_height(&command, files, w, self.args.ascii, &self.args.theme);
        let needed = dialog_h + LogoAnim::HEIGHT + 1;
        let logo = LogoAnim::new();
        self.open_dialog(needed.min(h), DialogMode::About { logo, command })
    }

    fn open_axis_picker(&mut self) -> io::Result<()> {
        let rows = AxisMetric::ALL.len() as u16;
        if let Some(metric) = self.saver.as_ref().and_then(Screensaver::metric) {
            let cursor = metric_idx(metric);
            return self.open_dialog(rows + 6, DialogMode::MetricPicker { cursor });
        }
        let cursor = match &self.saver {
            Some(Screensaver::Scatter(scatter)) => metric_idx(scatter.x_axis),
            _ => 0,
        };
        let field = AxisField::X;
        self.open_dialog(rows + 9, DialogMode::AxisPicker { cursor, field })
    }

    fn open_columns(&mut self) -> io::Result<()> {
        let height = dialogs::STAT_TOGGLE_DIALOG_H + if self.args.single { 2 } else { 0 };
        let identity =
            identity_column_states(&self.args, &self.states, &self.mode_labels, &self.targets);
        let cursor = 0;
        self.open_dialog(height, DialogMode::StatColumnToggle { cursor, identity })
    }

    fn open_filename_input(&mut self, format: OutputFormat) -> io::Result<()> {
        let input = String::new();
        self.open_dialog(DIALOG_ROWS, DialogMode::FilenameInput { format, input })
    }

    fn open_help(&mut self) -> io::Result<()> {
        self.reopen_help(LogoAnim::new())
    }

    /// Open the main menu on the row last selected, with `logo` above it.
    fn reopen_help(&mut self, logo: LogoAnim) -> io::Result<()> {
        let cursor = self.menu_cursor;
        self.open_dialog(self.menu_height(), DialogMode::Help { logo, cursor })
    }

    /// Rows the main menu wants: with the logo above it, when the terminal
    /// has room for that.
    fn menu_height(&self) -> u16 {
        let height = help_dialog_ideal_height(self.fullscreen_view) + dialogs::MENU_LOGO_ROWS;
        height.min(term_size().1)
    }

    fn open_save_defaults(&mut self) -> io::Result<()> {
        let dialog = make_save_defaults_dialog(
            Some(self.fullscreen_view),
            *self.sorting.mode(),
            self.show_col_keys,
            &self.args,
        );
        self.open_dialog(dialogs::SAVE_DEFAULTS_DIALOG_H, dialog)
    }

    fn open_scale_picker(&mut self) -> io::Result<()> {
        let auto_now = auto_scale(scale::global_p95(&self.states));
        let picker = dialogs::ScalePicker::new(self.args.max_range, auto_now);
        self.open_dialog(dialogs::SCALE_PICKER_H, DialogMode::ScalePicker(picker))
    }

    fn open_span_picker(&mut self) -> io::Result<()> {
        let view = self.fullscreen_view;
        let picker = dialogs::SpanPicker::new(
            self.args.span,
            dialogs::AutoSpan::new(view, &self.args, term_size().0),
            self.args.max_span_secs(),
            self.args.window == 0,
        );
        self.open_dialog(dialogs::SPAN_PICKER_H, DialogMode::SpanPicker(picker))
    }
}

/// Remove `item` if it's in `list`, or add it if not.  Returns whether it was
/// added.
fn toggle<T: Clone + PartialEq>(list: &mut Vec<T>, item: &T) -> bool {
    let add = !list.contains(item);
    if add {
        list.push(item.clone());
    } else {
        list.retain(|i| i != item);
    }
    add
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(app: &mut App, action: Action) {
        assert_eq!(app.apply(action).unwrap(), Flow::Redraw);
    }

    #[test]
    fn freezing_takes_a_new_snapshot_each_time() {
        let mut app = App::for_test(&[], 1);
        for label in ["first", "second"] {
            app.states[0].label = label.to_string();
            apply(&mut app, Action::ToggleFreeze);
            assert!(app.frozen);
            assert_eq!(app.states_snapshot[0].label, label);
            app.states[0].label = "live".to_string();
            apply(&mut app, Action::ToggleFreeze);
            assert!(!app.frozen);
            assert_eq!(app.states_snapshot[0].label, label);
        }
        assert!(matches!(app.dialog, DialogMode::None), "no toast");
    }

    #[test]
    fn spans_only_grow_history_but_windows_can_shrink_it() {
        fn set(value: u64) -> PickerOutcome<u64> {
            PickerOutcome {
                set: Some(Some(value)),
                close: false,
            }
        }
        let mut app = App::for_test(&["--window", "2h"], 1);
        apply(&mut app, Action::SetSpan(set(7200)));
        let long = app.graph_max_entries;
        apply(&mut app, Action::SetSpan(set(60)));
        assert_eq!((app.args.span, app.graph_max_entries), (Some(60), long));

        apply(&mut app, Action::SetSpan(set(7200)));
        let sort_interval = app.sorting.interval();
        apply(&mut app, Action::SetWindow(set(60)));
        assert_eq!((app.args.window, app.args.span), (60, Some(60)));
        assert!(app.graph_max_entries < long);
        assert!(app.sorting.interval() < sort_interval, "sorts more often");
    }

    #[test]
    fn pickers_can_close_without_setting_anything() {
        let mut app = App::for_test(&[], 1);
        let before = app.args.max_range;
        for (close, open) in [(false, true), (true, false)] {
            app.dialog = DialogMode::Explain { scroll: 0 };
            apply(
                &mut app,
                Action::SetScale(PickerOutcome { set: None, close }),
            );
            assert_eq!(!matches!(app.dialog, DialogMode::None), open);
        }
        assert_eq!(app.args.max_range, before);
    }

    #[test]
    fn refreshing_dns_respects_no_dns_refresh() {
        for (flags, resolving) in [(&[][..], true), (&["--no-dns-refresh"][..], false)] {
            // Any lookup is started on this runtime, but never gets to run.
            let rt = tokio::runtime::Builder::new_current_thread();
            let rt = { rt }.build().unwrap();
            let _guard = rt.enter();
            let mut app = App::for_test(flags, 1);
            app.targets[0].hostname = Some("host.invalid".to_string());
            app.targets[0].resolve_interval = 60;
            apply(&mut app, Action::RefreshDns);
            assert_eq!(app.states[0].resolving, resolving, "{flags:?}");
        }
    }

    #[test]
    fn port_column_rebuilds_the_mode_labels() {
        let mut app = App::for_test(&[], 1);
        app.targets[0].port = 8443;
        for (on, label) in [(true, "tcp:8443"), (false, "tcp")] {
            apply(&mut app, Action::SetIdentityColumn(2, on));
            assert_eq!(app.args.column_vis.port, Some(on));
            assert_eq!(app.mode_labels, [label]);
        }
    }

    #[test]
    fn stat_columns_toggle_back_and_forth() {
        let mut app = App::for_test(&[], 1);
        for idx in 0..BASE_STATS.len() + EXTRA_STAT_ALL.len() {
            let columns = |app: &App| {
                let extra = app.args.extra_stats.clone();
                (app.args.hidden_base_stats.clone(), extra)
            };
            let before = columns(&app);
            apply(&mut app, Action::ToggleStatColumn(idx));
            assert!(columns(&app) != before, "{idx}");
            apply(&mut app, Action::ToggleStatColumn(idx));
            let (base, mut extra) = columns(&app);
            let (base_before, mut extra_before) = before;
            sort_extra_stats(&mut extra);
            sort_extra_stats(&mut extra_before);
            assert!(base == base_before && extra == extra_before, "{idx}");
        }
    }

    #[test]
    fn single_view_has_its_own_status_and_p95_columns() {
        use crate::cli::ExtraStat;
        for stat in [ExtraStat::Status, ExtraStat::P95] {
            let idx = EXTRA_STAT_ALL.iter().position(|s| *s == stat).unwrap();
            let action = Action::ToggleStatColumn(BASE_STATS.len() + idx);
            for (single, graph_over_it, own) in [
                (true, false, true),
                (true, true, false),
                (false, false, false),
            ] {
                let mut app = App::for_test(&[], 1);
                app.args.single = single;
                app.fullscreen_target = graph_over_it.then_some(0);
                let shown = |app: &App| app.args.single_extra_stats().contains(&stat);
                let (before, columns) = (shown(&app), app.args.extra_stats.clone());
                apply(&mut app, action.clone());
                assert_eq!(shown(&app) != before, own);
                assert_eq!(app.args.extra_stats == columns, own);
            }
        }
    }

    #[test]
    fn failing_to_start_logging_still_closes_the_dialog() {
        let mut app = App::for_test(&[], 1);
        app.dialog = DialogMode::Explain { scroll: 0 };
        let path = "/nonexistent/dir/log.csv".to_string();
        let format = OutputFormat::Csv;
        apply(&mut app, Action::StartLogging { path, format });
        assert!(app.output_file.is_none());
        assert!(matches!(app.dialog, DialogMode::None));
        apply(&mut app, Action::ToggleLogging);
        assert!(matches!(app.dialog, DialogMode::FilenameInput { .. }));
    }

    #[test]
    fn axis_picker_depends_on_the_view() {
        use crate::cli::ViewMode::{Radar, Scatter};
        for view in [Radar, Scatter] {
            let mut app = App::for_test(&[], 1);
            app.saver = Screensaver::new(view, &app.states, &app.args, (80, 24));
            apply(&mut app, Action::OpenAxisPicker);
            match app.dialog {
                DialogMode::MetricPicker { .. } => assert!(view == Radar),
                DialogMode::AxisPicker { .. } => assert!(view == Scatter),
                _ => panic!("{view:?}"),
            }
        }
    }
}
