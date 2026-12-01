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

//! The active screensaver view and its per-view animation state.  At most one
//! screensaver is active at a time; holding it as a single enum (rather than
//! one `Option` per view) makes "two views active at once" unrepresentable and
//! gives freeze, dispatch and stepping one place to cover every view.

use ratatui::Frame;

use crate::cli::{Args, SortMode};
use crate::state::TargetState;
use crate::ui::{
    self, draw_bars, draw_bubble, draw_cards, draw_ekg, draw_pong, draw_radar, draw_scatter,
    draw_worm, pong_left_margin, AxisMetric, BarsState, BubbleState, CardsState, EkgState,
    PongState, RadarState, ScatterState, ViewCtx, WormState,
};

use super::FullscreenView;

#[derive(Clone)]
pub enum Screensaver {
    Worm(WormState),
    Radar(RadarState),
    Ekg(EkgState),
    Bars(BarsState),
    Cards(CardsState),
    Pong(PongState),
    Bubble(BubbleState),
    Scatter(ScatterState),
}

/// Everything a screensaver's per-tick step needs from the main loop.
pub struct StepCtx<'a> {
    pub states: &'a [TargetState],
    pub args: &'a Args,
    pub term: (u16, u16),
    pub show_headers: bool,
    pub show_col_keys: bool,
    pub shared_scale: f64,
    pub sort_mode: &'a SortMode,
}

/// Worm cell width for a terminal width: wider terminals use wider cells.
fn worm_cell_w(term_w: u16) -> u16 {
    (term_w / 80).clamp(1, 4)
}

impl Screensaver {
    /// Fresh state for `view` (None for the non-screensaver views).
    pub fn new(
        view: FullscreenView,
        states: &[TargetState],
        args: &Args,
        (w, h): (u16, u16),
    ) -> Option<Self> {
        let n = states.len();
        Some(match view {
            FullscreenView::Worm => Self::Worm(WormState::with_metric(
                n,
                w / worm_cell_w(w),
                h,
                args.worm_metric.to_axis_metric(),
            )),
            FullscreenView::Radar => Self::Radar(RadarState::with_metric(
                n,
                args.radar_metric.to_axis_metric(),
            )),
            FullscreenView::Ekg => Self::Ekg(EkgState::new(n)),
            FullscreenView::Bars => Self::Bars(BarsState::new(n)),
            FullscreenView::Cards => Self::Cards(CardsState::new(n)),
            FullscreenView::Pong => Self::Pong(PongState::new(n, w, pong_left_margin(states))),
            FullscreenView::Bubble => Self::Bubble(BubbleState::new(n, w, h)),
            FullscreenView::Scatter => Self::Scatter(ScatterState::with_axes(
                args.scatter_x.to_axis_metric(),
                args.scatter_y.to_axis_metric(),
            )),
            FullscreenView::List | FullscreenView::Single | FullscreenView::Graph => return None,
        })
    }

    /// The screensaver the startup flags select, if any (first flag wins).
    pub fn view_from_args(args: &Args) -> Option<FullscreenView> {
        [
            (args.worm, FullscreenView::Worm),
            (args.radar, FullscreenView::Radar),
            (args.ekg, FullscreenView::Ekg),
            (args.bars, FullscreenView::Bars),
            (args.cards, FullscreenView::Cards),
            (args.pong, FullscreenView::Pong),
            (args.bubble, FullscreenView::Bubble),
            (args.scatter, FullscreenView::Scatter),
        ]
        .into_iter()
        .find_map(|(on, v)| on.then_some(v))
    }

    pub fn view(&self) -> FullscreenView {
        match self {
            Self::Worm(_) => FullscreenView::Worm,
            Self::Radar(_) => FullscreenView::Radar,
            Self::Ekg(_) => FullscreenView::Ekg,
            Self::Bars(_) => FullscreenView::Bars,
            Self::Cards(_) => FullscreenView::Cards,
            Self::Pong(_) => FullscreenView::Pong,
            Self::Bubble(_) => FullscreenView::Bubble,
            Self::Scatter(_) => FullscreenView::Scatter,
        }
    }

    /// Mirror the active screensaver into the `args` view flags (all others off).
    pub fn sync_flags(active: Option<&Self>, args: &mut Args) {
        let v = active.map(Self::view);
        args.worm = v == Some(FullscreenView::Worm);
        args.radar = v == Some(FullscreenView::Radar);
        args.ekg = v == Some(FullscreenView::Ekg);
        args.bars = v == Some(FullscreenView::Bars);
        args.cards = v == Some(FullscreenView::Cards);
        args.pong = v == Some(FullscreenView::Pong);
        args.bubble = v == Some(FullscreenView::Bubble);
        args.scatter = v == Some(FullscreenView::Scatter);
    }

    /// The single-metric views (worm, radar) and their current metric.
    pub fn metric(&self) -> Option<AxisMetric> {
        match self {
            Self::Worm(w) => Some(w.metric),
            Self::Radar(r) => Some(r.metric),
            _ => None,
        }
    }

    pub fn set_metric(&mut self, m: AxisMetric) {
        match self {
            Self::Worm(w) => w.set_metric(m),
            Self::Radar(r) => r.set_metric(m),
            _ => {}
        }
    }

    pub fn scatter_mut(&mut self) -> Option<&mut ScatterState> {
        match self {
            Self::Scatter(s) => Some(s),
            _ => None,
        }
    }

    /// Whether the view overlays the ambient cycling logo (cards fills the screen).
    fn shows_logo(&self) -> bool {
        !matches!(self, Self::Cards(_))
    }

    /// Draw this view.  Returns whether the ambient logo should be overlaid.
    pub fn draw(&mut self, f: &mut Frame, states: &[TargetState], ctx: &ViewCtx) -> bool {
        match self {
            Self::Worm(s) => draw_worm(f, states, s, ctx),
            Self::Radar(s) => draw_radar(f, states, s, ctx),
            Self::Ekg(s) => draw_ekg(f, states, s, ctx),
            Self::Bars(s) => draw_bars(f, states, s, ctx),
            Self::Cards(s) => draw_cards(f, states, s, ctx),
            Self::Pong(s) => draw_pong(f, states, s, ctx),
            Self::Bubble(s) => draw_bubble(f, states, s, ctx),
            Self::Scatter(s) => draw_scatter(f, states, s, ctx),
        }
        self.shows_logo()
    }

    /// Advance the view's animation by one fast tick.
    pub fn step(&mut self, c: &StepCtx) {
        let (w, h) = c.term;
        let n = c.states.len() as u16;
        let max_jitter = || {
            c.states
                .iter()
                .filter(|s| !s.waiting)
                .map(|s| s.win_jitter_avg())
                .fold(0.0f64, f64::max)
        };
        let keys_rows =
            |view: &str| 2 * ui::col_keys_visible(view, c.show_col_keys, c.show_headers) as u16;
        let strip_h = ui::no_data::no_data_row_shown(c.states, c.show_headers) as u16;
        match self {
            Self::Worm(nw) => {
                let global_max_metric = c
                    .states
                    .iter()
                    .filter(|s| !s.waiting)
                    .map(|s| nw.metric.value(s, true))
                    .fold(0.0f64, f64::max);
                let rows_per_target = c.show_headers as u16; // draw_worm: one header row per target
                let snake_h = h.saturating_sub(n * rows_per_target + keys_rows("worm") + strip_h);
                nw.step(c.states, global_max_metric, w / worm_cell_w(w), snake_h);
            }
            Self::Radar(radar) => radar.step(c.states),
            Self::Ekg(ekg) => ekg.push(c.states, w as usize * 2),
            Self::Pong(pong) => {
                let rows_per_target: u16 = if c.show_headers {
                    if w >= 120 {
                        1
                    } else {
                        2
                    }
                } else {
                    0
                };
                let field_h = h.saturating_sub(n * rows_per_target + keys_rows("pong"));
                pong.step(
                    c.states,
                    c.shared_scale,
                    max_jitter(),
                    w,
                    field_h,
                    pong_left_margin(c.states),
                );
            }
            Self::Bubble(bb) => {
                let rows_per_target = c.show_headers as u16;
                let bubble_h =
                    h.saturating_sub(n * rows_per_target + keys_rows("bubble") + strip_h);
                bb.step(
                    c.states,
                    max_jitter(),
                    w,
                    bubble_h,
                    c.sort_mode,
                    c.args.is_window(),
                );
            }
            Self::Scatter(sc) => sc.step(c.states, c.args.is_window()),
            Self::Bars(_) | Self::Cards(_) => {}
        }
    }
}

/// The screensaver to draw: while frozen, the freeze-time snapshot when it is
/// of the same view as the live one; otherwise the live state.
pub fn for_display<'a>(
    live: &'a mut Option<Screensaver>,
    snapshot: &'a mut Option<Screensaver>,
    frozen: bool,
) -> Option<&'a mut Screensaver> {
    let same_view = matches!((&*live, &*snapshot), (Some(l), Some(s)) if l.view() == s.view());
    if frozen && same_view {
        snapshot.as_mut()
    } else {
        live.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn args(flags: &[&str]) -> Args {
        let mut v = vec!["vlat"];
        v.extend_from_slice(flags);
        v.push("127.0.0.1");
        Args::parse_from(v)
    }

    fn states(n: usize) -> Vec<TargetState> {
        (0..n)
            .map(|i| TargetState::new(format!("10.0.0.{i}")))
            .collect()
    }

    const SAVERS: [FullscreenView; 8] = [
        FullscreenView::Worm,
        FullscreenView::Radar,
        FullscreenView::Ekg,
        FullscreenView::Bars,
        FullscreenView::Cards,
        FullscreenView::Pong,
        FullscreenView::Bubble,
        FullscreenView::Scatter,
    ];

    #[test]
    fn new_round_trips_every_screensaver_view() {
        let a = args(&[]);
        for v in SAVERS {
            let s = Screensaver::new(v, &states(2), &a, (120, 40)).expect("screensaver view");
            assert!(s.view() == v);
        }
    }

    #[test]
    fn non_screensaver_views_have_no_state() {
        let a = args(&[]);
        for v in [
            FullscreenView::List,
            FullscreenView::Single,
            FullscreenView::Graph,
        ] {
            assert!(Screensaver::new(v, &states(1), &a, (80, 24)).is_none());
        }
    }

    #[test]
    fn sync_flags_sets_exactly_the_active_view() {
        let mut a = args(&[]);
        let radar = Screensaver::new(FullscreenView::Radar, &states(1), &a, (80, 24));
        Screensaver::sync_flags(radar.as_ref(), &mut a);
        assert!(
            a.radar
                && !a.worm
                && !a.ekg
                && !a.bars
                && !a.cards
                && !a.pong
                && !a.bubble
                && !a.scatter
        );
        assert!(Screensaver::view_from_args(&a) == Some(FullscreenView::Radar));
        Screensaver::sync_flags(None, &mut a);
        assert!(Screensaver::view_from_args(&a).is_none());
    }

    #[test]
    fn only_worm_and_radar_have_a_metric() {
        let a = args(&[]);
        for v in SAVERS {
            let mut s = Screensaver::new(v, &states(1), &a, (80, 24)).unwrap();
            let has = matches!(v, FullscreenView::Worm | FullscreenView::Radar);
            assert_eq!(s.metric().is_some(), has);
            s.set_metric(AxisMetric::ALL[1]); // no-op for the others, must not panic
            if has {
                assert!(s.metric() == Some(AxisMetric::ALL[1]));
            }
            assert_eq!(s.scatter_mut().is_some(), v == FullscreenView::Scatter);
        }
    }

    #[test]
    fn frozen_display_uses_snapshot_only_for_the_same_view() {
        let a = args(&[]);
        let st = states(1);
        let mut live = Screensaver::new(FullscreenView::Worm, &st, &a, (80, 24));
        let mut snap = Screensaver::new(FullscreenView::Radar, &st, &a, (80, 24));
        // Different view (switched while frozen): show the live view.
        assert!(for_display(&mut live, &mut snap, true).unwrap().view() == FullscreenView::Worm);
        // Same view: the snapshot is shown while frozen, the live state otherwise.
        let mut snap = Screensaver::new(FullscreenView::Worm, &st, &a, (80, 24));
        if let Some(Screensaver::Worm(w)) = snap.as_mut() {
            w.set_metric(AxisMetric::ALL[2]);
        }
        assert!(
            for_display(&mut live, &mut snap, true).unwrap().metric() == Some(AxisMetric::ALL[2])
        );
        assert!(
            for_display(&mut live, &mut snap, false).unwrap().metric() != Some(AxisMetric::ALL[2])
        );
        // No live screensaver: nothing to draw even if a stale snapshot exists.
        assert!(for_display(&mut None, &mut snap, true).is_none());
    }
}
