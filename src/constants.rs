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

// CLI defaults
pub const DEFAULT_TCP_PORT: u16 = 80;
pub const DEFAULT_UDP_PORT: u16 = 33434;
pub const DEFAULT_DNS_PORT: u16 = 53;
pub const DEFAULT_TLS_PORT: u16 = 443;
pub const DEFAULT_NTP_PORT: u16 = 123;
pub const DEFAULT_SSH_PORT: u16 = 22;
pub const DEFAULT_SMTP_PORT: u16 = 25;
pub const DEFAULT_SMTPS_PORT: u16 = 465;
pub const DEFAULT_QUIC_PORT: u16 = 443;
pub const DEFAULT_DNS_QUERY: &str = "example.net";

// Probe timeout ceiling - applies to all probe types
pub const MAX_PROBE_TIMEOUT_SECS: f64 = 60.0;

// Maximum number of targets vlat will probe in one run, after expanding any
// IP range / CIDR target specs. Applies regardless of how the targets were
// specified (explicit list, range, or CIDR block).
pub const MAX_TARGETS: usize = 256;

// App timing
pub const UI_TICK_MS: u64 = 1000;
pub const FAST_TICK_MS: u64 = 200;
pub const WARNING_DISMISS_SECS: u64 = 5;

// Sessions
pub const SESSION_MAX_TARGET_LISTS: usize = 20; // unnamed target lists with saved runs; named and presets are exempt
pub const SESSION_MAX_PER_TARGET_LIST: usize = 20; // runs kept of each, named or not
pub const SESSION_SAVE_SECS: u64 = 60; // periodic session-save interval

// --summary-json: how often the summary snapshot file is rewritten when no
// explicit --summary-json-interval is given.
pub const SUMMARY_JSON_DEFAULT_SECS: u64 = 5;

// Events column (ui/events_cell.rs): every event is gone EVENT secs after it
// happened, so the whole fade below has to fit in that. A drop counts as
// repeated if another began within REPEAT secs. A glyph's look follows how long it has shown what it shows now - not the event's age - so a steady
// state (an ongoing outage, a lasting trend) goes quiet. On a change the glyph
// blinks inverse once for FLASH secs (events only; the UI runs at the fast tick
// meanwhile so the blink is crisp), then steps on a shared BEAT that every row
// crosses at the same moment: it pulses bold/normal for PULSE_BEATS beats,
// holds plain, turns to a lighter glyph shape at MID_BEAT, and to the lightest
// shape, dimmed, at LIGHT_BEAT.
pub const EVENTS_FLASH_SECS: f64 = 0.6;
pub const EVENTS_BEAT_SECS: f64 = 1.0;
pub const EVENTS_PULSE_BEATS: u64 = 2;
pub const EVENTS_MID_BEAT: u64 = 3;
pub const EVENTS_LIGHT_BEAT: u64 = 4;
pub const EVENTS_EVENT_SECS: f64 = 5.0;
pub const EVENTS_REPEAT_SECS: f64 = 30.0;

// Overdue (`TargetState::is_overdue`): an up target that has gone quiet but
// hasn't timed out yet. A probe is late after srtt + 4 x rttvar (TCP's
// retransmit rule), and never sooner than this.
pub const OVERDUE_MIN_WAIT_MS: f64 = 500.0;
// One late probe may be a lone loss, so it takes this many.
pub const OVERDUE_LATE_PROBES: usize = 2;
// A probe with no result this long after its timeout was cancelled.
pub const CANCELLED_GRACE_MS: f64 = 2_000.0;

// Status text: how long without a failure before a target that has had losses
// reads plain "ok · no loss for T" again, instead of "ok now · N lost, ...".
pub const STATUS_ALL_CLEAR_SECS: u64 = 3_600;

// Status grading (state.rs `StatusGrade`, worded in ui/status_text.rs). Each
// grade has an ENTER threshold and a lower STAY threshold (hysteresis), so a
// value hovering near a boundary doesn't flip the word back and forth.
//
// Loss grades use window loss %, once the window holds enough resolved probes.
pub const GRADE_LOSS_MIN_SAMPLES: usize = 20;
// Between this many and GRADE_LOSS_MIN_SAMPLES only heavy loss is called: at
// least GRADE_EARLY_STRUGGLING_PCT, since 3 drops in 10 may be a blip.
pub const GRADE_EARLY_LOSS_MIN_SAMPLES: usize = 10;
pub const GRADE_EARLY_STRUGGLING_PCT: f64 = 50.0;
pub const GRADE_LOSSY_ENTER_PCT: f64 = 5.0;
pub const GRADE_LOSSY_STAY_PCT: f64 = 3.0;
pub const GRADE_STRUGGLING_ENTER_PCT: f64 = 25.0;
pub const GRADE_STRUGGLING_STAY_PCT: f64 = 20.0;
// An outage is this many consecutive drops; 2+ outages in the window = flapping.
// 3, not 2: heavy random loss produces pairs of drops by chance, and that's
// "struggling", not on/off flapping.
pub const GRADE_OUTAGE_MIN_DROPS: u32 = 3;
pub const GRADE_FLAPPING_OUTAGES: usize = 2;
// The status and lately columns and the grades behind them describe
// recent behaviour: they judge only the last GRADE_SPAN_SECS (or more, see below) of the stats
// window (all of it, if shorter), whatever --window is. Lifetime mode keeps a
// window of this length for them.
pub const GRADE_SPAN_SECS: u64 = 120;
// Slow pollers need longer to collect enough results to grade, so the span is
// at least this many probe intervals (`state::grade_span_secs`). Above
// GRADE_LOSS_MIN_SAMPLES, so uneven arrival times don't take the count below it.
pub const GRADE_SPAN_PROBES: u64 = 25;
// Quality grades judge every reply in the grading span (above), and jitpct
// every reply in the stats window (or the whole run); both need at least this
// many to say anything. If some probes were lost, the verdict waits
// for GRADE_QUALITY_MIN_LOSSY, when heavy loss can be told from a blip.
pub const GRADE_QUALITY_MIN_SAMPLES: usize = 5;
pub const GRADE_QUALITY_MIN_LOSSY: usize = GRADE_EARLY_LOSS_MIN_SAMPLES;
// Their medians are cached per target. Up to GRADE_MEDIANS_FULL_N replies they
// are re-sorted on every update; beyond that, at most once per
// GRADE_MEDIANS_REFRESH_SECS per GRADE_MEDIANS_FULL_N replies, capped at
// GRADE_MEDIANS_MAX_REFRESH_SECS - so a 24h run at 1s re-sorts ~86k values every
// 30s, not every probe. (Medians of that many replies barely move in 30s.)
pub const GRADE_MEDIANS_FULL_N: usize = 1_000;
pub const GRADE_MEDIANS_REFRESH_SECS: f64 = 1.0;
pub const GRADE_MEDIANS_MAX_REFRESH_SECS: f64 = 30.0;
// slow: window median vs --warn-rtt (enter at it, stay above this fraction of it).
pub const GRADE_SLOW_STAY_FRAC: f64 = 0.9;
// degraded: window median vs the target's own slow-moving baseline, both as a
// ratio and an absolute gap (so 0.3ms -> 0.7ms on a LAN isn't "degraded").
pub const GRADE_BASELINE_TAU_SECS: f64 = 3_600.0;
// No "degraded" until the baseline is this old (it has nothing to compare to yet).
pub const GRADE_BASELINE_WARMUP_SECS: f64 = 120.0;
pub const GRADE_DEGRADED_ENTER_RATIO: f64 = 2.0;
pub const GRADE_DEGRADED_STAY_RATIO: f64 = 1.5;
pub const GRADE_DEGRADED_ENTER_MS: f64 = 5.0;
pub const GRADE_DEGRADED_STAY_MS: f64 = 3.0;
// jittery: median probe-to-probe jitter vs median RTT.
pub const GRADE_JITTERY_ENTER_RATIO: f64 = 0.3;
pub const GRADE_JITTERY_STAY_RATIO: f64 = 0.2;
pub const GRADE_JITTERY_ENTER_MS: f64 = 5.0;
pub const GRADE_JITTERY_STAY_MS: f64 = 3.0;
// spiky: p99 vs median RTT - mostly fine, with occasional big outliers.
pub const GRADE_SPIKY_ENTER_RATIO: f64 = 4.0;
pub const GRADE_SPIKY_STAY_RATIO: f64 = 3.0;
pub const GRADE_SPIKY_ENTER_MS: f64 = 20.0;
pub const GRADE_SPIKY_STAY_MS: f64 = 15.0;
// Trends (improving / worsening): the last RECENT_SECS of the stats window vs
// the rest of it, each side needing MIN_SAMPLES resolved probes. Only clear
// changes count (both a ratio and an absolute gap), with hysteresis.
pub const GRADE_TREND_RECENT_SECS: f64 = 60.0;
pub const GRADE_TREND_MIN_SAMPLES: usize = 10;
pub const GRADE_LOSS_TREND_ENTER_PP: f64 = 5.0; // percentage points
pub const GRADE_LOSS_TREND_STAY_PP: f64 = 2.0;
pub const GRADE_LOSS_TREND_ENTER_RATIO: f64 = 1.5;
pub const GRADE_LATENCY_TREND_ENTER_RATIO: f64 = 1.25; // of the median
pub const GRADE_LATENCY_TREND_STAY_RATIO: f64 = 1.1;
pub const GRADE_LATENCY_TREND_ENTER_MS: f64 = 5.0;
pub const GRADE_LATENCY_TREND_STAY_MS: f64 = 3.0;

// Window / graph-width limits
pub const WINDOW_MIN_SECS: u64 = 10;
/// Default stats window (`--window`; must match its clap default_value).
/// Long enough to be a stable picture, short enough to still move; lifetime
/// is `-w 0`.
pub const DEFAULT_WINDOW_SECS: u64 = 3_600;
pub const WINDOW_MAX_SECS: u64 = 86_400; // 24 h

// Animation
pub const GRAPH_ANIM_SECS: f64 = 1.5;
pub const BAR_ANIM_SECS: f64 = 6.0;
pub const SCALE_DECREASE_HOLD_SECS: f64 = 30.0;
/// Auto chart scale (ms) until any target has replied.
pub const INITIAL_SCALE_MS: f64 = 10.0;
/// Smallest chart scale (ms), auto or fixed. Below it a chart would mostly show
/// the local machine's own timing noise.
pub const MIN_SCALE_MS: f64 = 0.5;

// Latency coloring tiers (pct deviation from recent p95)
pub const TIER_FAST_PCT: f64 = -0.75; // below this → fast (green)
pub const TIER_HIGH_PCT: f64 = 0.75; // above this → high (red)

// UI layout
pub const SINGLE_HISTORY_ROWS: u16 = 0; // history rows shown above stats in single view (adjust with Up/Down)
pub const DIALOG_ROWS: u16 = 12;
// Sorting.  Targets glide to their places one at a time, a row per step or as
// many as it takes to be done within the cap (all at once if even a step per
// target is too many).
pub const SORT_STEP_MS: u64 = 1600; // a multiple of FAST_TICK_MS
pub const SORT_GLIDE_SECS: u64 = 32; // cap on a regular re-sort
pub const SORT_GLIDE_USER_SECS: u64 = 16; // cap on the first sort, and after the user changes it
pub const SORT_FIRST_RESULTS: u64 = 5; // results half the targets need for the first sort
pub const SORT_MARK_SECS: u64 = 8; // how long a moved row keeps its arrow and highlight, if nothing else moves
pub const SORT_ARROW_FRAME_MS: u64 = 400; // each frame of that arrow
pub const FREEZE_NOTICE_SECS: u64 = 5;
pub const SORT_NOTICE_SECS: u64 = 5;
pub const THEME_NOTICE_SECS: u64 = 5;
pub const AXIS_NOTICE_SECS: u64 = 5;
pub const VIEW_NOTICE_SECS: u64 = 5;
pub const ASCII_NOTICE_SECS: u64 = 5;
pub const DNS_NOTICE_SECS: u64 = 5;
/// How long the single view's Up/Down history hint shows after entering it
/// (Up/Down presses don't show it again).
pub const HISTORY_HINT_SECS: u64 = 10;
/// How long the single view's newest history row stays highlighted after it
/// arrives.
pub const HISTORY_ARRIVAL_MS: u64 = 300;
/// A gap between two probes' send times this many intervals long, and at
/// least `PAUSE_MIN_SECS`, is a pause (the machine slept, vlat was stopped):
/// the history rows mark it.
pub const PAUSE_MIN_INTERVALS: f64 = 3.0;
pub const PAUSE_MIN_SECS: f64 = 2.0;
/// After a scale change's bar sweep (`BAR_ANIM_SECS`), the single view's
/// scale ruler stays up this long, then fades out over `RULER_FADE_SECS`.
pub const RULER_HOLD_SECS: f64 = 3.0;
/// How long the scale ruler stays up, before fading, when shown without a
/// scale change: after Up/Down or a terminal resize.
pub const RULER_SHOW_SECS: f64 = 4.0;
pub const RULER_FADE_SECS: f64 = 3.0;
pub const THEME_LABEL_SECS: u64 = 3;
