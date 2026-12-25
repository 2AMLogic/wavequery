//! Analog measurements on a signal that is linear between samples:
//! interpolated threshold crossings, time-weighted window statistics and
//! settling time.
//!
//! A [`Waveform`] pairs a strictly increasing time slice with a value slice,
//! so the measurements need no reader. Each treats the window as part of the
//! signal: an edge that falls between samples is interpolated, and so is a
//! crossing on its segment.

use num_rational::BigRational;
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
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

    /// Interpolates at an exact coordinate, rounding only the resulting value.
    /// Returns `None` outside the sampled range.
    pub fn value_at_rational(&self, at: &BigRational) -> Option<f64> {
        let next = self.time.partition_point(|&t| rational(t) < *at);
        let hi = *self.time.get(next)?;
        if rational(hi) == *at {
            return Some(self.value[next]);
        }
        if next == 0 {
            return None;
        }
        exact_value_at(at, self.segment(next)).to_f64()
    }

    /// The exact maximum (`Greater`) or minimum (`Less`) over the closed
    /// window `[start, end]`, and the first coordinate that holds it.
    /// `rounded` is that extremum as [`Self::stats`] reports it for the same
    /// window. An edge between samples is evaluated on its original segment,
    /// so a value that rounds onto a level is still ordered against it.
    pub(crate) fn exact_extremum(
        &self,
        start: f64,
        end: f64,
        side: Ordering,
        rounded: f64,
    ) -> (f64, BigRational) {
        let exact = |t: f64| {
            let next = self.time.partition_point(|&sample| sample < t);
            if self.time[next] == t {
                rational(self.value[next])
            } else {
                exact_value_at(&rational(t), self.segment(next))
            }
        };
        // Only a sample that reports the extremum can hold it, and all such
        // samples are equal, so the first stands for the rest.
        let inside = self
            .time
            .iter()
            .zip(self.value)
            .find(|&(&t, &v)| start < t && t < end && v == rounded)
            .map(|(&t, _)| t);
        let mut best = (start, exact(start));
        for t in inside.into_iter().chain([end]) {
            let value = exact(t);
            if value.cmp(&best.1) == side {
                best = (t, value);
            }
        }
        best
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
        self.stats_in(TimeBound::Binary(start), TimeBound::Binary(end))
    }

    /// Statistics over a window whose bounds can retain exact decimal coordinates.
    pub fn stats_in(&self, start: TimeBound<'_>, end: TimeBound<'_>) -> Result<Stats, Error> {
        self.check_window(start, end)?;
        let mut corners = self.indexed_corners(start, end);
        let first = corners.next().expect("validated window has a corner").value;
        let (min, max) = corners.clone().fold((first, first), |(min, max), corner| {
            (min.min(corner.value), max.max(corner.value))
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
            let exact_duration = match (start, end) {
                (TimeBound::Binary(_), TimeBound::Binary(_)) => None,
                _ => Some(start.duration_to(end)),
            };
            let root_duration = sqrt_span(start.rounded(), end.rounded());
            let mut t0 = start;
            for corner in corners {
                let t = corner.time;
                let b = corner.value / unit;
                let midpoint = a.midpoint(b);
                // Mix the segment means and mean squares by elapsed time.
                let root_weight = if let Some(duration) = &exact_duration {
                    let segment = t0.duration_to(t);
                    let fraction = &segment / start.duration_to(t);
                    mean = (rational(mean) + fraction * (rational(midpoint) - rational(mean)))
                        .to_f64()
                        .expect("weighted mean between finite values");
                    root_fraction(segment / duration)
                } else {
                    mean = linear_at(t0.rounded(), start.rounded(), t.rounded(), midpoint, mean);
                    sqrt_span(t0.rounded(), t.rounded()) / root_duration
                };

                // The exact segment mean square is midpoint² + (b-a)²/12.
                let segment_rms = midpoint.hypot((b - a) / 12.0_f64.sqrt());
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
            .settling_entry_in(
                TimeBound::Binary(start),
                TimeBound::Binary(end),
                target,
                tolerance,
            )?
            .map(|entry| match entry {
                SettlingEntry::WindowStart => start,
                SettlingEntry::BandEntry(event) => event.time(),
            }))
    }

    /// Settling entry using the requested coordinates for inclusive band membership.
    pub fn settling_entry_in(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        target: f64,
        tolerance: f64,
    ) -> Result<Option<SettlingEntry>, Error> {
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
                        None => SettlingEntry::WindowStart,
                        Some(from) => {
                            SettlingEntry::BandEntry(self.band_entry(from, corner, low, high))
                        }
                    });
                }
            } else {
                settled = None;
            }
            previous = Some(corner.time.rounded());
        }
        Ok(settled)
    }

    /// Whether the signal is within `[low, high]` at `corner`, bounds
    /// included. Between samples the decision is made exactly on the original
    /// segment, not on a rounded interpolated value or crossing time.
    fn in_band(&self, corner: Corner<'_>, low: f64, high: f64) -> bool {
        let (t, v, next) = (corner.time, corner.value, corner.next);
        if next == 0 || t == TimeBound::Binary(self.time[next]) {
            return low <= v && v <= high;
        }
        let segment = self.segment(next);
        let at = t.rational();
        compare_on_segment(&at, segment, low) != Ordering::Less
            && compare_on_segment(&at, segment, high) != Ordering::Greater
    }

    /// When the signal, out of band at `from` and in band at the corner
    /// `to`, entered the band. Both corners lie on the segment that ends at
    /// sample `to.next`.
    fn band_entry(&self, from: f64, to: Corner<'_>, low: f64, high: f64) -> EventTime {
        let next = to.next;
        let (t0, t1, v0, v1) = self.segment(next);
        let edge = if v0 > v1 { high } else { low };
        let mut entry = EventTime::interpolate(t0, t1, v0, v1, edge);
        entry.rounded = entry.rounded.clamp(from, to.time.rounded());
        entry
    }

    /// The window must lie inside the sampled range, start first.
    fn check_window(&self, start: TimeBound<'_>, end: TimeBound<'_>) -> Result<(), Error> {
        match (self.time.first(), self.time.last()) {
            (Some(&first), Some(&last))
                if TimeBound::Binary(first) <= start
                    && start <= end
                    && end <= TimeBound::Binary(last) =>
            {
                Ok(())
            }
            _ => Err(Error::Window {
                start: start.rounded(),
                end: end.rounded(),
            }),
        }
    }

    /// The value at `time` on the segment that ends at sample `next`.
    fn interpolate(&self, next: usize, time: f64) -> f64 {
        let segment = self.segment(next);
        if time == segment.0 {
            return segment.2;
        }
        if time == segment.1 {
            return segment.3;
        }
        // Round only the final value, as the crossing search does, so a
        // point measurement agrees with the crossing at the same coordinate.
        interpolated(time, segment)
    }

    /// Endpoints of the segment ending at sample `next` (which has a predecessor).
    fn segment(&self, next: usize) -> (f64, f64, f64, f64) {
        (
            self.time[next - 1],
            self.time[next],
            self.value[next - 1],
            self.value[next],
        )
    }

    /// The corners in the closed window, including its interpolated edges.
    fn indexed_corners<'w>(
        &'w self,
        start: TimeBound<'w>,
        end: TimeBound<'w>,
    ) -> impl Iterator<Item = Corner<'w>> + Clone + 'w {
        let first = self.time.partition_point(|&t| TimeBound::Binary(t) < start);
        let last = self.time.partition_point(|&t| TimeBound::Binary(t) <= end);
        let inside = (first..last).map(|next| Corner {
            time: TimeBound::Binary(self.time[next]),
            value: self.value[next],
            next,
        });
        let boundary = |time, next| {
            let value = match time {
                TimeBound::Binary(t) => self.interpolate(next, t),
                TimeBound::Exact(at) => exact_value_at(at, self.segment(next))
                    .to_f64()
                    .expect("value between finite samples"),
            };
            Corner { time, value, next }
        };
        let head = (TimeBound::Binary(self.time[first]) != start).then(|| boundary(start, first));
        let tail = (start < end && TimeBound::Binary(self.time[last - 1]) != end)
            .then(|| boundary(end, last));
        head.into_iter().chain(inside).chain(tail)
    }
}

/// A native waveform coordinate or an exact user-supplied tick count.
#[derive(Clone, Copy, Debug)]
pub enum TimeBound<'a> {
    /// A sample coordinate or a native floating-point window bound.
    Binary(f64),
    /// An exact tick count used for interpolation, durations and comparisons.
    Exact(&'a BigRational),
}

impl<'a> TimeBound<'a> {
    fn rounded(self) -> f64 {
        match self {
            Self::Binary(t) => t,
            Self::Exact(t) => t.to_f64().expect("rational converts to floating point"),
        }
    }

    fn rational(self) -> Cow<'a, BigRational> {
        match self {
            Self::Binary(t) => Cow::Owned(rational(t)),
            Self::Exact(t) => Cow::Borrowed(t),
        }
    }

    fn duration_to(self, end: Self) -> BigRational {
        end.rational().as_ref() - self.rational().as_ref()
    }
}

impl PartialEq for TimeBound<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.partial_cmp(other) == Some(Ordering::Equal)
    }
}

impl PartialOrd for TimeBound<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match (*self, *other) {
            (Self::Binary(a), Self::Binary(b)) => a.partial_cmp(&b),
            (Self::Binary(a), _) if !a.is_finite() => a.partial_cmp(&0.0),
            (_, Self::Binary(b)) if !b.is_finite() => 0.0f64.partial_cmp(&b),
            _ => Some(self.rational().cmp(&other.rational())),
        }
    }
}

#[derive(Clone, Copy)]
struct Corner<'a> {
    time: TimeBound<'a>,
    value: f64,
    // Index of the sample that ends this segment.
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

/// Square root of a positive duration fraction no greater than one. A
/// subnormal weight can lose all its significant bits before the root.
fn root_fraction(weight: BigRational) -> f64 {
    let rounded = weight.to_f64().expect("finite fraction");
    if rounded >= f64::MIN_POSITIVE {
        return rounded.sqrt();
    }
    // Scaling by 2^2044 brings every weight with a representable square
    // root into range. Undo the scale after taking the root.
    let scaled = BigRational::new_raw(weight.numer() << 2044, weight.denom().clone());
    scaled.to_f64().expect("scaled fraction").sqrt() * f64::MIN_POSITIVE
}

/// Exact rational value of a finite binary sample or coordinate.
fn rational(value: f64) -> BigRational {
    BigRational::from_float(value).expect("finite waveform coordinate or value")
}

/// Evaluate the segment without rounding its slope or the requested offset.
fn exact_value_at(t: &BigRational, (t0, t1, v0, v1): (f64, f64, f64, f64)) -> BigRational {
    let (t0, v0) = (rational(t0), rational(v0));
    let offset = (t - &t0) * (rational(v1) - &v0) / (rational(t1) - t0);
    v0 + offset
}

/// The value at `t` on a segment, rounded once from the exact result.
fn interpolated(t: f64, segment: (f64, f64, f64, f64)) -> f64 {
    exact_in_floats(t, segment).unwrap_or_else(|| {
        exact_value_at(&rational(t), segment)
            .to_f64()
            .expect("value between finite samples")
    })
}

/// `a + b` when it is exactly representable (Knuth's two-sum residue is zero).
fn exact_sum(a: f64, b: f64) -> Option<f64> {
    let sum = a + b;
    let virtual_b = sum - a;
    let residue = (a - (sum - virtual_b)) + (b - virtual_b);
    (sum.is_finite() && residue == 0.0).then_some(sum)
}

/// A product or quotient is usable when it is zero or far from the limits
/// where its fused-multiply-add residue could overflow or underflow.
fn in_exact_range(x: f64) -> bool {
    x == 0.0 || (1e-200..1e200).contains(&x.abs())
}

/// Evaluates the segment in floating point and returns the result only when
/// every step was exact, so it equals the rational evaluation. `None` sends
/// the caller to the rational path.
fn exact_in_floats(t: f64, (t0, t1, v0, v1): (f64, f64, f64, f64)) -> Option<f64> {
    let dt = exact_sum(t, -t0)?;
    let dv = exact_sum(v1, -v0)?;
    let width = exact_sum(t1, -t0)?;
    let product = dt * dv;
    if !in_exact_range(product)
        || (product == 0.0 && dt != 0.0 && dv != 0.0)
        || dt.mul_add(dv, -product) != 0.0
    {
        return None;
    }
    let offset = product / width;
    if !in_exact_range(offset) || offset.mul_add(width, -product) != 0.0 {
        return None;
    }
    let value = exact_sum(v0, offset)?;
    // The rational path yields a positive zero.
    Some(if value == 0.0 { 0.0 } else { value })
}

fn compare_on_segment(t: &BigRational, segment: (f64, f64, f64, f64), level: f64) -> Ordering {
    // A finite settling target plus or minus its tolerance can overflow.
    if level.is_infinite() {
        return 0.0_f64.total_cmp(&level);
    }
    exact_value_at(t, segment).cmp(&rational(level))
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// Where the final uninterrupted interval within the settling band begins.
#[derive(Clone, Copy, Debug)]
pub enum SettlingEntry {
    /// The entire window, including its requested start, is in band.
    WindowStart,
    /// The signal entered the band on this segment inside the window.
    BandEntry(EventTime),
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
        // Invert the original segment exactly and round only the resulting
        // coordinate. Rounding the fraction first can move an exact crossing
        // by a whole tick or even outside its own point window.
        let rounded = interpolated(level, (v0, v1, t0, t1));
        Self {
            rounded,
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
        if let Some(segment) = self.segment {
            if at < segment.t0 {
                return Ordering::Greater;
            }
            if at > segment.t1 {
                return Ordering::Less;
            }
        }
        self.compare_rational_time(&rational(at))
    }

    /// Orders the event against the caller's exact rational coordinate.
    pub fn compare_rational_time(self, at: &BigRational) -> Ordering {
        let Some(LevelCrossing {
            t0,
            t1,
            v0,
            v1,
            level,
        }) = self.segment
        else {
            return rational(self.rounded).cmp(at);
        };
        if at < &rational(t0) {
            return Ordering::Greater;
        }
        if at > &rational(t1) {
            return Ordering::Less;
        }
        let order = compare_on_segment(at, (t0, t1, v0, v1), level);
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
        self.next_edge().map(|(_, event)| event)
    }

    /// Like [`Self::next_crossing`], with the direction of the crossing:
    /// [`Edge::Rising`] or [`Edge::Falling`], never [`Edge::Either`].
    pub fn next_edge(&mut self) -> Option<(Edge, EventTime)> {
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
            let direction = if rising {
                self.below = false;
                Edge::Rising
            } else {
                self.above = false;
                Edge::Falling
            };
            let event = EventTime::interpolate(t0, t1, v0, v1, self.threshold);
            return Some((direction, event));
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
    fn the_exact_float_path_agrees_with_rational_interpolation() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut fast = 0;
        for i in 0..20_000 {
            // Small integers and halves often take the fast path; the wide
            // draws force the rational fallback.
            let scale = if i % 4 == 0 { 1e-3 } else { 0.5 };
            let draw = |bits: u64| ((bits % 4001) as f64 - 2000.0) * scale;
            let t0 = draw(next());
            let t1 = t0 + 1.0 + (next() % 64) as f64 * scale.abs();
            let t = t0 + (next() % 1000) as f64 / 1000.0 * (t1 - t0);
            let (v0, v1) = (draw(next()), draw(next()));
            let segment = (t0, t1, v0, v1);
            let exact = exact_value_at(&rational(t), segment).to_f64().unwrap();
            let expected = if exact == 0.0 { 0.0 } else { exact };
            if let Some(value) = exact_in_floats(t, segment) {
                fast += 1;
                assert_eq!(value.to_bits(), expected.to_bits(), "{segment:?} at {t}");
            }
            assert_eq!(interpolated(t, segment), expected);
        }
        assert!(fast > 1000, "the fast path was taken {fast} times");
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
        for stats in [
            pulse.stats(0.0, 1e200).unwrap(),
            pulse
                .stats_in(TimeBound::Exact(&rational(0.0)), TimeBound::Binary(1e200))
                .unwrap(),
        ] {
            assert!(relative_error(stats.mean, 0.5e-200) < 1e-14);
            assert_close(stats.rms, 1.0 / 3.0_f64.sqrt(), 1e-14);
        }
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
