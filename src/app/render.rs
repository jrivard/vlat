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

//! The renderer: every frame, for every view, goes through `App::render`, so
//! they all share one chart scale and one column layout.
//!
//! The main loop's event handlers don't draw.  They change state and ask for a
//! frame, and the loop draws at most one per iteration.

use std::io;
use std::time::Instant;

use ratatui::CompletedFrame;

use super::{scale, screensaver, App};
use crate::state::TargetState;
use crate::ui::dialogs::view_auto_scale_only;
use crate::ui::{
    compute_col_widths_at, compute_scale, draw_fullscreen_multi_ui, draw_fullscreen_ui,
    draw_list_ui, draw_single_ui, events_cell, render_ambient_logo, DialogMode, StatPrecision,
    ViewCtx,
};

impl App {
    /// Draw the current view, from live or frozen state.
    ///
    /// To keep a copy of what was drawn, use the returned frame's buffer.
    /// ratatui double-buffers and resets `current_buffer_mut()` on swap, so
    /// reading that back after drawing gives a *blank* frame.  (That bug is why
    /// Ctrl-C "preserve view" once showed an empty screen in every fullscreen
    /// view.)
    pub fn render(&mut self) -> io::Result<CompletedFrame<'_>> {
        if !self.frozen {
            let now = self.data_time();
            for s in &mut self.states {
                s.refresh_waiting(now);
            }
        }
        let shared_scale = self.update_scale();
        let disp: &[TargetState] = if self.frozen {
            &self.states_snapshot
        } else {
            &self.states
        };
        let args = &self.args;
        let precision = StatPrecision::choose(
            disp,
            args.is_window(),
            self.col_widths_stabilizer.precision(),
        );
        let extra_stats = if self.fullscreen_view == crate::cli::ViewMode::Single {
            args.single_extra_stats()
        } else {
            args.extra_stats.clone()
        };
        let fresh = compute_col_widths_at(
            precision,
            disp,
            args.is_window(),
            &extra_stats,
            &args.hidden_base_stats,
            args.ipv6,
            &args.column_vis,
            args.interval,
        );
        let col_widths = self.col_widths_stabilizer.apply(fresh, Instant::now());
        self.stats.ui_updates += 1;
        let ctx = ViewCtx {
            args,
            mode_labels: &self.mode_labels,
            col_widths: &col_widths,
            shared_scale,
            log_fmt: self.output_file.as_ref().map_or("", |f| f.format_name()),
            tick: self.tick_count,
            dialog: &self.dialog,
            sort_order: self.sorting.order(),
            sort_arrows: self.sorting.arrows(),
            sort_mode: self.sorting.mode(),
            sort_mode_changed: self.sorting.mode_changed(),
            sort_gliding: self.sorting.gliding(),
            frozen: self.frozen,
            show_headers: self.show_headers,
            show_col_keys: self.show_col_keys,
            // Up/Down only steps the history with a single target.
            history_hint: self.target_count == 1
                && self.history_hint_until.is_some_and(|t| Instant::now() < t),
        };
        let logo = &self.fullscreen_logo;

        // While frozen, screensavers draw from the freeze-time snapshot.
        let saver =
            screensaver::for_display(&mut self.saver, &mut self.saver_snapshot, self.frozen);
        if let Some(saver) = saver {
            return self.tui.draw(|f| {
                if saver.draw(f, disp, &ctx) {
                    render_ambient_logo(f, disp.len(), ctx.show_headers, logo, args);
                }
                if args.ascii {
                    crate::ui::theme::square_corners(f);
                }
                crate::ui::output_colors::finish_frame(f, &args.theme);
            });
        }
        let show_all = self.fullscreen_all || (args.fullscreen && disp.len() > 1);
        let graph_slot = if args.fullscreen && disp.len() == 1 {
            Some(0)
        } else {
            self.fullscreen_target
        };
        self.tui.draw(|f| {
            if show_all {
                draw_fullscreen_multi_ui(f, disp, &ctx, Some(logo));
            } else if let Some(slot) = graph_slot.filter(|&s| s < disp.len()) {
                draw_fullscreen_ui(f, &disp[slot], &ctx.mode_labels[slot], &ctx);
            } else if args.single {
                draw_single_ui(f, disp, &ctx);
            } else {
                draw_list_ui(f, disp, &ctx);
            }
            if args.ascii {
                crate::ui::theme::square_corners(f);
            }
            crate::ui::output_colors::finish_frame(f, &args.theme);
        })
    }

    /// Single source of truth for the chart scale: the scale the last frame
    /// settled on (the target of any in-flight animation, which is locked for
    /// the animation's whole duration), so consecutive frames and all views
    /// agree.  Before the first frame, the scale `states` need.
    pub fn current_scale(&self, states: &[TargetState]) -> f64 {
        self.scale
            .current_or(|| compute_scale(self.view_max_range(), scale::global_p95(states)))
    }

    /// True while anything needs the 200 ms cadence: a screensaver view, an open
    /// dialog, the ambient logo, a running animation, an unresolved/waiting
    /// target spinner, or a frozen display.  The fast ticker owns frame pacing
    /// whenever this holds; the 1 Hz ticker only requests frames when it doesn't.
    pub fn fast_mode_active(&self) -> bool {
        let now = crate::time::Instant::now();
        self.saver.is_some()
            || !matches!(self.dialog, DialogMode::None)
            || self.fullscreen_logo.is_active()
            || self.frozen
            || self.history_arrival_showing()
            || self.sorting.gliding()
            || self
                .sorting
                .arrows()
                .iter()
                .flatten()
                .any(|a| a.showing(now))
            || self.states.iter().any(|s| {
                s.graph_anim_start.is_some()
                    || s.bar_anim_start.is_some()
                    || s.current_ip.is_none()
                    || s.waiting
                    // An evt glyph's change blink: a few crisp frames, not the
                    // 1 Hz tick's luck.
                    || events_cell::flashing(s, now)
            })
    }

    /// Whether the single view's history rows need fast frames: the newest
    /// row was just highlighted on arrival (`HISTORY_ARRIVAL_MS`), so fast
    /// frames draw it as soon as it comes in and one more clears the
    /// highlight (rather than the 1 Hz tick showing it late and leaving it on
    /// for up to a second), or the scale ruler is fading out.
    fn history_arrival_showing(&self) -> bool {
        use crate::constants::{FAST_TICK_MS, HISTORY_ARRIVAL_MS};
        let window = std::time::Duration::from_millis(HISTORY_ARRIVAL_MS + FAST_TICK_MS);
        self.args.single
            && self.args.history_rows > 0
            && self.target_count == 1
            && self.fullscreen_target.is_none()
            && self.saver.is_none()
            && (self.states[0]
                .last_resolved_at()
                .is_some_and(|t| t.elapsed() < window)
                // The scale ruler fading out.
                || self.states[0].ruler_fading(crate::time::Instant::now()))
    }

    /// The fixed chart scale as the current view sees it (None = auto).
    fn view_max_range(&self) -> Option<f64> {
        self.args
            .max_range
            .filter(|_| !view_auto_scale_only(self.fullscreen_view))
    }

    /// Settle on the scale for the next frame, starting an animation if it
    /// changed.  See `scale` for the animation schedule.
    fn update_scale(&mut self) -> f64 {
        let max_range = self.view_max_range();
        // Cards ignore a fixed scale: switch at once when entering or leaving
        // them, even while frozen, rather than animating between views.
        let auto_only = view_auto_scale_only(self.fullscreen_view);
        if self
            .scale
            .set_auto_only(auto_only, self.args.max_range.is_some())
        {
            let p95 = scale::global_p95(if self.frozen {
                &self.states_snapshot
            } else {
                &self.states
            });
            self.scale.jump_to(compute_scale(max_range, p95));
            scale::clear_anims(&mut self.states);
            scale::clear_anims(&mut self.states_snapshot);
        }
        // Otherwise the scale stays put while frozen (the controller only
        // advances on live frames).
        if self.frozen {
            return self.current_scale(&self.states_snapshot);
        }
        let p95 = scale::global_p95(&self.states);
        if p95 != f64::MIN {
            self.scale
                .data_arrived(&mut self.states, max_range.is_none());
        }
        self.scale.update(
            &mut self.states,
            compute_scale(max_range, p95),
            Instant::now(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{SortMode, ViewMode};

    /// Give every target replies that need a much bigger scale.
    fn slow_down(app: &mut App) {
        for s in &mut app.states {
            for seq in 5..30 {
                s.record_sent(seq);
                s.record_result(seq, Ok(5000.0), app.args.window, false);
            }
        }
    }

    fn freeze(app: &mut App) {
        app.frozen = true;
        app.states_snapshot = app.states.clone();
    }

    #[test]
    fn current_scale_comes_from_the_data_until_the_first_frame() {
        let mut app = App::for_test(&[], 2);
        let fast = app.current_scale(&app.states);
        slow_down(&mut app);
        let slow = app.current_scale(&app.states);
        assert!(slow > fast, "{slow} vs {fast}");

        // After a frame, it's whatever that frame settled on.
        assert_eq!(app.update_scale(), slow);
        assert_eq!(app.current_scale(&[]), slow);
    }

    #[test]
    fn scale_holds_while_frozen_and_catches_up_after() {
        let mut app = App::for_test(&[], 2);
        let before = app.update_scale();
        freeze(&mut app);
        slow_down(&mut app);
        assert_eq!(app.update_scale(), before);
        assert_eq!(app.update_scale(), before);

        app.frozen = false;
        assert!(app.update_scale() > before);
    }

    #[test]
    fn cards_ignore_a_fixed_scale_and_switch_at_once() {
        for frozen in [false, true] {
            let mut app = App::for_test(&[], 2);
            app.args.max_range = Some(5000.0);
            app.fullscreen_view = ViewMode::Graph;
            assert_eq!(app.update_scale(), 5000.0);
            if frozen {
                freeze(&mut app);
            }

            app.fullscreen_view = ViewMode::Cards;
            assert_eq!(app.view_max_range(), None);
            assert!(app.update_scale() < 5000.0, "frozen={frozen}");
            assert!(!scale::anim_running(&app.states, Instant::now()));

            app.fullscreen_view = ViewMode::Graph;
            assert_eq!(app.view_max_range(), Some(5000.0));
            assert_eq!(app.update_scale(), 5000.0, "frozen={frozen}");
            assert!(!scale::anim_running(&app.states, Instant::now()));
        }
    }

    #[test]
    fn frozen_cards_scale_from_the_snapshot() {
        let mut app = App::for_test(&[], 2);
        let auto = app.current_scale(&app.states);
        app.args.max_range = Some(5000.0);
        app.update_scale();
        freeze(&mut app);
        slow_down(&mut app);
        app.fullscreen_view = ViewMode::Cards;
        assert_eq!(app.update_scale(), auto);
    }

    #[test]
    fn fast_mode_needs_a_reason() {
        type Change = fn(&mut App);
        let reasons: [(&str, Change); 8] = [
            ("frozen", |a| a.frozen = true),
            ("dialog", |a| a.dialog = DialogMode::Explain { scroll: 0 }),
            ("waiting", |a| a.states[1].waiting = true),
            ("unresolved", |a| a.states[1].current_ip = None),
            ("graph animation", |a| {
                a.states[1].graph_anim_start = Some(Instant::now());
            }),
            ("bar animation", |a| {
                a.states[1].bar_anim_start = Some(Instant::now());
            }),
            ("sorting", |a| {
                let now = Instant::now();
                a.states[0].record_sent(9);
                a.states[0].record_result(9, Ok(500.0), a.args.window, false);
                a.sorting.set_mode(SortMode::Avg, now);
                a.sorting.tick(&a.states, &a.targets, false, true, now);
            }),
            ("screensaver", |a| {
                let (view, size) = (ViewMode::Radar, (80, 24));
                a.saver = screensaver::Screensaver::new(view, &a.states, &a.args, size);
            }),
        ];
        for (name, change) in reasons {
            let mut app = App::for_test(&[], 2);
            assert!(!app.fast_mode_active(), "idle before {name}");
            change(&mut app);
            assert!(app.fast_mode_active(), "{name}");
        }
    }
}
