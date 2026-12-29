//! Analog measurements on a signal that is linear between samples:
//! interpolated threshold crossings, integrals of signals and products, window statistics,
//! settling time, transition time, and the overshoot and undershoot of a
//! step.
//!
//! A [`Waveform`] pairs a strictly increasing time slice with a value slice,
//! so the measurements need no reader. Each treats the window as part of the
//! signal: an edge that falls between samples is interpolated, and so is a
//! crossing on its segment.
//!
//! The samples are stored `f64` numbers, or the exact values of a pair of
//! signals: their difference or their mean, which a rounded slice could not
//! hold. [`Waveform::pair`] builds one from two waveforms, and every
//! measurement then decides on the exact value and rounds once when it
//! reports.

mod integral;
pub use integral::Integral;

use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;

/// A sample of a [`Waveform`]: a stored number, or a value kept exact.
pub trait Sample: Copy + fmt::Debug {
    /// Whether values derived from the samples (statistics, levels taken from
    /// the signal and settling bands) stay exact until they are compared or
    /// reported.
    const EXACT: bool;
    /// The exact value of the sample.
    fn exact(&self) -> BigRational;
    /// The value rounded to floating point.
    fn rounded(&self) -> f64;
    /// Whether the sample is a finite number.
    fn is_finite(&self) -> bool;
    /// Orders two samples exactly.
    fn compare(&self, other: &Self) -> Ordering;
    /// Orders the sample against a level, which a width may have made
    /// infinite: a finite sample is below positive infinity and above
    /// negative infinity.
    fn against(&self, level: f64) -> Ordering;
    /// The value at `t` on a segment when every floating-point step of the
    /// evaluation is exact, as the rational evaluation gives it. `None` sends
    /// the caller to that path.
    fn interpolated(t: f64, segment: (f64, f64, Self, Self)) -> Option<f64>;
    /// The time at which a segment reaches `level`, when every floating-point
    /// step of the evaluation is exact. `None` sends the caller to the
    /// rational path.
    fn crossing_time(level: f64, segment: (Self, Self, f64, f64)) -> Option<f64>;
}

impl Sample for f64 {
    const EXACT: bool = false;

    fn exact(&self) -> BigRational {
        rational(*self)
    }

    fn rounded(&self) -> f64 {
        *self
    }

    fn is_finite(&self) -> bool {
        f64::is_finite(*self)
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.partial_cmp(other).unwrap_or(Ordering::Equal)
    }

    fn against(&self, level: f64) -> Ordering {
        self.partial_cmp(&level).unwrap_or(Ordering::Equal)
    }

    fn interpolated(t: f64, segment: (f64, f64, Self, Self)) -> Option<f64> {
        exact_in_floats(t, segment)
    }

    fn crossing_time(level: f64, segment: (Self, Self, f64, f64)) -> Option<f64> {
        exact_in_floats(level, segment)
    }
}

/// A sample whose exact value is kept: one of a pair of signals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Exact<'a>(&'a BigRational);

impl Sample for Exact<'_> {
    const EXACT: bool = true;

    fn exact(&self) -> BigRational {
        self.0.clone()
    }

    fn rounded(&self) -> f64 {
        // The difference of two finite samples can exceed the finite range.
        self.0.to_f64().unwrap_or_else(|| {
            if self.0.is_negative() {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }
        })
    }

    fn is_finite(&self) -> bool {
        true
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.0.cmp(other.0)
    }

    fn against(&self, level: f64) -> Ordering {
        if level.is_infinite() {
            0.0_f64.total_cmp(&level)
        } else {
            self.0.cmp(&rational(level))
        }
    }

    fn interpolated(_t: f64, _segment: (f64, f64, Self, Self)) -> Option<f64> {
        None
    }

    fn crossing_time(_level: f64, _segment: (Self, Self, f64, f64)) -> Option<f64> {
        None
    }
}

/// A sampled signal, linear between adjacent samples.
#[derive(Clone, Copy, Debug)]
pub struct Waveform<'a, S: Sample = f64> {
    time: &'a [f64],
    value: &'a [S],
}

impl<'a, S: Sample> Waveform<'a, S> {
    /// Pairs each time in `time` with the value at the same index of `value`.
    ///
    /// Times must be strictly increasing and every number finite; any other
    /// pair is an error. Fewer than two samples is accepted: such a signal
    /// has no crossing, and no window longer than a point lies inside its
    /// range.
    pub fn new(time: &'a [f64], value: &'a [S]) -> Result<Self, Error> {
        if time.len() != value.len() {
            return Err(Error::LengthMismatch {
                time: time.len(),
                value: value.len(),
            });
        }
        let mut previous = f64::NEG_INFINITY;
        for (index, (&t, v)) in time.iter().zip(value).enumerate() {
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

    /// The times of the samples, strictly increasing.
    pub fn time(&self) -> &[f64] {
        self.time
    }

    /// The value at `time`, interpolated linearly between its neighbouring
    /// samples. `None` outside the sampled range.
    pub fn value_at(&self, time: f64) -> Option<f64> {
        let next = self.time.partition_point(|&t| t < time);
        if self.time.get(next) == Some(&time) {
            return Some(self.value[next].rounded());
        }
        if next == 0 || next == self.time.len() {
            return None;
        }
        Some(self.interpolate(next, time))
    }

    /// Interpolates at an exact coordinate, rounding only the resulting value.
    /// Returns `None` outside the sampled range.
    pub fn value_at_rational(&self, at: &BigRational) -> Option<f64> {
        self.exact_at(TimeBound::Exact(at))?.to_f64()
    }

    pub(crate) fn exact_at(&self, at: TimeBound<'_>) -> Option<BigRational> {
        let next = self.time.partition_point(|&t| TimeBound::Binary(t) < at);
        if TimeBound::Binary(*self.time.get(next)?) == at {
            return Some(self.value[next].exact());
        }
        (next > 0).then(|| exact_value_at(&at.rational(), self.segment(next)))
    }

    /// Find the first minimum and maximum in a validated window. Compare
    /// interior samples exactly and window edges exactly, so a rounded
    /// tie cannot change the winning coordinate.
    pub(crate) fn exact_extrema(&self, start: TimeBound<'_>, end: TimeBound<'_>) -> Extrema {
        let first = self
            .time
            .partition_point(|&t| TimeBound::Binary(t) <= start);
        let last = self.time.partition_point(|&t| TimeBound::Binary(t) < end);
        let initial = self.exact_at(start).expect("validated window start");
        let final_value = self.exact_at(end).expect("validated window end");
        let mut min = (start.rounded(), initial.clone());
        let mut max = (start.rounded(), initial.clone());
        if first < last {
            let (mut low, mut high) = (first, first);
            for i in first + 1..last {
                if self.value[i].compare(&self.value[low]) == Ordering::Less {
                    low = i;
                }
                if self.value[i].compare(&self.value[high]) == Ordering::Greater {
                    high = i;
                }
            }
            let candidate = self.value[low].exact();
            if candidate < min.1 {
                min = (self.time[low], candidate);
            }
            let candidate = self.value[high].exact();
            if candidate > max.1 {
                max = (self.time[high], candidate);
            }
        }
        if final_value < min.1 {
            min = (end.rounded(), final_value.clone());
        }
        if final_value > max.1 {
            max = (end.rounded(), final_value.clone());
        }
        Extrema {
            initial,
            final_value,
            min,
            max,
        }
    }

    /// The first coordinate of the minimum and of the maximum in the closed
    /// window `[start, end]`, in that order, counting the interpolated window
    /// edges. The window must lie inside the sampled range or is an
    /// [`Error::Window`].
    ///
    /// A zero-length window holds one value, so both coordinates are
    /// `start`.
    pub fn extrema_at(&self, start: f64, end: f64) -> Result<(f64, f64), Error> {
        let (start, end) = (TimeBound::Binary(start), TimeBound::Binary(end));
        self.check_window(start, end)?;
        let extrema = self.exact_extrema(start, end);
        Ok((extrema.min.0, extrema.max.0))
    }

    /// A search for the times at which the signal crosses `threshold`.
    pub fn crossings(&self, threshold: f64) -> Crossings<'a, S> {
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
        if S::EXACT {
            return Ok(self.exact_stats(start, end));
        }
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

    /// The statistics of exact samples, each rounded once.
    fn exact_stats(&self, start: TimeBound<'_>, end: TimeBound<'_>) -> Stats {
        let extrema = self.exact_extrema(start, end);
        let (min, max) = (extrema.min.1, extrema.max.1);
        let (mean, mean_square) = self.exact_moments(start, end);
        let nearest = |value: &BigRational| value.to_f64().expect("rational converts");
        Stats {
            min: nearest(&min),
            max: nearest(&max),
            peak_to_peak: nearest(&(&max - &min)),
            mean: nearest(&mean),
            rms: square_root(&mean_square),
        }
    }

    /// The exact mean and mean square over a validated window.
    pub(crate) fn exact_moments(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
    ) -> (BigRational, BigRational) {
        let mut corners = self.indexed_corners(start, end).map(|corner| {
            let value = self.exact_at(corner.time).expect("corner in the window");
            (corner.time.rational().into_owned(), value)
        });
        let (mut t0, mut a) = corners.next().expect("validated window has a corner");
        let (mut areas, mut squares) = (Vec::new(), Vec::new());
        for (t, b) in corners {
            let width = &t - &t0;
            areas.push(&width * (&a + &b));
            squares.push(&width * (&a * &a + &a * &b + &b * &b));
            (t0, a) = (t, b);
        }
        if areas.is_empty() {
            let square = &a * &a;
            return (a, square);
        }
        let duration = start.duration_to(end);
        let whole = |parts: i32| &duration * BigRational::from_integer(parts.into());
        (total(areas) / whole(2), total(squares) / whole(3))
    }

    /// Each sample less `level`, exactly: the signal reaches `level` where
    /// these reach zero.
    fn less(&self, level: &BigRational) -> Vec<BigRational> {
        self.value.iter().map(|v| v.exact() - level).collect()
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
    ) -> Result<Option<SettlingEntry<S>>, Error> {
        self.check_window(start, end)?;
        if !target.is_finite() {
            return Err(Error::NonFiniteLevel(target));
        }
        if !tolerance.is_finite() || tolerance < 0.0 {
            return Err(Error::NegativeWidth(tolerance));
        }
        if S::EXACT {
            return Ok(
                self.moved_settling(start, end, target, tolerance, |entry| match entry {
                    SettlingEntry::WindowStart => SettlingEntry::WindowStart,
                    SettlingEntry::BandEntry(event) => SettlingEntry::BandEntry(event.detach()),
                }),
            );
        }
        Ok(self.settled_within(start, end, target - tolerance, target + tolerance))
    }

    /// The settling entry of a validated window, decided on exact values.
    /// `target ± tolerance` need not be an `f64`, so the signal is moved
    /// instead of the band.
    fn moved_settling<R>(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        target: f64,
        tolerance: f64,
        read: impl FnOnce(SettlingEntry<Exact<'_>>) -> R,
    ) -> Option<R> {
        let moved = self.less(&rational(target));
        let samples: Vec<Exact<'_>> = moved.iter().map(Exact).collect();
        let moved = Waveform {
            time: self.time,
            value: &samples,
        };
        moved
            .settled_within(start, end, -tolerance, tolerance)
            .map(read)
    }

    /// [`Self::settling_time`] with the entry unrounded as well, to compare
    /// with a deadline. The level and width are those `settling_time` has
    /// already accepted.
    pub(crate) fn exact_settling_time(
        &self,
        start: f64,
        end: f64,
        target: f64,
        tolerance: f64,
    ) -> Option<(f64, BigRational)> {
        self.moved_settling(
            TimeBound::Binary(start),
            TimeBound::Binary(end),
            target,
            tolerance,
            |entry| match entry {
                SettlingEntry::WindowStart => (start, rational(start)),
                SettlingEntry::BandEntry(event) => (event.time(), event.exact_time()),
            },
        )
    }

    /// The last entry into `[low, high]` of a validated window.
    fn settled_within(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        low: f64,
        high: f64,
    ) -> Option<SettlingEntry<S>> {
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
        settled
    }

    /// The first transition between two levels in the closed window
    /// `[start, end]`, which must lie inside the sampled range.
    ///
    /// # Levels and thresholds
    ///
    /// The levels are those of [`TransitionSpec::levels`], or else the values
    /// of the signal at the two ends of the window. The thresholds lie at
    /// [`TransitionSpec::fractions`] of the way from the low level to the high
    /// one, whichever direction the signal moves in.
    ///
    /// # Direction
    ///
    /// With levels from the window ends, the signal is rising when it ends
    /// above where it started and falling when it ends below. There is no
    /// transition when the two are equal, or differ by less than 0.15 of the
    /// peak-to-peak value in the window, as after a pulse that returns to
    /// about where it began. With explicit levels both directions are
    /// searched, and the edge that reaches its second threshold first is
    /// reported.
    ///
    /// # Repeated crossings
    ///
    /// A rising edge ends at the first rising crossing of the high threshold
    /// that follows a rising crossing of the low one, and starts at the last
    /// such crossing of the low threshold before that end. A falling edge is
    /// the mirror image. So ringing after the signal first arrives, and
    /// excursions across the first threshold before it finally leaves, do
    /// not lengthen the transition. Crossings are those of
    /// [`Self::crossings`], where equality belongs to the upper side, and
    /// both must lie in the window.
    ///
    /// An error when a fraction or a level is unusable. A window that holds
    /// no complete transition is not an error: see [`Transition::edge`].
    pub fn transition(
        &self,
        start: f64,
        end: f64,
        spec: &TransitionSpec,
    ) -> Result<Transition<S>, Error> {
        self.transition_in(TimeBound::Binary(start), TimeBound::Binary(end), spec)
    }

    /// [`Self::transition`] over a window whose bounds can retain exact decimal
    /// coordinates.
    pub fn transition_in(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        spec: &TransitionSpec,
    ) -> Result<Transition<S>, Error> {
        let found = self.measure_transitions(start, end, spec, None)?;
        Ok(Transition {
            low_level: found.low_level,
            high_level: found.high_level,
            // Without `every`, a usable window holds exactly one edge or a reason.
            edge: found.edges.map(|edges| edges[0]),
        })
    }

    /// Every complete transition in the window in the direction `edge`, in
    /// the order they complete.
    ///
    /// Levels, thresholds and what completes an edge are those of
    /// [`Self::transition`]. A rising transition is a rising crossing of the
    /// high threshold paired with the latest rising crossing of the low one
    /// since the rising high crossing before it, so ringing that does not
    /// return past the low threshold starts no new transition. A falling
    /// transition mirrors this. [`Edge::Either`] merges the two directions,
    /// rising first at one instant. With levels taken from the window ends,
    /// its first transition is the one [`Self::transition`] measures.
    ///
    /// [`Transitions::edges`] is an error only when the window ends give no
    /// levels ([`NoTransition::NoStep`], [`NoTransition::StepTooSmall`]); a
    /// window with no complete transition holds an empty list.
    pub fn transitions_in(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        spec: &TransitionSpec,
        edge: Edge,
    ) -> Result<Transitions<S>, Error> {
        self.measure_transitions(start, end, spec, Some(edge))
    }

    /// The transition [`Self::transition_in`] reports, or with `every` all
    /// those of one [`Self::transitions_in`] query.
    fn measure_transitions(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        spec: &TransitionSpec,
        every: Option<Edge>,
    ) -> Result<Transitions<S>, Error> {
        let (low_fraction, high_fraction) = spec.fractions;
        if !(0.0 < low_fraction && low_fraction < high_fraction && high_fraction < 1.0) {
            return Err(Error::Fractions {
                low: low_fraction,
                high: high_fraction,
            });
        }
        if let Some((low, high)) = spec.levels {
            for level in [low, high] {
                if !level.is_finite() {
                    return Err(Error::NonFiniteLevel(level));
                }
            }
            if low >= high {
                return Err(Error::LevelOrder { low, high });
            }
        }
        self.check_window(start, end)?;

        if S::EXACT {
            return self.exact_transition(start, end, spec, every);
        }
        let ((low, high), directions, unusable) = match spec.levels {
            Some(levels) => (levels, &[Edge::Rising, Edge::Falling][..], None),
            None => {
                let extrema = self.exact_extrema(start, end);
                let first = extrema.initial.to_f64().expect("finite initial level");
                let last = extrema.final_value.to_f64().expect("finite final level");
                let unusable = extrema.no_step();
                let direction: &[Edge] = if last > first {
                    &[Edge::Rising]
                } else {
                    &[Edge::Falling]
                };
                ((first.min(last), first.max(last)), direction, unusable)
            }
        };
        let edges = match unusable {
            Some(reason) => Err(reason),
            None => {
                let at = |fraction| linear_at(fraction, 0.0, 1.0, low, high);
                let (low, high) = (at(low_fraction), at(high_fraction));
                self.complete_edges((self, low), (self, high), start, end, directions, every)?
                    .map(|found| {
                        found
                            .into_iter()
                            .map(|found| found.edge(low, high, (high - low).abs(), |event| event))
                            .collect()
                    })
            }
        };
        Ok(Transitions {
            low_level: low,
            high_level: high,
            edges,
        })
    }

    /// [`Self::transition_in`] on exact samples, with the levels and
    /// thresholds kept exact.
    fn exact_transition(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        spec: &TransitionSpec,
        every: Option<Edge>,
    ) -> Result<Transitions<S>, Error> {
        let (low_fraction, high_fraction) = spec.fractions;
        let ((low, high), directions, unusable): (_, &[Edge], _) = match spec.levels {
            Some((low, high)) => (
                (rational(low), rational(high)),
                &[Edge::Rising, Edge::Falling],
                None,
            ),
            None => {
                let extrema = self.exact_extrema(start, end);
                let unusable = extrema.no_step();
                let (first, last) = (extrema.initial, extrema.final_value);
                if last > first {
                    ((first, last), &[Edge::Rising], unusable)
                } else {
                    ((last, first), &[Edge::Falling], unusable)
                }
            }
        };
        let nearest = |value: &BigRational| value.to_f64().expect("rational converts");
        let edges = match unusable {
            Some(reason) => Err(reason),
            None => {
                let at = |fraction| &low + rational(fraction) * (&high - &low);
                let (from, to) = (at(low_fraction), at(high_fraction));
                let (moved_from, moved_to) = (self.less(&from), self.less(&to));
                let from_samples: Vec<Exact<'_>> = moved_from.iter().map(Exact).collect();
                let to_samples: Vec<Exact<'_>> = moved_to.iter().map(Exact).collect();
                let moved = |value| Waveform {
                    time: self.time,
                    value,
                };
                let (below, above) = (moved(&from_samples), moved(&to_samples));
                self.complete_edges((&below, 0.0), (&above, 0.0), start, end, directions, every)?
                    .map(|found| {
                        let height = nearest(&(&to - &from));
                        found
                            .into_iter()
                            .map(|found| {
                                found.edge(nearest(&from), nearest(&to), height, EventTime::detach)
                            })
                            .collect()
                    })
            }
        };
        Ok(Transitions {
            low_level: nearest(&low),
            high_level: nearest(&high),
            edges,
        })
    }

    /// The overshoot and undershoot of the step in the closed window
    /// `[start, end]`, which must lie inside the sampled range.
    ///
    /// # Levels
    ///
    /// The levels are `levels`, as the initial and the final one, or else the
    /// values of the signal at the two ends of the window, under the
    /// [`NoTransition::NoStep`] and [`NoTransition::StepTooSmall`] rules of
    /// [`Self::transition`]. Explicit levels need not rise: a step from
    /// `initial` down to `final` is measured as the mirror image of one up.
    /// Equal explicit levels are also `NoStep`. Once the window ends make a
    /// step, the excursions are measured from their exact values.
    ///
    /// # Definitions
    ///
    /// Overshoot is how far the signal passes the final level in the
    /// direction of the step, and undershoot how far it passes the initial
    /// level against it. Each is an [`Excursion`] that is never negative,
    /// and is zero with no coordinate when the signal stays within its level.
    /// Ringing back past the final level is neither. Whether an excursion is
    /// positive is decided on the exact value at the extremum, a window edge
    /// between samples included; the amount and the fraction are rounded once
    /// from the exact ones.
    ///
    /// An error when a level is not finite or the window lies outside the
    /// sampled range.
    pub fn overshoot(
        &self,
        start: f64,
        end: f64,
        levels: Option<(f64, f64)>,
    ) -> Result<Overshoot, Error> {
        self.overshoot_in(TimeBound::Binary(start), TimeBound::Binary(end), levels)
    }

    /// [`Self::overshoot`] over a window whose bounds can retain exact decimal
    /// coordinates. Inferred levels keep their exact values until reporting.
    pub fn overshoot_in(
        &self,
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        levels: Option<(f64, f64)>,
    ) -> Result<Overshoot, Error> {
        if let Some((initial, final_level)) = levels {
            for level in [initial, final_level] {
                if !level.is_finite() {
                    return Err(Error::NonFiniteLevel(level));
                }
            }
        }
        self.check_window(start, end)?;
        let extrema = self.exact_extrema(start, end);
        let (initial, final_value, unusable) = match levels {
            Some((first, last)) => (rational(first), rational(last), None),
            None => {
                let unusable = extrema.no_step();
                (
                    extrema.initial.clone(),
                    extrema.final_value.clone(),
                    unusable,
                )
            }
        };
        let initial_level = initial.to_f64().expect("finite initial level");
        let final_level = final_value.to_f64().expect("finite final level");
        let excursions = match unusable {
            Some(reason) => Err(reason),
            None if initial == final_value => Err(NoTransition::NoStep),
            None => {
                let rising = final_value > initial;
                let (over_side, under_side) = if rising {
                    (Ordering::Greater, Ordering::Less)
                } else {
                    (Ordering::Less, Ordering::Greater)
                };
                let step = (&final_value - &initial).abs();
                let measure = |side, level| {
                    let (exact, at) = extrema.excursion(side, level);
                    if !exact.is_positive() {
                        return Excursion {
                            amount: 0.0,
                            fraction: 0.0,
                            at: None,
                        };
                    }
                    Excursion {
                        amount: exact
                            .to_f64()
                            .expect("an excursion between finite samples converts"),
                        fraction: (&exact / &step)
                            .to_f64()
                            .expect("a fraction of a step converts"),
                        at: Some(at),
                    }
                };
                Ok(Excursions {
                    overshoot: measure(over_side, final_value),
                    undershoot: measure(under_side, initial),
                })
            }
        };
        Ok(Overshoot {
            initial_level,
            final_level,
            excursions,
        })
    }

    /// The edges in `directions` that complete in the window. The low and
    /// high threshold each come with the waveform to search for it.
    ///
    /// Without `every`, the one edge that completes first, or why there is
    /// none. With it, all the edges in that direction, replacing
    /// `directions`, in completion order, possibly none.
    fn complete_edges<T: Sample>(
        &self,
        low: (&Waveform<'_, T>, f64),
        high: (&Waveform<'_, T>, f64),
        start: TimeBound<'_>,
        end: TimeBound<'_>,
        directions: &[Edge],
        every: Option<Edge>,
    ) -> Result<Result<Vec<FoundEdge<T>>, NoTransition>, Error> {
        let directions = match every {
            None => directions,
            Some(Edge::Rising) => &[Edge::Rising],
            Some(Edge::Falling) => &[Edge::Falling],
            Some(Edge::Either) => &[Edge::Rising, Edge::Falling],
        };
        let mut found: Vec<(BigRational, FoundEdge<T>)> = Vec::new();
        let (mut low_crossed, mut high_crossed) = (false, false);
        for &direction in directions {
            let falling = direction == Edge::Falling;
            let (from, to) = if falling { (high, low) } else { (low, high) };
            let mut departures = edges_in(from, direction, start, end)?.peekable();
            let mut departure: Option<EventTime<T>> = None;
            let mut arrived = false;
            for arrival in edges_in(to, direction, start, end)? {
                arrived = true;
                let arrival_time = arrival.exact_time();
                while let Some(event) = departures.next_if(|d| d.exact_time() <= arrival_time) {
                    departure = Some(event);
                }
                // Each departure completes one edge at most.
                let Some(departure) = departure.take() else {
                    continue;
                };
                let transition_time = (&arrival_time - departure.exact_time())
                    .to_f64()
                    .expect("duration converts to floating point");
                let edge = FoundEdge {
                    direction,
                    from: departure,
                    to: arrival,
                    transition_time,
                };
                found.push((arrival_time, edge));
                if every.is_none() {
                    break;
                }
            }
            let departed = departure.is_some() || departures.next().is_some();
            low_crossed |= if falling { arrived } else { departed };
            high_crossed |= if falling { departed } else { arrived };
        }
        // Stable: of two edges completing at one instant, the direction
        // searched first stays first.
        found.sort_by(|a, b| a.0.cmp(&b.0));
        if every.is_none() {
            found.truncate(1);
            if found.is_empty() {
                return Ok(Err(match (low_crossed, high_crossed) {
                    (false, false) => NoTransition::NeitherThresholdCrossed,
                    (false, true) => NoTransition::LowThresholdNotCrossed,
                    // A signal that crosses both thresholds travels between
                    // them, which is a complete edge, so the low one alone
                    // was crossed.
                    (true, _) => NoTransition::HighThresholdNotCrossed,
                }));
            }
        }
        Ok(Ok(found.into_iter().map(|(_, edge)| edge).collect()))
    }

    /// Whether the signal is within `[low, high]` at `corner`, bounds
    /// included. Between samples, and at a sample that is kept exact, the
    /// decision is made exactly, not on a rounded interpolated value or
    /// crossing time.
    fn in_band(&self, corner: Corner<'_>, low: f64, high: f64) -> bool {
        let (t, next) = (corner.time, corner.next);
        if next == 0 || t == TimeBound::Binary(self.time[next]) {
            let sample = &self.value[next];
            return sample.against(low) != Ordering::Less
                && sample.against(high) != Ordering::Greater;
        }
        let segment = self.segment(next);
        let at = t.rational();
        compare_on_segment(&at, segment, low) != Ordering::Less
            && compare_on_segment(&at, segment, high) != Ordering::Greater
    }

    /// When the signal, out of band at `from` and in band at the corner
    /// `to`, entered the band. Both corners lie on the segment that ends at
    /// sample `to.next`.
    fn band_entry(&self, from: f64, to: Corner<'_>, low: f64, high: f64) -> EventTime<S> {
        let next = to.next;
        let (t0, t1, v0, v1) = self.segment(next);
        let edge = if v0.compare(&v1) == Ordering::Greater {
            high
        } else {
            low
        };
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
            return segment.2.rounded();
        }
        if time == segment.1 {
            return segment.3.rounded();
        }
        // Round only the final value, as the crossing search does, so a
        // point measurement agrees with the crossing at the same coordinate.
        interpolated(time, segment)
    }

    /// Endpoints of the segment ending at sample `next` (which has a predecessor).
    pub(crate) fn segment(&self, next: usize) -> (f64, f64, S, S) {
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
            value: self.value[next].rounded(),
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

/// The crossings of a level in one direction inside the closed window.
fn edges_in<'a, 'w: 'a, T: Sample + 'a>(
    (wave, level): (&Waveform<'w, T>, f64),
    direction: Edge,
    start: TimeBound<'a>,
    end: TimeBound<'a>,
) -> Result<impl Iterator<Item = EventTime<T>> + 'a, Error> {
    let mut crossings = wave.crossings(level).edge(direction).iter()?;
    Ok(std::iter::from_fn(move || crossings.next_crossing())
        .skip_while(move |event| event.compare_bound(start).is_lt())
        .take_while(move |event| !event.compare_bound(end).is_gt()))
}

/// An edge as [`Waveform::complete_edges`] found it, on the waveforms it searched.
struct FoundEdge<T: Sample> {
    direction: Edge,
    from: EventTime<T>,
    to: EventTime<T>,
    transition_time: f64,
}

impl<T: Sample> FoundEdge<T> {
    /// The edge between the thresholds `low` and `high`, `height` apart.
    fn edge<S: Sample>(
        self,
        low: f64,
        high: f64,
        height: f64,
        event: impl Fn(EventTime<T>) -> EventTime<S>,
    ) -> TransitionEdge<S> {
        let (from_level, to_level, rise) = match self.direction {
            Edge::Falling => (high, low, -height),
            _ => (low, high, height),
        };
        TransitionEdge {
            direction: self.direction,
            from_level,
            to_level,
            from: event(self.from),
            to: event(self.to),
            transition_time: self.transition_time,
            average_slope: rise / self.transition_time,
        }
    }
}

pub(crate) struct Extrema {
    initial: BigRational,
    final_value: BigRational,
    pub(crate) min: (f64, BigRational),
    pub(crate) max: (f64, BigRational),
}

impl Extrema {
    /// Signed distance past a level and the first coordinate holding it.
    pub(crate) fn excursion(&self, side: Ordering, level: BigRational) -> (BigRational, f64) {
        match side {
            Ordering::Greater => (&self.max.1 - level, self.max.0),
            _ => (level - &self.min.1, self.min.0),
        }
    }

    /// Whether the values at the window ends make a step, for
    /// [`Waveform::transition`] and [`Waveform::overshoot`] alike.
    ///
    /// Ends that round to the same `f64` are no step, since both would be
    /// reported as one level. The size of the step is compared before either
    /// difference is rounded: finite extrema may have a peak-to-peak distance
    /// larger than the greatest finite `f64`.
    fn no_step(&self) -> Option<NoTransition> {
        if self.initial.to_f64() == self.final_value.to_f64() {
            Some(NoTransition::NoStep)
        } else if (&self.final_value - &self.initial).abs()
            < rational(MIN_STEP_OF_PEAK_TO_PEAK) * (&self.max.1 - &self.min.1)
        {
            Some(NoTransition::StepTooSmall)
        } else {
            None
        }
    }
}

/// With levels taken from the window ends, a step smaller than this part of the
/// peak-to-peak value is not a transition, and has no overshoot to measure.
/// Being relative, it holds at any amplitude.
const MIN_STEP_OF_PEAK_TO_PEAK: f64 = 0.15;

/// What [`Waveform::transition`] measures between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionSpec {
    /// The low and high level, finite and in that order; the values at the
    /// window ends when `None`.
    pub levels: Option<(f64, f64)>,
    /// Where the low and high threshold lie between the levels, with
    /// `0 < low < high < 1`. Zero and one are refused: a threshold on a level
    /// the signal rests at has no well-defined crossing.
    pub fractions: (f64, f64),
}

impl Default for TransitionSpec {
    /// The 10 % to 90 % transition between the values at the window ends.
    fn default() -> Self {
        Self {
            levels: None,
            fractions: (0.1, 0.9),
        }
    }
}

/// The answer of [`Waveform::transition`].
#[derive(Clone, Copy, Debug)]
pub struct Transition<S: Sample = f64> {
    /// The low level that was used.
    pub low_level: f64,
    /// The high level that was used.
    pub high_level: f64,
    /// The measured edge, or why there is none.
    pub edge: Result<TransitionEdge<S>, NoTransition>,
}

/// The answer of [`Waveform::transitions_in`].
#[derive(Clone, Debug)]
pub struct Transitions<S: Sample = f64> {
    /// The low level that was used.
    pub low_level: f64,
    /// The high level that was used.
    pub high_level: f64,
    /// The complete edges in completion order, or why the window ends give no
    /// levels to measure between.
    pub edges: Result<Vec<TransitionEdge<S>>, NoTransition>,
}

/// One complete edge, from one threshold to the other.
#[derive(Clone, Copy, Debug)]
pub struct TransitionEdge<S: Sample = f64> {
    /// [`Edge::Rising`] or [`Edge::Falling`], never [`Edge::Either`].
    pub direction: Edge,
    /// The threshold the edge leaves: the low one when rising.
    pub from_level: f64,
    /// The threshold the edge reaches.
    pub to_level: f64,
    /// When the signal crosses `from_level`.
    pub from: EventTime<S>,
    /// When the signal crosses `to_level`.
    pub to: EventTime<S>,
    /// The time between the two crossings, rounded once from their exact
    /// positions, so it can differ from `to.time() - from.time()`.
    pub transition_time: f64,
    /// `(to_level - from_level) / transition_time`, negative when falling.
    pub average_slope: f64,
}

/// Why a window holds no complete transition, or no step to measure the
/// overshoot of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoTransition {
    /// The two levels are equal: the values at both window ends round to the
    /// same `f64`, or the levels given to [`Waveform::overshoot`] are equal.
    NoStep,
    /// The values at the window ends differ by less than 0.15 of the
    /// peak-to-peak value.
    StepTooSmall,
    /// The window holds no crossing of either threshold.
    NeitherThresholdCrossed,
    /// The window holds no crossing of the low threshold.
    LowThresholdNotCrossed,
    /// The window holds no crossing of the high threshold.
    HighThresholdNotCrossed,
}

/// The answer of [`Waveform::overshoot`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overshoot {
    /// The level the step leaves.
    pub initial_level: f64,
    /// The level the step arrives at.
    pub final_level: f64,
    /// The excursions, or why the window holds no step.
    pub excursions: Result<Excursions, NoTransition>,
}

/// The overshoot and undershoot of a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Excursions {
    /// Beyond the final level, in the direction of the step.
    pub overshoot: Excursion,
    /// Beyond the initial level, against the direction of the step.
    pub undershoot: Excursion,
}

/// How far a signal passes one level of its step in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Excursion {
    /// In signal units; never negative.
    pub amount: f64,
    /// `amount` as a part of the distance between the two levels.
    pub fraction: f64,
    /// The first coordinate of the window that holds the excursion; `None`
    /// when the excursion is zero.
    pub at: Option<f64>,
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

/// Sum in pairs, which keeps the denominators of the partial sums small.
fn total(mut parts: Vec<BigRational>) -> BigRational {
    while parts.len() > 1 {
        let mut pairs = parts.into_iter();
        parts = std::iter::from_fn(|| {
            let first = pairs.next()?;
            Some(match pairs.next() {
                Some(second) => first + second,
                None => first,
            })
        })
        .collect();
    }
    parts.pop().unwrap_or_else(|| rational(0.0))
}

/// The square root of a nonnegative exact value whose own `f64` may overflow
/// or underflow.
fn square_root(value: &BigRational) -> f64 {
    if !value.is_positive() {
        return 0.0;
    }
    // Take out an even power of two, and put half of it back on the root.
    let exponent = (value.numer().bits() as i64 - value.denom().bits() as i64) / 2;
    let shift = (2 * exponent.unsigned_abs()) as usize;
    let (mut numer, mut denom) = (value.numer().clone(), value.denom().clone());
    if exponent >= 0 {
        denom <<= shift;
    } else {
        numer <<= shift;
    }
    let scaled = BigRational::new_raw(numer, denom);
    let root = scaled.to_f64().expect("scaled value").sqrt();
    let half = (exponent / 2) as i32;
    nearest_root(
        value,
        root * 2.0_f64.powi(half) * 2.0_f64.powi(exponent as i32 - half),
    )
}

/// The `f64` nearest the square root of a positive `value`, from an estimate
/// a few steps from it. Each step is decided on the exact square of the
/// midpoint between two adjacent numbers, and a tie goes to the even one.
fn nearest_root(value: &BigRational, estimate: f64) -> f64 {
    // The number after `MAX`, for the midpoint at which a root overflows.
    let exact = |x: f64| {
        if x.is_finite() {
            rational(x)
        } else {
            // `MAX` plus its last place: 2 to the 1024.
            rational(f64::MAX) + rational(2.0_f64.powi(971))
        }
    };
    let against_midpoint = |a: f64, b: f64| {
        let midpoint = (exact(a) + exact(b)) / rational(2.0);
        value.cmp(&(&midpoint * &midpoint))
    };
    let mut root = estimate.min(f64::MAX);
    loop {
        let odd = root.to_bits() & 1 == 1;
        if root.is_finite() {
            let next = f64::from_bits(root.to_bits() + 1);
            let order = against_midpoint(root, next);
            if order.is_gt() || (order.is_eq() && odd) {
                root = next;
                continue;
            }
        }
        if root > 0.0 {
            let previous = f64::from_bits(root.to_bits() - 1);
            let order = against_midpoint(previous, root);
            if order.is_lt() || (order.is_eq() && odd) {
                root = previous;
                continue;
            }
        }
        return root;
    }
}

/// Exact rational value of a finite binary sample or coordinate.
fn rational(value: f64) -> BigRational {
    BigRational::from_float(value).expect("finite waveform coordinate or value")
}

/// Evaluate the segment without rounding its slope or the requested offset.
fn exact_value_at<S: Sample>(t: &BigRational, segment: (f64, f64, S, S)) -> BigRational {
    exact_inverse(t, segment)
}

/// The value at `t` on a segment, rounded once from the exact result.
fn interpolated<S: Sample>(t: f64, segment: (f64, f64, S, S)) -> f64 {
    S::interpolated(t, segment).unwrap_or_else(|| {
        exact_value_at(&rational(t), segment)
            .to_f64()
            .expect("value between finite samples")
    })
}

/// Invert a segment exactly: the coordinate at which it reaches `level`,
/// on either axis.
pub(crate) fn exact_inverse<S: Sample, T: Sample>(
    level: &BigRational,
    (x0, x1, y0, y1): (S, S, T, T),
) -> BigRational {
    let (x0, y0) = (x0.exact(), y0.exact());
    let offset = (level - &x0) * (y1.exact() - &y0) / (x1.exact() - &x0);
    y0 + offset
}

/// The time at which a segment reaches `level`, rounded once from the exact
/// result.
fn crossing_time<S: Sample>(level: f64, segment: (S, S, f64, f64)) -> f64 {
    S::crossing_time(level, segment).unwrap_or_else(|| {
        exact_inverse(&rational(level), segment)
            .to_f64()
            .expect("time between finite samples")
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

fn compare_on_segment<S: Sample>(
    t: &BigRational,
    segment: (f64, f64, S, S),
    level: f64,
) -> Ordering {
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
pub struct Crossings<'a, S: Sample = f64> {
    waveform: Waveform<'a, S>,
    threshold: f64,
    edge: Edge,
    hysteresis: f64,
}

impl<'a, S: Sample> Crossings<'a, S> {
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
    pub fn iter(self) -> Result<CrossingsIter<'a, S>, Error> {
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
        // The band edges of exact samples need not be `f64` numbers.
        let band = if S::EXACT {
            let (level, width) = (rational(threshold), rational(hysteresis));
            Band::Exact(Box::new((&level - &width, &level + &width)))
        } else {
            Band::Rounded(threshold - hysteresis, threshold + hysteresis)
        };
        let first = waveform.value.first();
        let below = first.is_some_and(|v| band.below(v));
        let above = first.is_some_and(|v| band.above(v));
        Ok(CrossingsIter {
            waveform,
            threshold,
            edge,
            band,
            next: 0,
            below,
            above,
        })
    }
}

/// The edges of the hysteresis band of a search.
#[derive(Clone, Debug)]
enum Band {
    Rounded(f64, f64),
    Exact(Box<(BigRational, BigRational)>),
}

impl Band {
    /// Whether `value` is at or below the lower edge.
    fn below<S: Sample>(&self, value: &S) -> bool {
        match self {
            Self::Rounded(low, _) => value.against(*low) != Ordering::Greater,
            Self::Exact(edges) => value.exact() <= edges.0,
        }
    }

    /// Whether `value` is at or above the upper edge.
    fn above<S: Sample>(&self, value: &S) -> bool {
        match self {
            Self::Rounded(_, high) => value.against(*high) != Ordering::Less,
            Self::Exact(edges) => value.exact() >= edges.1,
        }
    }
}

/// The crossings of one search, in time order. Created by [`Crossings::iter`].
#[derive(Clone, Debug)]
pub struct CrossingsIter<'a, S: Sample = f64> {
    waveform: Waveform<'a, S>,
    threshold: f64,
    edge: Edge,
    band: Band,
    next: usize,
    below: bool,
    above: bool,
}

/// Where the final uninterrupted interval within the settling band begins.
#[derive(Clone, Copy, Debug)]
pub enum SettlingEntry<S: Sample = f64> {
    /// The entire window, including its requested start, is in band.
    WindowStart,
    /// The signal entered the band on this segment inside the window.
    BandEntry(EventTime<S>),
}

/// An analog event time, with the original segment for interpolated events.
#[derive(Clone, Copy, Debug)]
pub struct EventTime<S: Sample = f64> {
    rounded: f64,
    segment: Option<LevelCrossing<S>>,
    /// Without a segment, where the exact time lies against `rounded`.
    residue: Ordering,
}

#[derive(Clone, Copy, Debug)]
struct LevelCrossing<S: Sample> {
    t0: f64,
    t1: f64,
    v0: S,
    v1: S,
    level: f64,
}

impl<S: Sample> EventTime<S> {
    fn interpolate(t0: f64, t1: f64, v0: S, v1: S, level: f64) -> Self {
        // Invert the original segment exactly and round only the resulting
        // coordinate. Rounding the fraction first can move an exact crossing
        // by a whole tick or even outside its own point window.
        let rounded = crossing_time(level, (v0, v1, t0, t1));
        Self {
            rounded,
            residue: Ordering::Equal,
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

    /// The same event without its segment, which may borrow samples that do
    /// not outlive the search. It still orders exactly against every `f64`.
    fn detach<T: Sample>(self) -> EventTime<T> {
        EventTime {
            rounded: self.rounded,
            segment: None,
            residue: self.exact_time().cmp(&rational(self.rounded)),
        }
    }

    /// The position of the event on its original segment, without rounding.
    /// An edge of a pair measured between levels taken from the signal holds
    /// no segment and gives the rounded time.
    pub fn exact_time(self) -> BigRational {
        match self.segment {
            Some(LevelCrossing {
                t0,
                t1,
                v0,
                v1,
                level,
            }) => exact_inverse(&rational(level), (v0, v1, t0, t1)),
            None => rational(self.rounded),
        }
    }

    fn compare_bound(self, bound: TimeBound<'_>) -> Ordering {
        match bound {
            TimeBound::Binary(at) => self.compare_time(at),
            TimeBound::Exact(at) => self.compare_rational_time(at),
        }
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
            return rational(self.rounded).cmp(at).then(self.residue);
        };
        if at < &rational(t0) {
            return Ordering::Greater;
        }
        if at > &rational(t1) {
            return Ordering::Less;
        }
        let order = compare_on_segment(at, (t0, t1, v0, v1), level);
        if v0.compare(&v1) == Ordering::Less {
            order.reverse()
        } else {
            order
        }
    }
}

impl<S: Sample> CrossingsIter<'_, S> {
    /// Advances the same search as `next`, retaining the crossing's segment
    /// for comparisons with window boundaries.
    pub fn next_crossing(&mut self) -> Option<EventTime<S>> {
        self.next_edge().map(|(_, event)| event)
    }

    /// Like [`Self::next_crossing`], with the direction of the crossing:
    /// [`Edge::Rising`] or [`Edge::Falling`], never [`Edge::Either`].
    pub fn next_edge(&mut self) -> Option<(Edge, EventTime<S>)> {
        let (time, value) = (self.waveform.time, self.waveform.value);
        while let Some(&t1) = time.get(self.next + 1) {
            let i = self.next;
            self.next += 1;
            let (t0, v0, v1) = (time[i], value[i], value[i + 1]);
            let (starts_low, ends_high, starts_high) = (
                v0.against(self.threshold) == Ordering::Less,
                v1.against(self.threshold) != Ordering::Less,
                v0.against(self.threshold) != Ordering::Less,
            );
            let rising = self.below && starts_low && ends_high;
            let falling = self.above && !ends_high && starts_high;
            self.below |= self.band.below(&v1);
            self.above |= self.band.above(&v1);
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

impl<S: Sample> Iterator for CrossingsIter<'_, S> {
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

/// How a pair of two signals is combined into one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    /// The first signal minus the second.
    Difference,
    /// The mean of the two, `(a + b) / 2`.
    Mean,
}

impl Combine {
    fn apply(self, first: &BigRational, second: &BigRational) -> BigRational {
        match self {
            Self::Difference => first - second,
            Self::Mean => (first + second) / BigRational::from_integer(2.into()),
        }
    }
}

/// Two signals combined into one, over the overlap of their sampled ranges.
///
/// Built by [`Waveform::pair`]. The pair has a sample at every time either
/// signal changes, with the other signal interpolated on its own segment,
/// and is linear between those times. Each value is exact: a difference or
/// a mean of stored samples that no `f64` needs to hold.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    time: Vec<f64>,
    value: Vec<BigRational>,
}

impl Pair {
    /// The times of the samples, strictly increasing, from the later first
    /// sample of the two signals to the earlier last one.
    pub fn time(&self) -> &[f64] {
        &self.time
    }

    /// The exact value at each time of [`Self::time`].
    pub fn value(&self) -> &[BigRational] {
        &self.value
    }

    /// The samples of the pair, for [`Self::waveform`].
    pub fn samples(&self) -> Vec<Exact<'_>> {
        self.value.iter().map(Exact).collect()
    }

    /// The pair as a waveform, over the whole of [`Self::samples`] of this
    /// pair. Every measurement on it decides on the exact values.
    pub fn waveform<'a>(
        &'a self,
        samples: &'a [Exact<'a>],
    ) -> Result<Waveform<'a, Exact<'a>>, Error> {
        Waveform::new(&self.time, samples)
    }
}

/// Times where either signal has a sample strictly inside the window, in
/// ascending order. A shared sample time appears once.
fn interior_knots<'a>(
    left: &'a [f64],
    right: &'a [f64],
    start: TimeBound<'_>,
    end: TimeBound<'_>,
) -> impl Iterator<Item = f64> + 'a {
    let inside = |time: &'a [f64]| {
        let from = time.partition_point(|&t| TimeBound::Binary(t) <= start);
        let rest = &time[from..];
        rest[..rest.partition_point(|&t| TimeBound::Binary(t) < end)]
            .iter()
            .copied()
            .peekable()
    };
    let (mut left, mut right) = (inside(left), inside(right));
    std::iter::from_fn(move || match (left.peek(), right.peek()) {
        (Some(a), Some(b)) if a == b => {
            right.next();
            left.next()
        }
        (Some(a), Some(b)) if b < a => right.next(),
        (Some(_), _) => left.next(),
        _ => right.next(),
    })
}

impl<S: Sample> Waveform<'_, S> {
    fn range(&self) -> Option<(f64, f64)> {
        Some((*self.time.first()?, *self.time.last()?))
    }

    fn overlap(&self, other: &Self) -> Result<(f64, f64), Error> {
        let (first, second) = (self.range(), other.range());
        first
            .zip(second)
            .and_then(|((a0, a1), (b0, b1))| {
                (b0 <= a1 && a0 <= b1).then(|| (a0.max(b0), a1.min(b1)))
            })
            .ok_or(Error::NoOverlap { first, second })
    }
}

impl Waveform<'_, f64> {
    /// The sample times and values of the whole signal.
    pub(crate) fn parts(&self) -> (&[f64], &[f64]) {
        (self.time, self.value)
    }

    /// The spectrum of the signal over the window `[start, end]`, as
    /// [`crate::spectrum::analyze`] measures it.
    ///
    /// The window is one period of the signal: the record is resampled at
    /// equal intervals from `start` inclusive to `end` exclusive, and the
    /// harmonics of a fundamental, supplied or detected, are measured on its
    /// discrete Fourier transform together with the distortion, noise and
    /// spurious figures of [`crate::spectrum`]. Times are in the axis units
    /// of the signal, and so are the inverse of every frequency.
    pub fn spectrum(
        &self,
        start: f64,
        end: f64,
        spec: &crate::spectrum::Spec,
    ) -> Result<crate::spectrum::Spectrum, crate::spectrum::Error> {
        crate::spectrum::analyze(self, start, end, spec)
    }

    /// `combine` of `self` and `other`, where both are defined.
    ///
    /// The pair is defined on the overlap of the two sampled ranges, and has
    /// a sample at each time either signal changes there; between them the
    /// other signal is interpolated on its own segment, so a value need not
    /// be an `f64`. Two variables of one rawfile plot share a scale, so
    /// their pair has that scale as its time axis and each value is the
    /// combination of the two stored samples.
    ///
    /// An error when the ranges do not overlap: the pair is then defined
    /// nowhere, which is not the same as a signal without a crossing.
    pub fn pair(&self, other: &Waveform<'_>, combine: Combine) -> Result<Pair, Error> {
        let (start, end) = self.overlap(other)?;
        let inside = interior_knots(
            self.time,
            other.time,
            TimeBound::Binary(start),
            TimeBound::Binary(end),
        );
        let time: Vec<_> = std::iter::once(start)
            .chain(inside)
            .chain((start < end).then_some(end))
            .collect();
        let value = time
            .iter()
            .map(|&t| {
                let at = TimeBound::Binary(t);
                combine.apply(
                    &self.exact_at(at).expect("inside the overlap"),
                    &other.exact_at(at).expect("inside the overlap"),
                )
            })
            .collect();
        Ok(Pair { time, value })
    }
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
    /// A level (`threshold`, `target` or a transition or overshoot level) is
    /// not finite. Holds the level.
    NonFiniteLevel(f64),
    /// The low level of a transition is not below the high one.
    LevelOrder {
        /// The level given as low.
        low: f64,
        /// The level given as high.
        high: f64,
    },
    /// The fractions of a transition are not `0 < low < high < 1`.
    Fractions {
        /// The fraction given as low.
        low: f64,
        /// The fraction given as high.
        high: f64,
    },
    /// The sampled ranges of two signals do not overlap, so their pair is
    /// defined nowhere. Holds the first and last sample time of each, `None`
    /// for a signal without samples.
    NoOverlap {
        /// The range of the first signal.
        first: Option<(f64, f64)>,
        /// The range of the second signal.
        second: Option<(f64, f64)>,
    },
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
            Self::LevelOrder { low, high } => {
                write!(f, "low level {low} must be below high level {high}")
            }
            Self::Fractions { low, high } => write!(
                f,
                "fractions {low} and {high} must satisfy 0 < low < high < 1"
            ),
            Self::NoOverlap { first, second } => {
                let range = |range: &Option<(f64, f64)>| {
                    match range {
                        Some((start, end)) => format!("[{start}, {end}]"),
                        None => "no samples".to_owned(),
                    }
                };
                write!(
                    f,
                    "the sampled ranges {} and {} do not overlap",
                    range(first),
                    range(second)
                )
            }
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
        assert_eq!(search.iter().unwrap().nth(1), Some(1.75));
        assert_eq!(search.iter().unwrap().nth(2), Some(2.25));
        assert_eq!(search.iter().unwrap().nth(3), None);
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
        assert_eq!(inside.crossings(0.0).iter().unwrap().next(), Some(1.0));
        assert_eq!(
            inside.settling_time(0.0, 1.0, -1.0, 1.0).unwrap(),
            Some(0.0)
        );
        let entering = waveform(&[0.0, 3.0], &[-1.0, 2.0]);
        assert_eq!(entering.crossings(0.0).iter().unwrap().next(), Some(1.0));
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
        assert_eq!(ramp.crossings(0.0).iter().unwrap().next(), Some(0.5));
        assert_eq!(ramp.settling_time(0.0, 1.0, 1e308, 0.0).unwrap(), Some(1.0));

        let wide = waveform(&[-1e308, 1e308], &[1.0, -1.0]);
        assert_eq!(wide.value_at(0.0), Some(0.0));
        assert_eq!(wide.crossings(0.0).iter().unwrap().next(), Some(0.0));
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

    /// Runs `check` on the pair of `a` and `b`, as a waveform of exact
    /// samples.
    fn with_pair<R>(
        a: &Waveform<'_>,
        b: &Waveform<'_>,
        combine: Combine,
        check: impl FnOnce(&Waveform<'_, Exact<'_>>) -> R,
    ) -> R {
        let pair = a.pair(b, combine).expect("the ranges overlap");
        let samples = pair.samples();
        let wave = pair.waveform(&samples).expect("valid samples");
        check(&wave)
    }

    fn rounded(wave: &Waveform<'_, Exact<'_>>) -> Vec<f64> {
        wave.value.iter().map(|v| v.rounded()).collect()
    }

    fn exact_hits(wave: &Waveform<'_, Exact<'_>>, threshold: f64) -> Vec<f64> {
        wave.crossings(threshold).iter().unwrap().collect()
    }

    #[test]
    fn a_pair_on_a_shared_scale_holds_the_exact_combination_of_each_sample() {
        let time = [0.0, 1.0, 2.0, 3.0];
        let a = waveform(&time, &[3.0, 5.0, 4.0, 1.0]);
        let b = waveform(&time, &[1.0, 2.0, 7.0, 1.0]);
        with_pair(&a, &b, Combine::Difference, |difference| {
            assert_eq!(difference.time(), &time);
            assert_eq!(rounded(difference), [2.0, 3.0, -3.0, 0.0]);
            let stats = difference.stats(0.0, 3.0).unwrap();
            assert_eq!((stats.min, stats.max, stats.peak_to_peak), (-3.0, 3.0, 6.0));
            assert_close(stats.mean, 1.0 / 3.0, 1e-12);
            assert_close(difference.value_at(2.5).unwrap(), -1.5, 0.0);
        });
        with_pair(&a, &b, Combine::Mean, |mean| {
            assert_eq!(rounded(mean), [2.0, 3.5, 5.5, 1.0]);
            let stats = mean.stats(0.0, 3.0).unwrap();
            assert_eq!((stats.min, stats.max), (1.0, 5.5));
            assert_close(stats.mean, 3.5, 1e-12);
            assert_close(mean.value_at(2.5).unwrap(), 3.25, 0.0);
        });
    }

    #[test]
    fn a_pair_takes_explicit_transition_levels_exactly() {
        let (time, high) = ([0.0, 1.0], 1.0 + f64::EPSILON);
        let values = [1.0, high];
        let a = waveform(&time, &values);
        let b = waveform(&time, &[0.0, 0.0]);
        with_pair(&a, &b, Combine::Difference, |ramp| {
            let spec = TransitionSpec {
                levels: Some((1.0, high)),
                ..TransitionSpec::default()
            };
            let edge = ramp.transition(0.0, 1.0, &spec).unwrap().edge.unwrap();
            assert_eq!((edge.from.time(), edge.to.time()), (0.1, 0.9));
        });
    }

    #[test]
    fn a_pair_rms_is_rounded_once() {
        let time = [0.0, 1.0];
        let a = waveform(&time, &[1.0, 1.0]);
        // Just below and just above half a step over one.
        for under in [1.1102230246251568e-16, 1.1102230246251564e-16] {
            let values = [-under, -under];
            let b = waveform(&time, &values);
            with_pair(&a, &b, Combine::Difference, |constant| {
                let stats = constant.stats(0.0, 1.0).unwrap();
                assert_eq!(stats.rms, stats.mean, "{under}");
            });
        }
        let one = rational(1.0);
        let midpoint = &one + rational(f64::EPSILON) / rational(2.0);
        let above = &midpoint + rational(2.0_f64.powi(-200));
        assert_eq!(square_root(&(&midpoint * &midpoint)), 1.0);
        assert_eq!(square_root(&(&above * &above)), 1.0 + f64::EPSILON);
        assert_eq!(square_root(&(rational(1e308) * rational(1e308))), 1e308);
        let beyond = rational(f64::MAX) * rational(2.0);
        assert_eq!(square_root(&(&beyond * &beyond)), f64::INFINITY);
    }

    #[test]
    fn a_pair_period_does_not_depend_on_the_time_origin() {
        use crate::period::Instant;
        for origin in [0.0, 2.0_f64.powi(50)] {
            let time = [0.0, 1.0, 2.0, 3.0].map(|t| origin + t);
            let a = waveform(&time, &[-1.0, 2.0, -2.0, 1.0]);
            let b = waveform(&time, &[0.0; 4]);
            with_pair(&a, &b, Combine::Difference, |wave| {
                let mut search = wave.crossings(0.0).edge(Edge::Rising).iter().unwrap();
                let first = search.next_crossing().unwrap();
                let second = search.next_crossing().unwrap();
                assert_eq!(second.since(first), 7.0 / 3.0, "{origin}");
            });
        }
    }

    #[test]
    fn a_difference_no_f64_holds_is_decided_exactly() {
        // In units of 2^-53, 1 - b runs from 1 + 1.5 to 1 - 2, through 1 at
        // t = 3/7. The start is not an f64 above 1, where the spacing is two
        // units: the rounded slice runs from 1 + 2, through 1 at t = 1/2.
        let unit = 2.0_f64.powi(-53);
        let (time, ends) = ([0.0, 1.0], [-1.5 * unit, 2.0 * unit]);
        let a = waveform(&time, &[1.0, 1.0]);
        let b = waveform(&time, &ends);
        with_pair(&a, &b, Combine::Difference, |difference| {
            assert_eq!(rounded(difference), [1.0 + 2.0 * unit, 1.0 - 2.0 * unit]);
            assert_crossings(exact_hits(difference, 1.0), &[3.0 / 7.0]);
            let extrema = difference.exact_extrema(TimeBound::Binary(0.0), TimeBound::Binary(1.0));
            assert!(extrema.min.1 < rational(1.0) && extrema.max.1 > rational(1.0));
            assert_eq!(difference.settling_time(0.0, 0.5, 1.0, 0.0).unwrap(), None);
            assert_eq!(difference.settling_time(0.0, 1.0, 1.0, 0.0).unwrap(), None);
        });
        let slice_ends = [1.0 + 2.0 * unit, 1.0 - 2.0 * unit];
        let slice = waveform(&time, &slice_ends);
        assert_crossings(slice.crossings(1.0).iter().unwrap().collect(), &[0.5]);
        assert_eq!(slice.settling_time(0.0, 0.5, 1.0, 0.0).unwrap(), Some(0.5));
    }

    #[test]
    fn crossings_of_a_pair_are_those_of_a_stored_difference() {
        let time: Vec<f64> = (0..=100).map(|i| i as f64 / 10.0).collect();
        let a: Vec<f64> = time.iter().map(|&t| (t * 0.7).sin()).collect();
        let b: Vec<f64> = time.iter().map(|&t| 0.25 * (t * 2.0).cos()).collect();
        let (first, second) = (waveform(&time, &a), waveform(&time, &b));
        // Quarters are exact, so the stored difference is the exact one.
        let stored: Vec<f64> = a.iter().map(|x| x - 0.25).collect();
        let inline = waveform(&time, &stored);
        let flat = vec![0.25; time.len()];
        let quarters = waveform(&time, &flat);
        with_pair(&first, &quarters, Combine::Difference, |difference| {
            for threshold in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                let expected: Vec<f64> = inline.crossings(threshold).iter().unwrap().collect();
                assert_crossings(exact_hits(difference, threshold), &expected);
            }
            let (expected, found) = (
                inline.stats(0.5, 9.5).unwrap(),
                difference.stats(0.5, 9.5).unwrap(),
            );
            assert_eq!((found.min, found.max), (expected.min, expected.max));
            assert_close(found.mean, expected.mean, 1e-12);
            assert_close(found.rms, expected.rms, 1e-12);
        });
        // The same signals, whose difference is not a stored variable.
        with_pair(&first, &second, Combine::Difference, |difference| {
            assert!(!exact_hits(difference, 0.0).is_empty());
            let stats = difference.stats(0.0, 10.0).unwrap();
            assert!((-1.25..-1.0).contains(&stats.min) && (1.0..1.25).contains(&stats.max));
        });
    }

    #[test]
    fn a_pair_changes_where_either_signal_changes_in_their_overlap() {
        let a = waveform(&[0.0, 2.0, 4.0, 6.0], &[0.0, 4.0, 4.0, 0.0]);
        let b = waveform(&[1.0, 3.0, 5.0], &[1.0, 1.0, 3.0]);
        with_pair(&a, &b, Combine::Difference, |difference| {
            // Overlap [1, 5]: at 1 and 5 `a` is interpolated, at 3 `b` is.
            assert_eq!(difference.time(), [1.0, 2.0, 3.0, 4.0, 5.0]);
            assert_eq!(rounded(difference), [1.0, 3.0, 3.0, 2.0, -1.0]);
            assert_crossings(exact_hits(difference, 0.0), &[14.0 / 3.0]);
            assert_crossings(exact_hits(difference, 2.0), &[1.5, 4.0]);
            let stats = difference.stats(1.0, 5.0).unwrap();
            assert_eq!((stats.min, stats.max), (-1.0, 3.0));
            assert_close(stats.mean, 2.0, 1e-12);
            // The default window is the overlap; one leaving it is refused.
            assert!(matches!(
                difference.stats(0.5, 5.0),
                Err(Error::Window { .. })
            ));
            assert!(a.stats(0.5, 5.0).is_ok());
        });
        with_pair(&a, &b, Combine::Mean, |mean| {
            assert_close(mean.value_at(4.5).unwrap(), 2.75, 0.0);
        });
    }

    #[test]
    fn a_pair_without_overlap_or_without_samples_is_an_error() {
        let a = waveform(&[0.0, 1.0], &[0.0, 1.0]);
        let b = waveform(&[2.0, 3.0], &[0.0, 1.0]);
        assert_eq!(
            a.pair(&b, Combine::Mean),
            Err(Error::NoOverlap {
                first: Some((0.0, 1.0)),
                second: Some((2.0, 3.0)),
            })
        );
        assert_eq!(
            a.pair(&waveform(&[], &[]), Combine::Mean),
            Err(Error::NoOverlap {
                first: Some((0.0, 1.0)),
                second: None,
            })
        );
        assert_eq!(
            a.pair(&b, Combine::Mean).unwrap_err().to_string(),
            "the sampled ranges [0, 1] and [2, 3] do not overlap"
        );
        // Touching ranges share one point, which is a signal of one sample.
        let touching = waveform(&[1.0, 3.0], &[1.0, 1.0]);
        with_pair(&a, &touching, Combine::Difference, |pair| {
            assert_eq!(pair.time(), [1.0]);
            assert_eq!(pair.stats(1.0, 1.0).unwrap().mean, 0.0);
            assert!(exact_hits(pair, 0.5).is_empty());
        });
    }

    #[test]
    fn a_combination_outside_the_f64_range_is_still_exact() {
        let big = f64::MAX;
        let (up, down) = ([big, -big], [-big, big]);
        let a = waveform(&[0.0, 1.0], &up);
        let b = waveform(&[0.0, 1.0], &down);
        with_pair(&a, &b, Combine::Difference, |difference| {
            assert_eq!(rounded(difference), [f64::INFINITY, f64::NEG_INFINITY]);
            // 2 * MAX falls through MAX a quarter of the way along.
            assert_crossings(exact_hits(difference, big), &[0.25]);
            assert_crossings(exact_hits(difference, 0.0), &[0.5]);
        });
        with_pair(&a, &b, Combine::Mean, |mean| {
            assert_eq!(rounded(mean), [0.0, 0.0]);
            assert_eq!(mean.stats(0.0, 1.0).unwrap().mean, 0.0);
        });
    }

    #[test]
    fn settling_slew_and_overshoot_of_a_pair_follow_the_exact_signal() {
        let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let a = waveform(&time, &[0.5, 0.5, 2.5, 2.75, 2.375, 2.5]);
        let b = waveform(&time, &[0.5; 6]);
        with_pair(&a, &b, Combine::Difference, |difference| {
            assert_eq!(rounded(difference), [0.0, 0.0, 2.0, 2.25, 1.875, 2.0]);
            assert_eq!(
                difference.settling_time(0.0, 5.0, 2.0, 0.25).unwrap(),
                Some(1.875)
            );
            assert_eq!(difference.settling_time(0.0, 4.0, 2.0, 0.1).unwrap(), None);
            let settled = difference.settling_time(0.0, 5.0, 2.0, 0.2).unwrap();
            assert_close(settled.unwrap(), 47.0 / 15.0, 1e-12);
            let transition = difference
                .transition(0.0, 5.0, &TransitionSpec::default())
                .unwrap();
            let edge = transition.edge.expect("a rising edge");
            assert_eq!((edge.from_level, edge.to_level), (0.2, 1.8));
            assert_close(edge.from.time(), 1.1, 1e-12);
            assert_close(edge.to.time(), 1.9, 1e-12);
            let overshoot = difference
                .overshoot(0.0, 5.0, None)
                .unwrap()
                .excursions
                .ok()
                .unwrap();
            assert_eq!(
                (overshoot.overshoot.amount, overshoot.overshoot.at),
                (0.25, Some(3.0))
            );
            assert_eq!(overshoot.undershoot.amount, 0.0);
        });
    }

    #[test]
    fn no_crossing_and_short_signals_are_not_errors() {
        assert_crossings(crossings(&[0.0, 1.0], &[0.0, 0.4], 0.5), &[]);
        assert_crossings(crossings(&[0.0, 1.0], &[2.0, 2.0], 0.5), &[]);
        assert_crossings(crossings(&[], &[], 0.5), &[]);
        assert_crossings(crossings(&[0.0], &[0.0], 0.5), &[]);
        assert_eq!(
            waveform(&[0.0], &[0.0])
                .crossings(0.5)
                .iter()
                .unwrap()
                .next(),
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
    fn extrema_at_reports_the_first_coordinate_of_each_extreme() {
        // A peak at 1, a floor held from 2 to 3, the peak again at 4, then a
        // fall to the end.
        let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let value = [0.0, 3.0, -1.0, -1.0, 3.0, 2.0, 1.0];
        let wave = waveform(&time, &value);
        assert_eq!(wave.extrema_at(0.0, 6.0).unwrap(), (2.0, 1.0));
        // A window that cuts a monotonic segment takes both extrema from its
        // interpolated edges.
        assert_eq!(wave.extrema_at(4.25, 4.75).unwrap(), (4.75, 4.25));
        assert_eq!(wave.extrema_at(1.5, 2.5).unwrap(), (2.0, 1.5));
        // A zero-length window holds one value, at its coordinate.
        assert_eq!(wave.extrema_at(1.5, 1.5).unwrap(), (1.5, 1.5));
        assert_eq!(
            wave.extrema_at(-1.0, 6.0).unwrap_err(),
            Error::Window {
                start: -1.0,
                end: 6.0
            }
        );
    }

    #[test]
    fn extrema_at_prefers_a_sample_to_a_rounded_tie_at_an_edge() {
        // v(t) rises from 1 - ε to 1, so v(0.875) = 1 - ε/8 rounds to the
        // value of the sample at 1. Only that sample holds the maximum.
        let wave = waveform(&[0.0, 1.0, 2.0], &[1.0 - f64::EPSILON, 1.0, 0.0]);
        assert_eq!(wave.extrema_at(0.875, 2.0).unwrap(), (2.0, 1.0));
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

    fn transition_of(time: &[f64], value: &[f64], spec: &TransitionSpec) -> Transition {
        waveform(time, value)
            .transition(time[0], time[time.len() - 1], spec)
            .expect("valid request")
    }

    fn levels(low: f64, high: f64) -> TransitionSpec {
        TransitionSpec {
            levels: Some((low, high)),
            ..TransitionSpec::default()
        }
    }

    #[test]
    fn a_linear_ramp_takes_eight_tenths_of_its_ramp_time() {
        let time = [0.0, 2.0, 12.0, 16.0];
        for (value, direction, from, to) in [
            ([0.0, 0.0, 10.0, 10.0], Edge::Rising, 1.0, 9.0),
            ([10.0, 10.0, 0.0, 0.0], Edge::Falling, 9.0, 1.0),
        ] {
            for spec in [TransitionSpec::default(), levels(0.0, 10.0)] {
                let found = transition_of(&time, &value, &spec);
                assert_eq!((found.low_level, found.high_level), (0.0, 10.0));
                let edge = found.edge.expect("a complete ramp");
                assert_eq!(edge.direction, direction);
                assert_eq!((edge.from_level, edge.to_level), (from, to));
                assert_eq!((edge.from.time(), edge.to.time()), (3.0, 11.0));
                assert_eq!(edge.transition_time, 8.0);
                assert_eq!(edge.average_slope, (to - from) / 8.0);
            }
        }
    }

    #[test]
    fn an_exponential_step_takes_ln_9_time_constants() {
        // With unit time constant |v''/v'| = 1, so a chord of width h puts
        // each crossing within h²/8 · e^(2h) of the true one.
        let h = 1e-3_f64;
        let bound = 2.0 * h * h / 8.0 * (2.0 * h).exp();
        for (start, end) in [(0.0, 1.0), (1.0, 0.0)] {
            let (time, value) = sampled(|t| end + (start - end) * (-t).exp());
            let edge = transition_of(&time, &value, &levels(0.0, 1.0))
                .edge
                .expect("a complete step");
            assert_close(edge.transition_time, 9.0_f64.ln(), bound);
        }
    }

    #[test]
    fn a_transition_does_not_depend_on_the_amplitude() {
        let (time, value) = sampled(|t| 1.0 - (-t).exp());
        let volts = transition_of(&time, &value, &TransitionSpec::default())
            .edge
            .unwrap();
        for scale in [1e-9, -1e-9, 1e-15] {
            let scaled: Vec<f64> = value.iter().map(|v| v * scale).collect();
            let edge = transition_of(&time, &scaled, &TransitionSpec::default())
                .edge
                .expect("a small step is still a step");
            let expected = if scale > 0.0 {
                Edge::Rising
            } else {
                Edge::Falling
            };
            assert_eq!(edge.direction, expected);
            assert_close(edge.transition_time, volts.transition_time, 1e-12);
        }
    }

    #[test]
    fn a_window_without_a_complete_transition_says_why() {
        let reason = |time: &[f64], value: &[f64], spec: &TransitionSpec| {
            transition_of(time, value, spec)
                .edge
                .expect_err("no complete transition")
        };
        let flat = [1.0, 1.0, 1.0];
        let time = [0.0, 1.0, 2.0];
        assert_eq!(
            reason(&time, &flat, &TransitionSpec::default()),
            NoTransition::NoStep
        );
        assert_eq!(
            reason(&time, &flat, &levels(0.0, 1.0)),
            NoTransition::NeitherThresholdCrossed
        );
        assert_eq!(
            reason(&time, &[0.0, 1.0, 0.1], &TransitionSpec::default()),
            NoTransition::StepTooSmall
        );
        // The window ends at half of the given swing, or starts half way.
        assert_eq!(
            reason(&time, &[0.0, 0.3, 0.5], &levels(0.0, 1.0)),
            NoTransition::HighThresholdNotCrossed
        );
        assert_eq!(
            reason(&time, &[0.5, 0.7, 1.0], &levels(0.0, 1.0)),
            NoTransition::LowThresholdNotCrossed
        );
    }

    #[test]
    fn a_ringing_step_is_measured_on_the_edge_that_first_arrives() {
        // Crosses 1 up, down and up again before it leaves for 9, then rings
        // back below 9 and below 1.
        let time: Vec<f64> = (0..10).map(f64::from).collect();
        let rising = [0.0, 2.0, 0.0, 2.0, 10.0, 8.0, 12.0, 0.0, 10.0, 10.0];
        let falling = rising.map(|v| 10.0 - v);
        for (value, direction) in [(rising, Edge::Rising), (falling, Edge::Falling)] {
            for spec in [TransitionSpec::default(), levels(0.0, 10.0)] {
                let edge = transition_of(&time, &value, &spec).edge.unwrap();
                assert_eq!(edge.direction, direction);
                assert_eq!((edge.from.time(), edge.to.time()), (2.5, 3.875));
                assert_eq!(edge.transition_time, 1.375);
            }
        }
    }

    #[test]
    fn explicit_levels_report_the_edge_that_completes_first() {
        let time = [0.0, 1.0, 2.0, 3.0, 4.0];
        for (value, direction) in [
            ([0.0, 10.0, 10.0, 0.0, 0.0], Edge::Rising),
            ([10.0, 0.0, 0.0, 10.0, 10.0], Edge::Falling),
        ] {
            let edge = transition_of(&time, &value, &levels(0.0, 10.0))
                .edge
                .unwrap();
            assert_eq!(edge.direction, direction);
            assert_eq!(edge.transition_time, 0.8);
        }
        // Neither edge covers the thresholds of a swing twice the signal's.
        let edge = transition_of(&time, &[10.0, 5.0, 0.0, 10.0, 10.0], &levels(0.0, 20.0))
            .edge
            .unwrap_err();
        assert_eq!(edge, NoTransition::HighThresholdNotCrossed);
    }

    #[test]
    fn a_transition_uses_only_crossings_inside_the_window() {
        let time = [0.0, 10.0];
        let value = [0.0, 10.0];
        let ramp = waveform(&time, &value);
        let spec = levels(0.0, 10.0);
        let edge = |start, end| ramp.transition(start, end, &spec).unwrap().edge;
        assert_eq!(edge(1.0, 9.0).unwrap().transition_time, 8.0);
        assert_eq!(
            edge(1.5, 9.0).unwrap_err(),
            NoTransition::LowThresholdNotCrossed
        );
        assert_eq!(
            edge(1.0, 8.5).unwrap_err(),
            NoTransition::HighThresholdNotCrossed
        );
        // Default levels follow the window: 10 % to 90 % of [2, 7].
        let found = ramp
            .transition(2.0, 7.0, &TransitionSpec::default())
            .unwrap();
        assert_eq!((found.low_level, found.high_level), (2.0, 7.0));
        assert_eq!(found.edge.unwrap().transition_time, 4.0);
    }

    #[test]
    fn unusable_transition_requests_are_errors() {
        let ramp = waveform(&[0.0, 1.0], &[0.0, 1.0]);
        let error = |spec: TransitionSpec| ramp.transition(0.0, 1.0, &spec).unwrap_err();
        for fractions in [
            (-0.1, 0.9),
            (0.1, 1.1),
            (0.9, 0.1),
            (0.5, 0.5),
            (0.0, 0.9),
            (0.1, 1.0),
            (f64::NAN, 0.9),
        ] {
            let spec = TransitionSpec {
                fractions,
                ..TransitionSpec::default()
            };
            assert!(
                matches!(error(spec), Error::Fractions { .. }),
                "{fractions:?}"
            );
        }
        for (low, high) in [(f64::NAN, 1.0), (0.0, f64::INFINITY)] {
            assert!(matches!(error(levels(low, high)), Error::NonFiniteLevel(_)));
        }
        for (low, high) in [(1.0, 0.0), (1.0, 1.0)] {
            assert_eq!(error(levels(low, high)), Error::LevelOrder { low, high });
        }
    }

    fn overshoot_of(time: &[f64], value: &[f64], levels: Option<(f64, f64)>) -> Overshoot {
        waveform(time, value)
            .overshoot(time[0], time[time.len() - 1], levels)
            .expect("valid request")
    }

    fn excursions_of(time: &[f64], value: &[f64], levels: Option<(f64, f64)>) -> Excursions {
        overshoot_of(time, value, levels)
            .excursions
            .expect("a step")
    }

    fn excursion(amount: f64, fraction: f64, at: Option<f64>) -> Excursion {
        Excursion {
            amount,
            fraction,
            at,
        }
    }

    const NONE: Excursion = Excursion {
        amount: 0.0,
        fraction: 0.0,
        at: None,
    };

    /// The unit step response of a second-order system with damping ratio
    /// `zeta` and natural frequency `omega_n`, sampled every `h` up to `end`:
    /// `1 - e^(-ζωt) (cos ωd t + ζ/√(1-ζ²) sin ωd t)` with `ωd = ωn√(1-ζ²)`.
    /// Its overshoot is `exp(-ζπ/√(1-ζ²))` at `t = π/ωd`.
    fn second_order_step(zeta: f64, omega_n: f64, h: f64, end: f64) -> (Vec<f64>, Vec<f64>) {
        let root = (1.0 - zeta * zeta).sqrt();
        let damped = omega_n * root;
        let time: Vec<f64> = (0..=(end / h) as usize).map(|i| i as f64 * h).collect();
        let value = time
            .iter()
            .map(|&t| {
                let decay = (-zeta * omega_n * t).exp();
                1.0 - decay * ((damped * t).cos() + zeta / root * (damped * t).sin())
            })
            .collect();
        (time, value)
    }

    #[test]
    fn second_order_overshoot_matches_the_closed_form() {
        // Sampled at h = 1e-3, the peak lies within h/2 of a sample, over
        // which the response curves by less than 1.5e-7; so the fraction is
        // within 1e-6 of the closed form and the time within one sample
        // interval, 1e-3.
        const ZETA: f64 = 0.5;
        const OMEGA_N: f64 = 1.0;
        let known = (-ZETA * PI / (1.0 - ZETA * ZETA).sqrt()).exp();
        let peak_time = PI / (OMEGA_N * (1.0 - ZETA * ZETA).sqrt());
        let (time, rising) = second_order_step(ZETA, OMEGA_N, 1e-3, 50.0);
        let falling: Vec<f64> = rising.iter().map(|v| 1.0 - v).collect();
        // By t = 50 the response is within 2e-11 of its final value, so the
        // levels at the window ends serve as well as the exact ones.
        for (value, levels, up) in [
            (&rising[..], Some((0.0, 1.0)), 1.0),
            (&falling[..], Some((1.0, 0.0)), -1.0),
            (&rising[..], None, 1.0),
            (&falling[..], None, -1.0),
        ] {
            let found = overshoot_of(&time, value, levels);
            assert_close(found.initial_level, (1.0 - up) / 2.0, 2e-11);
            assert_close(found.final_level, (1.0 + up) / 2.0, 2e-11);
            let excursions = found.excursions.expect("a step");
            let over = excursions.overshoot;
            assert!(
                relative_error(over.fraction, known) < 1e-6,
                "fraction {} vs {known}",
                over.fraction
            );
            assert!(
                relative_error(over.amount, known) < 1e-6,
                "amount {} vs {known}",
                over.amount
            );
            let at = over.at.expect("a peak");
            assert!((at - peak_time).abs() < 1e-3, "peak at {at} vs {peak_time}");
            assert_eq!(excursions.undershoot, NONE);
        }
    }

    #[test]
    fn overshoot_reports_an_excursion_past_the_initial_level() {
        // Rises to 1 but dips below 0 first, and rings past 1.
        let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let rising = [0.0, 0.0, -0.5, 1.25, 0.875, 1.0];
        let falling = rising.map(|v| 1.0 - v);
        for (value, levels) in [
            (&rising[..], None),
            (&rising[..], Some((0.0, 1.0))),
            (&falling[..], None),
            (&falling[..], Some((1.0, 0.0))),
        ] {
            assert_eq!(
                excursions_of(&time, value, levels),
                Excursions {
                    overshoot: excursion(0.25, 0.25, Some(3.0)),
                    undershoot: excursion(0.5, 0.5, Some(2.0)),
                },
                "{value:?} {levels:?}"
            );
        }
        // Ringing back below the final level is not undershoot.
        let value = [0.0, 1.25, 0.875, 1.0625, 1.0, 1.0];
        assert_eq!(
            excursions_of(&time, &value, None),
            Excursions {
                overshoot: excursion(0.25, 0.25, Some(1.0)),
                undershoot: NONE,
            }
        );
    }

    #[test]
    fn overshoot_takes_its_levels_from_the_window_ends_or_the_request() {
        let time = [0.0, 1.0, 2.0];
        // The window ends give 0 and 1, so the peak is an overshoot of 1.
        let value = [0.0, 2.0, 1.0];
        let found = overshoot_of(&time, &value, None);
        assert_eq!((found.initial_level, found.final_level), (0.0, 1.0));
        assert_eq!(found.excursions.unwrap().overshoot.amount, 1.0);
        // With the levels the signal reaches, there is nothing past either.
        let found = overshoot_of(&time, &value, Some((0.0, 2.0)));
        assert_eq!(
            found.excursions.unwrap(),
            Excursions {
                overshoot: NONE,
                undershoot: NONE
            }
        );
        // A signal that never reaches its final level has no overshoot.
        let found = overshoot_of(&time, &[0.0, 1.0, 1.0], Some((0.0, 2.0)));
        assert_eq!(found.excursions.unwrap().overshoot, NONE);
        // A fraction is part of the step between the levels, here 2.
        let found = overshoot_of(&time, &[0.0, 3.0, 2.0], Some((0.0, 2.0)));
        assert_eq!(
            found.excursions.unwrap().overshoot,
            excursion(1.0, 0.5, Some(1.0))
        );
    }

    #[test]
    fn overshoot_says_why_there_is_no_step() {
        let time = [0.0, 1.0, 2.0, 3.0];
        let reason = |value: &[f64], levels: Option<(f64, f64)>| {
            overshoot_of(&time, value, levels)
                .excursions
                .expect_err("no step")
        };
        assert_eq!(reason(&[1.0, 2.0, 0.0, 1.0], None), NoTransition::NoStep);
        assert_eq!(
            reason(&[0.0, 1.0, 0.0, 0.1], None),
            NoTransition::StepTooSmall
        );
        assert_eq!(
            reason(&[1.0, 2.0, 0.0, 1.0], Some((0.5, 0.5))),
            NoTransition::NoStep
        );
        // Explicit levels need no step at the window ends, and may fall.
        let value = [1.0, 2.0, 0.0, 1.0];
        assert_eq!(
            excursions_of(&time, &value, Some((0.0, 1.0))),
            Excursions {
                overshoot: excursion(1.0, 1.0, Some(1.0)),
                undershoot: NONE
            }
        );
        assert_eq!(
            excursions_of(&time, &value, Some((1.0, 0.0))),
            Excursions {
                overshoot: NONE,
                undershoot: excursion(1.0, 1.0, Some(1.0))
            }
        );
    }

    #[test]
    fn overshoot_peaks_respect_the_window_and_ties_report_the_first() {
        // v(t) = 10t: the maximum of [0.25, 0.5] is its interpolated end, and
        // moving the end moves the peak.
        let ramp = waveform(&[0.0, 1.0], &[0.0, 10.0]);
        let over = |start, end| {
            ramp.overshoot(start, end, Some((0.0, 4.0)))
                .unwrap()
                .excursions
                .unwrap()
                .overshoot
        };
        assert_eq!(over(0.25, 0.5), excursion(1.0, 0.25, Some(0.5)));
        assert_eq!(over(0.25, 0.75), excursion(3.5, 0.875, Some(0.75)));
        // An end exactly on the final level passes it by nothing.
        assert_eq!(
            ramp.overshoot(0.25, 0.5, Some((0.0, 5.0)))
                .unwrap()
                .excursions
                .unwrap()
                .overshoot,
            NONE
        );
        // The falling v(t) = 10 - 10t peaks at the start of [0.5, 1] against
        // its initial level and bottoms out at the end below its final one;
        // the step between those levels is 3.5.
        let falling = waveform(&[0.0, 1.0], &[10.0, 0.0]);
        assert_eq!(
            falling
                .overshoot(0.5, 1.0, Some((4.0, 0.5)))
                .unwrap()
                .excursions
                .unwrap(),
            Excursions {
                overshoot: excursion(0.5, 0.5 / 3.5, Some(1.0)),
                undershoot: excursion(1.0, 1.0 / 3.5, Some(0.5)),
            }
        );
        // A point window holds one value, at its coordinate.
        let found = ramp.overshoot(0.5, 0.5, Some((0.0, 0.5))).unwrap();
        assert_eq!(
            found.excursions.unwrap().overshoot,
            excursion(4.5, 9.0, Some(0.5))
        );
        // A plateau reports its first coordinate.
        let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let plateau = [0.0, 2.0, 2.0, 2.0, 1.0, 1.0];
        assert_eq!(
            excursions_of(&time, &plateau, Some((0.0, 1.0)))
                .overshoot
                .at,
            Some(1.0)
        );
        // The peak at t = 1 lies outside [1.5, 2]; the interpolated start,
        // 1.125, is the most the window goes past the initial level.
        let pulse = waveform(&[0.0, 1.0, 2.0], &[0.0, 1.25, 1.0]);
        assert_eq!(
            pulse
                .overshoot(1.5, 2.0, Some((1.0625, 1.0)))
                .unwrap()
                .excursions
                .unwrap(),
            Excursions {
                overshoot: NONE,
                undershoot: excursion(0.0625, 1.0, Some(1.5))
            }
        );
    }

    #[test]
    fn overshoot_prefers_a_sample_to_a_rounded_tie_at_the_start() {
        let values = [1.0 - f64::EPSILON, 1.0, 0.0];
        let wave = Waveform::new(&[0.0, 1.0, 2.0], &values).unwrap();
        // The start rounds to 1 but the peak is only reached at the sample.
        let found = wave.overshoot(0.875, 2.0, Some((0.0, 0.5))).unwrap();
        assert_eq!(
            found.excursions.unwrap().overshoot,
            excursion(0.5, 1.0, Some(1.0))
        );
    }

    #[test]
    fn inferred_overshoot_uses_the_unrounded_step_for_the_fraction() {
        let values = [1.0, 1.0 + 4.0 * f64::EPSILON, 1.0];
        let wave = Waveform::new(&[0.0, 1.0, 4.0], &values).unwrap();
        // At t = 3 the step is 4/3 ulps, leaving 8/3 ulps above it.
        let found = wave.overshoot(0.0, 3.0, None).unwrap();
        assert_eq!(found.final_level, 1.0 + f64::EPSILON);
        assert_eq!(
            found.excursions.unwrap().overshoot,
            excursion(8.0 * f64::EPSILON / 3.0, 2.0, Some(1.0))
        );
    }

    #[test]
    fn inferred_steps_compare_against_an_overflowing_range() {
        let time = [0.0, 1.0, 2.0, 3.0];
        let values = [0.0, -1e308, 1e308, 2e307];
        let wave = Waveform::new(&time, &values).unwrap();
        let slew = |end| {
            wave.transition(0.0, end, &TransitionSpec::default())
                .unwrap()
                .edge
        };
        assert!(slew(2.0).is_ok());
        assert_eq!(slew(3.0).unwrap_err(), NoTransition::StepTooSmall);
        assert_eq!(
            wave.overshoot(0.0, 3.0, None).unwrap().excursions,
            Err(NoTransition::StepTooSmall)
        );
    }

    #[test]
    fn overshoot_is_decided_on_exact_values() {
        // v(t) = 1 + t/3 over [0, 3] is exactly 4/3 at t = 1, and over the
        // window [0, 1] that is its maximum. Thirds have no `f64`: 4.0 / 3.0
        // lies below 4/3, so the signal passes that level by less than an
        // ulp, and a decision on the rounded value would report nothing.
        let rising = waveform(&[0.0, 3.0], &[1.0, 2.0]);
        let low = 4.0_f64 / 3.0;
        let over = |level| {
            rising
                .overshoot(0.0, 1.0, Some((1.0, level)))
                .unwrap()
                .excursions
                .unwrap()
                .overshoot
        };
        let below = over(low);
        assert_eq!(below.at, Some(1.0));
        assert!(below.amount > 0.0 && below.amount < 1e-16, "{below:?}");
        assert!(below.fraction > 0.0 && below.fraction < 1e-15, "{below:?}");
        // One ulp up, the level is not passed.
        assert_eq!(over(f64::from_bits(low.to_bits() + 1)), NONE);
    }

    #[test]
    fn overshoot_refuses_unusable_levels_and_windows() {
        let ramp = waveform(&[0.0, 1.0], &[0.0, 1.0]);
        for levels in [(f64::NAN, 1.0), (0.0, f64::INFINITY)] {
            assert!(
                matches!(
                    ramp.overshoot(0.0, 1.0, Some(levels)).unwrap_err(),
                    Error::NonFiniteLevel(_)
                ),
                "{levels:?}"
            );
        }
        assert_eq!(
            ramp.overshoot(-1.0, 1.0, None).unwrap_err(),
            Error::Window {
                start: -1.0,
                end: 1.0
            }
        );
    }
}
