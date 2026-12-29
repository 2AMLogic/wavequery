//! Finite-record NRZ eye measurements on piecewise-linear real data.
//! Fold on a specified UI, intersect the valid receiver phases of every
//! complete bit, and sample the vertical opening independently of bit decisions.

use crate::analog::{exact_inverse, Edge, Sample, TimeBound, Waveform};
use crate::model::{Number, SignalId, Trace};
use crate::sample::clock_edges;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use serde::{Serialize, Serializer};

/// Why a record cannot supply an eye measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The supplied unit interval is nonpositive or nonfinite.
    InvalidUi,
    /// The requested sampling phase is outside [0, UI).
    InvalidPhase,
    /// Fewer than two complete UIs fit within the sampled record.
    TooFewBits,
    /// The UI is shorter than the mean spacing of adjacent input samples.
    UiBelowSampleStep,
    /// The data has no observed midrange crossing.
    NoTransitions,
    /// The reference clock has no rising edge.
    NoClockEdge,
    /// Only one symbol class was observed among the complete bits.
    OneSymbol,
}

impl Reason {
    /// The machine-readable reason used by both CLI reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUi => "invalid_ui",
            Self::InvalidPhase => "invalid_phase",
            Self::TooFewBits => "too_few_bits",
            Self::UiBelowSampleStep => "ui_below_sample_step",
            Self::NoTransitions => "no_transitions",
            Self::NoClockEdge => "no_clock_edge",
            Self::OneSymbol => "one_symbol",
        }
    }
}

fn number(x: &BigRational) -> Number {
    Number(x.to_f64().expect("rational converts"))
}

fn serialize_number<S: Serializer>(x: &BigRational, s: S) -> Result<S::Ok, S::Error> {
    number(x).serialize(s)
}

fn serialize_origin<S: Serializer>(x: &BigRational, s: S) -> Result<S::Ok, S::Error> {
    if x.is_integer() {
        if let Some(tick) = x.to_u64() {
            return s.serialize_u64(tick);
        }
    }
    serialize_number(x, s)
}

/// A single measured eye. Times are in the input's units. Width and height
/// retain their exact values for comparison with assertion bounds.
#[derive(Debug, Serialize)]
pub struct Eye {
    /// Complete unit intervals, including consecutive equal symbols.
    pub bits_used: usize,
    /// First complete bit boundary. An integral VCD tick is serialized exactly.
    #[serde(serialize_with = "serialize_origin")]
    pub phase_origin: BigRational,
    /// Origin of the fixed grid used for crossing offsets. This is the clock
    /// origin if supplied, the first sample for an explicit phase, or
    /// `phase_origin` when the boundary phase is recovered from the data.
    #[serde(serialize_with = "serialize_origin")]
    pub jitter_origin: BigRational,
    /// Minimum observed over the complete bits.
    pub low_level: Number,
    /// Maximum observed over the complete bits.
    pub high_level: Number,
    /// Midrange, used for rising and falling jitter crossings.
    pub crossing_threshold: Number,
    /// Largest valid zero, 20% of the swing above the low level.
    pub width_low_threshold: Number,
    /// Smallest valid one, 80% of the swing above the low level.
    pub width_high_threshold: Number,
    /// Midpoint of the widest common 20/80 opening, if any.
    pub best_phase: Option<Number>,
    /// Bit-relative time at which height was sampled.
    pub sample_phase: Number,
    /// Weakest one minus strongest zero at the sampling phase.
    #[serde(serialize_with = "serialize_number")]
    pub height: BigRational,
    /// Duration of the widest phase interval satisfying both receiver thresholds.
    #[serde(serialize_with = "serialize_number")]
    pub width: BigRational,
    /// True for nonpositive height or zero width.
    pub closed: bool,
    /// Range of signed crossing offsets from the nearest jitter grid boundary.
    pub jitter_peak_to_peak: Number,
    /// Population RMS of crossing offsets about their mean.
    pub jitter_rms: Number,
    /// The exact times of the two samples determining the height, in order.
    #[serde(skip)]
    pub(crate) height_window: Interval,
    /// The exact bounds of the complete bits on which width was measured.
    #[serde(skip)]
    pub(crate) span: Interval,
}

impl Eye {
    /// Whether both grid origins can be reported on the VCD tick axis.
    /// Whole ticks serialize as integers. Fractional ticks at and beyond
    /// 2^52 would round to a different coordinate.
    pub fn has_reportable_tick_origins(&self) -> bool {
        [&self.phase_origin, &self.jitter_origin]
            .into_iter()
            .all(is_reportable_tick)
    }
}

/// Whether a coordinate on the VCD tick axis survives serialization.
pub(crate) fn is_reportable_tick(t: &BigRational) -> bool {
    t.is_integer() || t < &BigRational::from_integer((1u64 << 52).into())
}

/// First clean rising edge of a one-bit clock. Later edges do not retime the UI.
pub fn digital_clock_origin(trace: &Trace, signal: SignalId) -> Result<BigRational, Reason> {
    clock_edges(trace, signal, Edge::Rising, 0, trace.end_time)
        .find(|edge| edge.clean)
        .map(|edge| BigRational::from_integer(edge.time.into()))
        .ok_or(Reason::NoClockEdge)
}

/// First rising crossing of a real clock's midrange.
pub fn real_clock_origin(wave: &Waveform<'_>) -> Result<BigRational, Reason> {
    let level = midrange(wave).ok_or(Reason::NoClockEdge)?;
    let mut crossings = edges(wave, &level, true);
    crossings
        .find(|(_, rising)| *rising)
        .map(|(at, _)| at)
        .ok_or(Reason::NoClockEdge)
}

fn midrange<S: Sample>(wave: &Waveform<'_, S>) -> Option<BigRational> {
    let times = wave.time();
    let extrema = wave.exact_extrema(
        TimeBound::Binary(*times.first()?),
        TimeBound::Binary(*times.last()?),
    );
    Some((extrema.max.1 + extrema.min.1) / 2.0.exact())
}

/// Each change of side, interpolated once on its original segment. Choosing
/// which side owns equality makes a plateau exactly on either rail valid.
fn edges<'a, S: Sample>(
    wave: &'a Waveform<'_, S>,
    level: &'a BigRational,
    upper_inclusive: bool,
) -> impl Iterator<Item = (BigRational, bool)> + 'a {
    let binary = level
        .to_f64()
        .filter(|v| BigRational::from_float(*v).as_ref() == Some(level));
    let above = move |v: S| {
        let order = match binary {
            Some(level) => v.against(level),
            None => v.exact().cmp(level),
        };
        order.is_gt() || (upper_inclusive && order.is_eq())
    };
    (1..wave.time().len()).filter_map(move |i| {
        let (t0, t1, v0, v1) = wave.segment(i);
        let rising = above(v1);
        (above(v0) != rising).then(|| (exact_inverse(level, (v0, v1, t0, t1)), rising))
    })
}

/// Positive remainder for a possibly negative time difference.
fn phase(t: &BigRational, ui: &BigRational) -> BigRational {
    t - (t / ui).floor() * ui
}

type Interval = (BigRational, BigRational);

/// The rail violations of one symbol value, as absolute intervals. Adjacent
/// bits can look up only the intervals that intersect their own UI.
fn violations<S: Sample>(wave: &Waveform<'_, S>, level: &BigRational, one: bool) -> Vec<Interval> {
    let start = wave.time()[0].exact();
    let (_, _, initial, _) = wave.segment(1);
    let invalid = if one {
        initial.exact() < *level
    } else {
        initial.exact() > *level
    };
    let mut since = invalid.then_some(start);
    let mut spans = Vec::new();
    for (at, rising) in edges(wave, level, one) {
        if rising != one {
            since = Some(at);
        } else if let Some(from) = since.take() {
            spans.push((from, at));
        }
    }
    if let Some(from) = since {
        spans.push((from, wave.time().last().expect("samples").exact()));
    }
    spans
}

fn widest_gap(mut excluded: Vec<Interval>, ui: &BigRational) -> Interval {
    excluded.sort_unstable();
    let (mut width, mut center, mut end) =
        (BigRational::zero(), ui / 2.0.exact(), BigRational::zero());
    for (from, to) in excluded
        .into_iter()
        .chain(std::iter::once((ui.clone(), ui.clone())))
    {
        if &from - &end > width {
            width = &from - &end;
            center = (&from + &end) / 2.0.exact();
        }
        end = end.max(to);
    }
    (width, center)
}

/// Measure the range and population standard deviation of signed offsets from
/// the fixed grid. Center the wrapped offsets exactly before converting to
/// floating point. Use hypot so squaring a small spread cannot erase it.
fn jitter(
    hits: impl Iterator<Item = BigRational>,
    reference: &BigRational,
    ui: &BigRational,
) -> Option<(Number, Number)> {
    let half = ui / 2.0.exact();
    let mut offsets = hits.map(|t| phase(&(t - reference + &half), ui) - &half);
    let first = offsets.next()?;
    let (mut min, mut max) = (first.clone(), first.clone());
    let (mut n, mut mean, mut rms) = (1usize, 0., 0.);
    for offset in offsets {
        let delta = number(&(&offset - &first)).0 - mean;
        n += 1;
        mean += delta / n as f64;
        let previous_weight = ((n - 1) as f64 / n as f64).sqrt();
        rms = previous_weight * f64::hypot(rms, delta / (n as f64).sqrt());
        if offset < min {
            min = offset
        } else if offset > max {
            max = offset
        }
    }
    Some((number(&(max - min)), Number(rms)))
}

/// Measure complete bits from the supplied clock origin, or from the first
/// data sample when a phase is given. With neither, the first data midrange
/// crossing sets the boundary phase. The UI is fixed in all three cases.
///
/// Each bit's quarter-UI and three-quarter-UI probes vote for their rail
/// when both are in the same outer 20% of the observed swing. Otherwise the
/// direction between the probes identifies the destination symbol, with
/// equality decided at midrange. The height sample can then cross the
/// opposite rail without changing that decision.
///
/// The default sampling phase bisects the widest phase interval where all
/// complete bits meet their 20/80 thresholds. Ties favor the earliest
/// interval. When there is no opening, sample at half a UI by default.
pub fn measure<S: Sample>(
    wave: &Waveform<'_, S>,
    ui: f64,
    sample_phase: Option<f64>,
    clock: Option<&BigRational>,
) -> Result<Eye, Reason> {
    if !(ui.is_finite() && ui > 0.0) {
        return Err(Reason::InvalidUi);
    }
    if sample_phase.is_some_and(|p| !(0.0..ui).contains(&p)) {
        return Err(Reason::InvalidPhase);
    }
    let times = wave.time();
    if times.len() < 2 {
        return Err(Reason::TooFewBits);
    }
    let ui = ui.exact();
    let first = times[0].exact();
    let last = times[times.len() - 1].exact();
    let span = &last - &first;
    if &ui * BigRational::from_integer((times.len() - 1).into()) < span {
        return Err(Reason::UiBelowSampleStep);
    }
    let reference = clock.unwrap_or(&first);
    let earliest = first.clone().max(reference.clone());
    if &last - &earliest < &ui * 2.0.exact() {
        return Err(Reason::TooFewBits);
    }
    let (origin, jitter_origin) = if clock.is_some() || sample_phase.is_some() {
        let origin = &earliest + phase(&(reference - &earliest), &ui);
        (origin, reference.clone())
    } else {
        let mid = midrange(wave).expect("at least two samples");
        let (crossing, _) = edges(wave, &mid, true)
            .next()
            .ok_or(Reason::NoTransitions)?;
        let origin = &first + phase(&(crossing - &first), &ui);
        (origin.clone(), origin)
    };
    let bits = ((&last - &origin) / &ui)
        .to_integer()
        .to_usize()
        .expect("bounded by sample count");
    if bits < 2 {
        return Err(Reason::TooFewBits);
    }
    let end = &origin + &ui * BigRational::from_integer(bits.into());
    let extrema = wave.exact_extrema(TimeBound::Exact(&origin), TimeBound::Exact(&end));
    let (low, high) = (extrema.min.1, extrema.max.1);
    if low == high {
        return Err(Reason::NoTransitions);
    }
    let mid = (&low + &high) / 2.0.exact();
    let hits = edges(wave, &mid, true)
        .map(|(t, _)| t)
        .filter(|t| t >= &origin && t <= &end);
    let (jitter_peak_to_peak, jitter_rms) =
        jitter(hits, &jitter_origin, &ui).ok_or(Reason::NoTransitions)?;
    let fifth = (&high - &low) / 5.0.exact();
    let (low_rail, high_rail) = (&low + &fifth, &high - &fifth);
    let bad_low = violations(wave, &low_rail, false);
    let bad_high = violations(wave, &high_rail, true);
    let value = |t: &BigRational| wave.exact_at(TimeBound::Exact(t)).expect("complete bit");
    let quarter = &ui / 4.0.exact();
    let mut symbols = Vec::with_capacity(bits);
    let mut excluded = Vec::new();
    let mut start = origin.clone();
    for _ in 0..bits {
        let stop = &start + &ui;
        // A settled pair of probes votes for its rail. Through the transition
        // band the direction indicates the destination, including a slow RC
        // edge which has not yet crossed midrange at the requested phase.
        let a = value(&(&start + &quarter));
        let b = value(&(&stop - &quarter));
        let one = if a <= low_rail && b <= low_rail {
            false
        } else if a >= high_rail && b >= high_rail {
            true
        } else if a == b {
            a >= mid
        } else {
            b > a
        };
        let spans = if one { &bad_high } else { &bad_low };
        let from = spans.partition_point(|(_, to)| to <= &start);
        for (lo, hi) in spans[from..].iter().take_while(|(lo, _)| lo < &stop) {
            excluded.push((lo.max(&start) - &start, hi.min(&stop) - &start));
        }
        symbols.push(one);
        start = stop;
    }
    let (width, center) = widest_gap(excluded, &ui);
    let sampling = sample_phase
        .map(|p| p.exact())
        .unwrap_or_else(|| center.clone());
    let (height, height_window) = height_at(wave, &origin + &sampling, &ui, symbols)?;
    Ok(Eye {
        bits_used: bits,
        phase_origin: origin.clone(),
        jitter_origin,
        low_level: number(&low),
        high_level: number(&high),
        crossing_threshold: number(&mid),
        width_low_threshold: number(&low_rail),
        width_high_threshold: number(&high_rail),
        best_phase: (!width.is_zero()).then(|| number(&center)),
        sample_phase: number(&sampling),
        closed: height <= BigRational::zero() || width.is_zero(),
        height,
        width,
        jitter_peak_to_peak,
        jitter_rms,
        height_window,
        span: (origin, end),
    })
}

/// Keep the weakest one and strongest zero, including their sample times for
/// the assertion counterexample. The height remains signed on overlap.
fn height_at<S: Sample>(
    wave: &Waveform<'_, S>,
    mut at: BigRational,
    ui: &BigRational,
    symbols: Vec<bool>,
) -> Result<(BigRational, Interval), Reason> {
    let mut min_one = None;
    let mut max_zero = None;
    for one in symbols {
        let v = wave
            .exact_at(TimeBound::Exact(&at))
            .expect("sample in complete bit");
        if one {
            if min_one.as_ref().is_none_or(|(prev, _)| &v < prev) {
                min_one = Some((v, at.clone()));
            }
        } else if max_zero.as_ref().is_none_or(|(prev, _)| &v > prev) {
            max_zero = Some((v, at.clone()));
        }
        at += ui;
    }
    let ((one, t1), (zero, t0)) = min_one.zip(max_zero).ok_or(Reason::OneSymbol)?;
    let window = if t0 < t1 { (t0, t1) } else { (t1, t0) };
    Ok((one - zero, window))
}
