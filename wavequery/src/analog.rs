//! Analog measurements on a signal that is linear between samples:
//! interpolated threshold crossings, time-weighted window statistics and
//! settling time.
//!
//! A [`Waveform`] pairs a strictly increasing time slice with a value slice,
//! so the measurements need no reader. Each treats the window as part of the
//! signal: an edge that falls between samples is interpolated, and so is a
//! crossing on its segment.

use std::cmp::Ordering;
use std::fmt;

/// A sampled signal, linear between adjacent samples.
#[derive(Clone, Copy, Debug)]
pub struct Waveform<'a> {
    time: &'a [f64],
    value: &'a [f64],
}

impl<'a> Waveform<'a> {
    /// Pairs each time in `time` with the value at the same index of `value`.
    ///
    /// Times must be strictly increasing and every number finite; any other
    /// pair is an error. Fewer than two samples is accepted: such a signal
    /// has no crossing, and no window longer than a point lies inside its
    /// range.
    pub fn new(time: &'a [f64], value: &'a [f64]) -> Result<Self, Error> {
        if time.len() != value.len() {
            return Err(Error::LengthMismatch {
                time: time.len(),
                value: value.len(),
            });
        }
        let mut previous = f64::NEG_INFINITY;
        for (index, (&t, &v)) in time.iter().zip(value).enumerate() {
            if !t.is_finite() || !v.is_finite() {
                return Err(Error::NonFiniteSample(index));
            }
            if t <= previous {
                return Err(Error::NonIncreasingTime(index));
            }
            previous = t;
        }
        Ok(Self { time, value })
    }

    pub(crate) fn sample_times(&self) -> &[f64] {
        self.time
    }

    /// The value at `time`, interpolated linearly between its neighbouring
    /// samples. `None` outside the sampled range.
    pub fn value_at(&self, time: f64) -> Option<f64> {
        let next = self.time.partition_point(|&t| t < time);
        if self.time.get(next) == Some(&time) {
            return Some(self.value[next]);
        }
        if next == 0 || next == self.time.len() {
            return None;
        }
        Some(self.interpolate(next, time))
    }

    /// A search for the times at which the signal crosses `threshold`.
    pub fn crossings(&self, threshold: f64) -> Crossings<'a> {
        Crossings {
            waveform: *self,
            threshold,
            edge: Edge::Either,
            hysteresis: 0.0,
        }
    }

    /// The statistics of the signal over the closed window `[start, end]`,
    /// which must lie inside the sampled range or is an [`Error::Window`].
    ///
    /// A zero-length window holds one value: it is the `min`, the `max` and
    /// the `mean`, and its absolute value is the `rms`.
    pub fn stats(&self, start: f64, end: f64) -> Result<Stats, Error> {
        self.check_window(start, end)?;
        let mut corners = self.corners(start, end);
        let (mut t0, first) = corners.next().expect("validated window has a corner");
        let (min, max) = corners.clone().fold((first, first), |(min, max), (_, v)| {
            (min.min(v), max.max(v))
        });
        let peak = min.abs().max(max.abs());
        let (mean, rms) = if min == max {
            (min, min.abs())
        } else {
            // Scale small signals up. For large signals one bit of headroom
            // suffices for the difference between any two normalized samples.
            let unit = peak.min(2.0);
            let mut a = first / unit;
            let mut mean = a;
            let mut rms = 0.0_f64;
            let root_duration = sqrt_span(start, end);
            for (t, v) in corners {
                let b = v / unit;
                let midpoint = a.midpoint(b);
                // Mix the trapezoidal means in proportion to their durations.
                mean = linear_at(t0, start, t, midpoint, mean);

                // The exact segment mean square is midpoint² + (b-a)²/12.
                // Accumulate its time-weighted contribution as a vector norm.
                let segment_rms = midpoint.hypot((b - a) / 12.0_f64.sqrt());
                let root_weight = sqrt_span(t0, t) / root_duration;
                rms = rms.hypot(segment_rms * root_weight);
                (t0, a) = (t, b);
            }
            ((mean * unit).clamp(min, max), (rms * unit).min(peak))
        };
        Ok(Stats {
            min,
            max,
            peak_to_peak: max - min,
            mean,
            rms,
        })
    }

    /// The earliest time in the closed window `[start, end]` from which the
    /// signal stays within `tolerance` of `target` until `end`.
    ///
    /// `None` when the signal is outside that band at `end`. The window must
    /// lie inside the sampled range, `tolerance` be finite and nonnegative
    /// and `target` finite.
    pub fn settling_time(
        &self,
        start: f64,
        end: f64,
        target: f64,
        tolerance: f64,
    ) -> Result<Option<f64>, Error> {
        Ok(self
            .settling_entry(start, end, target, tolerance)?
            .map(EventTime::time))
    }

    /// The same entry as [`Self::settling_time`], retaining its segment for
    /// callers that need to check the precision of the timestamp.
    pub fn settling_entry(
        &self,
        start: f64,
        end: f64,
        target: f64,
        tolerance: f64,
    ) -> Result<Option<EventTime>, Error> {
        self.check_window(start, end)?;
        if !target.is_finite() {
            return Err(Error::NonFiniteLevel(target));
        }
        if !tolerance.is_finite() || tolerance < 0.0 {
            return Err(Error::NegativeWidth(tolerance));
        }
        let (low, high) = (target - tolerance, target + tolerance);
        let (mut settled, mut previous) = (None, None);
        for corner in self.indexed_corners(start, end) {
            if self.in_band(corner, low, high) {
                if settled.is_none() {
                    settled = Some(match previous {
                        None => EventTime {
                            rounded: corner.time,
                            segment: None,
                        },
                        Some(from) => self.band_entry(from, corner, low, high),
                    });
                }
            } else {
                settled = None;
            }
            previous = Some(corner.time);
        }
        Ok(settled)
    }

    /// Whether the signal is within `[low, high]` at `corner`, bounds
    /// included. Between samples the decision is made exactly on the original
    /// segment, not on a rounded interpolated value or crossing time.
    fn in_band(&self, corner: Corner, low: f64, high: f64) -> bool {
        let (t, v, next) = (corner.time, corner.value, corner.next);
        if next == 0 || self.time[next] == t {
            return low <= v && v <= high;
        }
        let segment = (
            self.time[next - 1],
            self.time[next],
            self.value[next - 1],
            self.value[next],
        );
        compare_on_segment(t, segment, low) != Ordering::Less
            && compare_on_segment(t, segment, high) != Ordering::Greater
    }

    /// When the signal, out of band at `from` and in band at the corner
    /// `to`, entered the band. Both corners lie on the segment that ends at
    /// sample `to.next`.
    fn band_entry(&self, from: f64, to: Corner, low: f64, high: f64) -> EventTime {
        let next = to.next;
        let (t0, t1) = (self.time[next - 1], self.time[next]);
        let (v0, v1) = (self.value[next - 1], self.value[next]);
        let edge = if v0 > v1 { high } else { low };
        let mut entry = EventTime::interpolate(t0, t1, v0, v1, edge);
        entry.rounded = entry.rounded.clamp(from, to.time);
        entry
    }

    /// The window must lie inside the sampled range, start first.
    fn check_window(&self, start: f64, end: f64) -> Result<(), Error> {
        match (self.time.first(), self.time.last()) {
            (Some(&first), Some(&last)) if first <= start && start <= end && end <= last => Ok(()),
            _ => Err(Error::Window { start, end }),
        }
    }

    /// The value at `time` on the segment that ends at sample `next`.
    fn interpolate(&self, next: usize, time: f64) -> f64 {
        let (t0, t1) = (self.time[next - 1], self.time[next]);
        linear_at(time, t0, t1, self.value[next - 1], self.value[next])
    }

    /// The `(time, value)` corners of the signal over `[start, end]`.
    fn corners(&self, start: f64, end: f64) -> impl Iterator<Item = (f64, f64)> + Clone + '_ {
        self.indexed_corners(start, end)
            .map(|corner| (corner.time, corner.value))
    }

    /// The corners of the signal over `[start, end]`: every sample inside
    /// it, with the edges interpolated when they fall between samples. The
    /// window must lie inside the sampled range.
    fn indexed_corners(&self, start: f64, end: f64) -> impl Iterator<Item = Corner> + Clone + '_ {
        let first = self.time.partition_point(|&t| t < start);
        let last = self.time.partition_point(|&t| t <= end);
        let inside = (first..last).map(|next| Corner {
            time: self.time[next],
            value: self.value[next],
            next,
        });
        let head = (self.time[first] != start).then(|| Corner {
            time: start,
            value: self.interpolate(first, start),
            next: first,
        });
        let tail = (start < end && self.time[last - 1] != end).then(|| Corner {
            time: end,
            value: self.interpolate(last, end),
            next: last,
        });
        head.into_iter().chain(inside).chain(tail)
    }
}

/// A `(time, value)` corner of a signal over a window. `next` is the index
/// of the sample that ends the segment the corner lies on.
#[derive(Clone, Copy)]
struct Corner {
    time: f64,
    value: f64,
    next: usize,
}

/// Square root of the distance between finite endpoints, even if their
/// difference exceeds the range of an `f64`.
fn sqrt_span(a: f64, b: f64) -> f64 {
    let distance = (a - b).abs();
    if distance.is_infinite() {
        (0.5 * a - 0.5 * b).abs().sqrt() * std::f64::consts::SQRT_2
    } else {
        distance.sqrt()
    }
}

/// Orders the segment's linear value at `t` against `level`, where
/// `segment` is `(t0, t1, v0, v1)` and `t0 < t1`.
///
/// The value is `v0 + (t - t0)(v1 - v0)/(t1 - t0)`, so it exceeds `level`
/// exactly when `(t - t0)(v1 - v0) > (level - v0)(t1 - t0)`. That sign is
/// computed without rounding using error-free sums and products. If an
/// intermediate overflows (extreme amplitudes), the rounded interpolated
/// value is compared instead.
fn compare_on_segment(t: f64, (t0, t1, v0, v1): (f64, f64, f64, f64), level: f64) -> Ordering {
    let [a, b, c, d] = [(t, t0), (v1, v0), (level, v0), (t1, t0)].map(|(x, y)| two_sum(x, -y));
    let mut sum = Expansion::default();
    for (x, y, sign) in [(a, b, 1.0), (c, d, -1.0)] {
        for p in [x.0, x.1] {
            for q in [y.0, y.1] {
                let product = p * q;
                sum.add(sign * product);
                sum.add(sign * p.mul_add(q, -product));
            }
        }
    }
    match sum.sign() {
        Some(order) => order,
        None => linear_at(t, t0, t1, v0, v1).total_cmp(&level),
    }
}

/// `(sum, error)` with `sum + error == a + b` exactly.
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let b_virtual = sum - a;
    let error = (a - (sum - b_virtual)) + (b - b_virtual);
    (sum, error)
}

/// A nonoverlapping floating-point expansion: an exact running sum.
struct Expansion {
    parts: [f64; 40],
    len: usize,
    finite: bool,
}

impl Default for Expansion {
    fn default() -> Self {
        Self {
            parts: [0.0; 40],
            len: 0,
            finite: true,
        }
    }
}

impl Expansion {
    /// Adds `x` exactly (Shewchuk's grow-expansion).
    fn add(&mut self, x: f64) {
        let mut carry = x;
        let mut kept = 0;
        for i in 0..self.len {
            let (sum, error) = two_sum(carry, self.parts[i]);
            carry = sum;
            if error != 0.0 {
                self.parts[kept] = error;
                kept += 1;
            }
        }
        if carry != 0.0 {
            self.parts[kept] = carry;
            kept += 1;
        }
        self.finite &= carry.is_finite();
        self.len = kept;
    }

    /// The sign of the exact sum, or `None` if rounding was not exact.
    fn sign(&self) -> Option<Ordering> {
        if !self.finite {
            return None;
        }
        Some(match self.len.checked_sub(1) {
            None => Ordering::Equal,
            Some(top) => self.parts[top].total_cmp(&0.0),
        })
    }
}

/// Interpolate between two endpoints at an interior coordinate or exact hit.
/// Either axis may run in either direction.
pub(crate) fn linear_at(x: f64, x0: f64, x1: f64, y0: f64, y1: f64) -> f64 {
    if x == x0 {
        return y0;
    }
    if x == x1 {
        return y1;
    }
    // Work from the nearer endpoint so a small offset survives rounding.
    let left = (x - x0).abs();
    let right = (x1 - x).abs();
    let (part, near, far) = if left <= right {
        (left, y0, y1)
    } else {
        (right, y1, y0)
    };
    let width = (x1 - x0).abs();
    let weight = if width.is_infinite() {
        (part * 0.5) / (0.5 * x1 - 0.5 * x0).abs()
    } else {
        part / width
    };
    let delta = far - near;
    if delta.is_infinite() {
        near * (1.0 - weight) + far * weight
    } else if weight < f64::MIN_POSITIVE {
        // The ratio itself can underflow while its product is representable.
        let root_weight = part.sqrt() / sqrt_span(x0, x1);
        near + (delta * root_weight) * root_weight
    } else {
        weight.mul_add(delta, near)
    }
}

/// The direction in which a signal crosses a threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Upward through the threshold.
    Rising,
    /// Downward through the threshold.
    Falling,
    /// Both directions, in time order.
    Either,
}

/// A search for the crossings of one threshold, interpolated on the segment
/// where each occurs. Created by [`Waveform::crossings`].
///
/// Equality belongs to the upper side. With the default search, touching
/// the threshold at a single sample from below and returning below gives a
/// rising and a falling crossing at that timestamp. Touching from above
/// and returning above gives no crossing.
#[derive(Clone, Copy, Debug)]
pub struct Crossings<'a> {
    waveform: Waveform<'a>,
    threshold: f64,
    edge: Edge,
    hysteresis: f64,
}

impl<'a> Crossings<'a> {
    /// Counts only crossings in `edge`; a new search counts both.
    pub fn edge(self, edge: Edge) -> Self {
        Self { edge, ..self }
    }

    /// Ignores crossings within a deadband of `± band` around the threshold.
    ///
    /// A rising crossing counts only after the signal has been at or below
    /// `threshold - band` since the previous counted rising crossing, and a
    /// falling one only after it has been at or above `threshold + band`
    /// since the previous counted falling one. The directions are
    /// independent, so with a band they need not alternate.
    pub fn hysteresis(self, band: f64) -> Self {
        Self {
            hysteresis: band,
            ..self
        }
    }

    /// The crossing times in nondecreasing order. An error when `threshold` is
    /// not finite or the hysteresis is negative or not finite.
    pub fn iter(self) -> Result<CrossingsIter<'a>, Error> {
        let Self {
            waveform,
            threshold,
            edge,
            hysteresis,
        } = self;
        if !threshold.is_finite() {
            return Err(Error::NonFiniteLevel(threshold));
        }
        if !hysteresis.is_finite() || hysteresis < 0.0 {
            return Err(Error::NegativeWidth(hysteresis));
        }
        let (low, high) = (threshold - hysteresis, threshold + hysteresis);
        let below = waveform.value.first().is_some_and(|&v| v <= low);
        let above = waveform.value.first().is_some_and(|&v| v >= high);
        Ok(CrossingsIter {
            waveform,
            threshold,
            edge,
            low,
            high,
            next: 0,
            below,
            above,
        })
    }

    /// The time of the crossing number `n`, counting from zero, or `None`
    /// when the signal has fewer crossings.
    pub fn nth(self, n: usize) -> Result<Option<f64>, Error> {
        Ok(self.iter()?.nth(n))
    }
}

/// The crossings of one search, in time order. Created by [`Crossings::iter`].
#[derive(Clone, Debug)]
pub struct CrossingsIter<'a> {
    waveform: Waveform<'a>,
    threshold: f64,
    edge: Edge,
    low: f64,
    high: f64,
    next: usize,
    below: bool,
    above: bool,
}

/// An analog event time, with the original segment for interpolated events.
#[derive(Clone, Copy, Debug)]
pub struct EventTime {
    rounded: f64,
    segment: Option<LevelCrossing>,
}

#[derive(Clone, Copy, Debug)]
struct LevelCrossing {
    t0: f64,
    t1: f64,
    v0: f64,
    v1: f64,
    level: f64,
}

impl EventTime {
    fn interpolate(t0: f64, t1: f64, v0: f64, v1: f64, level: f64) -> Self {
        Self {
            rounded: linear_at(level, v0, v1, t0, t1),
            segment: Some(LevelCrossing {
                t0,
                t1,
                v0,
                v1,
                level,
            }),
        }
    }

    /// The timestamp rounded to floating point.
    pub fn time(self) -> f64 {
        self.rounded
    }

    /// Orders the event against a finite time on the original segment, before
    /// rounding its timestamp. An event can round to a tick on either side.
    pub fn compare_time(self, at: f64) -> Ordering {
        let Some(LevelCrossing {
            t0,
            t1,
            v0,
            v1,
            level,
        }) = self.segment
        else {
            return self.rounded.partial_cmp(&at).expect("finite time");
        };
        if at < t0 {
            return Ordering::Greater;
        }
        if at > t1 {
            return Ordering::Less;
        }
        let order = if at == t0 {
            v0.partial_cmp(&level)
                .expect("finite samples and crossing level")
        } else if at == t1 {
            v1.partial_cmp(&level)
                .expect("finite samples and crossing level")
        } else {
            compare_on_segment(at, (t0, t1, v0, v1), level)
        };
        if v0 < v1 {
            order.reverse()
        } else {
            order
        }
    }
}

impl CrossingsIter<'_> {
    /// Advances the same search as `next`, retaining the crossing's segment
    /// for comparisons with window boundaries.
    pub fn next_crossing(&mut self) -> Option<EventTime> {
        let (time, value) = (self.waveform.time, self.waveform.value);
        while let Some(&t1) = time.get(self.next + 1) {
            let i = self.next;
            self.next += 1;
            let (t0, v0, v1) = (time[i], value[i], value[i + 1]);
            let rising = self.below && v0 < self.threshold && self.threshold <= v1;
            let falling = self.above && v1 < self.threshold && self.threshold <= v0;
            self.below |= v1 <= self.low;
            self.above |= v1 >= self.high;
            let hit = match self.edge {
                Edge::Rising => rising,
                Edge::Falling => falling,
                Edge::Either => rising || falling,
            };
            if !hit {
                continue;
            }
            if rising {
                self.below = false;
            } else {
                self.above = false;
            }
            return Some(EventTime::interpolate(t0, t1, v0, v1, self.threshold));
        }
        None
    }
}

impl Iterator for CrossingsIter<'_> {
    type Item = f64;

    fn next(&mut self) -> Option<f64> {
        self.next_crossing().map(EventTime::time)
    }
}

/// The statistics of a signal over a closed time window, counting the
/// interpolated window edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// The smallest value on the window.
    pub min: f64,
    /// The largest value on the window.
    pub max: f64,
    /// `max - min`.
    pub peak_to_peak: f64,
    /// The area under the signal divided by the window length.
    pub mean: f64,
    /// The square root of the area under the squared signal divided by the
    /// window length, with the square integrated exactly over each segment.
    pub rms: f64,
}

/// A signal or argument a measurement cannot use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    /// The time and value slices have different lengths.
    LengthMismatch {
        /// The number of times.
        time: usize,
        /// The number of values.
        value: usize,
    },
    /// A time or value is not a finite number. Holds the sample index.
    NonFiniteSample(usize),
    /// A time does not exceed the previous one. Holds the sample index.
    NonIncreasingTime(usize),
    /// A window does not lie inside the sampled range, or ends before it
    /// starts. Holds its bounds.
    Window {
        /// The first time of the window.
        start: f64,
        /// The last time of the window.
        end: f64,
    },
    /// A width (`hysteresis` or `tolerance`) is negative or not finite. Holds
    /// the width.
    NegativeWidth(f64),
    /// A level (`threshold` or `target`) is not finite. Holds the level.
    NonFiniteLevel(f64),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch { time, value } => {
                write!(f, "time has {time} samples but value has {value}")
            }
            Self::NonFiniteSample(index) => write!(f, "sample {index} is not a finite number"),
            Self::NonIncreasingTime(index) => {
                write!(f, "time at sample {index} does not exceed the previous one")
            }
            Self::Window { start, end } => write!(
                f,
                "window [{start}, {end}] must lie inside the sampled time range, its start no later than its end"
            ),
            Self::NegativeWidth(width) => write!(f, "width {width} must be finite and nonnegative"),
            Self::NonFiniteLevel(level) => write!(f, "level {level} must be finite"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const STEP_TIME: [f64; 4] = [0.0, 1.0, 2.0, 4.0];
    const STEP_VALUE: [f64; 4] = [0.0, 0.0, 2.0, 2.0];

    fn waveform<'a>(time: &'a [f64], value: &'a [f64]) -> Waveform<'a> {
        Waveform::new(time, value).expect("valid samples")
    }

    fn crossings(time: &[f64], value: &[f64], threshold: f64) -> Vec<f64> {
        waveform(time, value)
            .crossings(threshold)
            .iter()
            .expect("valid search")
            .collect()
    }

    fn relative_error(actual: f64, expected: f64) -> f64 {
        (actual / expected - 1.0).abs()
    }

    fn assert_close(actual: f64, expected: f64, tolerance: f64) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} is not within {tolerance} of {expected}"
        );
    }

    fn assert_crossings(actual: Vec<f64>, expected: &[f64]) {
        assert!(
            actual.len() == expected.len()
                && actual
                    .iter()
                    .zip(expected)
                    .all(|(actual, &expected)| (actual - expected).abs() < 1e-12),
            "{actual:?} vs {expected:?}"
        );
    }

    /// Samples `signal` from `0` to `8` time constants at `τ/1000` (τ = 1).
    fn sampled(signal: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
        let time: Vec<f64> = (0..=8000).map(|i| i as f64 / 1000.0).collect();
        let value: Vec<f64> = time.iter().map(|&t| signal(t)).collect();
        (time, value)
    }

    #[test]
    fn statistics_are_time_weighted() {
        let stats = waveform(&STEP_TIME, &STEP_VALUE).stats(0.0, 4.0).unwrap();
        assert_close(stats.mean, 1.25, 1e-12);
        assert_close(stats.rms, (7.0_f64 / 3.0).sqrt(), 1e-12);
        assert_close(stats.min, 0.0, 1e-12);
        assert_close(stats.max, 2.0, 1e-12);
        assert_close(stats.peak_to_peak, 2.0, 1e-12);
        assert_eq!(STEP_VALUE.iter().sum::<f64>() / 4.0, 1.0);

        let time = [0.0, 1.0, 3.0, 4.0];
        let value = [-2.0, -1.0, 1.0, 2.0];
        let ramp = waveform(&time, &value);
        let stats = ramp.stats(0.0, 4.0).unwrap();
        assert_close(stats.mean, 0.0, 1e-12);
        assert_close(stats.rms, 2.0 / 3.0_f64.sqrt(), 1e-12);
        assert_close(stats.peak_to_peak, 4.0, 1e-12);
    }

    #[test]
    fn sine_statistics_tolerate_mixed_steps() {
        let time: Vec<f64> = (0..500)
            .map(|i| i as f64 / 1000.0)
            .chain((0..250).map(|i| 0.5 + i as f64 / 500.0))
            .chain([1.0])
            .collect();
        let value: Vec<f64> = time.iter().map(|&t| (2.0 * PI * t).sin()).collect();
        let stats = waveform(&time, &value).stats(0.0, 1.0).unwrap();
        assert_close(stats.mean, 0.0, 1e-5);
        assert_close(stats.rms, 1.0 / 2.0_f64.sqrt(), 1e-5);
    }

    #[test]
    fn rc_rise_and_fall_times_match_the_closed_form() {
        let ln9 = 9.0_f64.ln();
        let (time, value) = sampled(|t| 1.0 - (-t).exp());
        let rise = waveform(&time, &value);
        let high = rise.crossings(0.9).iter().unwrap().next().unwrap();
        let low = rise.crossings(0.1).iter().unwrap().next().unwrap();
        assert!(relative_error(high - low, ln9) < 1e-6, "rise time");

        let (time, value) = sampled(|t| (-t).exp());
        let fall = waveform(&time, &value);
        let high = fall.crossings(0.9).iter().unwrap().next().unwrap();
        let low = fall.crossings(0.1).iter().unwrap().next().unwrap();
        assert!(relative_error(low - high, ln9) < 1e-6, "fall time");
    }

    #[test]
    fn rc_half_crossing_lags_the_step_by_tau_ln_2() {
        const STEP_AT: f64 = 2.0;
        let (time, value) = sampled(|t| {
            if t < STEP_AT {
                0.0
            } else {
                1.0 - (STEP_AT - t).exp()
            }
        });
        let half = waveform(&time, &value)
            .crossings(0.5)
            .iter()
            .unwrap()
            .next()
            .unwrap();
        assert!(relative_error(half - STEP_AT, 2.0_f64.ln()) < 1e-6);
    }

    #[test]
    fn crossings_are_interpolated_on_their_segment() {
        let time = [0.0, 1.0, 4.0, 5.0];
        let value = [0.0, 2.0, 0.0, 0.0];
        let pulse = waveform(&time, &value);
        let search = |threshold, edge| -> Vec<f64> {
            pulse
                .crossings(threshold)
                .edge(edge)
                .iter()
                .unwrap()
                .collect()
        };
        assert_crossings(search(0.5, Edge::Rising), &[0.25]);
        assert_crossings(search(0.5, Edge::Falling), &[3.25]);
        assert_crossings(search(0.5, Edge::Either), &[0.25, 3.25]);
        assert_crossings(search(1.5, Edge::Either), &[0.75, 1.75]);
    }

    #[test]
    fn nth_crossing_counts_from_zero() {
        let time = [0.0, 1.0, 2.0, 3.0];
        let value = [0.0, 2.0, 0.0, 2.0];
        let search = waveform(&time, &value).crossings(0.5);
        assert_crossings(search.iter().unwrap().collect(), &[0.25, 1.75, 2.25]);
        assert_eq!(search.nth(1).unwrap(), Some(1.75));
        assert_eq!(search.nth(2).unwrap(), Some(2.25));
        assert_eq!(search.nth(3).unwrap(), None);
    }

    #[test]
    fn hysteresis_rejects_a_near_threshold_wiggle() {
        let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let value = [0.0, 0.55, 0.45, 0.55, 0.45, 1.0, 0.0];
        assert_crossings(
            crossings(&time, &value, 0.5),
            &[0.5 / 0.55, 1.5, 2.5, 3.5, 4.0 + 0.05 / 0.55, 5.5],
        );
        let clean = waveform(&time, &value)
            .crossings(0.5)
            .hysteresis(0.1)
            .iter()
            .unwrap()
            .collect();
        assert_crossings(clean, &[0.5 / 0.55, 5.5]);
    }

    #[test]
    fn threshold_equality_belongs_to_the_upper_side() {
        let time = [0.3, 0.9, 1.0];
        assert_eq!(crossings(&time, &[0.0, 1.0, 0.0], 1.0), [0.9, 0.9]);
        assert!(crossings(&time, &[1.0, 0.5, 1.0], 0.5).is_empty());
    }

    #[test]
    fn settling_at_a_sample_returns_its_timestamp() {
        let pulse = waveform(&[0.3, 0.9, 1.0], &[0.0, 1.0, 0.0]);
        assert_eq!(pulse.settling_time(0.3, 0.9, 1.0, 0.0).unwrap(), Some(0.9));
    }

    #[test]
    fn settling_at_an_interpolated_window_end_follows_the_band_crossing() {
        // Exactly v(t) = t - 1; the rounded value at t = 1 is not exactly the edge.
        let inside = waveform(&[0.0, 5.0], &[-1.0, 4.0]);
        assert_eq!(inside.crossings(0.0).nth(0).unwrap(), Some(1.0));
        assert_eq!(
            inside.settling_time(0.0, 1.0, -1.0, 1.0).unwrap(),
            Some(0.0)
        );
        let entering = waveform(&[0.0, 3.0], &[-1.0, 2.0]);
        assert_eq!(entering.crossings(0.0).nth(0).unwrap(), Some(1.0));
        assert_eq!(
            entering.settling_time(0.0, 1.0, 1.0, 1.0).unwrap(),
            Some(1.0)
        );
        // A window that ends just outside the band is still not settled.
        assert_eq!(
            inside.settling_time(0.0, 1.0 + 1e-9, -1.0, 1.0).unwrap(),
            None
        );
        assert_eq!(
            entering.settling_time(0.0, 1.0 - 1e-9, 1.0, 1.0).unwrap(),
            None
        );
    }

    #[test]
    fn settling_band_edges_are_decided_exactly_on_the_segment() {
        // v(t) = t exactly; the band edge is hit by a time that does not round.
        let (time, value) = ([0.0, 25.0], [0.0, 25.0]);
        let rising = waveform(&time, &value);
        assert_eq!(rising.settling_time(0.0, 7.0, 8.0, 1.0).unwrap(), Some(7.0));
        let (time, value) = ([0.0, 49.0], [0.0, 49.0]);
        let wide = waveform(&time, &value);
        assert_eq!(wide.settling_time(0.0, 1.0, 0.0, 1.0).unwrap(), Some(0.0));
        // One ulp below the lower bound is outside the band.
        let end = 1.0_f64.next_down();
        assert_eq!(wide.settling_time(0.0, end, 2.0, 1.0).unwrap(), None);
        // Falling segments, by negation.
        let (time, value) = ([0.0, 25.0], [0.0, -25.0]);
        let falling = waveform(&time, &value);
        assert_eq!(
            falling.settling_time(0.0, 7.0, -8.0, 1.0).unwrap(),
            Some(7.0)
        );
        let (time, value) = ([0.0, 49.0], [0.0, -49.0]);
        let wide = waveform(&time, &value);
        assert_eq!(wide.settling_time(0.0, 1.0, 0.0, 1.0).unwrap(), Some(0.0));
        assert_eq!(wide.settling_time(0.0, end, -2.0, 1.0).unwrap(), None);
    }

    #[test]
    fn interpolation_handles_large_opposite_endpoints() {
        let ramp = waveform(&[0.0, 1.0], &[-1e308, 1e308]);
        assert_eq!(ramp.value_at(0.5), Some(0.0));
        assert_eq!(ramp.crossings(0.0).nth(0).unwrap(), Some(0.5));
        assert_eq!(ramp.settling_time(0.0, 1.0, 1e308, 0.0).unwrap(), Some(1.0));

        let wide = waveform(&[-1e308, 1e308], &[1.0, -1.0]);
        assert_eq!(wide.value_at(0.0), Some(0.0));
        assert_eq!(wide.crossings(0.0).nth(0).unwrap(), Some(0.0));
        assert_eq!(
            wide.settling_time(-1e308, 1e308, -0.5, 0.5).unwrap(),
            Some(0.0)
        );
    }

    #[test]
    fn statistics_preserve_large_and_small_amplitudes() {
        for amplitude in [1e308, f64::MAX, -1e-200] {
            let constant = [amplitude; 2];
            let wave = waveform(&[0.0, 1.0], &constant);
            for end in [1.0, 0.0] {
                let stats = wave.stats(0.0, end).unwrap();
                assert_eq!(stats.mean, amplitude);
                assert_eq!(stats.rms, amplitude.abs());
            }
            let values = [0.0, amplitude, amplitude];
            let stats = waveform(&[-1e308, 0.0, 1e308], &values)
                .stats(-1e308, 1e308)
                .unwrap();
            assert!(relative_error(stats.mean, amplitude * 0.75) < 1e-14);
            assert!(relative_error(stats.rms, amplitude.abs() * (2.0_f64 / 3.0).sqrt()) < 1e-14);
        }
    }

    #[test]
    fn a_short_pulse_contributes_even_if_its_time_fraction_underflows() {
        let pulse = waveform(&[0.0, 1e-200, 1e200], &[1e200, 0.0, 0.0]);
        let stats = pulse.stats(0.0, 1e200).unwrap();
        assert!(relative_error(stats.mean, 0.5e-200) < 1e-14);
        assert_close(stats.rms, 1.0 / 3.0_f64.sqrt(), 1e-14);
    }

    #[test]
    fn no_crossing_and_short_signals_are_not_errors() {
        assert_crossings(crossings(&[0.0, 1.0], &[0.0, 0.4], 0.5), &[]);
        assert_crossings(crossings(&[0.0, 1.0], &[2.0, 2.0], 0.5), &[]);
        assert_crossings(crossings(&[], &[], 0.5), &[]);
        assert_crossings(crossings(&[0.0], &[0.0], 0.5), &[]);
        assert_eq!(
            waveform(&[0.0], &[0.0]).crossings(0.5).nth(0).unwrap(),
            None
        );

        let step = waveform(&STEP_TIME, &STEP_VALUE);
        assert_eq!(step.value_at(0.0), Some(0.0));
        assert_eq!(step.value_at(1.5), Some(1.0));
        assert_eq!(step.value_at(4.0), Some(2.0));
        assert_eq!(step.value_at(-0.1), None);
        assert_eq!(step.value_at(4.1), None);
    }

    #[test]
    fn window_edges_are_interpolated() {
        let step = waveform(&STEP_TIME, &STEP_VALUE);
        let stats = step.stats(1.25, 1.75).unwrap();
        assert_close(stats.min, 0.5, 1e-12);
        assert_close(stats.max, 1.5, 1e-12);
        assert_close(stats.peak_to_peak, 1.0, 1e-12);
        assert_close(stats.mean, 1.0, 1e-12);
        assert_close(stats.rms, (13.0_f64 / 12.0).sqrt(), 1e-12);
        let point = step.stats(1.5, 1.5).unwrap();
        assert_close(point.mean, 1.0, 1e-12);
        assert_close(point.rms, 1.0, 1e-12);
    }

    #[test]
    fn settling_time_is_the_last_entry_into_the_band() {
        let time = [0.0, 1.0, 2.0, 3.0, 4.0];
        let value = [2.0, 0.0, 2.0, 0.0, 0.0];
        let ring = waveform(&time, &value);
        assert_eq!(ring.settling_time(0.0, 4.0, 0.0, 1.0).unwrap(), Some(2.5));
        assert_eq!(ring.settling_time(2.75, 4.0, 0.0, 1.0).unwrap(), Some(2.75));
        assert_eq!(ring.settling_time(0.0, 2.0, 0.0, 1.0).unwrap(), None);
        assert_eq!(ring.settling_time(0.0, 4.0, 0.0, 0.0).unwrap(), Some(3.0));
        assert_eq!(
            waveform(&[0.0, 1.0, 2.0], &[-2.0, 0.0, 0.0])
                .settling_time(0.0, 2.0, 0.0, 1.0)
                .unwrap(),
            Some(0.5)
        );
        let time = [0.0, 1.0, 2.0];
        let value = [0.5, -0.5, 0.0];
        let quiet = waveform(&time, &value);
        assert_eq!(quiet.settling_time(0.0, 2.0, 0.0, 1.0).unwrap(), Some(0.0));
        assert_eq!(quiet.settling_time(1.0, 2.0, 0.0, 1.0).unwrap(), Some(1.0));
        let late = quiet.settling_time(1.5, 2.0, 0.0, 0.1).unwrap();
        assert_close(late.unwrap(), 1.8, 1e-12);
    }

    #[test]
    fn invalid_slices_and_arguments_are_errors() {
        let mismatch = Waveform::new(&[0.0, 1.0], &[0.0]).unwrap_err();
        assert_eq!(mismatch, Error::LengthMismatch { time: 2, value: 1 });
        assert_eq!(mismatch.to_string(), "time has 2 samples but value has 1");
        assert_eq!(
            Waveform::new(&[0.0, 0.0], &[0.0, 1.0]).unwrap_err(),
            Error::NonIncreasingTime(1)
        );
        assert_eq!(
            Waveform::new(&[1.0, 0.0], &[0.0, 1.0]).unwrap_err(),
            Error::NonIncreasingTime(1)
        );
        assert_eq!(
            Waveform::new(&[0.0, f64::NAN], &[0.0, 1.0]).unwrap_err(),
            Error::NonFiniteSample(1)
        );
        assert_eq!(
            Waveform::new(&[0.0, 1.0], &[f64::INFINITY, 1.0]).unwrap_err(),
            Error::NonFiniteSample(0)
        );

        let step = waveform(&STEP_TIME, &STEP_VALUE);
        let window = |start, end| Error::Window { start, end };
        assert_eq!(step.stats(-1.0, 4.0).unwrap_err(), window(-1.0, 4.0));
        assert_eq!(step.stats(3.0, 1.0).unwrap_err(), window(3.0, 1.0));
        assert_eq!(
            step.settling_time(0.0, 4.5, 0.0, 1.0).unwrap_err(),
            window(0.0, 4.5)
        );
        assert_eq!(
            step.settling_time(0.0, 4.0, 0.0, -1.0).unwrap_err(),
            Error::NegativeWidth(-1.0)
        );
        assert_eq!(
            step.crossings(0.5).hysteresis(-0.1).iter().unwrap_err(),
            Error::NegativeWidth(-0.1)
        );
        assert!(matches!(
            step.crossings(f64::NAN).iter().unwrap_err(),
            Error::NonFiniteLevel(_)
        ));
    }
}
