//! The `activity` check. Every number it decides on is that of
//! [`crate::activity::summarize`], which `wq activity` prints.

use super::*;
use crate::activity::{summarize, Summary};
use crate::model::{Transition, VarKind};

pub(super) fn validate(id: &str, check: &Check) -> Result<(), ManifestError> {
    let Check::Activity {
        min_changes,
        max_changes,
        max_zero_width,
        min_known_toggles,
        max_known_toggles,
        min_distinct_values,
        min_bit_rising,
        min_bit_falling,
        max_x_dwell,
        max_z_dwell,
        ..
    } = check
    else {
        return Ok(());
    };
    let named = [
        min_changes,
        max_changes,
        max_zero_width,
        min_known_toggles,
        max_known_toggles,
        min_distinct_values,
        min_bit_rising,
        min_bit_falling,
        max_x_dwell,
        max_z_dwell,
    ]
    .iter()
    .any(|bound| bound.is_some());
    if !named {
        return Err(invalid(format!(
            "assertion `{id}`: `activity` names at least one bound"
        )));
    }
    for (low, high, low_name, high_name) in [
        (min_changes, max_changes, "min_changes", "max_changes"),
        (
            min_known_toggles,
            max_known_toggles,
            "min_known_toggles",
            "max_known_toggles",
        ),
    ] {
        if low.is_some() && high.is_some() {
            bounds(id, *low, *high, low_name, high_name)?;
        }
    }
    Ok(())
}

fn count(value: u64) -> Sample {
    Sample::Count(usize::try_from(value).unwrap_or(usize::MAX))
}

/// What a counterexample shows of the signal.
#[derive(Clone, Copy)]
enum Evidence {
    /// The whole window of the check: what is missing from it.
    Window,
    /// The changes, from the first to the last.
    Changes,
    /// The first zero-width change.
    ZeroWidth,
    /// The first stretch of time a bit spends in a state.
    Stretch(usize, Logic),
}

/// One violated bound.
struct Finding {
    reason: Violation,
    bit: Option<usize>,
    expected: u64,
    actual: u64,
    evidence: Evidence,
}

/// The signal of one `activity` check over its window.
struct Measured<'a> {
    name: &'a str,
    changes: &'a [Transition],
    start: u64,
    end: u64,
}

impl Measured<'_> {
    /// The window a counterexample shows, and the tick it is at. A change or
    /// a stretch the evidence names exists whenever its bound is violated.
    fn locate(&self, evidence: Evidence, summary: &Summary) -> (Option<u64>, u64, u64) {
        let found = match evidence {
            Evidence::Window => None,
            Evidence::Changes => summary.first_change.zip(summary.last_change),
            Evidence::ZeroWidth => summary.first_zero_width.map(|at| (at, at)),
            Evidence::Stretch(bit, state) => self.stretch(bit, state),
        };
        match found {
            Some((from, to)) => (Some(from), from, to),
            None => (None, self.start, self.end),
        }
    }

    /// The first stretch of the window, of some duration, that `bit` spends
    /// in `state`. A bit without a value is `x`, as `summarize` counts it.
    fn stretch(&self, bit: usize, state: Logic) -> Option<(u64, u64)> {
        let holds = |value: Option<&Value>| {
            let digit = match value {
                Some(Value::Scalar(logic)) => Some(*logic),
                Some(Value::Vector(bits)) => bits.bit(bit),
                Some(Value::Real(_)) | None => None,
            };
            digit.unwrap_or(Logic::X) == state
        };
        let first = self
            .changes
            .partition_point(|change| change.time <= self.start);
        let last = self
            .changes
            .partition_point(|change| change.time <= self.end);
        let mut value = first.checked_sub(1).map(|at| &self.changes[at].value);
        let mut since = self.start;
        let mut open = None;
        for change in effective_changes(&self.changes[first..last]) {
            if change.time > since {
                if holds(value) {
                    open.get_or_insert(since);
                } else if let Some(from) = open {
                    return Some((from, since));
                }
            }
            value = Some(&change.value);
            since = change.time;
        }
        if self.end > since && holds(value) {
            return Some((open.unwrap_or(since), self.end));
        }
        open.map(|from| (from, since))
    }

    /// The value in force before `from`, then every write up to `to` that
    /// differs from the one before it, those replaced at their own tick
    /// included: the first `max_events`, and whether there are more.
    fn slice(&self, from: u64, to: u64, max_events: usize) -> (Vec<Event>, bool) {
        let first = self.changes.partition_point(|change| change.time < from);
        let last = self.changes.partition_point(|change| change.time <= to);
        let held = first.checked_sub(1).map(|at| &self.changes[at].value);
        let mut current = held;
        let writes = self.changes[first..last].iter().filter_map(|change| {
            let differs = current != Some(&change.value);
            current = Some(&change.value);
            differs.then_some((change.time, &change.value))
        });
        let mut events = held.map(|value| (from, value)).into_iter().chain(writes);
        let samples = events
            .by_ref()
            .take(max_events)
            .map(|(tick, value)| Event {
                at: Time::Tick(tick),
                signal: self.name.to_owned(),
                value: logic_text(value),
            })
            .collect();
        (samples, events.next().is_some())
    }
}

/// Calls `record` for each violated bound: those of the signal first, then
/// those of each bit from the least significant.
fn findings(check: &Check, summary: &Summary, mut record: impl FnMut(Finding)) {
    let Check::Activity {
        min_changes,
        max_changes,
        max_zero_width,
        min_known_toggles,
        max_known_toggles,
        min_distinct_values,
        min_bit_rising,
        min_bit_falling,
        max_x_dwell,
        max_z_dwell,
        ..
    } = check
    else {
        return;
    };
    // Only a minimum shows the whole window: it is missed below its bound,
    // every other bound above.
    let mut hold = |bound: &Option<u64>, actual: u64, reason, bit, evidence| {
        let minimum = matches!(evidence, Evidence::Window);
        let violated = |&expected: &u64| {
            if minimum {
                actual < expected
            } else {
                actual > expected
            }
        };
        if let Some(expected) = bound.filter(violated) {
            record(Finding {
                reason,
                bit,
                expected,
                actual,
                evidence,
            });
        }
    };
    let (changes, toggles) = (summary.changes, summary.known_toggles);
    let distinct = summary.distinct_values as u64;
    for (bound, actual, reason, evidence) in [
        (
            min_changes,
            changes,
            Violation::TooFewChanges,
            Evidence::Window,
        ),
        (
            max_changes,
            changes,
            Violation::TooManyChanges,
            Evidence::Changes,
        ),
        (
            max_zero_width,
            summary.zero_width,
            Violation::TooManyZeroWidth,
            Evidence::ZeroWidth,
        ),
        (
            min_known_toggles,
            toggles,
            Violation::TooFewToggles,
            Evidence::Window,
        ),
        (
            max_known_toggles,
            toggles,
            Violation::TooManyToggles,
            Evidence::Changes,
        ),
        (
            min_distinct_values,
            distinct,
            Violation::TooFewDistinctValues,
            Evidence::Window,
        ),
    ] {
        hold(bound, actual, reason, None, evidence);
    }
    for (bit, activity) in summary.bits.iter().enumerate() {
        let [_, _, x, z] = activity.dwell;
        for (bound, actual, reason, evidence) in [
            (
                min_bit_rising,
                activity.rising,
                Violation::TooFewBitRises,
                Evidence::Window,
            ),
            (
                min_bit_falling,
                activity.falling,
                Violation::TooFewBitFalls,
                Evidence::Window,
            ),
            (
                max_x_dwell,
                x,
                Violation::XDwellTooLong,
                Evidence::Stretch(bit, Logic::X),
            ),
            (
                max_z_dwell,
                z,
                Violation::ZDwellTooLong,
                Evidence::Stretch(bit, Logic::Z),
            ),
        ] {
            hold(bound, actual, reason, Some(bit), evidence);
        }
    }
}

pub(super) fn activity(frame: &Frame, trace: &model::Trace, check: &Check) -> Outcome {
    let Check::Activity {
        signal,
        start,
        end,
        min_distinct_values,
        ..
    } = check
    else {
        return misrouted(frame);
    };
    let resolved = digital_signal(frame, trace, signal).and_then(|declaration| {
        if declaration.kind == VarKind::Event {
            return Err(frame.fault(
                Some(signal),
                Problem::Unsupported,
                format!("`{signal}` is an event, which holds no logic value"),
            ));
        }
        let window = vcd_window(frame, trace, signal, *start, *end)?;
        Ok((declaration, window))
    });
    let (declaration, (start, end)) = match resolved {
        Ok(resolved) => resolved,
        Err(fault) => return Outcome::Errored(fault),
    };
    let measured = Measured {
        name: signal,
        changes: trace.transitions(declaration.signal).unwrap_or_default(),
        start,
        end,
    };
    // Counting up to the bound decides it: a count short of it is exact.
    let max_distinct =
        min_distinct_values.map_or(0, |bound| usize::try_from(bound).unwrap_or(usize::MAX));
    let summary = match summarize(
        measured.changes,
        declaration.width,
        start,
        end,
        max_distinct,
    ) {
        Ok(summary) => summary,
        Err(reversed) => {
            return Outcome::Errored(frame.fault(Some(signal), Problem::InvalidWindow, reversed))
        }
    };
    let mut failures = frame.failures();
    findings(check, &summary, |finding| {
        failures.record(|| {
            let (at, from, to) = measured.locate(finding.evidence, &summary);
            let mut failure = frame.failure(signal, finding.reason);
            failure.bit = finding.bit;
            failure.at = at.map(Time::Tick);
            failure.expected = Some(count(finding.expected));
            failure.actual = Some(count(finding.actual));
            failure.window = Some(Window {
                start: Time::Tick(from),
                end: Time::Tick(to),
            });
            let (samples, truncated) = measured.slice(from, to, frame.limits.events);
            failure.samples = samples;
            failure.truncated = truncated;
            failure
        });
    });
    failures.finish()
}
