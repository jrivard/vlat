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

//! Per-column caches that resample a history to a chart's width, keeping peaks and drops.

use crate::state::GraphColCache;
use crate::types::Sample;

/// Combine two samples into one taking the peak RTT - drops dominate, otherwise
/// the higher RTT wins.  Used when multiple source samples map to a single output
/// column so that brief spikes survive aggregation.
pub(super) fn combine_peak(a: &Sample, b: &Sample) -> Sample {
    if a.is_drop() || b.is_drop() {
        return Sample::Drop;
    }
    let av = a.rtt().unwrap_or(0.0);
    let bv = b.rtt().unwrap_or(0.0);
    let peak = av.max(bv);
    if peak > 0.0 {
        Sample::Hit(peak)
    } else {
        Sample::Pending
    }
}

/// Peak-aggregate a chunk of source samples into a single output sample.
fn bucket_peak(chunk: &[Sample]) -> Sample {
    if chunk.is_empty() {
        return Sample::Pending;
    }
    if chunk.iter().any(|s| s.is_drop()) {
        return Sample::Drop;
    }
    let peak = chunk.iter().filter_map(|s| s.rtt()).fold(0.0_f64, f64::max);
    if peak > 0.0 {
        Sample::Hit(peak)
    } else {
        Sample::Pending
    }
}

/// Map `src` (up to `span_cols` most-recent samples) into exactly `out_cols` output columns.
///
/// **Stretch** (take ≤ out_cols): each source sample fans out across multiple columns using a
/// right-anchored mapping so the newest sample always occupies the rightmost column.
///
/// **Compression** (take > out_cols): bucket-aggregate by peak RTT - each output column
/// represents `take/out_cols` source samples and shows the peak (drops dominate) so brief
/// spikes survive the down-sampling.  Right-anchored: rightmost bucket holds the newest.
///
/// Returns the resampled vec and `data_end` - the number of columns with real data
/// (remaining columns to the right are `Sample::Pending` padding during fill-up).
pub(super) fn resample_to_cols(
    hist: &[Sample],
    span_cols: usize,
    out_cols: usize,
) -> (Vec<Sample>, usize) {
    if out_cols == 0 || span_cols == 0 {
        return (vec![Sample::Pending; out_cols], 0);
    }
    let take = span_cols.min(hist.len());

    // ── Compression: bucket-aggregate take samples into out_cols cols, peak per bucket.
    // Only with a full span of history: less must not stretch over the whole
    // width, or it would be drawn (and labelled) as covering the full span.
    if take == span_cols && take > out_cols {
        let src = &hist[hist.len() - take..];
        let mut v = vec![Sample::Pending; out_cols];
        for (col, slot) in v.iter_mut().enumerate() {
            let lo = (col * take) / out_cols;
            let hi = ((col + 1) * take) / out_cols;
            *slot = bucket_peak(&src[lo..hi]);
        }
        return (v, out_cols);
    }

    // ── Stretch/fill-up: left-anchored, fixed horizontal scale ──────────────
    // Oldest sample is at column 0; newest at data_end-1.  Blank columns are
    // on the RIGHT and disappear as history accumulates.  The scale is fixed:
    // each column represents span_cols/out_cols source samples throughout.
    let src = &hist[hist.len() - take..];
    let data_end = (take * out_cols).div_ceil(span_cols).min(out_cols);
    let mut v = vec![Sample::Pending; out_cols];
    for (col, slot) in v.iter_mut().enumerate().take(data_end) {
        let rc = data_end - 1 - col;
        let src_hi = take - rc * take / data_end;
        let src_lo = (take - (rc + 1) * take / data_end).min(src_hi.saturating_sub(1));
        if src_lo >= src.len() {
            break;
        }
        let chunk = &src[src_lo..src_hi.min(src.len())];
        *slot = bucket_peak(chunk);
    }
    (v, data_end)
}

/// Incrementally update the column cache for one target.
///
/// Uses a fixed advance rate of `out_cols/span_cols` columns per sample
/// throughout both fill-up and steady-state, so the horizontal scale is
/// constant and columns are stable (no shimmer from variable rate).
///
/// Each new source sample is processed individually:
///  - If `frac` does not cross an integer boundary, the sample is folded into
///    the live (rightmost) bucket as a peak - drops dominate, otherwise the
///    higher RTT wins.  This means brief spikes that share a bucket with
///    faster samples still survive into the displayed graph.
///  - If `frac` crosses one or more boundaries, those columns are "frozen"
///    and the sample starts a fresh live bucket on the right.  In stretch
///    mode (advance > 1) a single sample may freeze multiple columns.
///
/// - Fill-up (data_end < out_cols): each column advance appends on the right;
///   the blank region on the right shrinks as history accumulates.
/// - Steady-state (data_end == out_cols): each column advance evicts the
///   leftmost column and appends a new one on the right (scrolls left).
///
/// Viewport/span changes invalidate the cache and trigger a full rebuild.
pub(super) fn update_col_cache(
    cache: &mut GraphColCache,
    hist: &[Sample],
    push_count: usize, // monotonic total pushes - stays accurate when hist.len() is capped
    span_cols: usize,
    out_cols: usize,
) {
    // ── Cache invalidation ──────────────────────────────────────────────────
    if cache.out_cols != out_cols || cache.span_cols != span_cols || cache.cols.len() != out_cols {
        let drain_count = cache.drain_count;
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        *cache = GraphColCache {
            cols,
            data_end,
            frac: 0.0,
            push_count,
            out_cols,
            span_cols,
            drain_count,
        };
        return;
    }

    // Use push_count (not hist.len()) so that push+drain cycles at capacity
    // are detected as new samples - hist.len() stays constant when capped.
    let new_samples = push_count.saturating_sub(cache.push_count);
    cache.push_count = push_count;

    if new_samples == 0 {
        return;
    }

    // Catching up from a long pause / huge backlog: rebuild from scratch
    // rather than running a long per-sample loop.
    if new_samples > out_cols.saturating_mul(2) {
        let drain_count = cache.drain_count;
        let (cols, data_end) = resample_to_cols(hist, span_cols, out_cols);
        cache.cols = cols;
        cache.data_end = data_end;
        cache.frac = 0.0;
        cache.drain_count = drain_count;
        return;
    }

    let advance = out_cols as f64 / span_cols as f64;
    let recent_start = hist.len().saturating_sub(new_samples);

    for sample in hist[recent_start..].iter() {
        cache.frac += advance;
        let cols_for_sample = cache.frac.floor() as usize;

        if cols_for_sample == 0 {
            // Live bucket: combine into the rightmost column as peak so spikes
            // are preserved when multiple samples share a column.
            if cache.data_end == 0 {
                cache.cols[0] = sample.clone();
                cache.data_end = 1;
            } else {
                let live = &mut cache.cols[cache.data_end - 1];
                *live = combine_peak(live, sample);
            }
            continue;
        }

        cache.frac -= cols_for_sample as f64;
        for _ in 0..cols_for_sample {
            if cache.data_end < out_cols {
                cache.cols[cache.data_end] = sample.clone();
                cache.data_end += 1;
            } else {
                cache.drain_count += 1;
                cache.cols.drain(..1);
                cache.cols.push(sample.clone());
            }
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::state::GraphColCache;
    use crate::types::Sample;

    fn hit(v: f64) -> Sample {
        Sample::Hit(v)
    }

    // ── combine_peak ────────────────────────────────────────────────────

    #[test]
    fn combine_peak_takes_max_rtt() {
        assert_eq!(combine_peak(&hit(10.0), &hit(20.0)), Sample::Hit(20.0));
        assert_eq!(combine_peak(&hit(20.0), &hit(10.0)), Sample::Hit(20.0));
    }

    #[test]
    fn combine_peak_drop_dominates() {
        assert_eq!(combine_peak(&Sample::Drop, &hit(10.0)), Sample::Drop);
        assert_eq!(combine_peak(&hit(10.0), &Sample::Drop), Sample::Drop);
    }

    #[test]
    fn combine_peak_pending_with_hit_returns_hit() {
        assert_eq!(
            combine_peak(&Sample::Pending, &hit(15.0)),
            Sample::Hit(15.0)
        );
        assert_eq!(
            combine_peak(&hit(15.0), &Sample::Pending),
            Sample::Hit(15.0)
        );
    }

    #[test]
    fn combine_peak_pending_with_pending_stays_pending() {
        assert_eq!(
            combine_peak(&Sample::Pending, &Sample::Pending),
            Sample::Pending
        );
    }

    // ── bucket_peak ─────────────────────────────────────────────────────

    #[test]
    fn bucket_peak_empty_is_pending() {
        assert_eq!(bucket_peak(&[]), Sample::Pending);
    }

    #[test]
    fn bucket_peak_picks_max_rtt() {
        let chunk = vec![hit(10.0), hit(50.0), hit(20.0), hit(100.0), hit(30.0)];
        assert_eq!(bucket_peak(&chunk), Sample::Hit(100.0));
    }

    #[test]
    fn bucket_peak_drop_dominates_over_hits() {
        let chunk = vec![hit(10.0), hit(200.0), Sample::Drop, hit(50.0)];
        assert_eq!(bucket_peak(&chunk), Sample::Drop);
    }

    #[test]
    fn bucket_peak_all_pending_is_pending() {
        let chunk = vec![Sample::Pending, Sample::Pending];
        assert_eq!(bucket_peak(&chunk), Sample::Pending);
    }

    // ── resample_to_cols compression ────────────────────────────────────

    #[test]
    fn resample_compression_preserves_spike_peak() {
        // 10 samples → 5 cols (compression 2:1).  A single spike anywhere should
        // surface as the peak of its bucket rather than be averaged or dropped.
        let mut hist = vec![hit(10.0); 10];
        hist[3] = hit(500.0); // spike in bucket [2,4)
        let (cols, data_end) = resample_to_cols(&hist, 10, 5);
        assert_eq!(data_end, 5);
        assert_eq!(cols.len(), 5);
        assert_eq!(
            cols[1],
            hit(500.0),
            "bucket containing index 3 must show 500"
        );
        assert!(
            cols.iter().any(|s| s == &hit(500.0)),
            "spike must survive compression"
        );
    }

    #[test]
    fn resample_compression_drop_overrides_bucket() {
        let mut hist = vec![hit(10.0); 10];
        hist[5] = Sample::Drop;
        let (cols, _) = resample_to_cols(&hist, 10, 5);
        assert_eq!(cols[2], Sample::Drop, "drop in bucket [4,6) must dominate");
    }

    #[test]
    fn resample_compression_right_anchored() {
        // newest sample (index 9) must occupy the rightmost bucket
        let mut hist = vec![hit(10.0); 10];
        hist[9] = hit(999.0);
        let (cols, _) = resample_to_cols(&hist, 10, 5);
        assert_eq!(cols[4], hit(999.0));
    }

    // ── resample_to_cols stretch ────────────────────────────────────────

    #[test]
    fn resample_stretch_left_anchored_fillup() {
        // 3 samples, span_cols=10, out_cols=5 - partial fill, oldest at col 0.
        let hist = vec![hit(10.0), hit(20.0), hit(30.0)];
        let (cols, data_end) = resample_to_cols(&hist, 10, 5);
        assert!(data_end <= 5, "should not exceed out_cols");
        assert!(data_end >= 1, "should fill at least 1 col");
        // the rightmost real column should reflect the newest sample
        let last = cols[..data_end].last().unwrap();
        assert_eq!(*last, hit(30.0));
        // padding to the right is Pending
        for c in cols.iter().skip(data_end) {
            assert_eq!(*c, Sample::Pending);
        }
    }

    // ── update_col_cache spike preservation ─────────────────────────────

    fn fill_cache(
        cache: &mut GraphColCache,
        hist: &mut Vec<Sample>,
        push_count: &mut usize,
        span_cols: usize,
        out_cols: usize,
        samples: &[Sample],
    ) {
        for s in samples {
            hist.push(s.clone());
            *push_count += 1;
            update_col_cache(cache, hist, *push_count, span_cols, out_cols);
        }
    }

    #[test]
    fn resample_keeps_the_time_scale_when_history_is_shorter_than_the_span() {
        // 600 samples of a 3600-sample span fill 1/6 of the width, even though
        // there are more samples than columns (zooming out with 'x').
        let hist = vec![hit(10.0); 600];
        let (cols, data_end) = resample_to_cols(&hist, 3600, 120);
        assert_eq!(data_end, 20);
        assert!(cols[..20].iter().all(|c| c == &hit(10.0)));
        assert!(cols[20..].iter().all(Sample::is_pending));
        // Every sample still lands in some bucket, so no spike is lost.
        for i in 0..hist.len() {
            let mut spiky = hist.clone();
            spiky[i] = hit(500.0);
            let (cols, _) = resample_to_cols(&spiky, 3600, 120);
            assert!(cols.contains(&hit(500.0)), "spike at {i} lost");
        }
    }

    #[test]
    fn update_col_cache_preserves_spike_within_bucket() {
        // span_cols=10, out_cols=5 → advance=0.5, 2 samples per col.
        // A spike at sample 1 (within bucket containing samples 0,1) must NOT
        // be discarded when sample 2 (lower RTT) advances the column.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 5];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            10,
            5,
            &[hit(10.0), hit(500.0), hit(20.0)],
        );
        // After 3 samples (frac 0.5, 1.0, 1.5): bucket 0 = peak(s0, s1) = 500,
        // bucket 1 = s2 = 20 (live, possibly fed forward).
        // The spike must be visible somewhere in the cached cols.
        assert!(
            cache.cols[..cache.data_end]
                .iter()
                .any(|s| s == &hit(500.0)),
            "spike must be visible in cached cols: got {:?}",
            &cache.cols[..cache.data_end]
        );
    }

    #[test]
    fn update_col_cache_live_edge_updates_between_advances() {
        // advance=0.25 (1 col per 4 samples).  Successive non-advancing samples
        // must update the live edge as a peak so spikes appear immediately.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 4];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(10.0)]);
        assert_eq!(cache.cols[0], hit(10.0));
        // Spike arrives BEFORE the bucket completes - it must show on the live edge.
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(200.0)]);
        assert_eq!(
            cache.cols[cache.data_end - 1],
            hit(200.0),
            "live edge must reflect in-progress peak"
        );
        // A subsequent lower sample within the same bucket must NOT erase the peak.
        fill_cache(&mut cache, &mut hist, &mut pc, 16, 4, &[hit(15.0)]);
        assert_eq!(
            cache.cols[cache.data_end - 1],
            hit(200.0),
            "peak must survive a lower follow-up sample within the bucket"
        );
    }

    #[test]
    fn update_col_cache_steady_state_scrolls_left() {
        // span_cols=4, out_cols=4 → advance=1, every sample shifts the cache by 1.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 4];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            4,
            4,
            &[hit(1.0), hit(2.0), hit(3.0), hit(4.0)],
        );
        assert_eq!(cache.data_end, 4);
        assert_eq!(&cache.cols, &[hit(1.0), hit(2.0), hit(3.0), hit(4.0)]);
        // One more sample should drop the leftmost and append on the right.
        fill_cache(&mut cache, &mut hist, &mut pc, 4, 4, &[hit(5.0)]);
        assert_eq!(&cache.cols, &[hit(2.0), hit(3.0), hit(4.0), hit(5.0)]);
    }

    #[test]
    fn update_col_cache_drop_propagates_into_bucket() {
        // 2 samples per col (advance=0.5).  A Drop within the bucket dominates.
        let mut cache = GraphColCache::new();
        cache.cols = vec![Sample::Pending; 5];
        let mut hist = Vec::new();
        let mut pc = 0;
        fill_cache(
            &mut cache,
            &mut hist,
            &mut pc,
            10,
            5,
            &[hit(10.0), Sample::Drop, hit(20.0)],
        );
        assert!(
            cache.cols[..cache.data_end].iter().any(|s| s.is_drop()),
            "drop must surface in cached cols"
        );
    }
}
