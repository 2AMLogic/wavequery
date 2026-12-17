//! Analog measurements on a signal that is linear between samples:
//! interpolated threshold crossings, time-weighted window statistics and
//! settling time.
//!
//! A [`Waveform`] pairs a strictly increasing time slice with a value slice,
//! so the measurements need no reader. Each treats the window as part of the
//! signal: an edge that falls between samples is interpolated, and so is a
//! crossing on its segment.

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
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut area, mut square_area) = (0.0, 0.0);
        let mut previous: Option<(f64, f64)> = None;
        for (t, v) in self.corners(start, end) {
            min = min.min(v);
            max = max.max(v);
            if let Some((t0, v0)) = previous {
                area += (t - t0) * (v0 + v) / 2.0;
                square_area += (t - t0) * (v0 * v0 + v0 * v + v * v) / 3.0;
            }
            previous = Some((t, v));
        }
        let (mean, mean_square) = if start < end {
            (area / (end - start), square_area / (end - start))
        } else {
            (max, max * max)
        };
        Ok(Stats {
            min,
            max,
            peak_to_peak: max - min,
            mean,
            rms: mean_square.sqrt(),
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
        self.check_window(start, end)?;
        if !target.is_finite() {
            return Err(Error::NonFiniteLevel(target));
        }
        if !tolerance.is_finite() || tolerance < 0.0 {
            return Err(Error::NegativeWidth(tolerance));
        }
        let (low, high) = (target - tolerance, target + tolerance);
        let (mut settled, mut previous) = (None, None);
        for (t, v) in self.corners(start, end) {
            if low <= v && v <= high {
                if settled.is_none() {
                    settled = Some(match previous {
                        None => t,
                        Some((t0, v0)) => {
                            let edge = if v0 > high { high } else { low };
                            t0 + (edge - v0) / (v - v0) * (t - t0)
                        }
                    });
                }
            } else {
                settled = None;
            }
            previous = Some((t, v));
        }
        Ok(settled)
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
        let fraction = (time - t0) / (t1 - t0);
        self.value[next - 1] + fraction * (self.value[next] - self.value[next - 1])
    }

    /// The `(time, value)` corners of the signal over `[start, end]`: every
    /// sample inside it, with the edges interpolated when they fall between
    /// samples. The window must lie inside the sampled range.
    fn corners(&self, start: f64, end: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        let first = self.time.partition_point(|&t| t < start);
        let last = self.time.partition_point(|&t| t <= end);
        let inside = self.time[first..last]
            .iter()
            .zip(&self.value[first..last])
            .map(|(&t, &v)| (t, v));
        let head = (self.time[first] != start).then(|| (start, self.interpolate(first, start)));
        let tail =
            (start < end && self.time[last - 1] != end).then(|| (end, self.interpolate(last, end)));
        head.into_iter().chain(inside).chain(tail)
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
/// A sample exactly on the threshold counts as reached: arriving at it from
/// below is a rising crossing and leaving it downward is a falling one, so a
/// signal that only touches the threshold and returns gives one of each, at
/// the same time.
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

    /// The crossing times in increasing order. An error when `threshold` is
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

impl Iterator for CrossingsIter<'_> {
    type Item = f64;

    fn next(&mut self) -> Option<f64> {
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
            return Some(t0 + (self.threshold - v0) / (v1 - v0) * (t1 - t0));
        }
        None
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
    fn a_touching_signal_crosses_both_ways() {
        assert_crossings(
            crossings(&[0.0, 1.0, 2.0], &[0.0, 0.5, 0.0], 0.5),
            &[1.0, 1.0],
        );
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
