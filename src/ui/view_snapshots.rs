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

//! Whole-view render snapshots: every view drawn from a fixed set of targets
//! at two terminal sizes, compared as text (glyphs only, no colors) against
//! `snapshots/views/<view>_<w>x<h>.txt`.  They pin down layout so refactors
//! that should change nothing on screen can prove it.
//!
//! To accept an intended change: run with `UPDATE_SNAPSHOTS=1`, then review
//! the result with `git diff src/ui/snapshots/views`.
//!
//! Worm and bubble seed their motion from the wall clock, so they get
//! structural checks (renders, shows every target) instead of exact snapshots.

use std::path::PathBuf;

use clap::Parser;
use ratatui::{backend::TestBackend, buffer::Buffer, Frame, Terminal};

use crate::cli::Args;
use crate::state::TargetState;

use super::{
    compute_col_widths, draw_bars, draw_bubble, draw_cards, draw_ekg, draw_fullscreen_multi_ui,
    draw_fullscreen_ui, draw_list_ui, draw_pong, draw_radar, draw_scatter, draw_single_ui,
    draw_worm, pong_left_margin, AxisMetric, BarsState, BubbleState, CardsState, DialogMode,
    EkgState, PongState, RadarState, ScatterState, ViewCtx, WormState,
};

const SIZES: [(u16, u16); 2] = [(120, 40), (80, 24)];
const SCALE: f64 = 100.0;

/// Deterministic RTT pattern per target: a fast steady one, a mid-range
/// jittery one with a drop, and a slow one with two drops.
const TARGETS: [(&str, &str, &[Option<f64>]); 3] = [
    (
        "10.0.0.1",
        "icmp",
        &[
            Some(12.0),
            Some(13.5),
            Some(12.2),
            Some(14.1),
            Some(12.8),
            Some(13.0),
            Some(12.4),
            Some(13.9),
        ],
    ),
    (
        "10.0.0.2",
        "tcp",
        &[
            Some(35.0),
            Some(48.0),
            None,
            Some(41.0),
            Some(57.0),
            Some(39.0),
            Some(44.0),
            Some(52.0),
        ],
    ),
    (
        "10.0.0.3",
        "udp",
        &[
            Some(80.0),
            None,
            Some(86.0),
            Some(91.0),
            None,
            Some(78.0),
            Some(84.0),
            Some(95.0),
        ],
    ),
];

fn args(view: &str, extra: &[&str]) -> Args {
    let base = ["vlat", "-v", view, "10.0.0.1", "10.0.0.2", "10.0.0.3"];
    let mut args = Args::parse_from(base.iter().chain(extra));
    args.theme = args.theme_name.to_theme();
    let (stats, vis) = crate::cli::resolve_columns(&args.extra_stats).unwrap();
    args.extra_stats = stats;
    args.column_vis = vis;
    args
}

fn states(n: usize) -> Vec<TargetState> {
    TARGETS[..n]
        .iter()
        .map(|(addr, _, rtts)| {
            let mut s = TargetState::new(addr.to_string());
            s.current_ip = addr.parse().ok();
            for (seq, rtt) in rtts.iter().enumerate() {
                s.record_sent(seq);
                s.record_result(seq, rtt.ok_or(()), 0, false);
                s.flush_to_graph(512);
            }
            s
        })
        .collect()
}

/// Render `draw` into a `w`x`h` test terminal, with `states` and a ViewCtx
/// built the way the main loop builds it.
fn render(
    view: &str,
    states: &[TargetState],
    size: (u16, u16),
    draw: impl FnOnce(&mut Frame, &ViewCtx),
) -> Buffer {
    render_with(view, &[], DialogMode::None, states, size, draw)
}

/// `render`, with `extra` command-line arguments and `dialog` open.
fn render_with(
    view: &str,
    extra: &[&str],
    dialog: DialogMode,
    states: &[TargetState],
    (w, h): (u16, u16),
    draw: impl FnOnce(&mut Frame, &ViewCtx),
) -> Buffer {
    let args = args(view, extra);
    let mode_labels: Vec<String> = TARGETS[..states.len()]
        .iter()
        .map(|(_, m, _)| m.to_string())
        .collect();
    let col_widths = compute_col_widths(
        states,
        args.is_window(),
        &args.extra_stats,
        &args.hidden_base_stats,
        args.ipv6,
        &args.column_vis,
        args.interval,
    );
    let sort_order: Vec<usize> = (0..states.len()).collect();
    let sort_arrows: Vec<Option<crate::ui::SortArrow>> = vec![None; states.len()];
    let ctx = ViewCtx {
        args: &args,
        mode_labels: &mode_labels,
        col_widths: &col_widths,
        shared_scale: SCALE,
        log_fmt: "",
        tick: 0,
        dialog: &dialog,
        sort_order: &sort_order,
        sort_arrows: &sort_arrows,
        sort_mode: &args.sort,
        sort_mode_changed: None,
        sort_gliding: false,
        frozen: false,
        show_headers: true,
        show_col_keys: args.keys,
        history_hint: false,
    };
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, &ctx)).unwrap();
    term.backend().buffer().clone()
}

fn text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

fn snapshot_path(name: &str, (w, h): (u16, u16)) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/ui/snapshots/views")
        .join(format!("{name}_{w}x{h}.txt"))
}

fn assert_snapshot(name: &str, size: (u16, u16), buf: &Buffer) {
    let path = snapshot_path(name, size);
    let actual = text(buf);
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    // Ignore CRs: git on Windows may check the file out with CRLF line endings.
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(expected == actual,
        "view snapshot {} differs; rerun with UPDATE_SNAPSHOTS=1 and review `git diff`\n--- expected\n{expected}--- actual\n{actual}",
        path.display());
}

/// Snapshot `name` at every size, with `n` targets.
fn check(
    name: &str,
    view: &str,
    n: usize,
    mut draw: impl FnMut(&mut Frame, &[TargetState], &ViewCtx, (u16, u16)),
) {
    for size in SIZES {
        let st = states(n);
        let buf = render(view, &st, size, |f, ctx| draw(f, &st, ctx, size));
        assert_snapshot(name, size, &buf);
    }
}

// ── exact snapshots ─────────────────────────────────────────────────────────

#[test]
fn list_view() {
    check("list", "list", 3, |f, st, ctx, _| draw_list_ui(f, st, ctx));
}

#[test]
fn single_view() {
    check("single", "single", 1, |f, st, ctx, _| {
        draw_single_ui(f, st, ctx)
    });
}

#[test]
fn graph_view_one_target() {
    check("graph_single", "graph", 1, |f, st, ctx, _| {
        draw_fullscreen_ui(f, &st[0], "icmp", ctx)
    });
}

#[test]
fn graph_view_all_targets() {
    check("graph_multi", "graph", 3, |f, st, ctx, _| {
        draw_fullscreen_multi_ui(f, st, ctx, None)
    });
}

#[test]
fn radar_view() {
    check("radar", "radar", 3, |f, st, ctx, _| {
        draw_radar(
            f,
            st,
            &RadarState::with_metric(st.len(), AxisMetric::ALL[0]),
            ctx,
        );
    });
}

#[test]
fn ekg_view() {
    check("ekg", "ekg", 3, |f, st, ctx, (w, _)| {
        let mut ekg = EkgState::new(st.len());
        for _ in 0..20 {
            ekg.push(st, w as usize * 2);
        }
        draw_ekg(f, st, &mut ekg, ctx);
    });
}

#[test]
fn bars_view() {
    check("bars", "bars", 3, |f, st, ctx, _| {
        draw_bars(f, st, &mut BarsState::new(st.len()), ctx)
    });
}

#[test]
fn cards_view() {
    check("cards", "cards", 3, |f, st, ctx, _| {
        draw_cards(f, st, &mut CardsState::new(st.len()), ctx)
    });
}

#[test]
fn pong_view() {
    check("pong", "pong", 3, |f, st, ctx, (w, _)| {
        draw_pong(
            f,
            st,
            &mut PongState::new(st.len(), w, pong_left_margin(st)),
            ctx,
        );
    });
}

#[test]
fn scatter_view() {
    check("scatter", "scatter", 3, |f, st, ctx, _| {
        let mut sc = ScatterState::with_axes(AxisMetric::ALL[0], AxisMetric::ALL[1]);
        sc.step(st, ctx.args.is_window());
        draw_scatter(f, st, &sc, ctx);
    });
}

// ── structural checks (randomized motion) ───────────────────────────────────

/// Every target's address appears somewhere on screen.
fn assert_shows_targets(view: &str, buf: &Buffer, n: usize) {
    let screen = text(buf);
    for (addr, _, _) in &TARGETS[..n] {
        assert!(
            screen.contains(addr),
            "{view}: {addr} not on screen\n{screen}"
        );
    }
}

#[test]
fn worm_view_renders_every_target() {
    for (w, h) in SIZES {
        let st = states(3);
        let buf = render("worm", &st, (w, h), |f, ctx| {
            let mut worm = WormState::with_metric(st.len(), w, h, AxisMetric::ALL[0]);
            for _ in 0..30 {
                worm.step(&st, SCALE, w, h);
            }
            draw_worm(f, &st, &worm, ctx);
        });
        assert_shows_targets("worm", &buf, 3);
    }
}

#[test]
fn bubble_view_renders_every_target() {
    for (w, h) in SIZES {
        let st = states(3);
        let buf = render("bubble", &st, (w, h), |f, ctx| {
            let mut bb = BubbleState::new(st.len(), w, h);
            for _ in 0..30 {
                bb.step(&st, 10.0, w, h, &ctx.args.sort, false);
            }
            draw_bubble(f, &st, &bb, ctx);
        });
        assert_shows_targets("bubble", &buf, 3);
    }
}

// ── column dialog ───────────────────────────────────────────────────────────

/// Every view marks, in the column dialog, the columns it had no room for.
#[test]
fn every_view_flags_columns_it_has_no_room_for() {
    type Draw = fn(&mut Frame, &[TargetState], &ViewCtx);
    let views: [(&str, Draw); 10] = [
        ("list", |f, st, ctx| draw_list_ui(f, st, ctx)),
        ("graph", |f, st, ctx| {
            draw_fullscreen_multi_ui(f, st, ctx, None)
        }),
        ("radar", |f, st, ctx| {
            draw_radar(
                f,
                st,
                &RadarState::with_metric(st.len(), AxisMetric::ALL[0]),
                ctx,
            )
        }),
        ("ekg", |f, st, ctx| {
            draw_ekg(f, st, &mut EkgState::new(st.len()), ctx)
        }),
        ("bars", |f, st, ctx| {
            draw_bars(f, st, &mut BarsState::new(st.len()), ctx)
        }),
        ("cards", |f, st, ctx| {
            draw_cards(f, st, &mut CardsState::new(st.len()), ctx)
        }),
        ("pong", |f, st, ctx| {
            draw_pong(
                f,
                st,
                &mut PongState::new(st.len(), 80, pong_left_margin(st)),
                ctx,
            )
        }),
        ("scatter", |f, st, ctx| {
            let sc = ScatterState::with_axes(AxisMetric::ALL[0], AxisMetric::ALL[1]);
            draw_scatter(f, st, &sc, ctx)
        }),
        ("worm", |f, st, ctx| {
            draw_worm(f, st, &WormState::new(st.len(), 80, 30), ctx)
        }),
        ("bubble", |f, st, ctx| {
            draw_bubble(f, st, &BubbleState::new(st.len(), 80, 30), ctx)
        }),
    ];
    for (view, draw) in views {
        let st = states(3);
        let dialog = DialogMode::StatColumnToggle {
            cursor: 0,
            identity: [true; 5],
        };
        let buf = render_with(
            view,
            &["--columns", "all"],
            dialog,
            &st,
            (80, 60),
            |f, ctx| draw(f, &st, ctx),
        );
        let screen = text(&buf);
        assert!(
            screen.contains("terminal too narrow"),
            "{view}: no narrow-column legend\n{screen}"
        );
    }
}
