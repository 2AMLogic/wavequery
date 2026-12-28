//! Clock edges of a VCD signal, and the values signals hold at them.
//!
//! An edge is a change of the clock between the final values of successive
//! ticks, to `1` (rising) or to `0` (falling). Several writes at one tick
//! are one change at most, and the first tick the clock is written is not an
//! edge. A change from `0` to `1` or from `1` to `0` is clean. A change to
//! `0` or `1` from `x` or `z` is listed but not clean. A change to `x` or `z`
//! is not an edge.

use crate::analog::Edge;
use crate::model::{Logic, SignalId, Trace, Transition, Value};
use serde::Serialize;
use std::fmt;

/// One edge of a clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockEdge {
    pub time: u64,
    /// [`Edge::Rising`] or [`Edge::Falling`], never [`Edge::Either`].
    pub direction: Edge,
    /// Whether the clock was `0` or `1` before the edge, not `x` or `z`.
    pub clean: bool,
}

/// Which value a signal has at an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// The value in force just before the tick of the edge: what a register
    /// captures when its data changes on that same tick.
    Before,
    /// The value once every write at that tick has been applied.
    After,
}

#[derive(Debug, PartialEq)]
pub struct Row<'a> {
    pub edge: ClockEdge,
    /// One value for each signal, in the order asked for. `None` before the
    /// signal's first value.
    pub values: Vec<Option<&'a Value>>,
}

#[derive(Debug, PartialEq)]
pub struct Table<'a> {
    pub rows: Vec<Row<'a>>,
    /// True exactly when the window holds an edge beyond the limit.
    pub truncated: bool,
}

/// The final write at each tick of a single signal's timeline.
pub(crate) fn effective_changes(changes: &[Transition]) -> impl Iterator<Item = &Transition> {
    changes
        .chunk_by(|a, b| a.time == b.time)
        .filter_map(|writes| writes.last())
}

/// The edges of a one-bit `clock` in the direction `edge` with a tick in
/// `[start, end]`, in time order. The clock's value from before `start`
/// decides whether there is an edge at `start`.
pub fn clock_edges(
    trace: &Trace,
    clock: SignalId,
    edge: Edge,
    start: u64,
    end: u64,
) -> impl Iterator<Item = ClockEdge> + '_ {
    let writes = trace.transitions(clock).unwrap_or_default();
    // The last write before the window is already final.
    let first = writes
        .partition_point(|write| write.time < start)
        .saturating_sub(1);
    let mut changes = effective_changes(&writes[first..]);
    let mut before = changes.next();
    changes
        .take_while(move |after| after.time <= end)
        .filter_map(move |after| {
            let previous = before.replace(after)?;
            let direction = match after.value {
                Value::Scalar(Logic::One) => Edge::Rising,
                Value::Scalar(Logic::Zero) => Edge::Falling,
                _ => return None,
            };
            let wanted = edge == Edge::Either || edge == direction;
            (after.time >= start && previous.value != after.value && wanted).then_some(ClockEdge {
                time: after.time,
                direction,
                clean: matches!(previous.value, Value::Scalar(Logic::Zero | Logic::One)),
            })
        })
}

/// The value of `signal` at the tick `time` under `reading`.
pub fn value_at_edge(
    trace: &Trace,
    signal: SignalId,
    time: u64,
    reading: Reading,
) -> Option<&Value> {
    match reading {
        Reading::Before => trace.value_at(signal, time.checked_sub(1)?),
        Reading::After => trace.value_at(signal, time),
    }
}

/// The values of `signals` at the first `max_rows` edges of `clock` that
/// [`clock_edges`] finds.
#[allow(clippy::too_many_arguments)]
pub fn sample<'a>(
    trace: &'a Trace,
    clock: SignalId,
    signals: &[SignalId],
    edge: Edge,
    reading: Reading,
    start: u64,
    end: u64,
    max_rows: usize,
) -> Table<'a> {
    let mut edges = clock_edges(trace, clock, edge, start, end);
    let rows = edges
        .by_ref()
        .take(max_rows)
        .map(|edge| Row {
            edge,
            values: signals
                .iter()
                .map(|&signal| value_at_edge(trace, signal, edge.time, reading))
                .collect(),
        })
        .collect();
    Table {
        rows,
        truncated: edges.next().is_some(),
    }
}

/// The most samples [`real_samples`] gathers, so a spectrum over them stays
/// bounded however long the window is.
pub const MAX_REAL_SAMPLES: usize = crate::spectrum::MAX_POINTS;

/// Why the samples of a word on a clock are not a real signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleError {
    /// The signal holds no value yet, or a value with an `x` or `z` digit,
    /// at this tick.
    Unknown(u64),
    /// A tick from 2^53 up, which has no exact floating-point time.
    InexactTick(u64),
    /// More than [`MAX_REAL_SAMPLES`] edges lie in the window.
    TooManySamples,
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(at) => write!(f, "has no known value at tick {at}"),
            Self::InexactTick(at) => {
                write!(f, "tick {at} cannot be represented exactly as a time")
            }
            Self::TooManySamples => write!(
                f,
                "the window holds more than {MAX_REAL_SAMPLES} clock edges"
            ),
        }
    }
}

impl std::error::Error for SampleError {}

/// A sampled value as a number. A vector is its digits, most significant
/// first: an unsigned one is the binary number they spell, a signed one the
/// two's complement number, whatever the declared range. A one-bit value is
/// `0` or `1`, and a real value is itself. `None` when a digit is `x` or `z`.
pub fn real_value(value: &Value, signed: bool) -> Option<f64> {
    match value {
        Value::Real(real) => Some(*real),
        Value::Scalar(logic) => Some(match logic {
            Logic::Zero => 0.0,
            Logic::One => 1.0,
            Logic::X | Logic::Z => return None,
        }),
        Value::Vector(bits) => {
            let width = bits.width();
            let negative = signed && width > 0 && bits.bit(width - 1) == Some(Logic::One);
            // A negative word is −1 less the number its complemented digits
            // spell: the sign is decoded first, so that no low bit is lost to
            // rounding the unsigned number.
            let (zero, one) = if negative { (1.0, 0.0) } else { (0.0, 1.0) };
            let mut magnitude = 0.0;
            for index in (0..width).rev() {
                magnitude = magnitude * 2.0
                    + match bits.bit(index)? {
                        Logic::Zero => zero,
                        Logic::One => one,
                        Logic::X | Logic::Z => return None,
                    };
            }
            Some(if negative {
                -1.0 - magnitude
            } else {
                magnitude
            })
        }
    }
}

/// The values of `signal` at the edges of `clock` from `start` inclusive to
/// `end` exclusive, as a real signal: the tick of each edge and its value
/// under [`real_value`]. The edges are those of [`sample`] with the same
/// arguments, read the same way.
#[allow(clippy::too_many_arguments)]
pub fn real_samples(
    trace: &Trace,
    clock: SignalId,
    signal: SignalId,
    edge: Edge,
    reading: Reading,
    start: u64,
    end: u64,
    signed: bool,
) -> Result<(Vec<f64>, Vec<f64>), SampleError> {
    let mut time = Vec::new();
    let mut value = Vec::new();
    for at in clock_edges(trace, clock, edge, start, end) {
        if at.time >= end {
            break;
        }
        if time.len() == MAX_REAL_SAMPLES {
            return Err(SampleError::TooManySamples);
        }
        let tick = at.time as f64;
        if tick as u128 != u128::from(at.time) {
            return Err(SampleError::InexactTick(at.time));
        }
        let found = value_at_edge(trace, signal, at.time, reading)
            .and_then(|value| real_value(value, signed))
            .ok_or(SampleError::Unknown(at.time))?;
        time.push(tick);
        value.push(found);
    }
    Ok((time, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_vcd;

    fn trace(changes: &str) -> (Trace, SignalId) {
        let input = format!("$var wire 1 ! clk $end $enddefinitions $end {changes}");
        let trace = parse_vcd(input.as_bytes()).unwrap();
        let clock = trace.declarations()[0].signal;
        (trace, clock)
    }

    fn word(digits: &str) -> Value {
        parse_vcd(format!("$var wire 8 ! w $end $enddefinitions $end {digits} !").as_bytes())
            .unwrap()
            .transitions(SignalId::from_index(0))
            .unwrap()[0]
            .value
            .clone()
    }

    #[test]
    fn words_are_unsigned_or_two_s_complement_numbers() {
        assert_eq!(real_value(&word("b00000111"), false), Some(7.0));
        assert_eq!(real_value(&word("b00000111"), true), Some(7.0));
        assert_eq!(real_value(&word("b11111111"), false), Some(255.0));
        assert_eq!(real_value(&word("b11111111"), true), Some(-1.0));
        assert_eq!(real_value(&word("b10000000"), false), Some(128.0));
        assert_eq!(real_value(&word("b10000000"), true), Some(-128.0));
        let wide = format!(
            "$var wire 64 ! w $end $enddefinitions $end b{}10 !",
            "1".repeat(62)
        );
        let wide = parse_vcd(wide.as_bytes()).unwrap();
        let wide = &wide.transitions(SignalId::from_index(0)).unwrap()[0].value;
        assert_eq!(real_value(wide, true), Some(-2.0));
        assert_eq!(real_value(&word("b111111x"), false), None);
        assert_eq!(real_value(&word("bz111111"), true), None);
        assert_eq!(real_value(&Value::Scalar(Logic::One), true), Some(1.0));
        assert_eq!(real_value(&Value::Scalar(Logic::Z), false), None);
        assert_eq!(real_value(&Value::Real(-2.5), true), Some(-2.5));
    }

    #[test]
    fn real_samples_read_the_word_at_each_edge_up_to_the_end() {
        // The code is first written at 10, is `x` from 20 to 25, and `11` after.
        let input = "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 2 \" code $end \
                     $enddefinitions $end #0 0! #5 1! #10 0! b01 \" #15 1! b10 \" #20 0! bx \" \
                     #25 1! b11 \" #30 0! #35 1! #40";
        let trace = parse_vcd(input.as_bytes()).unwrap();
        let (clock, code) = (
            trace.declarations()[0].signal,
            trace.declarations()[1].signal,
        );
        let samples = |start, end| {
            real_samples(
                &trace,
                clock,
                code,
                Edge::Rising,
                Reading::Before,
                start,
                end,
                true,
            )
        };
        assert_eq!(samples(10, 20).unwrap(), (vec![15.0], vec![1.0]));
        // The edge at 35 reads `11`, which is −1 signed; the one at 5 a
        // code not written yet; the one at 25 the `x` written at 20.
        assert_eq!(samples(26, 40).unwrap(), (vec![35.0], vec![-1.0]));
        assert_eq!(samples(0, 20).unwrap_err(), SampleError::Unknown(5));
        assert_eq!(samples(10, 30).unwrap_err(), SampleError::Unknown(25));
        // The end is excluded: it is the first edge of the next period.
        assert_eq!(samples(10, 15).unwrap(), (vec![], vec![]));
        // After the tick, the edge at 25 reads the `11` written there.
        let after = real_samples(
            &trace,
            clock,
            code,
            Edge::Rising,
            Reading::After,
            15,
            30,
            false,
        )
        .unwrap();
        assert_eq!(after, (vec![15.0, 25.0], vec![2.0, 3.0]));
    }

    /// `(tick, rising, clean)` of every edge in the window.
    fn edges(changes: &str, start: u64, end: u64) -> Vec<(u64, bool, bool)> {
        let (trace, clock) = trace(changes);
        clock_edges(&trace, clock, Edge::Either, start, end)
            .map(|edge| (edge.time, edge.direction == Edge::Rising, edge.clean))
            .collect()
    }

    #[test]
    fn a_change_from_x_or_z_is_marked_and_a_change_to_one_is_no_edge() {
        assert_eq!(
            edges("#0 x! #1 1! #2 x! #3 0! #4 z! #5 1! #6 0!", 0, 9),
            [
                (1, true, false),
                (3, false, false),
                (5, true, false),
                (6, false, true)
            ]
        );
    }

    #[test]
    fn writes_at_one_tick_count_once_by_their_final_value() {
        assert_eq!(
            edges("#0 0! #1 1! 0! #2 0! 1! 0! 1!", 0, 9),
            [(2, true, true)]
        );
    }

    #[test]
    fn both_window_ends_are_included_and_the_first_write_is_no_edge() {
        let changes = "#2 1! #4 0! #6 1! #8 0!";
        assert_eq!(edges(changes, 4, 6), [(4, false, true), (6, true, true)]);
        assert_eq!(edges(changes, 0, 3), []);
        assert_eq!(edges(changes, 5, 5), []);
        assert_eq!(edges(changes, 9, 9), []);
        assert_eq!(edges("", 0, 9), []);
    }
}
