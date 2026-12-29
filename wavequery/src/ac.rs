//! Gain, bandwidth and the stability margins of a frequency response: the
//! complex ratio of two signals of an AC sweep against its frequency scale.
//!
//! A [`Response`] holds the response as two curves over the logarithm of
//! frequency: the magnitude in dB and the phase in degrees, unwrapped
//! across the sweep. Between adjacent samples each curve is linear in
//! `ln f`, so a level crossing and the value of the other curve there are
//! interpolated on the same segment. Nothing is extrapolated past the first
//! or the last sample: a measurement the sweep does not hold is an error
//! with a [`Reason`], and every other measurement stays available.
//!
//! The phase is unwrapped assuming the phase changes by less than half a
//! turn between adjacent samples. A step of exactly half a turn has two
//! equally valid unwraps; it is taken as `+180°` and counted in
//! [`Response::half_turns`]. Samples alone cannot show a full turn hidden
//! between two of them, which [`Response::max_phase_step_deg`] makes
//! visible as a step near 180°.
//!
//! # Loop-gain sign convention
//!
//! The margins are those of the loop gain `T` the response holds, under the
//! [`LoopGain`] convention named in the request. The **unity-gain crossings**
//! are where the magnitude passes 0 dB. The **phase margin** at one is the
//! unwrapped phase there less the nearest multiple of 360° of the critical
//! phase, so it lies in `[-180°, 180°)`: positive while the loop is stable,
//! negative once the phase has passed the critical axis. The **phase
//! crossover** is the first frequency at which the phase reaches the
//! critical axis, and the **gain margin** there is the negative of the
//! magnitude in dB, positive while the loop is stable.

use crate::analog::Edge;
use crate::spice_raw::Complex;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The half-power level below a peak: `10·log10(2)` dB.
pub const HALF_POWER_DB: f64 = 3.010_299_956_639_812;

/// Which loop gain a response holds, which fixes where its loop is
/// critical.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopGain {
    /// The response is measured around a break in a negative-feedback loop
    /// and comes back inverted: its phase starts near ±180° and the loop is
    /// critical where the phase reaches 0°, modulo 360°.
    #[default]
    Inverted,
    /// The response is the loop gain with the inversion removed, as a
    /// textbook loop gain or a Tian or Middlebrook probe gives it: its
    /// phase starts near 0° and the loop is critical where it reaches
    /// −180°, modulo 360°.
    Direct,
}

impl LoopGain {
    /// The phase subtracted from the unwrapped phase before the critical
    /// axis is taken to be a multiple of 360°.
    fn offset(self) -> f64 {
        match self {
            Self::Inverted => 0.0,
            Self::Direct => 180.0,
        }
    }

    /// The signed phase margin at unwrapped phase `deg`: the phase less the
    /// nearest multiple of 360° of the critical phase, in `[-180°, 180°)`.
    fn phase_margin(self, deg: f64) -> f64 {
        let turn = (deg - self.offset()).rem_euclid(360.0);
        if turn >= 180.0 {
            turn - 360.0
        } else {
            turn
        }
    }
}

/// A frequency response: complex samples at strictly increasing positive
/// frequencies, represented as gain in dB and unwrapped phase in degrees.
#[derive(Clone, Debug, PartialEq)]
pub struct Response<'a> {
    frequency: &'a [f64],
    magnitude_db: Vec<f64>,
    phase_deg: Vec<f64>,
    peak: usize,
    max_step_deg: f64,
    half_turns: usize,
}

/// A point of the response: a frequency, the gain there in dB and the
/// unwrapped phase there in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    /// The frequency in Hz.
    pub at: f64,
    /// The magnitude in dB.
    pub db: f64,
    /// The unwrapped phase in degrees.
    pub phase_deg: f64,
}

/// A crossing of a level: where it happens and in which direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossing {
    /// The frequency in Hz, interpolated on the segment between two samples.
    pub at: f64,
    /// Whether the curve rises or falls through the level there.
    pub edge: Edge,
    /// The index of the lower of the two samples the crossing lies between.
    pub segment: usize,
}

/// The half-power band around the peak of the response.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bandwidth {
    /// The level of the edges in dB: the peak less [`HALF_POWER_DB`].
    pub level_db: f64,
    /// The last edge below the peak; [`Reason::BelowSweep`] when the sweep
    /// starts above the level.
    pub lower: Result<Crossing, Reason>,
    /// The first edge above the peak; [`Reason::AboveSweep`] when the sweep
    /// ends above the level.
    pub upper: Result<Crossing, Reason>,
    /// `upper.at - lower.at` in Hz; the [`Reason`] of the first edge that is
    /// missing when there is one.
    pub hz: Result<f64, Reason>,
}

/// A crossing of 0 dB, with the phase there and the margin it leaves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnityCrossing {
    /// The frequency in Hz.
    pub at: f64,
    /// Whether the gain rises or falls through 0 dB there.
    pub edge: Edge,
    /// The unwrapped phase in degrees at the crossing.
    pub phase_deg: f64,
    /// The signed phase margin in degrees at the crossing.
    pub phase_margin_deg: f64,
    /// The index of the lower of the two samples the crossing lies between.
    pub segment: usize,
}

/// The first frequency at which the phase reaches the critical axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseCrossover {
    /// The frequency in Hz.
    pub at: f64,
    /// Whether the phase rises or falls through the critical axis there.
    pub edge: Edge,
    /// The gain in dB at the crossover.
    pub db: f64,
    /// The signed gain margin in dB: the negative of `db`.
    pub gain_margin_db: f64,
    /// The index of the lower of the two samples the crossover lies between.
    pub segment: usize,
}

/// Why a measurement is unavailable from the sweep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The frequency asked for lies outside the sampled range.
    OutsideSweep,
    /// The edge lies below the sampled range: the sweep starts above the
    /// level.
    BelowSweep,
    /// The edge lies above the sampled range: the sweep ends above the
    /// level.
    AboveSweep,
    /// The gain never passes 0 dB inside the sweep.
    NoUnityCrossing,
    /// The phase never reaches the critical axis inside the sweep.
    NoPhaseCrossover,
}

impl Reason {
    /// The name a report spells the reason by.
    pub fn name(self) -> &'static str {
        match self {
            Self::OutsideSweep => "outside_sweep",
            Self::BelowSweep => "below_sweep",
            Self::AboveSweep => "above_sweep",
            Self::NoUnityCrossing => "no_unity_crossing",
            Self::NoPhaseCrossover => "no_phase_crossover",
        }
    }
}

/// A sweep a measurement cannot use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    /// The sweep holds no sample.
    Empty,
    /// The frequency scale and a signal have different lengths.
    LengthMismatch {
        /// The number of frequencies.
        frequency: usize,
        /// The number of samples of the signal, or of the reference.
        signal: usize,
        /// Whether the mismatching signal was the reference.
        reference: bool,
    },
    /// A frequency is not a finite number. Holds the sample index.
    NonFiniteFrequency(usize),
    /// A frequency is zero or negative, so it has no logarithm. Holds the
    /// sample index.
    NonPositiveFrequency(usize),
    /// A frequency does not exceed the previous one. Holds the sample index.
    NonIncreasingFrequency(usize),
    /// A part of a sample of the signal or the reference is not finite.
    /// Holds the sample index.
    NonFiniteSample(usize),
    /// The reference sample has zero magnitude, so the ratio is undefined.
    /// Holds the sample index.
    ZeroReference(usize),
    /// The response sample is zero or overflows, so it has neither a finite
    /// gain in dB nor a phase. Holds the sample index.
    UndefinedResponse(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the sweep holds no sample"),
            Self::LengthMismatch {
                frequency,
                signal,
                reference,
            } => write!(
                f,
                "the frequency scale has {frequency} samples but the {} has {signal}",
                if *reference { "reference" } else { "signal" }
            ),
            Self::NonFiniteFrequency(i) => write!(f, "frequency at sample {i} is not finite"),
            Self::NonPositiveFrequency(i) => {
                write!(f, "frequency at sample {i} is not positive")
            }
            Self::NonIncreasingFrequency(i) => {
                write!(f, "frequency at sample {i} does not exceed the previous one")
            }
            Self::NonFiniteSample(i) => {
                write!(f, "sample {i} of the signal or the reference is not finite")
            }
            Self::ZeroReference(i) => write!(
                f,
                "the reference at sample {i} is zero, so the ratio is undefined"
            ),
            Self::UndefinedResponse(i) => write!(
                f,
                "the response at sample {i} is zero or overflows, so it has no gain in dB and no phase"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// The full turn of the phase axis, in degrees.
const TURN: f64 = 360.0;

/// Where a frequency lies in a sweep.
enum Place {
    /// On the sample at this index.
    Sample(usize),
    /// This far along the logarithmic axis from the sample at the first
    /// index towards the next one.
    Between(usize, f64),
}

/// A phase difference wrapped into `(-180°, 180°]`: an exact half turn is
/// `+180°`.
fn wrap(deg: f64) -> f64 {
    let turn = deg.rem_euclid(TURN);
    if turn > 180.0 {
        turn - TURN
    } else {
        turn
    }
}

/// The least multiple of a turn that exceeds `deg`.
fn multiple_above(deg: f64) -> f64 {
    let rest = deg.rem_euclid(TURN);
    if rest == 0.0 {
        deg + TURN
    } else {
        deg - rest + TURN
    }
}

/// The greatest multiple of a turn that does not exceed `deg`.
fn multiple_at_or_below(deg: f64) -> f64 {
    deg - deg.rem_euclid(TURN)
}

/// `x` times `2^exponent`, in steps that are each representable.
fn shift(mut x: f64, mut exponent: i32) -> f64 {
    while exponent != 0 {
        let step = exponent.clamp(-1000, 1000);
        x *= 2.0_f64.powi(step);
        exponent -= step;
    }
    x
}

/// `z` as a sample whose greater part is near one, times a power of two,
/// so that sums and products of its parts neither overflow nor underflow.
fn normalized(z: Complex) -> (Complex, i32) {
    let greatest = z.re.abs().max(z.im.abs());
    if greatest == 0.0 {
        return (z, 0);
    }
    let exponent = greatest.log2().floor() as i32;
    let scaled = Complex::new(shift(z.re, -exponent), shift(z.im, -exponent));
    (scaled, exponent)
}

/// The quotient of two finite complex samples, the second not zero. It
/// overflows or underflows only when the quotient itself does.
fn ratio(z: Complex, by: Complex) -> Complex {
    let ((z, up), (by, down)) = (normalized(z), normalized(by));
    let quotient = if by.re.abs() < by.im.abs() {
        let r = by.re / by.im;
        let denominator = by.re * r + by.im;
        Complex::new(
            (z.re * r + z.im) / denominator,
            (z.im * r - z.re) / denominator,
        )
    } else {
        let r = by.im / by.re;
        let denominator = by.im * r + by.re;
        Complex::new(
            (z.re + z.im * r) / denominator,
            (z.im - z.re * r) / denominator,
        )
    };
    Complex::new(shift(quotient.re, up - down), shift(quotient.im, up - down))
}

/// Whether two nonzero samples point in exactly opposite directions.
fn opposed(a: Complex, b: Complex) -> bool {
    let (a, b) = (normalized(a).0, normalized(b).0);
    a.re * b.im - a.im * b.re == 0.0 && a.re * b.re + a.im * b.im < 0.0
}

/// `ln(high / low)` of two positive frequencies, also when the quotient
/// overflows.
fn ln_ratio(high: f64, low: f64) -> f64 {
    let quotient = high / low;
    if quotient.is_finite() {
        quotient.ln()
    } else {
        high.ln() - low.ln()
    }
}

/// A magnitude in dB, or `None` when it has no finite value.
fn decibels(magnitude: f64) -> Option<f64> {
    if magnitude == 0.0 || !magnitude.is_finite() {
        None
    } else {
        Some(20.0 * magnitude.log10())
    }
}

impl<'a> Response<'a> {
    /// Pairs each frequency in `frequency` with the sample at the same
    /// index of `signal`, divided by the reference at that index when `by`
    /// names one.
    ///
    /// Frequencies must be finite, positive and strictly increasing, and
    /// every sample finite. A zero reference sample makes the ratio
    /// undefined, and a zero or overflowing response has no gain in dB and
    /// no phase: both are errors. Fewer than two samples is accepted: such
    /// a response has a gain and a peak, and no crossing.
    pub fn new(
        frequency: &'a [f64],
        signal: &'a [Complex],
        by: Option<&'a [Complex]>,
    ) -> Result<Self, Error> {
        if frequency.len() != signal.len() {
            return Err(Error::LengthMismatch {
                frequency: frequency.len(),
                signal: signal.len(),
                reference: false,
            });
        }
        if let Some(by) = by {
            if by.len() != frequency.len() {
                return Err(Error::LengthMismatch {
                    frequency: frequency.len(),
                    signal: by.len(),
                    reference: true,
                });
            }
        }
        let Some(&first) = frequency.first() else {
            return Err(Error::Empty);
        };
        let mut magnitude_db = Vec::with_capacity(frequency.len());
        let mut phase_deg = Vec::with_capacity(frequency.len());
        let (mut peak, mut peak_magnitude) = (0, 0.0_f64);
        let (mut max_step_deg, mut half_turns) = (0.0_f64, 0);
        let (mut previous_frequency, mut previous_phase, mut previous) =
            (first, 0.0, Complex::default());
        for (index, (&f, &sample)) in frequency.iter().zip(signal).enumerate() {
            if !f.is_finite() {
                return Err(Error::NonFiniteFrequency(index));
            }
            if f <= 0.0 {
                return Err(Error::NonPositiveFrequency(index));
            }
            if index > 0 && f <= previous_frequency {
                return Err(Error::NonIncreasingFrequency(index));
            }
            previous_frequency = f;
            if !sample.re.is_finite() || !sample.im.is_finite() {
                return Err(Error::NonFiniteSample(index));
            }
            let response = match by {
                None => sample,
                Some(by) => {
                    let by = by[index];
                    if !by.re.is_finite() || !by.im.is_finite() {
                        return Err(Error::NonFiniteSample(index));
                    }
                    if by.re == 0.0 && by.im == 0.0 {
                        return Err(Error::ZeroReference(index));
                    }
                    ratio(sample, by)
                }
            };
            let magnitude = response.re.hypot(response.im);
            let Some(db) = decibels(magnitude) else {
                return Err(Error::UndefinedResponse(index));
            };
            let raw = response.im.atan2(response.re).to_degrees();
            let phase = if index == 0 {
                raw
            } else {
                // The rounded angles of an exact half turn can differ by
                // just under or just over 180°, so the tie picks the step.
                let step = if opposed(previous, response) {
                    half_turns += 1;
                    TURN / 2.0
                } else {
                    wrap(raw - previous_phase)
                };
                max_step_deg = max_step_deg.max(step.abs());
                phase_deg[index - 1] + step
            };
            previous_phase = raw;
            previous = response;
            magnitude_db.push(db);
            phase_deg.push(phase);
            if index == 0 || magnitude > peak_magnitude {
                peak = index;
                peak_magnitude = magnitude;
            }
        }
        Ok(Self {
            frequency,
            magnitude_db,
            phase_deg,
            peak,
            max_step_deg,
            half_turns,
        })
    }

    /// The number of samples.
    pub fn len(&self) -> usize {
        self.frequency.len()
    }

    /// Whether there is no sample.
    pub fn is_empty(&self) -> bool {
        self.frequency.is_empty()
    }

    /// The frequencies in Hz, in sweep order.
    pub fn frequency(&self) -> &'a [f64] {
        self.frequency
    }

    /// The gain in dB at each sample.
    pub fn magnitude_db(&self) -> &[f64] {
        &self.magnitude_db
    }

    /// The unwrapped phase in degrees at each sample.
    pub fn phase_deg(&self) -> &[f64] {
        &self.phase_deg
    }

    /// The largest phase change between adjacent samples, in degrees: at
    /// most 180°. A value near 180° means the unwrap rests on samples too
    /// far apart to be trusted.
    pub fn max_phase_step_deg(&self) -> f64 {
        self.max_step_deg
    }

    /// How many adjacent sample pairs are exactly half a turn apart, where
    /// the two unwraps are equally valid.
    pub fn half_turns(&self) -> usize {
        self.half_turns
    }

    /// The gain at `at` Hz, or at the lowest sampled frequency when `at`
    /// is `None`. [`Reason::OutsideSweep`] for a frequency the sweep does
    /// not hold.
    pub fn gain(&self, at: Option<f64>) -> Result<Point, Reason> {
        let at = at.unwrap_or(self.frequency[0]);
        match self.place(at) {
            Some(Place::Sample(index)) => Ok(self.point(index)),
            Some(Place::Between(segment, fraction)) => Ok(Point {
                at,
                db: self.on(&self.magnitude_db, segment, fraction),
                phase_deg: self.on(&self.phase_deg, segment, fraction),
            }),
            None => Err(Reason::OutsideSweep),
        }
    }

    /// The sample with the greatest gain: of equal gains, the first in
    /// sweep order.
    pub fn peak(&self) -> Point {
        self.point(self.peak)
    }

    /// Every crossing of the half-power level, the peak less
    /// [`HALF_POWER_DB`], in frequency order.
    pub fn edges(&self) -> impl Iterator<Item = Crossing> + '_ {
        self.crossings(&self.magnitude_db, self.half_power_db())
    }

    /// The half-power level: the gain of the peak less [`HALF_POWER_DB`].
    fn half_power_db(&self) -> f64 {
        self.magnitude_db[self.peak] - HALF_POWER_DB
    }

    /// The half-power band around the peak.
    pub fn bandwidth(&self) -> Bandwidth {
        let peak = self.peak;
        let mut lower = Err(Reason::BelowSweep);
        let mut upper = Err(Reason::AboveSweep);
        for edge in self.edges() {
            if edge.segment < peak {
                lower = Ok(edge);
            } else if upper.is_err() {
                upper = Ok(edge);
            }
        }
        let hz = match (lower, upper) {
            (Ok(lower), Ok(upper)) => Ok(upper.at - lower.at),
            (Err(reason), _) => Err(reason),
            (_, Err(reason)) => Err(reason),
        };
        Bandwidth {
            level_db: self.half_power_db(),
            lower,
            upper,
            hz,
        }
    }

    /// Every crossing of 0 dB in frequency order, each with the phase and
    /// the phase margin there. The first of them gives the margins of the
    /// loop; the rest are listed for a loop that crosses more than once.
    pub fn unity_crossings(&self, loop_gain: LoopGain) -> impl Iterator<Item = UnityCrossing> + '_ {
        self.crossings(&self.magnitude_db, 0.0)
            .map(move |crossing| {
                let fraction = self.fraction((crossing.segment, crossing.at));
                let phase_deg = self.on(&self.phase_deg, crossing.segment, fraction);
                UnityCrossing {
                    at: crossing.at,
                    edge: crossing.edge,
                    phase_deg,
                    phase_margin_deg: loop_gain.phase_margin(phase_deg),
                    segment: crossing.segment,
                }
            })
    }

    /// The frequency of the first crossing of 0 dB.
    pub fn unity_frequency(&self, loop_gain: LoopGain) -> Result<f64, Reason> {
        self.unity_crossings(loop_gain)
            .next()
            .map(|crossing| crossing.at)
            .ok_or(Reason::NoUnityCrossing)
    }

    /// The phase margin at the first crossing of 0 dB.
    pub fn phase_margin(&self, loop_gain: LoopGain) -> Result<f64, Reason> {
        self.unity_crossings(loop_gain)
            .next()
            .map(|crossing| crossing.phase_margin_deg)
            .ok_or(Reason::NoUnityCrossing)
    }

    /// The first frequency at which the phase reaches the critical axis,
    /// with the gain margin there.
    pub fn phase_crossover(&self, loop_gain: LoopGain) -> Result<PhaseCrossover, Reason> {
        let offset = loop_gain.offset();
        let phase = self.phase_deg.iter().map(|deg| deg - offset);
        let segments = phase.clone().zip(phase.skip(1)).enumerate();
        for (segment, (previous, next)) in segments {
            let crossing = if next < previous {
                let level = multiple_at_or_below(previous);
                (level > next).then_some((Edge::Falling, level))
            } else if previous < next {
                let level = multiple_above(previous);
                (level <= next).then_some((Edge::Rising, level))
            } else {
                None
            };
            if let Some((edge, level)) = crossing {
                let fraction = (level - previous) / (next - previous);
                let db = self.on(&self.magnitude_db, segment, fraction);
                return Ok(PhaseCrossover {
                    at: self.frequency_at(segment, fraction),
                    edge,
                    db,
                    gain_margin_db: -db,
                    segment,
                });
            }
        }
        Err(Reason::NoPhaseCrossover)
    }

    /// The gain margin at the first phase crossover.
    pub fn gain_margin(&self, loop_gain: LoopGain) -> Result<f64, Reason> {
        self.phase_crossover(loop_gain)
            .map(|crossover| crossover.gain_margin_db)
    }

    /// Where `at` lies in the sweep: on a sample, or at a fraction of the
    /// way from one sample to the next in the logarithm of frequency.
    /// `None` outside the sampled range.
    fn place(&self, at: f64) -> Option<Place> {
        let next = self.frequency.partition_point(|&f| f < at);
        if self.frequency.get(next) == Some(&at) {
            return Some(Place::Sample(next));
        }
        if next == 0 || next == self.frequency.len() {
            return None;
        }
        Some(Place::Between(next - 1, self.fraction((next - 1, at))))
    }

    /// The position of `at` between the samples of `segment`, on the
    /// logarithmic frequency axis.
    fn fraction(&self, (segment, at): (usize, f64)) -> f64 {
        let (low, high) = (self.frequency[segment], self.frequency[segment + 1]);
        (ln_ratio(at, low) / ln_ratio(high, low)).clamp(0.0, 1.0)
    }

    /// The frequency at `fraction` along `segment`: never outside it, and
    /// exactly its sample at either end.
    fn frequency_at(&self, segment: usize, fraction: f64) -> f64 {
        let (low, high) = (self.frequency[segment], self.frequency[segment + 1]);
        if fraction >= 1.0 {
            return high;
        }
        let offset = ln_ratio(high, low) * fraction;
        let mut at = low * offset.exp();
        if !at.is_finite() {
            at = (low.ln() + offset).exp();
        }
        at.clamp(low, high)
    }

    /// The value of `curve` at `fraction` along `segment`.
    fn on(&self, curve: &[f64], segment: usize, fraction: f64) -> f64 {
        let (low, high) = (curve[segment], curve[segment + 1]);
        if fraction >= 1.0 {
            high
        } else {
            low + (high - low) * fraction
        }
    }

    fn point(&self, index: usize) -> Point {
        Point {
            at: self.frequency[index],
            db: self.magnitude_db[index],
            phase_deg: self.phase_deg[index],
        }
    }

    /// Every crossing of `level` by `curve` in frequency order. A sample
    /// equal to the level belongs to the side above it, as in
    /// [`crate::analog`].
    fn crossings<'s>(
        &'s self,
        curve: &'s [f64],
        level: f64,
    ) -> impl Iterator<Item = Crossing> + 's {
        curve
            .windows(2)
            .enumerate()
            .filter_map(move |(segment, window)| {
                let (low, high) = (window[0], window[1]);
                let edge = if low < level && level <= high {
                    Edge::Rising
                } else if high < level && level <= low {
                    Edge::Falling
                } else {
                    return None;
                };
                let fraction = (level - low) / (high - low);
                Some(Crossing {
                    at: self.frequency_at(segment, fraction),
                    edge,
                    segment,
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{LN_10, PI};

    /// `per_decade` samples per decade from `low` to `high` Hz, both ends
    /// included, of `response`.
    fn sampled(
        low: f64,
        high: f64,
        per_decade: usize,
        response: impl Fn(f64) -> Complex,
    ) -> (Vec<f64>, Vec<Complex>) {
        let count = ((high / low).log10() * per_decade as f64).round() as usize;
        let frequency: Vec<f64> = (0..=count)
            .map(|i| low * (high / low).powf(i as f64 / count as f64))
            .collect();
        let signal = frequency.iter().map(|&f| response(f)).collect();
        (frequency, signal)
    }

    #[test]
    fn a_segment_wider_than_the_float_range_interpolates_inside_itself() {
        let frequency = [1e-200, 1e200];
        let signal = [Complex::new(0.1, 0.0), Complex::new(10.0, 0.0)];
        let wide = response(&frequency, &signal);
        for (at, db) in [(1.0, 0.0), (1e180, 18.0)] {
            let point = wide.gain(Some(at)).expect("inside the sweep");
            assert!((point.db - db).abs() < 1e-9, "{point:?}");
        }
        let unity = wide.unity_frequency(LoopGain::Direct).expect("a crossing");
        assert!((unity.ln()).abs() < 1e-9, "{unity}");
        // A crossing near the far end, where `exp` of the offset overflows.
        let signal = [Complex::new(0.1, 0.0), Complex::new(1.0001, 0.0)];
        let near_end = response(&frequency, &signal);
        let unity = near_end.unity_frequency(LoopGain::Direct).expect("one");
        assert!(unity > 1e199 && unity <= 1e200, "{unity}");
    }

    #[test]
    fn a_crossing_on_the_last_sample_is_that_sample() {
        let frequency = [1.0, 10.0];
        let signal = [Complex::new(0.5, 0.0), Complex::new(1.0, 0.0)];
        let rising = response(&frequency, &signal);
        assert_eq!(rising.unity_frequency(LoopGain::Direct), Ok(10.0));
    }

    #[test]
    fn an_exact_half_turn_is_applied_as_a_positive_step() {
        for scale in [1.0, 1e200, 1e-200] {
            let frequency = [1.0, 2.0];
            let signal = [
                Complex::new(7.0 * scale, 2.0 * scale),
                Complex::new(-7.0 * scale, -2.0 * scale),
            ];
            let tie = response(&frequency, &signal);
            assert_eq!(tie.half_turns(), 1);
            assert_eq!(tie.phase_deg()[1], tie.phase_deg()[0] + 180.0);
        }
    }

    #[test]
    fn dividing_by_a_reference_does_not_overflow_on_the_way() {
        let frequency = [1.0];
        for part in [1e308, f64::MAX, 5e-324] {
            let signal = [Complex::new(part, part)];
            let unit = Response::new(&frequency, &signal, Some(&signal)).expect("unity");
            let point = unit.peak();
            assert_eq!((point.db, point.phase_deg), (0.0, 0.0), "{part}");
        }
    }

    fn response<'a>(frequency: &'a [f64], signal: &'a [Complex]) -> Response<'a> {
        Response::new(frequency, signal, None).expect("a usable sweep")
    }

    fn polar(magnitude: f64, degrees: f64) -> Complex {
        let radians = degrees * PI / 180.0;
        Complex::new(magnitude * radians.cos(), magnitude * radians.sin())
    }

    fn low_pass(corner: f64) -> impl Fn(f64) -> Complex {
        move |f| ratio(Complex::new(1.0, 0.0), Complex::new(1.0, f / corner))
    }

    fn high_pass(corner: f64) -> impl Fn(f64) -> Complex {
        move |f| ratio(Complex::new(0.0, f / corner), Complex::new(1.0, f / corner))
    }

    /// A loop gain of `gain` over its poles at the given frequencies.
    fn loop_gain(gain: f64, poles: &[f64]) -> impl Fn(f64) -> Complex + '_ {
        move |f| {
            poles.iter().fold(Complex::new(gain, 0.0), |z, pole| {
                ratio(z, Complex::new(1.0, f / pole))
            })
        }
    }

    /// A band-pass with unity peak at `centre` and quality `q`.
    fn band_pass(centre: f64, q: f64) -> impl Fn(f64) -> Complex {
        move |f| {
            let u = f / centre;
            ratio(Complex::new(0.0, u / q), Complex::new(1.0 - u * u, u / q))
        }
    }

    fn decibels(z: Complex) -> f64 {
        20.0 * z.re.hypot(z.im).log10()
    }

    fn degrees(z: Complex) -> f64 {
        z.im.atan2(z.re) * 180.0 / PI
    }

    fn relative(actual: f64, expected: f64) -> f64 {
        ((actual - expected) / expected).abs()
    }

    /// The geometric mean of `low` and `high`.
    fn geometric_mean(low: f64, high: f64) -> f64 {
        (low * high).sqrt()
    }

    /// Where the continuous function crosses from `below` to not `below`,
    /// by bisection in the logarithm of frequency.
    fn bisect(mut low: f64, mut high: f64, mut below: impl FnMut(f64) -> bool) -> f64 {
        for _ in 0..200 {
            let mid = geometric_mean(low, high);
            if below(mid) {
                low = mid;
            } else {
                high = mid;
            }
        }
        geometric_mean(low, high)
    }

    /// The frequency at which `gain` over `poles` has unit magnitude.
    fn unity(gain: f64, poles: &[f64]) -> f64 {
        bisect(1e-3, 1e12, |f| decibels(loop_gain(gain, poles)(f)) > 0.0)
    }

    /// The unwrapped lag, in degrees, of `gain` over `poles` at `f`.
    fn lag(poles: &[f64], f: f64) -> f64 {
        poles.iter().map(|pole| (f / pole).atan()).sum::<f64>() * 180.0 / PI
    }

    /// The frequency at which `gain` over `poles` lags by `deg` degrees.
    fn lagging_by(poles: &[f64], deg: f64) -> f64 {
        bisect(1e-3, 1e12, |f| lag(poles, f) < deg)
    }

    const CORNER: f64 = 1.0 / (2.0 * PI * 1e3 * 1e-6);

    #[test]
    fn a_one_pole_low_pass_matches_its_closed_form() {
        let (frequency, signal) = sampled(1.0, 1e6, 50, low_pass(CORNER));
        let response = response(&frequency, &signal);
        // Samples `h` apart in `ln f` are interpolated within `h²/8·max|m''|`,
        // and a crossing moves by that over the slope there. On the dB curve
        // of a one-pole response both are `10/ln 10` at the corner, so the
        // corner is found within `h²/8` in `ln f` and a gain within
        // `h²/8·10/ln 10` dB; the phase, whose curvature is below
        // `0.25·180/π`, within `h²/8·45/π` degrees.
        let h = (1e6f64).ln() / 300.0;
        let corner_tolerance = h * h / 8.0;
        let db_tolerance = h * h / 8.0 * 10.0 / LN_10;
        let phase_tolerance = h * h / 8.0 * 45.0 / PI;

        // A sample is reported as it is.
        let first = response.gain(None).expect("the lowest sampled frequency");
        assert_eq!(first.at, 1.0);
        assert!((first.db - decibels(low_pass(CORNER)(1.0))).abs() < 1e-12);
        assert!((first.phase_deg - degrees(low_pass(CORNER)(1.0))).abs() < 1e-12);
        let tenth = response.gain(Some(frequency[10])).expect("a sample");
        assert_eq!(tenth.at, frequency[10]);
        assert!((tenth.db - decibels(low_pass(CORNER)(frequency[10]))).abs() < 1e-12);

        // Off the grid, the gain is interpolated in the logarithm of the
        // frequency, which is within the bound above of the closed form.
        let at = 1234.5;
        let closed = low_pass(CORNER)(at);
        let gain = response.gain(Some(at)).expect("inside the sweep");
        assert!((gain.db - decibels(closed)).abs() < db_tolerance);
        assert!((gain.phase_deg - degrees(closed)).abs() < phase_tolerance);

        // The peak is the first sample, and the upper half-power edge is
        // the corner, falling, at -45 degrees.
        assert_eq!(response.peak(), first);
        let bandwidth = response.bandwidth();
        assert_eq!(bandwidth.lower, Err(Reason::BelowSweep));
        assert_eq!(bandwidth.hz, Err(Reason::BelowSweep));
        let upper = bandwidth.upper.expect("the corner is inside the sweep");
        assert_eq!(upper.edge, Edge::Falling);
        assert!(relative(upper.at, CORNER) < corner_tolerance);
        assert!((bandwidth.level_db - (first.db - HALF_POWER_DB)).abs() < 1e-12);
        let at_edge = response.gain(Some(upper.at)).expect("the edge is inside");
        assert!((at_edge.db + HALF_POWER_DB).abs() < db_tolerance);
        // The phase moves by `180/2π` degrees per `ln f` at the corner.
        assert!(
            (at_edge.phase_deg + 45.0).abs()
                < phase_tolerance + corner_tolerance * 180.0 / PI / 2.0
        );
        assert_eq!(response.edges().count(), 1);

        // Nothing crosses 0 dB or the critical axis in a one-pole sweep.
        assert_eq!(
            response.phase_margin(LoopGain::Direct),
            Err(Reason::NoUnityCrossing)
        );
        assert_eq!(
            response.phase_margin(LoopGain::Inverted),
            Err(Reason::NoUnityCrossing)
        );
        assert_eq!(
            response.gain_margin(LoopGain::Direct),
            Err(Reason::NoPhaseCrossover)
        );
        assert_eq!(
            response.gain_margin(LoopGain::Inverted),
            Err(Reason::NoPhaseCrossover)
        );

        // No extrapolation past either end.
        assert_eq!(response.gain(Some(0.5)), Err(Reason::OutsideSweep));
        assert_eq!(response.gain(Some(2e6)), Err(Reason::OutsideSweep));
    }

    #[test]
    fn a_two_pole_loop_gain_has_the_textbook_margins_in_both_conventions() {
        let poles = [1e3, 1e7];
        let (frequency, direct) = sampled(1.0, 1e9, 100, loop_gain(1e3, &poles));
        let negated: Vec<Complex> = direct.iter().map(|z| Complex::new(-z.re, -z.im)).collect();
        let textbook = response(&frequency, &direct);
        let measured = response(&frequency, &negated);
        // The phase moves by less than `180/π·(1 + 0.01)` degrees per `ln f`
        // at the crossover, and the crossing is found within `h²/8` in
        // `ln f` as above, so the margin is within `h²/8·183/π` degrees.
        let h = (1e9f64).ln() / 800.0;
        let tolerance = margin_of(h);
        let expected_frequency = unity(1e3, &poles);
        let expected_margin = 180.0 + degrees(loop_gain(1e3, &poles)(expected_frequency));

        for (gain, response) in [
            (LoopGain::Direct, &textbook),
            (LoopGain::Inverted, &measured),
        ] {
            let margin = response.phase_margin(gain).expect("a unity crossing");
            assert!((margin - expected_margin).abs() < tolerance, "{margin}");
            assert!(
                relative(
                    response.unity_frequency(gain).expect("a crossing"),
                    expected_frequency
                ) < h * h / 8.0
            );
            let crossing = response.unity_crossings(gain).next().expect("a crossing");
            assert_eq!(
                (crossing.at, crossing.edge, crossing.phase_margin_deg),
                (
                    response.unity_frequency(gain).unwrap(),
                    Edge::Falling,
                    margin
                )
            );
            assert_eq!(response.unity_crossings(gain).count(), 1);
        }
        // Two poles never reach the critical axis.
        assert_eq!(
            textbook.gain_margin(LoopGain::Direct),
            Err(Reason::NoPhaseCrossover)
        );
        assert_eq!(
            measured.gain_margin(LoopGain::Inverted),
            Err(Reason::NoPhaseCrossover)
        );
        // The unwrapped phase starts at the first sample as `atan2` gives
        // it: near 180 degrees for the measured loop gain, near 0 for the
        // textbook one.
        assert!((measured.phase_deg()[0] - degrees(negated[0])).abs() < 1e-12);
        assert!((textbook.phase_deg()[0] - degrees(direct[0])).abs() < 1e-12);
        assert!((measured.phase_deg()[0] - 180.0).abs() < 0.1);
        assert!(textbook.phase_deg()[0].abs() < 0.1);
    }

    #[test]
    fn signed_margins_report_a_stable_and_an_unstable_loop() {
        let poles = [1e3, 1e6, 3e6];
        // At the phase crossover the phase moves by `180/π·2.27` degrees
        // per `ln f`, its curvature is below `180/π·2·0.0962·3` and the dB
        // curve moves by `20/ln 10·2.27` dB: the crossover is found within
        // `h²/8·0.28` in `ln f` and the gain margin within `h²/8·25` dB.
        let h = (1e9f64).ln() / 800.0;
        let frequency_tolerance = h * h / 8.0 * 0.28;
        let margin_tolerance = h * h / 8.0 * 25.0;
        for (gain, stable) in [(1e3, true), (1e5, false)] {
            let (frequency, signal) = sampled(1.0, 1e9, 100, loop_gain(gain, &poles));
            let response = response(&frequency, &signal);
            let phase_margin = response
                .phase_margin(LoopGain::Direct)
                .expect("a unity crossing");
            let expected = 180.0 - lag(&poles, unity(gain, &poles));
            assert!(
                (phase_margin - expected).abs() < margin_of(h),
                "{phase_margin}"
            );
            assert_eq!(phase_margin > 0.0, stable, "phase margin {phase_margin}");
            let crossover = response
                .phase_crossover(LoopGain::Direct)
                .expect("a phase crossover");
            let at = lagging_by(&poles, 180.0);
            assert!(relative(crossover.at, at) < frequency_tolerance);
            assert_eq!(crossover.edge, Edge::Falling);
            assert!(
                (crossover.gain_margin_db - -decibels(loop_gain(gain, &poles)(at))).abs()
                    < margin_tolerance
            );
            assert_eq!(
                crossover.gain_margin_db > 0.0,
                stable,
                "gain margin {}",
                crossover.gain_margin_db
            );
        }
    }

    /// The bound on a phase margin at a unity crossing `h` apart in `ln f`:
    /// the crossing is found within `h²/8`, and the phase moves by less
    /// than `183/π` degrees per `ln f` there.
    fn margin_of(h: f64) -> f64 {
        h * h / 8.0 * 183.0 / PI
    }

    #[test]
    fn a_resonant_response_matches_its_closed_form_peak_and_bandwidth() {
        let (q, centre) = (10.0, 1e4);
        let (frequency, signal) = sampled(1e3, 1e5, 200, band_pass(centre, q));
        let response = response(&frequency, &signal);
        // The half-power edges of a band-pass are inflections of its dB
        // curve, so the error there is bounded by the curvature `h` below
        // the edge, `8Q²(10/ln 10)(1 - 4Q²d²)/(1 + 4Q²d²)²` at `d = 1/2Q - h`,
        // over the slope `2Q·10/ln 10` at the edge: `h²/8·…` in `ln f`.
        let h = (100f64).ln() / 400.0;
        let d = 1.0 / (2.0 * q) - h;
        let u = 4.0 * q * q * d * d;
        let curvature = 8.0 * q * q * (10.0 / LN_10) * (1.0 - u) / (1.0 + u).powi(2);
        let edge_tolerance = h * h / 8.0 * curvature / (2.0 * q * 10.0 / LN_10);
        // The phase there is interpolated too: its curvature at the edge
        // is `(1/Q)[2uD - (1 + u²)D']/D²` in radians, with `D = (u/Q)² + (1 - u²)²`,
        // about 12,000 degrees per `ln f` squared, so it is within
        // `h²/8·|φ''|` of 45 degrees, and the phase moves by
        // `(1/Q)(1 + u²)/D` radians per `ln f` with the edge's own error.
        let width = 1.0 / (2.0 * q);
        let root = (1.0 + width * width).sqrt();
        let u = root - width;
        let d = (u / q).powi(2) + (1.0 - u * u).powi(2);
        let d_prime = 2.0 * u / (q * q) - 4.0 * u * (1.0 - u * u);
        let curvature = (2.0 * u * d - (1.0 + u * u) * d_prime) / (q * d * d);
        let slope = (1.0 + u * u) / (q * d);
        let phase_tolerance =
            h * h / 8.0 * curvature.abs() * 180.0 / PI + edge_tolerance * slope * 180.0 / PI;

        // The grid holds the resonance, so the peak is exact.
        let peak = response.peak();
        assert_eq!(peak.at, centre);
        assert!(peak.db.abs() < 1e-12);
        assert!(peak.phase_deg.abs() < 1e-12);

        let bandwidth = response.bandwidth();
        for (edge, expected, direction, phase) in [
            (bandwidth.lower, centre * (root - width), Edge::Rising, 45.0),
            (
                bandwidth.upper,
                centre * (root + width),
                Edge::Falling,
                -45.0,
            ),
        ] {
            let edge = edge.expect("both edges are inside the sweep");
            assert_eq!(edge.edge, direction);
            assert!(
                relative(edge.at, expected) < edge_tolerance,
                "{} vs {expected}",
                edge.at
            );
            let at_edge = response.gain(Some(edge.at)).unwrap();
            assert!(
                (at_edge.phase_deg - phase).abs() < phase_tolerance,
                "{} vs {phase}",
                at_edge.phase_deg
            );
        }
        assert!(relative(bandwidth.hz.expect("both edges"), centre / q) < 2.0 * edge_tolerance);
        assert_eq!(response.edges().count(), 2);
    }

    #[test]
    fn an_off_grid_gain_is_interpolated_in_the_logarithm_of_frequency() {
        // Half a decade apart: the geometric mean is halfway in `ln f`, so
        // the gain is halfway in dB, which an interpolation in frequency
        // would put at -5.8 dB.
        let frequency = [10.0, 100.0];
        let signal = [
            polar(10f64.powf(-1.0 / 20.0), 0.0),
            polar(10f64.powf(-21.0 / 20.0), -90.0),
        ];
        let response = response(&frequency, &signal);
        let gain = response.gain(Some(geometric_mean(10.0, 100.0))).unwrap();
        assert!((gain.db + 11.0).abs() < 1e-12, "{}", gain.db);
        assert!((gain.phase_deg + 45.0).abs() < 1e-12);
        assert_eq!(
            response.gain(Some(100.0)),
            Ok(Point {
                at: 100.0,
                db: -21.0,
                phase_deg: -90.0
            })
        );
        assert_eq!(response.gain(Some(9.0)), Err(Reason::OutsideSweep));
        assert_eq!(response.gain(Some(101.0)), Err(Reason::OutsideSweep));
    }

    #[test]
    fn phase_is_unwrapped_and_an_exact_half_turn_is_counted() {
        // A quarter turn down per sample, written as `atan2` gives it.
        let frequency = [1.0, 2.0, 4.0, 8.0, 16.0];
        let signal = [
            polar(1.0, 0.0),
            polar(1.0, -90.0),
            polar(1.0, 180.0),
            polar(1.0, 90.0),
            polar(1.0, 0.0),
        ];
        let sweep = response(&frequency, &signal);
        assert_eq!(sweep.phase_deg(), [0.0, -90.0, -180.0, -270.0, -360.0]);
        assert_eq!(sweep.max_phase_step_deg(), 90.0);
        assert_eq!(sweep.half_turns(), 0);
        // The textbook critical axis at -180 degrees is crossed exactly at
        // the third sample: the crossover is that sample.
        let crossover = sweep.phase_crossover(LoopGain::Direct).unwrap();
        assert_eq!((crossover.at, crossover.edge), (4.0, Edge::Falling));
        assert_eq!(crossover.db, sweep.magnitude_db()[2]);
        assert_eq!(crossover.gain_margin_db, -crossover.db);
        // The measured convention's axis is 0 degrees, which this sweep
        // starts on exactly: the phase falls through it at the first sample.
        let crossover = sweep.phase_crossover(LoopGain::Inverted).unwrap();
        assert_eq!((crossover.at, crossover.edge), (1.0, Edge::Falling));
        // Negated, the same samples are a measured loop gain whose phase
        // runs from 180 degrees down through the axis at the third sample.
        let negated: Vec<Complex> = signal.iter().map(|z| Complex::new(-z.re, -z.im)).collect();
        let measured = response(&frequency, &negated);
        assert_eq!(measured.phase_deg()[0].abs(), 180.0);
        let crossover = measured.phase_crossover(LoopGain::Inverted).unwrap();
        assert_eq!((crossover.at, crossover.edge), (4.0, Edge::Falling));

        // Exactly half a turn has two unwraps; `+180` is taken and counted.
        let frequency = [1.0, 2.0];
        for (signal, unwrapped) in [
            (
                [Complex::new(1.0, 0.0), Complex::new(-1.0, 0.0)],
                [0.0, 180.0],
            ),
            (
                [Complex::new(-1.0, 0.0), Complex::new(1.0, 0.0)],
                [180.0, 360.0],
            ),
        ] {
            let sweep = response(&frequency, &signal);
            assert_eq!(sweep.phase_deg(), unwrapped);
            assert_eq!(sweep.half_turns(), 1);
            assert_eq!(sweep.max_phase_step_deg(), 180.0);
        }
        // A full turn hidden between two samples cannot be seen: the step
        // is taken as the short way round.
        let signal = [polar(1.0, 0.0), polar(1.0, -10.0)];
        assert_eq!(response(&frequency, &signal).phase_deg()[1], -10.0);
    }

    #[test]
    fn several_unity_crossings_are_listed_and_the_first_controls_the_margin() {
        let frequency = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
        let gain = [10.0, -5.0, 6.0, -2.0, 8.0, -10.0];
        let phase = [180.0, 150.0, 120.0, 90.0, 60.0, 30.0];
        let signal: Vec<Complex> = gain
            .iter()
            .zip(phase)
            .map(|(&db, deg)| polar(10f64.powf(db / 20.0), deg))
            .collect();
        let response = response(&frequency, &signal);
        let crossings: Vec<UnityCrossing> = response.unity_crossings(LoopGain::Inverted).collect();
        let edges: Vec<Edge> = crossings.iter().map(|c| c.edge).collect();
        assert_eq!(
            edges,
            [
                Edge::Falling,
                Edge::Rising,
                Edge::Falling,
                Edge::Rising,
                Edge::Falling
            ]
        );
        // Two thirds of the way from 1 Hz to 2 Hz, where the phase has
        // moved two thirds of the way from 180 to 150 degrees.
        let first = crossings[0];
        assert!((first.at - 2f64.powf(2.0 / 3.0)).abs() < 1e-15);
        assert!((first.phase_deg - 160.0).abs() < 1e-12);
        assert!((first.phase_margin_deg - 160.0).abs() < 1e-12);
        // The scalar is the first crossing, in either convention.
        assert_eq!(response.unity_frequency(LoopGain::Inverted), Ok(first.at));
        assert_eq!(
            response.phase_margin(LoopGain::Inverted),
            Ok(first.phase_margin_deg)
        );
        assert_eq!(response.phase_margin(LoopGain::Direct), Ok(-20.0));
        assert_eq!(response.unity_crossings(LoopGain::Direct).count(), 5);
    }

    #[test]
    fn a_sample_exactly_at_a_level_counts_as_above_it() {
        let frequency = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
        let gain = [0.0, -3.0, -6.0, -3.0, 0.0, 3.0];
        let signal: Vec<Complex> = gain
            .iter()
            .map(|&db| polar(10f64.powf(db / 20.0), 0.0))
            .collect();
        let response = response(&frequency, &signal);
        let unity: Vec<UnityCrossing> = response.unity_crossings(LoopGain::Inverted).collect();
        assert_eq!((unity[0].at, unity[0].edge), (1.0, Edge::Falling));
        assert_eq!((unity[1].at, unity[1].edge), (16.0, Edge::Rising));
        assert_eq!(unity.len(), 2);
        // The sweep ends at 0 dB on the way up: no crossing there.
        let peak = response.peak();
        assert_eq!(peak.at, 32.0);
        assert!((peak.db - 3.0).abs() < 1e-12);
        let bandwidth = response.bandwidth();
        let lower = bandwidth.lower.expect("a lower edge");
        assert_eq!((lower.edge, lower.segment), (Edge::Rising, 3));
        assert_eq!(bandwidth.upper, Err(Reason::AboveSweep));
        assert_eq!(bandwidth.hz, Err(Reason::AboveSweep));
    }

    #[test]
    fn bandwidth_is_the_passband_that_holds_the_peak() {
        let frequency = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0];
        let gain = [0.0, -10.0, -1.0, -10.0, 0.5, -10.0, 0.0];
        let signal: Vec<Complex> = gain
            .iter()
            .map(|&db| polar(10f64.powf(db / 20.0), 0.0))
            .collect();
        let response = response(&frequency, &signal);
        assert_eq!(response.edges().count(), 6);
        let bandwidth = response.bandwidth();
        let (lower, upper) = (bandwidth.lower.unwrap(), bandwidth.upper.unwrap());
        assert_eq!((lower.edge, lower.segment), (Edge::Rising, 3));
        assert_eq!((upper.edge, upper.segment), (Edge::Falling, 4));
        assert_eq!(bandwidth.hz, Ok(upper.at - lower.at));
        assert!((bandwidth.level_db - (0.5 - HALF_POWER_DB)).abs() < 1e-12);
    }

    #[test]
    fn a_high_pass_has_a_lower_edge_only() {
        let (frequency, signal) = sampled(1.0, 1e6, 50, high_pass(CORNER));
        let response = response(&frequency, &signal);
        let bandwidth = response.bandwidth();
        let lower = bandwidth.lower.expect("the corner is inside the sweep");
        assert_eq!(lower.edge, Edge::Rising);
        assert!(relative(lower.at, CORNER) < (1e6f64).ln() / 300.0 * (1e6f64).ln() / 300.0 / 8.0);
        assert_eq!(bandwidth.upper, Err(Reason::AboveSweep));
        assert_eq!(bandwidth.hz, Err(Reason::AboveSweep));
        assert_eq!(response.peak().at, 1e6);
    }

    #[test]
    fn a_sweep_ending_before_the_edge_keeps_its_valid_measurements() {
        let (frequency, signal) = sampled(1.0, 100.0, 1, low_pass(CORNER));
        let response = response(&frequency, &signal);
        let bandwidth = response.bandwidth();
        assert_eq!(bandwidth.lower, Err(Reason::BelowSweep));
        assert_eq!(bandwidth.upper, Err(Reason::AboveSweep));
        assert_eq!(bandwidth.hz, Err(Reason::BelowSweep));
        assert_eq!(response.edges().count(), 0);
        let gain = response.gain(None).unwrap();
        assert!((gain.db - decibels(low_pass(CORNER)(1.0))).abs() < 1e-12);
        assert_eq!(response.peak(), gain);
        assert_eq!(
            response.phase_margin(LoopGain::Direct),
            Err(Reason::NoUnityCrossing)
        );
    }

    #[test]
    fn a_single_sample_gives_its_gain_and_peak_and_nothing_interpolated() {
        let (frequency, signal) = ([1000.0], [Complex::new(3.0, 4.0)]);
        let response = response(&frequency, &signal);
        let point = Point {
            at: 1000.0,
            db: 20.0 * 5.0f64.log10(),
            phase_deg: degrees(Complex::new(3.0, 4.0)),
        };
        assert_eq!(response.gain(None), Ok(point));
        assert_eq!(response.gain(Some(1000.0)), Ok(point));
        assert_eq!(response.gain(Some(999.0)), Err(Reason::OutsideSweep));
        assert_eq!(response.peak(), point);
        assert_eq!(response.edges().count(), 0);
        let bandwidth = response.bandwidth();
        assert_eq!(
            (bandwidth.lower, bandwidth.upper, bandwidth.hz),
            (
                Err(Reason::BelowSweep),
                Err(Reason::AboveSweep),
                Err(Reason::BelowSweep)
            )
        );
        assert_eq!(
            response.phase_margin(LoopGain::Inverted),
            Err(Reason::NoUnityCrossing)
        );
        assert_eq!(
            response.gain_margin(LoopGain::Inverted),
            Err(Reason::NoPhaseCrossover)
        );
        assert_eq!(
            (response.max_phase_step_deg(), response.half_turns()),
            (0.0, 0)
        );
    }

    #[test]
    fn a_complex_reference_changes_magnitude_and_phase() {
        // The reference is itself an RC response scaled by 0.5 and turned
        // by 30 degrees, so dividing by it changes both the magnitude and
        // the phase of every sample.
        let reference = |f: f64| ratio(polar(0.5, 30.0), Complex::new(1.0, f / 1e3));
        let frequency: Vec<f64> = (0..=100)
            .map(|i| 1e3 * 10f64.powf(i as f64 / 50.0))
            .collect();
        let product = |f: f64| {
            let (h, r) = (band_pass(1e4, 5.0)(f), reference(f));
            Complex::new(h.re * r.re - h.im * r.im, h.re * r.im + h.im * r.re)
        };
        let output: Vec<Complex> = frequency.iter().map(|&f| product(f)).collect();
        let by: Vec<Complex> = frequency.iter().map(|&f| reference(f)).collect();
        let ratioed = Response::new(&frequency, &output, Some(&by)).unwrap();
        let alone_signal: Vec<Complex> =
            frequency.iter().map(|&f| band_pass(1e4, 5.0)(f)).collect();
        let alone = response(&frequency, &alone_signal);
        // Dividing by the reference undoes its 9 dB and 15 degrees at the
        // first sample.
        assert!((decibels(product(1e3)) - alone.magnitude_db()[0] + 9.0).abs() < 0.1);
        assert!((degrees(product(1e3)) - alone.phase_deg()[0] + 15.0).abs() < 0.1);
        for (a, b) in ratioed.magnitude_db().iter().zip(alone.magnitude_db()) {
            assert!((a - b).abs() < 1e-12);
        }
        for (a, b) in ratioed.phase_deg().iter().zip(alone.phase_deg()) {
            assert!((a - b).abs() < 1e-10);
        }
        assert!((ratioed.bandwidth().hz.unwrap() - alone.bandwidth().hz.unwrap()).abs() < 1e-6);
        // A constant reference scales the gain and shifts the phase.
        let by = vec![polar(2.0, 10.0); frequency.len()];
        let scaled = Response::new(&frequency, &alone_signal, Some(&by)).unwrap();
        assert!((scaled.peak().db - alone.peak().db + 20.0 * 2.0f64.log10()).abs() < 1e-12);
        assert!((scaled.peak().phase_deg - alone.peak().phase_deg + 10.0).abs() < 1e-10);
    }

    #[test]
    fn unusable_sweeps_are_errors() {
        let two = [Complex::new(1.0, 0.0); 2];
        let three = [Complex::new(1.0, 0.0); 3];
        assert_eq!(Response::new(&[], &[], None), Err(Error::Empty));
        assert_eq!(Response::new(&[1.0, 2.0], &two, None).map(|_| ()), Ok(()));
        assert_eq!(
            Response::new(&[1.0, 2.0], &three, None),
            Err(Error::LengthMismatch {
                frequency: 2,
                signal: 3,
                reference: false
            })
        );
        assert_eq!(
            Response::new(&[1.0, 2.0, 4.0], &three, Some(&two)),
            Err(Error::LengthMismatch {
                frequency: 3,
                signal: 2,
                reference: true
            })
        );
        assert_eq!(
            Response::new(&[1.0, 2.0], &two, Some(&three)),
            Err(Error::LengthMismatch {
                frequency: 2,
                signal: 3,
                reference: true
            })
        );
        fn at<'a>(frequency: &'a [f64], signal: &'a [Complex]) -> Result<Response<'a>, Error> {
            Response::new(frequency, &signal[..frequency.len()], None)
        }
        assert_eq!(
            at(&[1.0, f64::NAN], &two),
            Err(Error::NonFiniteFrequency(1))
        );
        assert_eq!(at(&[1.0, 0.0], &two), Err(Error::NonPositiveFrequency(1)));
        assert_eq!(at(&[1.0, -2.0], &two), Err(Error::NonPositiveFrequency(1)));
        assert_eq!(at(&[1.0, 1.0], &two), Err(Error::NonIncreasingFrequency(1)));
        assert_eq!(at(&[2.0, 1.0], &two), Err(Error::NonIncreasingFrequency(1)));
        assert_eq!(
            Response::new(
                &[1.0, 2.0],
                &[two[0], Complex::new(f64::INFINITY, 0.0)],
                None
            ),
            Err(Error::NonFiniteSample(1))
        );
        assert_eq!(
            Response::new(
                &[1.0, 2.0],
                &two,
                Some(&[two[0], Complex::new(0.0, f64::NAN)])
            ),
            Err(Error::NonFiniteSample(1))
        );
        assert_eq!(
            Response::new(&[1.0, 2.0], &two, Some(&[Complex::default(); 2])),
            Err(Error::ZeroReference(0))
        );
        assert_eq!(
            Response::new(&[1.0, 2.0], &[two[0], Complex::default()], None),
            Err(Error::UndefinedResponse(1))
        );
        assert_eq!(
            Response::new(
                &[1.0, 2.0],
                &[two[0], Complex::new(1e308, 0.0)],
                Some(&[Complex::new(1e-308, 0.0); 2])
            ),
            Err(Error::UndefinedResponse(1))
        );
        assert_eq!(
            Response::new(
                &[1.0, 2.0],
                &[two[0], Complex::new(1e-200, 0.0)],
                Some(&[Complex::new(1e-200, 0.0); 2])
            )
            .map(|r| r.magnitude_db()[1]),
            Ok(0.0)
        );
        for error in [
            Error::Empty,
            Error::NonPositiveFrequency(2),
            Error::ZeroReference(3),
        ] {
            assert!(!error.to_string().is_empty());
        }
    }
}
