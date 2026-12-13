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

//! The last step of drawing: turning the colors a frame was drawn with into
//! the ones the terminal gets.
//!
//! Everything is drawn for a black background.  That is fitted to the terminal's
//! real one here, once per finished frame, rather than in every view: fading to
//! black then fades to that background, and on a light one, light and dark trade
//! places.  Terminals without 24-bit color get the nearest of the 256 standard
//! ones.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

use super::lerp_rgb;
use super::theme::{color_to_rgb, Theme};

type Rgb = (u8, u8, u8);

// ── Color depth ───────────────────────────────────────────────────────────────

/// How many colors the terminal can show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorDepth {
    /// 24-bit RGB.
    True,
    /// The 256-color palette.
    Indexed,
}

/// Set once at startup (see `set_color_depth`); 24-bit until then.
static INDEXED: AtomicBool = AtomicBool::new(false);

/// Sets the depth every later frame and printed summary is converted to.
pub fn set_color_depth(depth: ColorDepth) {
    INDEXED.store(depth == ColorDepth::Indexed, Ordering::Relaxed);
}

fn color_depth() -> ColorDepth {
    if INDEXED.load(Ordering::Relaxed) {
        ColorDepth::Indexed
    } else {
        ColorDepth::True
    }
}

impl ColorDepth {
    /// The terminal's depth, going by its environment variables (`var`).
    /// `COLORTERM` is the standard way to say 24-bit; the rest are terminals
    /// known to have it, as `COLORTERM` often gets lost (e.g. over ssh).
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let is = |name: &str, known: &[&str]| var(name).is_some_and(|v| known.contains(&&*v));
        let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
        let term = var("TERM").unwrap_or_default();
        let known_term = [
            "direct",
            "truecolor",
            "kitty",
            "alacritty",
            "ghostty",
            "foot",
        ]
        .iter()
        .any(|t| term.contains(t));
        let true_color = cfg!(target_os = "windows")
            || is("COLORTERM", &["truecolor", "24bit"])
            || known_term
            || is(
                "TERM_PROGRAM",
                &["iTerm.app", "WezTerm", "vscode", "ghostty", "Hyper", "mintty"],
            )
            || is("LC_TERMINAL", &["iTerm2"]) // ssh passes this one on
            || set("WT_SESSION")
            || set("KONSOLE_VERSION")
            || set("VTE_VERSION")
            || set("TMUX"); // converts colors itself, if the terminal around it needs that
        if true_color {
            ColorDepth::True
        } else {
            ColorDepth::Indexed
        }
    }
}

/// The nearest color in the 256-color palette's 6x6x6 cube or grey ramp.  The
/// first 16 are never used: every terminal shows those differently.
fn nearest_indexed((r, g, b): Rgb) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let (r, g, b) = (r as i32, g as i32, b as i32);
    let dist = |(x, y, z): (i32, i32, i32)| {
        // Weighted by how much each channel adds to the brightness.
        3 * (r - x).pow(2) + 6 * (g - y).pow(2) + (b - z).pow(2)
    };
    let level = |v: i32| (0..6).min_by_key(|&i| (LEVELS[i] - v).abs()).unwrap_or(0);
    let (lr, lg, lb) = (level(r), level(g), level(b));
    let cube = dist((LEVELS[lr], LEVELS[lg], LEVELS[lb]));
    let luma = (299 * r + 587 * g + 114 * b) / 1000;
    let step = ((luma - 3) / 10).clamp(0, 23);
    let grey = 8 + 10 * step;
    if dist((grey, grey, grey)) < cube {
        (232 + step) as u8
    } else {
        (16 + 36 * lr + 6 * lg + lb) as u8
    }
}

/// `c` as a terminal of this depth can show it.
fn at_depth(c: Color, depth: ColorDepth) -> Color {
    match (c, depth) {
        (Color::Rgb(r, g, b), ColorDepth::Indexed) => Color::Indexed(nearest_indexed((r, g, b))),
        _ => c,
    }
}

// ── The background ────────────────────────────────────────────────────────────

/// The terminal's own background: its color, where that's known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background {
    /// Taken to be dark, but the views that need it black paint it so.
    Unknown,
    Dark(Option<Rgb>),
    Light(Option<Rgb>),
}

/// Set once at startup (see `set_background`).
static BACKGROUND: OnceLock<Background> = OnceLock::new();

/// Sets the background every later frame and printed summary is fitted to.
pub fn set_background(background: Background) {
    let _ = BACKGROUND.set(background);
}

fn background() -> Background {
    *BACKGROUND.get().unwrap_or(&Background::Unknown)
}

impl Background {
    /// A background of this color: light if black stands out from it more
    /// than white does.
    pub fn of_color(rgb: Rgb) -> Self {
        if contrast(rgb, (0, 0, 0)) > contrast(rgb, (255, 255, 255)) {
            Background::Light(Some(rgb))
        } else {
            Background::Dark(Some(rgb))
        }
    }

    /// From `COLORFGBG`, which some terminals set to the palette numbers of
    /// their text and background colors, e.g. "0;15".
    pub fn from_colorfgbg(value: &str) -> Self {
        match value.rsplit(';').next().map(str::parse) {
            Some(Ok(0..=6 | 8)) => Background::Dark(None),
            Some(Ok(7 | 9..=15)) => Background::Light(None),
            _ => Background::Unknown,
        }
    }
}

/// What a frame's colors are fitted to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ground {
    /// Black, as drawn.
    Painted,
    /// The terminal's own dark background, of this color.
    Dark(Rgb),
    /// A light background of this color.  `paint` it, as the terminal's isn't.
    Light { paper: Rgb, paint: bool },
}

fn ground(theme_light: bool, terminal: Background) -> Ground {
    match terminal {
        Background::Light(c) => Ground::Light {
            paper: c.unwrap_or(PAPER),
            paint: false,
        },
        _ if theme_light => Ground::Light {
            paper: PAPER,
            paint: true,
        },
        Background::Dark(c) => Ground::Dark(c.unwrap_or((0, 0, 0))),
        Background::Unknown => Ground::Painted,
    }
}

/// Whether frames drawn with `theme` end up on a light background.
pub fn shows_light(theme: &Theme) -> bool {
    matches!(ground(theme.light, background()), Ground::Light { .. })
}

/// Whether `c` is the black that views paint as their background.
fn is_black(c: Color) -> bool {
    matches!(c, Color::Black | Color::Rgb(0, 0, 0))
}

/// A light background whose color isn't known, and text on it where no color
/// was set.
const PAPER: Rgb = (250, 250, 250);
const INK: Rgb = (40, 40, 40);
/// Text on a dark background keeps at least this contrast, if it had it on
/// black.  Much more would wash the colors out on a greyish one.
const DARK_CONTRAST: f64 = 3.0;
/// Colors stand out from the paper at most about this much (a WCAG contrast
/// ratio): any more and they all turn to near-black.
const VIVID_CONTRAST: f64 = 4.5;
/// How far dim text fades into the background.
const DIM_FADE: f64 = 0.4;

/// An sRGB channel in linear light.
fn linear(v: u8) -> f64 {
    static TABLE: OnceLock<[f64; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    })[v as usize]
}

/// The inverse of `linear`.
fn encode(v: f64) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

fn luminance((r, g, b): Rgb) -> f64 {
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// How much two colors stand out from each other: their WCAG contrast ratio,
/// from 1 to 21.
fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// A color chosen for a black background, for a dark one of color `bg`: what
/// was faded to black fades to `bg`, and bright colors stay as they are.
fn on_dark(rgb: Rgb, bg: Rgb) -> Rgb {
    let fade = 1.0 - rgb.0.max(rgb.1).max(rgb.2) as f64 / 255.0;
    let mix = |c: u8, b: u8| (c as f64 + b as f64 * fade).min(255.0) as u8;
    (mix(rgb.0, bg.0), mix(rgb.1, bg.1), mix(rgb.2, bg.2))
}

/// `on_dark` for text, whitened if it would be hard to make out on `bg`.
fn text_on_dark(rgb: Rgb, bg: Rgb) -> Rgb {
    let out = on_dark(rgb, bg);
    let want = contrast(rgb, (0, 0, 0)).min(DARK_CONTRAST) * (luminance(bg) + 0.05) - 0.05;
    let have = luminance(out);
    if have >= want {
        return out;
    }
    let white = ((want - have) / (1.0 - have)).min(1.0);
    let mix = |c: u8| encode(linear(c) + (1.0 - linear(c)) * white);
    (mix(out.0), mix(out.1), mix(out.2))
}

/// Fit a frame to the terminal's own dark background, `bg`.
fn fit_dark(buf: &mut Buffer, bg: Rgb) {
    for cell in buf.content.iter_mut() {
        if is_black(cell.bg) {
            cell.bg = Color::Reset;
        }
        if bg == (0, 0, 0) {
            continue;
        }
        if cell.bg == Color::Reset {
            cell.fg = dark_text_color(cell.fg, bg);
        } else if let Color::Rgb(r, g, b) = cell.bg {
            let (r, g, b) = on_dark((r, g, b), bg);
            cell.bg = Color::Rgb(r, g, b);
        }
    }
}

/// Text color `c` on `bg`.  The terminal's own colors suit its background
/// already, but for the greys: some palettes hide those in it.
fn dark_text_color(c: Color, bg: Rgb) -> Color {
    match c {
        Color::Rgb(..) | Color::Gray | Color::DarkGray => {
            let (r, g, b) = text_on_dark(color_to_rgb(c), bg);
            Color::Rgb(r, g, b)
        }
        _ => c,
    }
}

/// A color chosen for a black background, for a light one of color `paper`: the
/// same hue, standing out from it about as much as `rgb` does from black.
fn on_paper(rgb: Rgb, paper: Rgb) -> Rgb {
    let lin = [linear(rgb.0), linear(rgb.1), linear(rgb.2)];
    let max = lin.iter().fold(0.0, |a: f64, &b| a.max(b));
    if max <= 0.0 {
        return paper;
    }
    let (hi, lo) = (
        rgb.0.max(rgb.1).max(rgb.2) as f64,
        rgb.0.min(rgb.1).min(rgb.2) as f64,
    );
    let saturation = (hi - lo) / hi;
    let mut contrast = (luminance(rgb) + 0.05) / 0.05;
    if contrast > VIVID_CONTRAST {
        contrast = VIVID_CONTRAST + (contrast - VIVID_CONTRAST) * (1.0 - 0.85 * saturation);
    }
    // On a greyish one there's less to go around: keep some of it for the hue.
    let paper_lum = luminance(paper);
    let most = (paper_lum + 0.05) / 0.05;
    contrast = contrast.min(most * (1.0 - 0.35 * saturation));
    let want = ((paper_lum + 0.05) / contrast - 0.05).max(0.0);
    // Scale the hue at its brightest down to that luminance, or if it's still
    // too dark, mix in the paper.
    let pure = lin.map(|v| v / max);
    let pure_lum = 0.2126 * pure[0] + 0.7152 * pure[1] + 0.0722 * pure[2];
    let out = if want <= pure_lum {
        pure.map(|v| v * want / pure_lum)
    } else {
        let fade = (want - pure_lum) / (paper_lum - pure_lum);
        let paper = [linear(paper.0), linear(paper.1), linear(paper.2)];
        std::array::from_fn(|i| pure[i] + (paper[i] - pure[i]) * fade)
    };
    (encode(out[0]), encode(out[1]), encode(out[2]))
}

/// Turn a frame drawn for a black background into one on `paper`: the
/// terminal's own background, unless it's to be painted.
fn lighten(buf: &mut Buffer, paper: Rgb, paint: bool) {
    let mut last = None; // neighbors mostly share their colors
    for cell in buf.content.iter_mut() {
        let dim = cell.modifier.contains(Modifier::DIM);
        let drawn = (cell.fg, cell.bg, dim);
        let (fg, bg) = match last {
            Some((prev, out)) if prev == drawn => out,
            _ => {
                let plain_bg = cell.bg == Color::Reset || is_black(cell.bg);
                let bg = if plain_bg {
                    paper
                } else {
                    on_paper(color_to_rgb(cell.bg), paper)
                };
                let mut fg = match cell.fg {
                    Color::Reset => INK,
                    c => on_paper(color_to_rgb(c), paper),
                };
                if dim {
                    fg = lerp_rgb(fg.0, fg.1, fg.2, bg.0, bg.1, bg.2, DIM_FADE);
                }
                let rgb = |c: Rgb| Color::Rgb(c.0, c.1, c.2);
                let own_bg = plain_bg && !paint;
                let own_fg = own_bg && !dim && cell.fg == Color::Reset;
                (
                    if own_fg { Color::Reset } else { rgb(fg) },
                    if own_bg { Color::Reset } else { rgb(bg) },
                )
            }
        };
        last = Some((drawn, (fg, bg)));
        cell.fg = fg;
        cell.bg = bg;
        // Terminals dim by darkening, which makes dark text stand out more.
        cell.modifier.remove(Modifier::DIM);
    }
}

// ── No color ──────────────────────────────────────────────────────────────────

/// Take every color out of a drawn frame, for the nocolor theme: text in the
/// terminal's own colors, highlights in reverse video instead.  Bold, dim and
/// the like stay.
fn strip_colors(buf: &mut Buffer) {
    for cell in buf.content.iter_mut() {
        let highlight = is_highlight(cell.bg);
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
        if highlight {
            cell.modifier.insert(Modifier::REVERSED);
        }
    }
}

/// Backgrounds at least this bright stand out as highlights under the
/// nocolor theme; darker ones are shading, and go.
const HIGHLIGHT_LUMA: u32 = 96;

/// Whether `bg` marks a highlight rather than shading, under nocolor.
fn is_highlight(bg: Color) -> bool {
    match bg {
        Color::Reset | Color::Black | Color::DarkGray | Color::Indexed(0) => false,
        Color::Rgb(r, g, b) => {
            (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000 >= HIGHLIGHT_LUMA
        }
        _ => true,
    }
}

// ── Entry points ──────────────────────────────────────────────────────────────

/// Finish a frame drawn with `theme`: convert its colors to what the theme and
/// the terminal call for.
pub fn finish_frame(f: &mut ratatui::Frame, theme: &Theme) {
    let ground = ground(theme.light, background());
    finish_buffer(f.buffer_mut(), theme, ground, color_depth());
}

fn finish_buffer(buf: &mut Buffer, theme: &Theme, ground: Ground, depth: ColorDepth) {
    if theme.plain {
        strip_colors(buf);
        return;
    }
    match ground {
        Ground::Painted => {}
        Ground::Dark(bg) => fit_dark(buf, bg),
        Ground::Light { paper, paint } => lighten(buf, paper, paint),
    }
    if depth == ColorDepth::Indexed {
        for cell in buf.content.iter_mut() {
            cell.fg = at_depth(cell.fg, depth);
            cell.bg = at_depth(cell.bg, depth);
        }
    }
}

/// `c` as a swatch on the light theme's paper, for showing that theme in
/// another one: the foreground and background.
pub fn paper_swatch((r, g, b): Rgb) -> (Color, Color) {
    let (r, g, b) = on_paper((r, g, b), PAPER);
    (Color::Rgb(r, g, b), Color::Rgb(PAPER.0, PAPER.1, PAPER.2))
}

/// Text color `c` for printing after the run, on the terminal's own
/// background.  `light` is the theme's, which only counts when the terminal's
/// background isn't known.
pub fn printed(c: Color, light: bool) -> Color {
    let ground = match background() {
        Background::Dark(_) => ground(false, background()),
        terminal => ground(light, terminal),
    };
    at_depth(printed_on(c, ground), color_depth())
}

fn printed_on(c: Color, ground: Ground) -> Color {
    match (c, ground) {
        (Color::Reset, _) | (_, Ground::Painted | Ground::Dark((0, 0, 0))) => c,
        (_, Ground::Dark(bg)) => dark_text_color(c, bg),
        (_, Ground::Light { paper, .. }) => {
            let rgb = color_to_rgb(c);
            let (hi, lo) = (rgb.0.max(rgb.1).max(rgb.2), rgb.0.min(rgb.1).min(rgb.2));
            if hi > 180 && hi - lo < 30 {
                Color::Reset // plain text: the terminal's own color is safest
            } else {
                let (r, g, b) = on_paper(rgb, paper);
                Color::Rgb(r, g, b)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    const PAINTED_PAPER: Ground = Ground::Light {
        paper: PAPER,
        paint: true,
    };

    fn rgb(c: Color) -> Rgb {
        match c {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => panic!("not RGB: {c:?}"),
        }
    }

    #[test]
    fn nocolor_keeps_highlights_as_reverse_video_and_drops_shading() {
        let t = Theme::nocolor();
        assert!(t.plain && !Theme::greyscale().plain);
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        // Plain colored text, a selection bar, an alert, and dark shading.
        buf[(0, 0)].set_fg(Color::Rgb(200, 0, 0));
        buf[(1, 0)].set_fg(Color::Black).set_bg(t.dlg_help_title);
        buf[(2, 0)].set_bg(t.rtt_alert_bg).set_style(Modifier::BOLD);
        buf[(3, 0)].set_bg(t.c(t.drop_bg_unicode));
        finish_buffer(&mut buf, &t, Ground::Painted, ColorDepth::Indexed);
        for x in 0..4 {
            let cell = &buf[(x, 0)];
            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset), "cell {x}");
        }
        let reversed = |x| buf[(x, 0)].modifier.contains(Modifier::REVERSED);
        assert_eq!(
            (0..4).map(reversed).collect::<Vec<_>>(),
            [false, true, true, false]
        );
        assert!(buf[(2, 0)].modifier.contains(Modifier::BOLD), "keeps bold");
    }

    #[test]
    fn depth_from_the_environment() {
        let detect = |vars: &[(&str, &str)]| {
            ColorDepth::detect(|name| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.to_string())
            })
        };
        let xterm = ("TERM", "xterm-256color");
        assert_eq!(
            detect(&[xterm, ("COLORTERM", "truecolor")]),
            ColorDepth::True
        );
        assert_eq!(detect(&[("TERM", "xterm-kitty")]), ColorDepth::True);
        assert_eq!(detect(&[xterm, ("TMUX", "/tmp/x")]), ColorDepth::True);
        if !cfg!(target_os = "windows") {
            assert_eq!(detect(&[xterm]), ColorDepth::Indexed);
            assert_eq!(
                detect(&[xterm, ("TERM_PROGRAM", "Apple_Terminal")]),
                ColorDepth::Indexed
            );
        }
    }

    #[test]
    fn nearest_of_the_256_colors() {
        assert_eq!(nearest_indexed((0, 0, 0)), 16);
        assert_eq!(nearest_indexed((255, 255, 255)), 231);
        assert_eq!(nearest_indexed((255, 0, 0)), 196);
        assert_eq!(nearest_indexed((95, 135, 175)), 67);
        assert_eq!(nearest_indexed((46, 46, 46)), 236); // the rule under the keys
        assert_eq!(nearest_indexed((28, 28, 28)), 234);
    }

    #[test]
    fn indexed_frames_have_no_rgb_left() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf[(0, 0)].set_fg(Color::Rgb(255, 0, 0));
        finish_buffer(
            &mut buf,
            &Theme::colorful(),
            Ground::Painted,
            ColorDepth::Indexed,
        );
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
        assert_eq!(buf[(1, 0)].fg, Color::Reset);
        finish_buffer(
            &mut buf,
            &Theme::light(),
            PAINTED_PAPER,
            ColorDepth::Indexed,
        );
        assert!(matches!(buf[(1, 0)].bg, Color::Indexed(_)));
    }

    #[test]
    fn light_theme_is_readable_on_its_paper() {
        let t = Theme::light();
        let mut colors = t.targets.to_vec();
        colors.extend([t.grad_low, t.grad_mid, t.grad_high]);
        colors.extend([t.rtt_warn, t.rtt_good, t.drop_color].map(color_to_rgb));
        for c in colors {
            let ratio = contrast(on_paper(c, PAPER), PAPER);
            assert!((3.9..9.0).contains(&ratio), "{c:?} -> {ratio:.1}");
        }
        assert!(contrast(on_paper((255, 255, 255), PAPER), PAPER) > 12.0);
        assert_eq!(on_paper((0, 0, 0), PAPER), PAPER);
        // Fading to black fades to the paper.
        let fade: Vec<f64> = [1.0, 0.6, 0.3, 0.1]
            .iter()
            .map(|f| {
                let (r, g, b) = t.targets[0];
                let s = |v: u8| (v as f64 * f) as u8;
                contrast(on_paper((s(r), s(g), s(b)), PAPER), PAPER)
            })
            .collect();
        assert!(fade.windows(2).all(|w| w[0] > w[1]), "{fade:?}");
    }

    #[test]
    fn light_theme_paints_every_cell_and_keeps_highlights() {
        let t = Theme::light();
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        buf[(1, 0)].set_bg(Color::Black).set_fg(Color::DarkGray);
        buf[(2, 0)].set_fg(Color::Black).set_bg(t.dlg_help_title);
        buf[(3, 0)].set_style(Modifier::DIM);
        finish_buffer(&mut buf, &t, PAINTED_PAPER, ColorDepth::True);
        let cell = |x| (rgb(buf[(x, 0)].fg), rgb(buf[(x, 0)].bg));
        assert_eq!(cell(0), (INK, PAPER));
        assert_eq!(cell(1).1, PAPER);
        let (fg, bg) = cell(2);
        assert!(contrast(bg, PAPER) > 3.0 && contrast(fg, bg) > 4.0);
        let (fg, _) = cell(3);
        assert!(contrast(fg, PAPER) > 3.0 && contrast(fg, PAPER) < contrast(INK, PAPER));
        assert!(!buf[(3, 0)].modifier.contains(Modifier::DIM));
    }

    #[test]
    fn printed_text_suits_a_light_terminal() {
        let white = Theme::light().rtt_normal;
        assert_eq!(printed_on(white, PAINTED_PAPER), Color::Reset);
        assert_eq!(printed_on(white, Ground::Painted), white);
        let green = rgb(printed_on(Color::Rgb(0, 210, 70), PAINTED_PAPER));
        assert!(contrast(green, PAPER) > 3.9);
    }

    #[test]
    fn background_from_its_color_or_colorfgbg() {
        for dark in [
            (0, 0, 0),
            (0, 43, 54),
            (40, 42, 54),
            (0, 0, 170),
            (90, 90, 90),
        ] {
            assert_eq!(Background::of_color(dark), Background::Dark(Some(dark)));
        }
        for light in [
            (255, 255, 255),
            (253, 246, 227),
            (200, 220, 200),
            (150, 150, 150),
        ] {
            assert_eq!(Background::of_color(light), Background::Light(Some(light)));
        }
        assert_eq!(Background::from_colorfgbg("15;0"), Background::Dark(None));
        assert_eq!(
            Background::from_colorfgbg("0;default;15"),
            Background::Light(None)
        );
        assert_eq!(Background::from_colorfgbg("0;default"), Background::Unknown);
        assert_eq!(Background::from_colorfgbg(""), Background::Unknown);
    }

    #[test]
    fn the_light_theme_paints_only_where_the_terminal_is_not_light() {
        let cream = (253, 246, 227);
        let own = Ground::Light {
            paper: cream,
            paint: false,
        };
        for theme_light in [false, true] {
            assert_eq!(ground(theme_light, Background::Light(Some(cream))), own);
        }
        assert_eq!(ground(true, Background::Dark(None)), PAINTED_PAPER);
        assert_eq!(ground(true, Background::Unknown), PAINTED_PAPER);
        assert_eq!(ground(false, Background::Unknown), Ground::Painted);
    }

    #[test]
    fn a_known_background_is_left_to_show() {
        let light = ground(false, Background::Light(None));
        let dark = ground(false, Background::Dark(Some((40, 42, 54))));
        for ground in [light, dark, ground(false, Background::Dark(None))] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
            buf[(0, 0)]
                .set_bg(Color::Black)
                .set_fg(Color::Rgb(200, 0, 0));
            buf[(1, 0)].set_bg(Color::Rgb(0, 0, 0));
            buf[(2, 0)].set_bg(Color::Rgb(80, 200, 220));
            finish_buffer(&mut buf, &Theme::nord(), ground, ColorDepth::True);
            assert_eq!(buf[(0, 0)].bg, Color::Reset, "{ground:?}");
            assert_eq!(
                (buf[(1, 0)].fg, buf[(1, 0)].bg),
                (Color::Reset, Color::Reset)
            );
            assert_ne!(buf[(2, 0)].bg, Color::Reset, "keeps highlights");
        }
    }

    #[test]
    fn every_theme_is_readable_on_any_background() {
        let backgrounds = [
            (255, 255, 255),
            (253, 246, 227), // solarized light
            (200, 220, 200),
            (0, 0, 0),
            (0, 43, 54),  // solarized dark
            (40, 42, 54), // dracula
            (60, 60, 60),
            (0, 0, 170),
            (60, 10, 60),
        ];
        for bg in backgrounds {
            for i in 0..crate::ui::HELP_THEMES.len() {
                let t = crate::cli::ThemeName::at_idx(i).to_theme();
                for c in t
                    .targets
                    .into_iter()
                    .chain([t.grad_low, t.grad_mid, t.grad_high])
                {
                    let out = match Background::of_color(bg) {
                        Background::Light(_) => on_paper(c, bg),
                        _ => text_on_dark(c, bg),
                    };
                    let want = contrast(c, (0, 0, 0)).min(DARK_CONTRAST) - 0.15;
                    let got = contrast(out, bg);
                    assert!(got >= want, "{} {c:?} on {bg:?}: {out:?} {got:.1}", t.name);
                }
            }
        }
    }

    #[test]
    fn fading_to_black_fades_to_the_background() {
        let bg = (40, 42, 54);
        assert_eq!(on_dark((0, 0, 0), bg), bg);
        assert_eq!(on_dark((255, 80, 0), bg), (255, 80, 0));
        // A grid line a little lighter than black stays lighter than `bg`.
        assert!(contrast(text_on_dark((40, 40, 40), bg), bg) > 1.3);
    }
}
