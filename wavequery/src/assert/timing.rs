//! The `period`, `eye`, `slew` and `margin` checks. The measurements are those of
//! [`crate::period`], [`crate::eye`], [`crate::analog`] and [`crate::sample`], which the `wq`
//! verbs of the same names use.

use super::*;
use crate::analog::{Error, EventTime, NoTransition, TransitionSpec};
use crate::eye;
use crate::model::VarKind;
use crate::period::{crossing_marks, digital_marks, frequency_hz, Accumulator, Cycle, Instant};
use crate::sample::{edge_margins, real_samples, RealSampleError};
use std::convert::Infallible;

/// The trace a timing check reads.
#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Vcd(&'a model::Trace),
    Raw(&'a Plot),
}

pub(super) fn validate(id: &str, check: &Check) -> Result<(), ManifestError> {
    let fail = |message: String| Err(invalid(format!("assertion `{id}`: {message}")));
    let ordered_bounds = |low: Option<f64>, high: Option<f64>, low_name: &str, high_name: &str| {
        for (name, value) in [(low_name, low), (high_name, high)] {
            if let Some(value) = value {
                finite(id, name, value)?;
            }
        }
        match (low, high) {
            (Some(_), Some(_)) => bounds(id, low, high, low_name, high_name),
            _ => Ok(()),
        }
    };
    match check {
        Check::Eye {
            ui,
            phase,
            min_height,
            min_width,
            ..
        } => {
            if !ui.is_finite() || *ui <= 0. {
                return fail("`ui` must be finite and positive".to_owned());
            }
            if phase.is_some_and(|p| !(0.0..*ui).contains(&p)) {
                return fail("`phase` must be in [0, ui)".to_owned());
            }
            if min_height.is_none() && min_width.is_none() {
                return fail("`eye` requires `min_height` or `min_width`".to_owned());
            }
            if let Some(h) = min_height {
                nonnegative(id, "min_height", *h)?;
            }
            if let Some(w) = min_width {
                nonnegative(id, "min_width", *w)?;
            }
            Ok(())
        }
        Check::Period {
            threshold,
            hysteresis,
            edge,
            start,
            end,
            min_period,
            max_period,
            min_freq_hz,
            max_freq_hz,
            min_duty_cycle,
            max_duty_cycle,
            max_jitter_stddev,
            max_cycle_to_cycle_jitter,
            min_periods,
            ..
        } => {
            if let Some(threshold) = *threshold {
                finite(id, "threshold", threshold)?;
            }
            for (name, value) in [
                ("hysteresis", hysteresis),
                ("max_jitter_stddev", max_jitter_stddev),
                ("max_cycle_to_cycle_jitter", max_cycle_to_cycle_jitter),
            ] {
                if let Some(value) = *value {
                    nonnegative(id, name, value)?;
                }
            }
            if *edge == Some(Edge::Either) {
                return fail("periods are delimited by `rising` or `falling` edges".to_owned());
            }
            ordered_bounds(*min_period, *max_period, "min_period", "max_period")?;
            ordered_bounds(*min_freq_hz, *max_freq_hz, "min_freq_hz", "max_freq_hz")?;
            ordered_bounds(
                *min_duty_cycle,
                *max_duty_cycle,
                "min_duty_cycle",
                "max_duty_cycle",
            )?;
            if *min_periods == Some(0) {
                return fail("`min_periods` is at least 1".to_owned());
            }
            let none = [
                min_period,
                max_period,
                min_freq_hz,
                max_freq_hz,
                min_duty_cycle,
                max_duty_cycle,
                max_jitter_stddev,
                max_cycle_to_cycle_jitter,
            ]
            .iter()
            .all(|bound| bound.is_none());
            if none && min_periods.is_none() {
                return fail("`period` names at least one bound".to_owned());
            }
            analog_window(id, *start, *end)
        }
        Check::Slew {
            low,
            high,
            low_fraction,
            high_fraction,
            start,
            end,
            min,
            max,
            min_count,
            ..
        } => {
            match (*low, *high) {
                (Some(low), Some(high)) => {
                    finite(id, "low", low)?;
                    finite(id, "high", high)?;
                    if low >= high {
                        return fail(format!("`low` {low} is not below `high` {high}"));
                    }
                }
                (None, None) => {}
                _ => return fail("`low` and `high` go together".to_owned()),
            }
            let (from, to) = (low_fraction.unwrap_or(0.1), high_fraction.unwrap_or(0.9));
            if !(0.0 < from && from < to && to < 1.0) {
                return fail(format!(
                    "the fractions need 0 < `low_fraction` < `high_fraction` < 1, not {from} and {to}"
                ));
            }
            ordered_bounds(*min, *max, "min", "max")?;
            if *min_count == Some(0) {
                return fail("`min_count` is at least 1".to_owned());
            }
            if min.is_none() && max.is_none() && min_count.is_none() {
                return fail(
                    "`slew` names at least one of `min`, `max` and `min_count`".to_owned(),
                );
            }
            analog_window(id, *start, *end)
        }
        Check::Margin {
            edge: _,
            start,
            end,
            min_setup,
            min_hold,
            ..
        } => {
            if min_setup.is_none() && min_hold.is_none() {
                return fail(
                    "`margin` names at least one of `min_setup` and `min_hold`".to_owned(),
                );
            }
            ordered(id, *start, *end)
        }
        _ => Ok(()),
    }
}

/// A coordinate of an analog measurement: a whole tick of a VCD trace is
/// written as one.
fn coordinate(vcd: bool, at: f64) -> Time {
    if vcd && at >= 0.0 && at.fract() == 0.0 && at < u64::MAX as f64 {
        Time::Tick(at as u64)
    } else {
        Time::Real(at)
    }
}

/// One real signal of a trace.
struct Operand {
    name: String,
    time: Vec<f64>,
    value: Vec<f64>,
}

impl Operand {
    fn load(frame: &Frame, input: Input<'_>, name: &str) -> Result<Self, Fault> {
        let (time, value) = match input {
            Input::Vcd(trace) => {
                let declaration = vcd_declaration(frame, trace, name)?;
                if !declaration.kind.is_real() {
                    return Err(frame.fault(
                        Some(name),
                        Problem::Unsupported,
                        format!("`{name}` is not a real variable"),
                    ));
                }
                let changes = trace.transitions(declaration.signal).unwrap_or_default();
                real_samples(changes).map_err(|error| {
                    let message = match error {
                        RealSampleError::Precision { index, tick } => format!(
                            "sample {index} of `{name}` at tick {tick} cannot be represented exactly"
                        ),
                        RealSampleError::NotReal { index } => {
                            format!("sample {index} of `{name}` is not a real number")
                        }
                    };
                    frame.fault(Some(name), Problem::InvalidWaveform, message)
                })?
            }
            Input::Raw(plot) => {
                let real = Real::load(
                    frame,
                    plot,
                    Subject {
                        signal: name,
                        with: None,
                        combine: None,
                    },
                )?;
                (real.time.to_vec(), real.operands[0].1.to_vec())
            }
        };
        Ok(Self {
            name: name.to_owned(),
            time,
            value,
        })
    }

    fn waveform(&self, frame: &Frame) -> Result<Waveform<'_>, Fault> {
        Waveform::new(&self.time, &self.value)
            .map_err(|error| measurement_fault(frame, &self.name, error))
    }
}

/// A declaration whose values the reader holds.
fn vcd_declaration<'a>(
    frame: &Frame,
    trace: &'a model::Trace,
    name: &str,
) -> Result<&'a Declaration, Fault> {
    let declaration = find_declaration(trace, name).map_err(|reason| {
        let message = match reason {
            Problem::AmbiguousSignal => {
                format!("several VCD signals are named `{name}` in `{}`", frame.path)
            }
            _ => format!("no VCD signal named `{name}` in `{}`", frame.path),
        };
        frame.fault(Some(name), reason, message)
    })?;
    match declaration.skipped {
        Some(reason) => Err(frame.fault(
            Some(name),
            Problem::Unsupported,
            format!(
                "values of `{name}` in `{}` were skipped ({})",
                frame.path,
                reason.name()
            ),
        )),
        None => Ok(declaration),
    }
}

/// What a failure names and samples: a one-bit signal, or one real signal or
/// a pair of them.
enum Measured<'a> {
    Bit {
        name: &'a str,
        trace: &'a model::Trace,
        signal: SignalId,
    },
    Real {
        operands: Vec<Operand>,
        combine: Option<Combine>,
        vcd: bool,
    },
}

impl<'a> Measured<'a> {
    fn real(
        frame: &Frame,
        input: Input<'_>,
        signal: &str,
        with: Option<&str>,
        combine: Option<Combine>,
    ) -> Result<Self, Fault> {
        let operands = std::iter::once(signal)
            .chain(with)
            .map(|name| Operand::load(frame, input, name))
            .collect::<Result<_, _>>()?;
        Ok(Self::Real {
            operands,
            combine: with.map(|_| combine.unwrap_or(Combine::Difference)),
            vcd: matches!(input, Input::Vcd(_)),
        })
    }

    fn name(&self) -> &str {
        match self {
            Self::Bit { name, .. } => name,
            Self::Real { operands, .. } => &operands[0].name,
        }
    }

    fn failure(&self, frame: &Frame, reason: Violation) -> Failure {
        let mut failure = frame.failure(self.name(), reason);
        if let Self::Real {
            operands, combine, ..
        } = self
        {
            if let Some(second) = operands.get(1) {
                failure.with = Some(second.name.clone());
                failure.combine = *combine;
            }
        }
        failure
    }

    /// Fills in the window of a failure and the samples that show it.
    fn evidence(&self, frame: &Frame, failure: &mut Failure, start: Time, end: Time) {
        let max_events = frame.limits.events;
        failure.window = Some(Window { start, end });
        let (samples, truncated) = match self {
            Self::Bit {
                name,
                trace,
                signal,
            } => {
                let tick = |time: Time| match time {
                    Time::Tick(tick) => tick,
                    other => other.real() as u64,
                };
                Digital {
                    frame,
                    trace,
                    signal: name,
                    start: None,
                    end: None,
                }
                .slice(*signal, tick(start), tick(end))
            }
            Self::Real { operands, vcd, .. } => real_slice(
                frame,
                operands,
                *vcd,
                (start.real(), end.real()),
                max_events,
            ),
        };
        failure.samples = samples;
        failure.truncated = truncated;
    }
}

/// The values of every operand at the two ends of the window, interpolated
/// when between samples, and the samples between them. The ends are kept
/// first when `max_events` cuts the slice.
fn real_slice(
    frame: &Frame,
    operands: &[Operand],
    vcd: bool,
    (start, end): Span,
    max_events: usize,
) -> (Vec<Event>, bool) {
    let mut events = Vec::new();
    let mut context = Vec::new();
    let mut more = false;
    for (rank, operand) in operands.iter().enumerate() {
        let Ok(wave) = operand.waveform(frame) else {
            continue;
        };
        let ends = std::iter::once(start).chain((end != start).then_some(end));
        events.extend(ends.filter_map(|at| wave.value_at(at).map(|value| (at, rank, value))));
        let first = operand.time.partition_point(|&t| t <= start);
        let last = operand.time.partition_point(|&t| t < end).max(first);
        // Never more than the slice can hold, however long the window is.
        let kept = (last - first).min(max_events);
        more |= last - first > kept;
        context.extend((first..first + kept).map(|i| (operand.time[i], rank, operand.value[i])));
    }
    let order = |a: &(f64, usize, f64), b: &(f64, usize, f64)| {
        a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))
    };
    events.sort_by(order);
    context.sort_by(order);
    let room = max_events.saturating_sub(events.len());
    let truncated = more || events.len() > max_events || context.len() > room;
    context.truncate(room);
    events.truncate(max_events);
    events.extend(context);
    events.sort_by(order);
    let events = events
        .into_iter()
        .map(|(at, rank, value)| Event {
            at: coordinate(vcd, at),
            signal: operands[rank].name.clone(),
            value: Sample::Real(value),
        })
        .collect();
    (events, truncated)
}

/// One counterexample before its samples are taken.
#[derive(Clone)]
struct Finding {
    reason: Violation,
    at: Option<Time>,
    expected: Option<Sample>,
    actual: Option<Sample>,
    window: (Time, Time),
}

/// Counterexamples of which only the first `limit` are kept.
struct Findings {
    limit: usize,
    total: usize,
    kept: Vec<Finding>,
}

impl Findings {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            total: 0,
            kept: Vec::new(),
        }
    }

    fn push(&mut self, finding: Finding) {
        self.total += 1;
        if self.kept.len() < self.limit {
            self.kept.push(finding);
        }
    }

    /// The outcome, with `first` listed ahead of the rest.
    fn finish(self, frame: &Frame, measured: &Measured<'_>, first: Vec<Finding>) -> Outcome {
        let mut failures = frame.failures();
        for finding in first.into_iter().chain(self.kept.iter().cloned()) {
            failures.record(|| {
                let mut failure = measured.failure(frame, finding.reason);
                failure.at = finding.at;
                failure.expected = finding.expected;
                failure.actual = finding.actual;
                measured.evidence(frame, &mut failure, finding.window.0, finding.window.1);
                failure
            });
        }
        failures.total += self.total - self.kept.len();
        failures.finish()
    }
}

/// The bounds of a `period` check.
struct PeriodBounds {
    period: (Option<f64>, Option<f64>),
    frequency: (Option<f64>, Option<f64>),
    duty_cycle: (Option<f64>, Option<f64>),
    jitter: Option<f64>,
    cycle_to_cycle: Option<f64>,
    periods: u64,
}

/// What a `period` check follows while the periods go by.
struct PeriodRun<'a, T> {
    bounds: &'a PeriodBounds,
    time: &'a dyn Fn(T) -> Time,
    accumulator: Accumulator<T>,
    findings: Findings,
    /// The paired periods of the least and the greatest duty cycle.
    duty_ends: [Option<(f64, Time, Time)>; 2],
    /// The first of the shortest and of the longest periods.
    length_ends: [Option<(f64, Time, Time)>; 2],
}

impl<'a, T: Instant> PeriodRun<'a, T> {
    fn new(
        bounds: &'a PeriodBounds,
        time: &'a dyn Fn(T) -> Time,
        delimiter: Edge,
        limit: usize,
    ) -> Option<Self> {
        Some(Self {
            bounds,
            time,
            accumulator: Accumulator::new(delimiter).ok()?,
            findings: Findings::new(limit),
            duty_ends: [None; 2],
            length_ends: [None; 2],
        })
    }

    fn push(&mut self, mark: crate::period::Mark<T>) {
        let Some(cycle) = self.accumulator.step(mark) else {
            return;
        };
        self.cycle(cycle);
    }

    fn cycle(&mut self, cycle: Cycle<T>) {
        let (start, end) = ((self.time)(cycle.start), (self.time)(cycle.end));
        let length = cycle.length;
        let finding = |reason, bound, actual, from| Finding {
            reason,
            at: Some(from),
            expected: Some(Sample::Real(bound)),
            actual: Some(Sample::Real(actual)),
            window: (from, end),
        };
        let (least, most) = self.bounds.period;
        if let Some(bound) = least.filter(|&bound| length < bound) {
            self.findings
                .push(finding(Violation::PeriodTooShort, bound, length, start));
        }
        if let Some(bound) = most.filter(|&bound| length > bound) {
            self.findings
                .push(finding(Violation::PeriodTooLong, bound, length, start));
        }
        if let (Some(bound), Some((previous, before))) =
            (self.bounds.cycle_to_cycle, cycle.previous)
        {
            let change = (length - before).abs();
            if change > bound {
                self.findings.push(finding(
                    Violation::CycleToCycleJitterTooHigh,
                    bound,
                    change,
                    (self.time)(previous),
                ));
            }
        }
        extremes(&mut self.length_ends, length, start, end);
        if let Some(high) = cycle.high_time {
            extremes(&mut self.duty_ends, high / length, start, end);
        }
    }

    /// Judges the statistics of the whole sequence.
    fn finish(
        self,
        frame: &Frame,
        measured: &Measured<'_>,
        span: (Time, Time),
        tick_fs: Option<f64>,
    ) -> Outcome {
        let bounds = self.bounds;
        let statistics = self.accumulator.finish();
        let mut whole = Vec::new();
        let finding = |reason, expected, actual, shown: Option<(f64, Time, Time)>| {
            let (at, window) = match shown {
                Some((_, start, end)) => (Some(start), (start, end)),
                None => (None, span),
            };
            Finding {
                reason,
                at,
                expected: Some(expected),
                actual: Some(actual),
                window,
            }
        };
        if statistics.periods < bounds.periods {
            whole.push(finding(
                Violation::TooFewPeriods,
                Sample::Count(bounds.periods),
                Sample::Count(statistics.periods),
                None,
            ));
        }
        let [shortest, longest] = self.length_ends;
        let [least_duty, most_duty] = self.duty_ends;
        let mut judge =
            |value: f64,
             (least, most): (Option<f64>, Option<f64>),
             (low, low_at): (Violation, Option<(f64, Time, Time)>),
             (high, high_at): (Violation, Option<(f64, Time, Time)>)| {
                if let Some(bound) = least.filter(|&bound| value < bound) {
                    whole.push(finding(
                        low,
                        Sample::Real(bound),
                        Sample::Real(value),
                        low_at,
                    ));
                }
                if let Some(bound) = most.filter(|&bound| value > bound) {
                    whole.push(finding(
                        high,
                        Sample::Real(bound),
                        Sample::Real(value),
                        high_at,
                    ));
                }
            };
        if let Some(period) = statistics.period {
            // The longest period pulls the frequency down, the shortest up.
            if bounds.frequency != (None, None) {
                judge(
                    frequency_hz(period.mean, tick_fs),
                    bounds.frequency,
                    (Violation::FrequencyTooLow, longest),
                    (Violation::FrequencyTooHigh, shortest),
                );
            }
        }
        if let Some(duty) = statistics.duty_cycle {
            judge(
                duty,
                bounds.duty_cycle,
                (Violation::DutyCycleTooLow, least_duty),
                (Violation::DutyCycleTooHigh, most_duty),
            );
        }
        if let (Some(stddev), Some(period)) =
            (statistics.period_population_stddev, statistics.period)
        {
            // Show the period farthest from the mean.
            let farthest = if period.max - period.mean >= period.mean - period.min {
                longest
            } else {
                shortest
            };
            judge(
                stddev,
                (None, bounds.jitter),
                (Violation::JitterTooHigh, None),
                (Violation::JitterTooHigh, farthest),
            );
        }
        if whole.is_empty() && self.findings.total == 0 {
            let undefined = if statistics.duty_cycle.is_none() && bounds.duty_cycle != (None, None)
            {
                Some("no period holds both edges, so there is no duty cycle")
            } else if statistics.max_adjacent_period_change.is_none()
                && bounds.cycle_to_cycle.is_some()
            {
                Some("no two periods are adjacent, so there is no cycle-to-cycle jitter")
            } else {
                None
            };
            if let Some(message) = undefined {
                return Outcome::Errored(frame.fault(
                    Some(measured.name()),
                    Problem::Unavailable,
                    format!("`{}` in {}: {message}", measured.name(), frame.place()),
                ));
            }
        }
        self.findings.finish(frame, measured, whole)
    }
}

/// Keeps the first of the least and of the greatest value seen.
fn extremes(ends: &mut [Option<(f64, Time, Time)>; 2], value: f64, start: Time, end: Time) {
    let [least, most] = ends;
    if least.is_none_or(|(least, ..)| value < least) {
        *least = Some((value, start, end));
    }
    if most.is_none_or(|(most, ..)| value > most) {
        *most = Some((value, start, end));
    }
}

/// How the periods of a real signal are found.
struct Crossing {
    threshold: f64,
    hysteresis: f64,
    delimiter: Edge,
}

/// The window on a waveform, whose ends default to its samples.
fn sampled_window<S: analog::Sample>(
    frame: &Frame,
    name: &str,
    wave: &Waveform<'_, S>,
    start: Option<f64>,
    end: Option<f64>,
    inside: bool,
) -> Result<Span, Fault> {
    let time = wave.time();
    let fault = |message: String| frame.fault(Some(name), Problem::InvalidWindow, message);
    let (Some(&first), Some(&last)) = (time.first(), time.last()) else {
        return Err(fault(format!(
            "`{name}` has no samples in {}",
            frame.place()
        )));
    };
    let (start, end) = (start.unwrap_or(first), end.unwrap_or(last));
    if start > end || (inside && !(first <= start && end <= last)) {
        return Err(fault(format!(
            "window [{start}, {end}] does not lie inside [{first}, {last}], the sampled range of `{name}` in {}",
            frame.place()
        )));
    }
    Ok((start, end))
}

#[allow(clippy::too_many_arguments)]
fn real_periods<S: analog::Sample>(
    frame: &Frame,
    measured: &Measured<'_>,
    wave: &Waveform<'_, S>,
    crossing: &Crossing,
    (start, end): (Option<f64>, Option<f64>),
    bounds: &PeriodBounds,
    tick_fs: Option<f64>,
) -> Outcome {
    let name = measured.name();
    let (vcd, pair) = match measured {
        Measured::Real { vcd, operands, .. } => (*vcd, operands.len() > 1),
        Measured::Bit { .. } => return misrouted(frame),
    };
    // A pair is defined on the overlap of its signals only.
    let (start, end) = match sampled_window(frame, name, wave, start, end, pair) {
        Ok(span) => span,
        Err(fault) => return Outcome::Errored(fault),
    };
    let search = match wave
        .crossings(crossing.threshold)
        .hysteresis(crossing.hysteresis)
        .iter()
    {
        Ok(search) => search,
        Err(error) => return Outcome::Errored(measurement_fault(frame, name, error)),
    };
    let time = |event: EventTime<S>| coordinate(vcd, event.time());
    let Some(mut run) = PeriodRun::new(
        bounds,
        &time,
        crossing.delimiter,
        frame.limits.counterexamples,
    ) else {
        return misrouted(frame);
    };
    let place = |event: EventTime<S>| {
        if event.compare_time(end).is_gt() {
            Ordering::Greater
        } else if event.compare_time(start).is_lt() {
            Ordering::Less
        } else {
            Ordering::Equal
        }
    };
    let Ok(()) = crossing_marks(search, place, |_, mark| {
        run.push(mark);
        Ok::<(), Infallible>(())
    });
    run.finish(
        frame,
        measured,
        (coordinate(vcd, start), coordinate(vcd, end)),
        tick_fs,
    )
}

/// A whole tick from a window bound of a one-bit signal.
fn whole_tick(frame: &Frame, name: &str, value: Option<f64>) -> Result<Option<u64>, Fault> {
    // Above 2^53 a JSON number read as `f64` need not be the tick written.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match value {
        Some(value) if !(value >= 0.0 && value.fract() == 0.0 && value <= EXACT) => Err(frame
            .fault(
                Some(name),
                Problem::InvalidWindow,
                format!("the window of the one-bit `{name}` is in whole ticks, not {value}"),
            )),
        value => Ok(value.map(|value| value as u64)),
    }
}

pub(super) fn period(frame: &Frame, input: Input<'_>, check: &Check) -> Outcome {
    let Check::Period {
        signal,
        with,
        combine,
        threshold,
        hysteresis,
        edge,
        start,
        end,
        min_period,
        max_period,
        min_freq_hz,
        max_freq_hz,
        min_duty_cycle,
        max_duty_cycle,
        max_jitter_stddev,
        max_cycle_to_cycle_jitter,
        min_periods,
    } = check
    else {
        return misrouted(frame);
    };
    let bounds = PeriodBounds {
        period: (*min_period, *max_period),
        frequency: (*min_freq_hz, *max_freq_hz),
        duty_cycle: (*min_duty_cycle, *max_duty_cycle),
        jitter: *max_jitter_stddev,
        cycle_to_cycle: *max_cycle_to_cycle_jitter,
        periods: min_periods.unwrap_or(1),
    };
    let unsupported = |message: String| {
        Outcome::Errored(frame.fault(Some(signal), Problem::Unsupported, message))
    };
    let delimiter = edge.unwrap_or(Edge::Rising);
    let wants_frequency = bounds.frequency != (None, None);
    let mut tick_fs = None;
    match input {
        Input::Vcd(trace) => {
            tick_fs = trace.timescale.map(|scale| scale.tick_fs() as f64);
            if wants_frequency && tick_fs.is_none() {
                return unsupported(format!(
                    "frequency bounds need a timescale, which `{}` does not have",
                    frame.path
                ));
            }
        }
        Input::Raw(plot) => {
            let kind = plot.variables().first().map_or("", |scale| scale.kind());
            if !kind.eq_ignore_ascii_case("time") {
                return unsupported(format!(
                    "`period` needs a time scale; the scale of {} is of kind `{kind}`",
                    frame.place()
                ));
            }
        }
    }

    // A one-bit signal of its own is read from its changes.
    if let (Input::Vcd(trace), None) = (input, with) {
        let declaration = match vcd_declaration(frame, trace, signal) {
            Ok(declaration) => declaration,
            Err(fault) => return Outcome::Errored(fault),
        };
        if !declaration.kind.is_real() {
            if declaration.width != 1 || declaration.kind == VarKind::Event {
                return unsupported(format!(
                    "`period` needs a one-bit or a real signal, which `{signal}` is not"
                ));
            }
            if threshold.is_some() || hysteresis.is_some() {
                return unsupported(format!(
                    "`threshold` and `hysteresis` apply to real signals; `{signal}` is one bit"
                ));
            }
            let window = whole_tick(frame, signal, *start)
                .and_then(|start| Ok((start, whole_tick(frame, signal, *end)?)))
                .and_then(|(start, end)| vcd_window(frame, trace, signal, start, end));
            let (start, end) = match window {
                Ok(window) => window,
                Err(fault) => return Outcome::Errored(fault),
            };
            let measured = Measured::Bit {
                name: signal,
                trace,
                signal: declaration.signal,
            };
            let time: &dyn Fn(u64) -> Time = &Time::Tick;
            let Some(mut run) =
                PeriodRun::new(&bounds, time, delimiter, frame.limits.counterexamples)
            else {
                return misrouted(frame);
            };
            let changes = trace.transitions(declaration.signal).unwrap_or_default();
            if let Err(at) = digital_marks(changes, start, end, |mark| run.push(mark)) {
                return Outcome::Errored(frame.fault(
                    Some(signal),
                    Problem::InvalidWaveform,
                    format!("`{signal}`: the value at tick {at} is not one bit"),
                ));
            }
            return run.finish(
                frame,
                &measured,
                (Time::Tick(start), Time::Tick(end)),
                tick_fs,
            );
        }
    }

    let measured = match Measured::real(frame, input, signal, with.as_deref(), *combine) {
        Ok(measured) => measured,
        Err(fault) => return Outcome::Errored(fault),
    };
    let Some(threshold) = *threshold else {
        return Outcome::Errored(frame.fault(
            Some(signal),
            Problem::InvalidMeasurement,
            format!("`period` needs a `threshold` for the real signal `{signal}`"),
        ));
    };
    let crossing = Crossing {
        threshold,
        hysteresis: hysteresis.unwrap_or(0.0),
        delimiter,
    };
    on_waveform(frame, &measured, |wave| match wave {
        Wave::One(wave) => real_periods(
            frame,
            &measured,
            wave,
            &crossing,
            (*start, *end),
            &bounds,
            tick_fs,
        ),
        Wave::Pair(wave) => real_periods(
            frame,
            &measured,
            wave,
            &crossing,
            (*start, *end),
            &bounds,
            tick_fs,
        ),
    })
}

/// Lends the waveform of a real signal or pair.
fn on_waveform(
    frame: &Frame,
    measured: &Measured<'_>,
    measure: impl FnOnce(&Wave<'_>) -> Outcome,
) -> Outcome {
    let Measured::Real {
        operands, combine, ..
    } = measured
    else {
        return misrouted(frame);
    };
    let waves = operands
        .iter()
        .map(|operand| operand.waveform(frame))
        .collect::<Result<Vec<_>, _>>();
    let waves = match waves {
        Ok(waves) => waves,
        Err(fault) => return Outcome::Errored(fault),
    };
    match waves.as_slice() {
        [one] => measure(&Wave::One(*one)),
        [first, second] => {
            let pair = match first.pair(second, combine.unwrap_or(Combine::Difference)) {
                Ok(pair) => pair,
                Err(error) => {
                    return Outcome::Errored(measurement_fault(frame, measured.name(), error))
                }
            };
            let samples = pair.samples();
            match pair.waveform(&samples) {
                Ok(wave) => measure(&Wave::Pair(wave)),
                Err(error) => Outcome::Errored(measurement_fault(frame, measured.name(), error)),
            }
        }
        _ => misrouted(frame),
    }
}

/// The bounds of a `slew` check.
struct SlewQuery {
    spec: TransitionSpec,
    edge: Edge,
    start: Option<f64>,
    end: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    min_count: usize,
}

fn transitions<S: analog::Sample>(
    frame: &Frame,
    measured: &Measured<'_>,
    wave: &Waveform<'_, S>,
    query: &SlewQuery,
) -> Outcome {
    let name = measured.name();
    let vcd = matches!(measured, Measured::Real { vcd: true, .. });
    let (start, end) = match sampled_window(frame, name, wave, query.start, query.end, true) {
        Ok(span) => span,
        Err(fault) => return Outcome::Errored(fault),
    };
    let found: Result<_, Error> = wave.transitions_in(
        TimeBound::Binary(start),
        TimeBound::Binary(end),
        &query.spec,
        query.edge,
    );
    let found = match found {
        Ok(found) => found,
        Err(error) => return Outcome::Errored(measurement_fault(frame, name, error)),
    };
    let edges = match found.edges {
        Ok(edges) => edges,
        Err(reason) => {
            let why = match reason {
                NoTransition::StepTooSmall => "differ by too little",
                _ => "are equal",
            };
            return Outcome::Errored(frame.fault(
                Some(name),
                Problem::Unavailable,
                format!(
                    "the values of `{name}` at the window ends {why} in {}; name `low` and `high`",
                    frame.place()
                ),
            ));
        }
    };
    let mut findings = Findings::new(frame.limits.counterexamples);
    let mut whole = Vec::new();
    if edges.len() < query.min_count {
        whole.push(Finding {
            reason: Violation::TooFewTransitions,
            at: None,
            expected: Some(Sample::Count(query.min_count as u64)),
            actual: Some(Sample::Count(edges.len() as u64)),
            window: (coordinate(vcd, start), coordinate(vcd, end)),
        });
    }
    for edge in &edges {
        let from = coordinate(vcd, edge.from.time());
        let to = coordinate(vcd, edge.to.time());
        let time = edge.transition_time;
        for (bound, reason) in [
            (query.min.filter(|&min| time < min), Violation::BelowMin),
            (query.max.filter(|&max| time > max), Violation::AboveMax),
        ] {
            if let Some(bound) = bound {
                findings.push(Finding {
                    reason,
                    at: Some(from),
                    expected: Some(Sample::Real(bound)),
                    actual: Some(Sample::Real(time)),
                    window: (from, to),
                });
            }
        }
    }
    findings.finish(frame, measured, whole)
}

pub(super) fn slew(frame: &Frame, input: Input<'_>, check: &Check) -> Outcome {
    let Check::Slew {
        signal,
        with,
        combine,
        edge,
        low,
        high,
        low_fraction,
        high_fraction,
        start,
        end,
        min,
        max,
        min_count,
    } = check
    else {
        return misrouted(frame);
    };
    let defaults = TransitionSpec::default();
    let query = SlewQuery {
        spec: TransitionSpec {
            levels: low.zip(*high),
            fractions: (
                low_fraction.unwrap_or(defaults.fractions.0),
                high_fraction.unwrap_or(defaults.fractions.1),
            ),
        },
        edge: edge.unwrap_or(Edge::Either),
        start: *start,
        end: *end,
        min: *min,
        max: *max,
        min_count: min_count.unwrap_or(1),
    };
    let measured = match Measured::real(frame, input, signal, with.as_deref(), *combine) {
        Ok(measured) => measured,
        Err(fault) => return Outcome::Errored(fault),
    };
    on_waveform(frame, &measured, |wave| match wave {
        Wave::One(wave) => transitions(frame, &measured, wave, &query),
        Wave::Pair(wave) => transitions(frame, &measured, wave, &query),
    })
}

fn eye_clock(frame: &Frame, input: Input<'_>, clock: &str) -> Result<BigRational, Fault> {
    let unavailable =
        |why: eye::Reason| frame.fault(Some(clock), Problem::Unavailable, why.as_str());
    if let Input::Vcd(trace) = input {
        let declaration = vcd_declaration(frame, trace, clock)?;
        if !declaration.kind.is_real() {
            if declaration.width != 1 || declaration.kind == VarKind::Event {
                return Err(frame.fault(
                    Some(clock),
                    Problem::Unsupported,
                    "an eye clock must be one bit or real",
                ));
            }
            return eye::digital_clock_origin(trace, declaration.signal).map_err(unavailable);
        }
    }
    let operand = Operand::load(frame, input, clock)?;
    eye::real_clock_origin(&operand.waveform(frame)?).map_err(unavailable)
}

pub(super) fn eye(frame: &Frame, input: Input<'_>, check: &Check) -> Outcome {
    let Check::Eye {
        signal,
        with,
        combine,
        ui,
        phase,
        clock,
        min_height,
        min_width,
    } = check
    else {
        return misrouted(frame);
    };
    if let Input::Raw(plot) = input {
        if !plot
            .variables()
            .first()
            .is_some_and(|s| s.kind().eq_ignore_ascii_case("time"))
        {
            return Outcome::Errored(frame.fault(
                Some(signal),
                Problem::Unsupported,
                "`eye` needs a time scale",
            ));
        }
    }
    let measured = match Measured::real(frame, input, signal, with.as_deref(), *combine) {
        Ok(m) => m,
        Err(e) => return Outcome::Errored(e),
    };
    let origin = match clock
        .as_ref()
        .map(|name| eye_clock(frame, input, name))
        .transpose()
    {
        Ok(origin) => origin,
        Err(e) => return Outcome::Errored(e),
    };
    on_waveform(frame, &measured, |wave| {
        let result = match wave {
            Wave::One(w) => eye::measure(w, *ui, *phase, origin.as_ref()),
            Wave::Pair(w) => eye::measure(w, *ui, *phase, origin.as_ref()),
        };
        let eye = match result {
            Ok(eye) if matches!(input, Input::Vcd(_)) && !eye.has_reportable_tick_origins() => {
                return Outcome::Errored(frame.fault(
                    Some(signal),
                    Problem::InvalidWaveform,
                    "interpolated eye origin cannot be represented at this VCD tick",
                ));
            }
            Ok(eye) => eye,
            Err(why) => {
                return Outcome::Errored(frame.fault(
                    Some(signal),
                    Problem::Unavailable,
                    why.as_str(),
                ))
            }
        };
        let mut failures = frame.failures();
        let vcd = matches!(input, Input::Vcd(_));
        let mut record = |reason, expected: Option<f64>, actual, (start, end)| {
            failures.record(|| {
                let mut failure = measured.failure(frame, reason);
                failure.expected = expected.map(Sample::Real);
                failure.actual = Some(Sample::Real(actual));
                measured.evidence(
                    frame,
                    &mut failure,
                    coordinate(vcd, start),
                    coordinate(vcd, end),
                );
                failure
            });
        };
        if eye.closed {
            let (value, window) = if eye.height <= exact(0.) {
                (&eye.height, eye.height_window)
            } else {
                (&eye.width, eye.span)
            };
            record(Violation::EyeClosed, None, nearest(value), window);
        } else {
            if let Some(h) = min_height.filter(|h| eye.height < exact(*h)) {
                record(
                    Violation::EyeTooLow,
                    Some(h),
                    nearest(&eye.height),
                    eye.height_window,
                );
            }
            if let Some(w) = min_width.filter(|w| eye.width < exact(*w)) {
                record(
                    Violation::EyeTooNarrow,
                    Some(w),
                    nearest(&eye.width),
                    eye.span,
                );
            }
        }
        failures.finish()
    })
}

pub(super) fn margin(frame: &Frame, trace: &model::Trace, check: &Check) -> Outcome {
    let Check::Margin {
        signal,
        clock,
        edge,
        start,
        end,
        min_setup,
        min_hold,
    } = check
    else {
        return misrouted(frame);
    };
    let resolve = |name: &str, role: &str, one_bit: bool| {
        let declaration = digital_signal(frame, trace, name)?;
        if declaration.kind == VarKind::Event || (one_bit && declaration.width != 1) {
            return Err(frame.fault(
                Some(name),
                Problem::Unsupported,
                format!("`{name}` cannot be the {role} of `margin`"),
            ));
        }
        Ok(declaration.signal)
    };
    let signals = resolve(clock, "clock", true)
        .and_then(|clock| Ok((clock, resolve(signal, "data", false)?)))
        .and_then(|signals| {
            let window = vcd_window(frame, trace, signal, *start, *end)?;
            Ok((signals, window))
        });
    let ((clock_id, data_id), (start, end)) = match signals {
        Ok(found) => found,
        Err(fault) => return Outcome::Errored(fault),
    };
    let direction = edge.unwrap_or(Edge::Rising);
    let measured = Measured::Bit {
        name: signal,
        trace,
        signal: data_id,
    };
    let (setup_bound, hold_bound) = (min_setup.unwrap_or(0), min_hold.unwrap_or(0));
    let mut findings = Findings::new(frame.limits.counterexamples);
    let mut edges = 0u64;
    for margin in edge_margins(trace, clock_id, data_id, direction, start, end) {
        edges += 1;
        let at = margin.time;
        // The required setup and hold interval, inside the trace.
        let window = (
            Time::Tick(at.saturating_sub(setup_bound)),
            Time::Tick(at.saturating_add(hold_bound).min(trace.end_time)),
        );
        let finding = |reason, expected: Option<Sample>, actual| Finding {
            reason,
            at: Some(Time::Tick(at)),
            expected,
            actual,
            window,
        };
        let Some(setup) = margin.setup() else {
            findings.push(finding(
                Violation::UnknownAtEdge,
                None,
                margin.since.map(|(_, value)| logic_text(value)),
            ));
            continue;
        };
        if let Some(bound) = min_setup.filter(|&bound| setup < bound) {
            findings.push(finding(
                Violation::SetupViolation,
                Some(Sample::Count(bound)),
                Some(Sample::Count(setup)),
            ));
        }
        let Some(bound) = *min_hold else {
            continue;
        };
        match margin.hold() {
            Some(hold) if hold < bound => findings.push(finding(
                Violation::HoldViolation,
                Some(Sample::Count(bound)),
                Some(Sample::Count(hold)),
            )),
            None if trace.end_time - at < bound => findings.push(finding(
                Violation::HoldUnobserved,
                Some(Sample::Count(bound)),
                Some(Sample::Count(trace.end_time - at)),
            )),
            _ => {}
        }
    }
    if edges == 0 {
        return Outcome::Errored(frame.fault(
            Some(clock),
            Problem::NoSamples,
            format!(
                "`{clock}` has no clean {} edge in [{start}, {end}] to check",
                edge_name(direction)
            ),
        ));
    }
    findings.finish(frame, &measured, Vec::new())
}
