//! Period, pulse width, duty cycle and period jitter of a sequence of timed
//! edges.
//!
//! The module knows nothing about a waveform: the caller turns its signal
//! into [`Mark`]s in time order, from the changes of a digital signal or from
//! [`CrossingsIter::next_edge`](crate::analog::CrossingsIter::next_edge), and
//! feeds them to an [`Accumulator`], which holds a fixed amount of state
//! however long the sequence is.
//!
//! One direction, rising or falling, *delimits* periods. A **period** is the
//! time from one delimiting edge to the next, so whatever precedes the first
//! or follows the last delimiting edge is not counted. A period is *paired*
//! when it holds at least one edge of the other direction; the **last** such
//! edge splits it into its high time and low time. An unpaired period (which
//! crossings with a hysteresis band can produce) counts as a period but has
//! no high or low time.

use crate::analog::{Edge, EventTime, Sample};
use num_traits::ToPrimitive;
use std::fmt;

/// A time coordinate of an edge.
pub trait Instant: Copy {
    /// The time from `earlier` to `self`.
    fn since(self, earlier: Self) -> f64;
}

impl Instant for f64 {
    fn since(self, earlier: Self) -> f64 {
        self - earlier
    }
}

/// Whole ticks are subtracted exactly, then rounded to floating point.
impl Instant for u64 {
    fn since(self, earlier: Self) -> f64 {
        (self - earlier) as f64
    }
}

/// Durations are differences of the rounded event times. Those of exact
/// samples are differences of the unrounded times, rounded once, so they do
/// not depend on where the time axis starts.
impl<S: Sample> Instant for EventTime<S> {
    fn since(self, earlier: Self) -> f64 {
        if S::EXACT {
            (self.exact_time() - earlier.exact_time())
                .to_f64()
                .expect("duration converts to floating point")
        } else {
            self.time() - earlier.time()
        }
    }
}

/// One step of an edge sequence, in nondecreasing time order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark<T> {
    /// A clean change from low to high.
    Rising(T),
    /// A clean change from high to low.
    Falling(T),
    /// The signal was unknown: no period spans this point, and the periods on
    /// its two sides are not adjacent.
    Break,
}

/// The extremes and arithmetic mean of a set of durations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    /// The shortest duration.
    pub min: f64,
    /// The longest duration.
    pub max: f64,
    /// The sum of the durations over their number.
    pub mean: f64,
}

/// The statistics of the complete periods of one edge sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Statistics<T> {
    /// The number of complete periods.
    pub periods: u64,
    /// The periods with no edge of the other direction.
    pub unpaired_periods: u64,
    /// `None` without a complete period.
    pub period: Option<Spread>,
    /// Over the paired periods; `None` without one.
    pub high_time: Option<Spread>,
    /// Over the paired periods; `None` without one.
    pub low_time: Option<Spread>,
    /// Total high time over the total duration of the paired periods.
    pub duty_cycle: Option<f64>,
    /// The population standard deviation of the period (divisor: the number
    /// of periods), so zero for a single period. `None` without a period.
    pub period_population_stddev: Option<f64>,
    /// The largest absolute difference between two adjacent periods, which
    /// share a delimiting edge. `None` without two adjacent periods.
    pub max_adjacent_period_change: Option<f64>,
    /// Where the first of the shortest periods starts.
    pub shortest_period_start: Option<T>,
    /// Where the first of the longest periods starts.
    pub longest_period_start: Option<T>,
}

/// [`Edge::Either`] was asked to delimit periods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EitherEdge;

impl fmt::Display for EitherEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("periods are delimited by rising or by falling edges, not by either")
    }
}

impl std::error::Error for EitherEdge {}

/// A sum, the extremes and the number of the durations seen.
#[derive(Clone, Copy, Debug)]
struct Total {
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
}

impl Total {
    const EMPTY: Self = Self {
        count: 0,
        sum: 0.0,
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
    };

    fn add(&mut self, duration: f64) {
        self.count += 1;
        self.sum += duration;
        self.min = self.min.min(duration);
        self.max = self.max.max(duration);
    }

    fn spread(self) -> Option<Spread> {
        (self.count > 0).then(|| Spread {
            min: self.min,
            max: self.max,
            // Rounding of the sum must not put the mean outside the extremes.
            mean: (self.sum / self.count as f64).clamp(self.min, self.max),
        })
    }
}

/// Gathers [`Statistics`] from the marks of one signal, one at a time.
#[derive(Clone, Debug)]
pub struct Accumulator<T> {
    falling_delimits: bool,
    /// The delimiting edge that opened the current period, and the last edge
    /// of the other direction since.
    open: Option<(T, Option<T>)>,
    /// The length of the period that ended where the current one opened.
    previous: Option<f64>,
    period: Total,
    high: Total,
    low: Total,
    /// The total duration of the paired periods.
    paired: f64,
    /// Welford's running mean and sum of squared deviations: equal periods
    /// give a deviation of exactly zero.
    running_mean: f64,
    squares: f64,
    largest_change: Option<f64>,
    shortest: Option<T>,
    longest: Option<T>,
}

impl<T: Instant> Accumulator<T> {
    /// Periods run from one `delimiter` edge to the next.
    pub fn new(delimiter: Edge) -> Result<Self, EitherEdge> {
        let falling_delimits = match delimiter {
            Edge::Rising => false,
            Edge::Falling => true,
            Edge::Either => return Err(EitherEdge),
        };
        Ok(Self {
            falling_delimits,
            open: None,
            previous: None,
            period: Total::EMPTY,
            high: Total::EMPTY,
            low: Total::EMPTY,
            paired: 0.0,
            running_mean: 0.0,
            squares: 0.0,
            largest_change: None,
            shortest: None,
            longest: None,
        })
    }

    /// Adds the next mark. Times must not decrease.
    pub fn push(&mut self, mark: Mark<T>) {
        let (at, falling) = match mark {
            Mark::Rising(at) => (at, false),
            Mark::Falling(at) => (at, true),
            Mark::Break => {
                self.open = None;
                self.previous = None;
                return;
            }
        };
        if falling != self.falling_delimits {
            if let Some((_, other)) = &mut self.open {
                *other = Some(at);
            }
            return;
        }
        if let Some((start, other)) = self.open {
            self.close(start, other, at);
        }
        self.open = Some((at, None));
    }

    fn close(&mut self, start: T, other: Option<T>, end: T) {
        let length = end.since(start);
        if self.period.count == 0 || length < self.period.min {
            self.shortest = Some(start);
        }
        if self.period.count == 0 || length > self.period.max {
            self.longest = Some(start);
        }
        self.period.add(length);
        let delta = length - self.running_mean;
        self.running_mean += delta / self.period.count as f64;
        self.squares += delta * (length - self.running_mean);
        if let Some(previous) = self.previous.replace(length) {
            let change = (length - previous).abs();
            self.largest_change = Some(self.largest_change.map_or(change, |c| c.max(change)));
        }
        if let Some(other) = other {
            let (first, second) = (other.since(start), end.since(other));
            let (high, low) = if self.falling_delimits {
                (second, first)
            } else {
                (first, second)
            };
            self.high.add(high);
            self.low.add(low);
            self.paired += length;
        }
    }

    /// The statistics of the periods completed by the marks so far.
    pub fn finish(&self) -> Statistics<T> {
        let periods = self.period.count;
        Statistics {
            periods,
            unpaired_periods: periods - self.high.count,
            period: self.period.spread(),
            high_time: self.high.spread(),
            low_time: self.low.spread(),
            // Divided only when the divisor is positive, so the lazy form.
            duty_cycle: if self.paired > 0.0 {
                Some(self.high.sum / self.paired)
            } else {
                None
            },
            period_population_stddev: if periods > 0 {
                Some((self.squares / periods as f64).sqrt())
            } else {
                None
            },
            max_adjacent_period_change: self.largest_change,
            shortest_period_start: self.shortest,
            longest_period_start: self.longest,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mark::{Break, Falling, Rising};

    fn run(delimiter: Edge, marks: &[Mark<u64>]) -> Statistics<u64> {
        let mut periods = Accumulator::new(delimiter).expect("one direction");
        marks.iter().for_each(|&mark| periods.push(mark));
        periods.finish()
    }

    #[test]
    fn either_edge_delimits_nothing() {
        assert_eq!(
            Accumulator::<u64>::new(Edge::Either).err(),
            Some(EitherEdge)
        );
    }

    #[test]
    fn one_edge_of_the_delimiting_kind_completes_no_period() {
        let found = run(Edge::Rising, &[Falling(1), Rising(2), Falling(3)]);
        assert_eq!(found.periods, 0);
        assert_eq!(found.period, None);
        assert_eq!(found.high_time, None);
        assert_eq!(found.duty_cycle, None);
        assert_eq!(found.period_population_stddev, None);
        assert_eq!(found.longest_period_start, None);
    }

    #[test]
    fn falling_edges_can_delimit() {
        let found = run(Edge::Falling, &[Falling(0), Rising(7), Falling(10)]);
        let spread = |x| {
            Some(Spread {
                min: x,
                max: x,
                mean: x,
            })
        };
        assert_eq!(found.low_time, spread(7.0));
        assert_eq!(found.high_time, spread(3.0));
        assert_eq!(found.duty_cycle, Some(0.3));
        assert_eq!(found.period_population_stddev, Some(0.0));
        assert_eq!(found.max_adjacent_period_change, None);
    }

    #[test]
    fn a_break_separates_periods() {
        let marks = [
            Rising(0),
            Rising(10),
            Break,
            Rising(20),
            Falling(21),
            Rising(50),
        ];
        let found = run(Edge::Rising, &marks);
        assert_eq!((found.periods, found.unpaired_periods), (2, 1));
        assert_eq!(found.period.map(|p| (p.min, p.max)), Some((10.0, 30.0)));
        assert_eq!(found.high_time.map(|h| h.mean), Some(1.0));
        assert_eq!(found.duty_cycle, Some(1.0 / 30.0));
        assert_eq!(found.max_adjacent_period_change, None);
    }

    #[test]
    fn the_last_opposite_edge_splits_a_period() {
        let found = run(
            Edge::Rising,
            &[Rising(0), Falling(2), Falling(4), Rising(10)],
        );
        assert_eq!(found.high_time.map(|h| h.mean), Some(4.0));
        assert_eq!(found.low_time.map(|l| l.mean), Some(6.0));
    }
}
