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

//! The shared chart scale and its animation schedule.
//!
//! One scale transition runs at a time.  While a graph rescale animation is on
//! screen (`GRAPH_ANIM_SECS`) the scale is locked to that animation's target;
//! any change needed meanwhile waits for it to finish and then starts its own
//! fresh animation from exactly what is on screen.  Decreases additionally
//! wait out a hold (`SCALE_DECREASE_HOLD_SECS`) so auto-scaling doesn't wobble.
//! The one exception is the first reply: auto jumps from its placeholder scale
//! straight to what the data needs, with no animation or hold.

use std::time::Duration;

use crate::constants::{BAR_ANIM_SECS, GRAPH_ANIM_SECS, SCALE_DECREASE_HOLD_SECS};
use crate::state::TargetState;
use crate::time::Instant;

/// Owns the scale every view draws with.  Feed it the data-required scale
/// once per live frame via [`ScaleController::update`].
#[derive(Debug, Default)]
pub struct ScaleController {
    /// Scale on screen: the target of any in-flight animation. 0 = no frame yet.
    drawn: f64,
    /// Some target has replied, so the scale is no longer a placeholder.
    has_data: bool,
    /// The current view always auto-scales, ignoring a fixed scale.
    auto_only: bool,
    /// Next update jumps straight to the data scale with no animation.
    jump_next: bool,
    /// The user picked a new scale: the next transition skips the decrease hold.
    user_changed: bool,
    /// When the data scale first dropped below the drawn scale (hold clock).
    decrease_since: Option<Instant>,
}

impl ScaleController {
    pub fn new() -> Self {
        Self::default()
    }

    /// The drawn scale, or `fallback` before the first frame has settled one.
    pub fn current_or(&self, fallback: impl FnOnce() -> f64) -> f64 {
        if self.drawn > 0.0 {
            self.drawn
        } else {
            fallback()
        }
    }

    /// Make the next update jump to the data scale without animating (used when
    /// the stats window changes; callers clear every state's animation).
    pub fn jump_next(&mut self) {
        self.jump_next = true;
    }

    /// Call on live frames once any target has replied, before `update`. The
    /// first call, if the scale is `auto`, makes that update jump to the data
    /// scale, ending any animation still running on the placeholder.
    pub fn data_arrived(&mut self, states: &mut [TargetState], auto: bool) {
        if self.has_data {
            return;
        }
        self.has_data = true;
        if auto {
            clear_anims(states);
            self.jump_next();
        }
    }

    /// Call on every frame, live or frozen, with whether the current view is
    /// auto-only. Returns true if switching views changed which setting applies
    /// (`fixed`: a fixed scale is set); the caller must then `jump_to` the new
    /// scale. In auto, all views share one scale, so nothing needs to jump
    /// unless a change the user made hasn't been drawn yet.
    pub fn set_auto_only(&mut self, auto_only: bool, fixed: bool) -> bool {
        let switched = std::mem::replace(&mut self.auto_only, auto_only) != auto_only;
        switched && (fixed || self.user_changed)
    }

    /// Switch to `scale` right now, with no animation. Works while frozen too
    /// (callers `clear_anims` on every set of states that can be drawn).
    pub fn jump_to(&mut self, scale: f64) {
        self.drawn = scale;
        self.user_changed = false;
        self.decrease_since = None;
    }

    /// The user changed the configured scale: animate to it without the hold.
    /// Like any change it still waits for an in-flight animation to finish.
    pub fn user_changed(&mut self) {
        self.user_changed = true;
    }

    /// Advance the schedule for one live frame and return the scale to draw.
    /// `data_scale` is what the current data needs; starting a transition arms
    /// the animation fields on every state.
    pub fn update(&mut self, states: &mut [TargetState], data_scale: f64, now: Instant) -> f64 {
        if self.jump_next {
            self.jump_next = false;
            self.jump_to(data_scale);
            return self.drawn;
        }
        // The hold clock runs whether or not an animation is in flight, so a
        // long animation doesn't extend the hold.
        if self.drawn > 0.0 && data_scale < self.drawn {
            self.decrease_since.get_or_insert(now);
        } else {
            self.decrease_since = None;
        }
        if anim_running(states, now) {
            return self.drawn;
        }
        if self.drawn <= 0.0 {
            self.drawn = data_scale; // first frame: nothing on screen to animate from
        } else {
            let hold_done = self.decrease_since.is_some_and(|t| {
                now.saturating_duration_since(t).as_secs_f64() >= SCALE_DECREASE_HOLD_SECS
            });
            let target = if data_scale > self.drawn || self.user_changed || hold_done {
                data_scale
            } else {
                self.drawn
            };
            if target != self.drawn {
                start_anim(states, self.drawn, target, now);
                self.drawn = target;
                self.decrease_since = None;
            }
        }
        self.user_changed = false;
        self.drawn
    }
}

/// Highest windowed p95 of the targets that have ever replied, or `f64::MIN`
/// if none has. Failed probes alone don't count: they say nothing about scale.
pub fn global_p95(states: &[TargetState]) -> f64 {
    states
        .iter()
        .filter(|s| s.lifetime_max != f64::MIN)
        .map(|s| s.win_p95())
        .fold(f64::MIN, f64::max)
}

/// True while a scale animation is on screen: the scale lock.
pub fn anim_running(states: &[TargetState], now: Instant) -> bool {
    let duration = Duration::from_secs_f64(GRAPH_ANIM_SECS);
    states.iter().any(|s| {
        s.graph_anim_start
            .is_some_and(|t| now.saturating_duration_since(t) < duration)
    })
}

/// Start one complete scale transition `from` → `to` on every target.  Only
/// called when [`anim_running`] is false, so the graph always animates from
/// exactly what is on screen.  The range-bar sweep runs on its own longer
/// clock (`BAR_ANIM_SECS`); if the previous sweep is still going, the new one
/// starts from the bar's current blended scale so it continues without a jump.
pub fn start_anim(states: &mut [TargetState], from: f64, to: f64, now: Instant) {
    for s in states.iter_mut() {
        // Graph family (area graphs, sparklines, ekg): set on waiting targets too,
        // so their axes animate along with everyone else's.
        s.scale_anim_old = from;
        s.scale_anim_new = to;
        s.scale_anim_up = to > from;
        s.graph_anim_start = Some(now);

        if !s.waiting {
            let bar_from = match (s.scale_anim, s.bar_anim_start) {
                (Some(_), Some(start)) if s.bar_anim_old > 0.0 => {
                    let elapsed = now.saturating_duration_since(start).as_secs_f64();
                    let frac = (elapsed / BAR_ANIM_SECS).clamp(0.0, 1.0);
                    s.bar_anim_old + (from - s.bar_anim_old) * frac
                }
                _ => from,
            };
            s.bar_anim_old = bar_from;
            s.bar_anim_up = to > bar_from;
            s.scale_anim = Some(8);
            s.bar_anim_start = Some(now);
            s.rescaled = Some(crate::state::Rescale {
                at: now,
                from: bar_from,
                to,
            });
        }
    }
}

/// Stop every scale animation, finished or not.
pub fn clear_anims(states: &mut [TargetState]) {
    for s in states.iter_mut() {
        s.scale_anim = None;
        s.bar_anim_start = None;
        s.graph_anim_start = None;
    }
}

/// Clear finished graph animations so they stop pinning the fast frame cadence.
pub fn expire_graph_anims(states: &mut [TargetState], now: Instant) {
    let duration = Duration::from_secs_f64(GRAPH_ANIM_SECS);
    for s in states.iter_mut() {
        if s.graph_anim_start
            .is_some_and(|t| now.saturating_duration_since(t) >= duration)
        {
            s.graph_anim_start = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> TargetState {
        let mut s = TargetState::new("127.0.0.1".to_string());
        s.waiting = false;
        s
    }

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    /// A controller that has already settled on `scale` (first frame drawn).
    fn settled(states: &mut [TargetState], scale: f64, now: Instant) -> ScaleController {
        let mut c = ScaleController::new();
        assert_eq!(c.update(states, scale, now), scale);
        c
    }

    // ── anim_running / start_anim ─────────────────────────────────────────

    #[test]
    fn lock_holds_for_graph_anim_duration_only() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        assert!(!anim_running(&states, t0));
        start_anim(&mut states, 100.0, 300.0, t0);
        assert!(anim_running(&states, t0 + secs(GRAPH_ANIM_SECS - 0.1)));
        // Past GRAPH_ANIM_SECS the lock releases even though the slower
        // range-bar sweep (scale_anim) is still going.
        assert!(!anim_running(&states, t0 + secs(GRAPH_ANIM_SECS + 0.1)));
        assert!(states[0].scale_anim.is_some());
    }

    #[test]
    fn new_anim_starts_graph_from_screen_and_bar_from_its_blend() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        start_anim(&mut states, 100.0, 500.0, t0);
        // Halfway through the bar sweep; the graph's animation is long done.
        start_anim(&mut states, 500.0, 200.0, t0 + secs(BAR_ANIM_SECS / 2.0));
        let s = &states[0];
        // Graph: a fresh A→B from exactly what was on screen (the old target).
        assert_eq!(
            (s.scale_anim_old, s.scale_anim_new, s.scale_anim_up),
            (500.0, 200.0, false)
        );
        // Bar: continues from where its sweep had reached (300), no jump.
        assert!(
            (s.bar_anim_old - 300.0).abs() < 1e-9,
            "bar_anim_old = {}",
            s.bar_anim_old
        );
        assert!(!s.bar_anim_up);
    }

    #[test]
    fn waiting_targets_get_graph_anim_but_not_bar_sweep() {
        let mut w = target();
        w.waiting = true;
        let mut states = vec![w];
        start_anim(&mut states, 100.0, 200.0, Instant::now());
        assert!(states[0].graph_anim_start.is_some());
        assert!(states[0].scale_anim.is_none() && states[0].bar_anim_start.is_none());
    }

    #[test]
    fn expire_clears_only_finished_graph_anims() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        start_anim(&mut states, 100.0, 200.0, t0);
        expire_graph_anims(&mut states, t0 + secs(GRAPH_ANIM_SECS - 0.1));
        assert!(states[0].graph_anim_start.is_some());
        expire_graph_anims(&mut states, t0 + secs(GRAPH_ANIM_SECS));
        assert!(states[0].graph_anim_start.is_none());
    }

    // ── ScaleController ───────────────────────────────────────────────────

    #[test]
    fn first_frame_settles_without_animating() {
        let mut states = vec![target()];
        let mut c = ScaleController::new();
        assert_eq!(c.current_or(|| 42.0), 42.0);
        assert_eq!(c.update(&mut states, 100.0, Instant::now()), 100.0);
        assert!(states[0].graph_anim_start.is_none());
        assert_eq!(c.current_or(|| 42.0), 100.0);
    }

    #[test]
    fn first_reply_jumps_without_animation_or_hold() {
        for first in [10.0, 300.0] {
            let t0 = Instant::now();
            let mut states = vec![target()];
            let mut c = settled(&mut states, 100.0, t0);
            // Even if the placeholder scale is mid-animation.
            start_anim(&mut states, 50.0, 100.0, t0);
            c.data_arrived(&mut states, true);
            assert_eq!(c.update(&mut states, first, t0), first);
            let s = &states[0];
            assert!(
                s.graph_anim_start.is_none()
                    && s.bar_anim_start.is_none()
                    && s.scale_anim.is_none()
            );
            // Only the first reply jumps; later changes animate.
            c.data_arrived(&mut states, true);
            assert_eq!(c.update(&mut states, 500.0, t0), 500.0);
            assert_eq!(states[0].graph_anim_start, Some(t0));
        }
    }

    #[test]
    fn first_reply_leaves_a_fixed_scale_animation_alone() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        c.update(&mut states, 300.0, t0);
        c.data_arrived(&mut states, false);
        assert_eq!(c.update(&mut states, 300.0, t0), 300.0);
        assert_eq!(states[0].graph_anim_start, Some(t0));
    }

    #[test]
    fn only_replies_count_as_data() {
        let mut states = vec![TargetState::new("127.0.0.1".to_string())];
        assert_eq!(global_p95(&states), f64::MIN);
        states[0].record_sent(0);
        states[0].record_result(0, Err(()), 0, false);
        assert!(!states[0].waiting);
        assert_eq!(global_p95(&states), f64::MIN);
        states[0].record_sent(1);
        states[0].record_result(1, Ok(35.0), 0, false);
        assert_eq!(global_p95(&states), 35.0);
    }

    #[test]
    fn increase_animates_immediately() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        assert_eq!(c.update(&mut states, 300.0, t0), 300.0);
        assert_eq!(
            (states[0].scale_anim_old, states[0].scale_anim_new),
            (100.0, 300.0)
        );
        assert_eq!(states[0].graph_anim_start, Some(t0));
    }

    #[test]
    fn change_during_animation_waits_then_animates_from_screen() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        c.update(&mut states, 300.0, t0);
        // Mid-animation the data needs more: the scale stays locked at 300.
        let mid = t0 + secs(GRAPH_ANIM_SECS / 2.0);
        assert_eq!(c.update(&mut states, 500.0, mid), 300.0);
        assert_eq!(
            (states[0].scale_anim_old, states[0].scale_anim_new),
            (100.0, 300.0)
        );
        assert_eq!(
            states[0].graph_anim_start,
            Some(t0),
            "in-flight animation untouched"
        );
        // Once it ends, a fresh 300 → 500 animation starts.
        let done = t0 + secs(GRAPH_ANIM_SECS);
        assert_eq!(c.update(&mut states, 500.0, done), 500.0);
        assert_eq!(
            (states[0].scale_anim_old, states[0].scale_anim_new),
            (300.0, 500.0)
        );
        assert_eq!(states[0].graph_anim_start, Some(done));
    }

    #[test]
    fn decrease_waits_out_the_hold() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 300.0, t0);
        assert_eq!(c.update(&mut states, 100.0, t0), 300.0);
        assert_eq!(
            c.update(
                &mut states,
                100.0,
                t0 + secs(SCALE_DECREASE_HOLD_SECS - 1.0)
            ),
            300.0
        );
        assert!(
            states[0].graph_anim_start.is_none(),
            "nothing animates during the hold"
        );
        let done = t0 + secs(SCALE_DECREASE_HOLD_SECS);
        assert_eq!(c.update(&mut states, 100.0, done), 100.0);
        assert_eq!(
            (states[0].scale_anim_old, states[0].scale_anim_new),
            (300.0, 100.0)
        );
    }

    #[test]
    fn hold_restarts_when_data_recovers() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 300.0, t0);
        c.update(&mut states, 100.0, t0);
        c.update(&mut states, 300.0, t0 + secs(20.0)); // back up: hold resets
        let t1 = t0 + secs(21.0);
        c.update(&mut states, 100.0, t1);
        assert_eq!(
            c.update(
                &mut states,
                100.0,
                t0 + secs(SCALE_DECREASE_HOLD_SECS + 1.0)
            ),
            300.0
        );
        assert_eq!(
            c.update(&mut states, 100.0, t1 + secs(SCALE_DECREASE_HOLD_SECS)),
            100.0
        );
    }

    #[test]
    fn user_change_skips_hold_but_waits_its_turn() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        c.update(&mut states, 300.0, t0); // animation in flight
        c.user_changed();
        let mid = t0 + secs(GRAPH_ANIM_SECS / 2.0);
        assert_eq!(
            c.update(&mut states, 50.0, mid),
            300.0,
            "queued behind the animation"
        );
        let done = t0 + secs(GRAPH_ANIM_SECS);
        assert_eq!(
            c.update(&mut states, 50.0, done),
            50.0,
            "no 30 s hold for a user change"
        );
        assert_eq!(
            (states[0].scale_anim_old, states[0].scale_anim_new),
            (300.0, 50.0)
        );
    }

    #[test]
    fn jump_next_switches_without_animating() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 300.0, t0);
        c.jump_next();
        assert_eq!(c.update(&mut states, 100.0, t0), 100.0);
        assert!(states[0].graph_anim_start.is_none());
        // Back to normal afterwards.
        assert_eq!(c.update(&mut states, 200.0, t0), 200.0);
        assert!(states[0].graph_anim_start.is_some());
    }

    #[test]
    fn auto_only_view_needs_a_jump_only_if_the_setting_differs() {
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, Instant::now());
        // Auto everywhere: same scale in every view.
        assert!(!c.set_auto_only(true, false));
        assert!(!c.set_auto_only(false, false));
        // Fixed: jump on the way in and on the way out, once each.
        assert!(c.set_auto_only(true, true));
        assert!(!c.set_auto_only(true, true));
        assert!(c.set_auto_only(false, true));
        // Back to auto while frozen: not drawn yet, so the view must jump.
        c.user_changed();
        assert!(c.set_auto_only(true, false));
    }

    #[test]
    fn jump_to_skips_the_animation_and_the_hold() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        c.update(&mut states, 300.0, t0); // animation in flight
        clear_anims(&mut states);
        c.jump_to(50.0);
        assert_eq!(c.current_or(|| 42.0), 50.0, "applies without a live frame");
        assert_eq!(c.update(&mut states, 50.0, t0), 50.0);
        assert!(!anim_running(&states, t0));
    }

    #[test]
    fn steady_data_never_animates() {
        let t0 = Instant::now();
        let mut states = vec![target()];
        let mut c = settled(&mut states, 100.0, t0);
        for i in 0..50 {
            assert_eq!(c.update(&mut states, 100.0, t0 + secs(i as f64)), 100.0);
        }
        assert!(states[0].graph_anim_start.is_none());
    }
}
