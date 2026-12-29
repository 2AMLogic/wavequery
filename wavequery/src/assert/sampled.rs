//! Real operands, coordinates and bounded evidence shared by sampled checks.

use super::*;
use crate::sample::{real_samples, RealSampleError};
use std::borrow::Cow;

/// A trace that supplies sampled signals.
#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Vcd(&'a model::Trace),
    Raw(&'a Plot),
}

/// A coordinate of an analog measurement: a whole tick of a VCD trace is
/// written as one.
pub(super) fn coordinate(vcd: bool, at: f64) -> Time {
    if vcd && at >= 0.0 && at.fract() == 0.0 && at < u64::MAX as f64 {
        Time::Tick(at as u64)
    } else {
        Time::Real(at)
    }
}

/// One real signal of a trace.
pub(super) struct Operand<'a> {
    pub(super) name: String,
    time: Cow<'a, [f64]>,
    value: Cow<'a, [f64]>,
}

impl<'a> Operand<'a> {
    pub(super) fn load(frame: &Frame, input: Input<'a>, name: &str) -> Result<Self, Fault> {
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
                let (time, value) = real_samples(changes).map_err(|error| {
                    let message = match error {
                        RealSampleError::Precision { index, tick } => format!(
                            "sample {index} of `{name}` at tick {tick} cannot be represented exactly"
                        ),
                        RealSampleError::NotReal { index } => {
                            format!("sample {index} of `{name}` is not a real number")
                        }
                    };
                    frame.fault(Some(name), Problem::InvalidWaveform, message)
                })?;
                (Cow::Owned(time), Cow::Owned(value))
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
                (Cow::Borrowed(real.time), Cow::Borrowed(real.operands[0].1))
            }
        };
        Ok(Self {
            name: name.to_owned(),
            time,
            value,
        })
    }

    pub(super) fn waveform(&self, frame: &Frame) -> Result<Waveform<'_>, Fault> {
        Waveform::new(&self.time, &self.value)
            .map_err(|error| measurement_fault(frame, &self.name, error))
    }
}

/// A declaration whose values the reader holds.
pub(super) fn vcd_declaration<'a>(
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

/// The values of every operand at the two ends of the window, interpolated
/// when between samples, and the samples between them. The ends are kept
/// first when `max_events` cuts the slice.
pub(super) fn real_slice(
    frame: &Frame,
    operands: &[Operand<'_>],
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

pub(super) fn integral(frame: &Frame, input: Input<'_>, check: &Check) -> Result<Outcome, Fault> {
    let Check::Integral {
        signal,
        times,
        quantity,
        negate,
        start,
        end,
        min,
        max,
    } = check
    else {
        return Ok(misrouted(frame));
    };
    let operands = std::iter::once(signal)
        .chain(times)
        .map(|name| Operand::load(frame, input, name))
        .collect::<Result<Vec<_>, _>>()?;
    let wave = operands[0].waveform(frame)?;
    let factor = operands
        .get(1)
        .map(|operand| operand.waveform(frame))
        .transpose()?;
    let result = wave
        .integrate(
            factor.as_ref(),
            start.map(TimeBound::Binary),
            end.map(TimeBound::Binary),
            *negate,
        )
        .map_err(|err| measurement_fault(frame, signal, err))?;
    let value = match quantity {
        IntegralQuantity::Integral => result.integral,
        IntegralQuantity::Average => result.average,
    };
    let violation = min
        .filter(|&min| value < exact(min))
        .map(|bound| (Violation::BelowMin, bound))
        .or_else(|| {
            max.filter(|&max| value > exact(max))
                .map(|bound| (Violation::AboveMax, bound))
        });
    let Some((reason, bound)) = violation else {
        return Ok(Outcome::Pass);
    };
    Ok(frame.one_failure(|| {
        let vcd = matches!(input, Input::Vcd(_));
        let mut failure = frame.failure(signal, reason);
        failure.integration = Some(Box::new(IntegratedSignal {
            times: times.clone(),
            negate: *negate,
            quantity: *quantity,
        }));
        failure.actual = Some(Sample::Real(nearest(&value)));
        failure.expected = Some(Sample::Real(bound));
        failure.window = Some(Window {
            start: coordinate(vcd, result.start),
            end: coordinate(vcd, result.end),
        });
        (failure.samples, failure.truncated) = real_slice(
            frame,
            &operands,
            vcd,
            (result.start, result.end),
            frame.limits.events,
        );
        failure
    }))
}
