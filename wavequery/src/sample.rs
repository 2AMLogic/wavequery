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

/// Whether a logic value has no `x` or `z` bit.
pub fn is_known(value: &Value) -> bool {
    match value {
        Value::Scalar(logic) => matches!(logic, Logic::Zero | Logic::One),
        Value::Vector(bits) => {
            (0..bits.width()).all(|index| matches!(bits.bit(index), Some(Logic::Zero | Logic::One)))
        }
        Value::Real(_) | Value::String(_) => false,
    }
}

/// The data around one clean clock edge, the input of a setup and hold
/// measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeMargin<'a> {
    /// The tick of the edge.
    pub time: u64,
    /// The last change of the data at or before the edge: its tick and the
    /// value held since. `None` before the data is first written.
    pub since: Option<(u64, &'a Value)>,
    /// The first change of the data after the edge.
    pub next: Option<u64>,
}

impl EdgeMargin<'_> {
    /// Whether the data holds a value without `x` or `z` at the edge.
    pub fn is_known(&self) -> bool {
        self.since.is_some_and(|(_, value)| is_known(value))
    }

    /// Ticks from the last data change to the edge; `None` when the data is
    /// not known at the edge.
    pub fn setup(&self) -> Option<u64> {
        let (tick, _) = self.since.filter(|_| self.is_known())?;
        Some(self.time - tick)
    }

    /// Ticks from the edge to the next data change, zero when the data
    /// changes at the edge; `None` when the data is not known at the edge or
    /// never changes again.
    pub fn hold(&self) -> Option<u64> {
        let (tick, _) = self.since.filter(|_| self.is_known())?;
        // A change at the tick of the edge is also the next change.
        if tick == self.time {
            Some(0)
        } else {
            self.next.map(|next| next - self.time)
        }
    }
}

/// The data around each clean edge of a one-bit `clock` in the direction
/// `edge` with a tick in `[start, end]`, in time order. A data change is its
/// first write or a change of its final value at a tick. `wq margin` and the
/// `margin` check of [`crate::assert`] both measure from these.
pub fn edge_margins(
    trace: &Trace,
    clock: SignalId,
    data: SignalId,
    edge: Edge,
    start: u64,
    end: u64,
) -> impl Iterator<Item = EdgeMargin<'_>> {
    let mut held = None;
    let mut changes =
        effective_changes(trace.transitions(data).unwrap_or_default()).filter_map(move |change| {
            let changed = held.is_none_or(|value| value != &change.value);
            held = Some(&change.value);
            changed.then_some((change.time, &change.value))
        });
    let mut since = None;
    let mut next = changes.next();
    clock_edges(trace, clock, edge, start, end)
        .filter(|edge| edge.clean)
        .map(move |edge| {
            while next.is_some_and(|(tick, _)| tick <= edge.time) {
                since = next;
                next = changes.next();
            }
            EdgeMargin {
                time: edge.time,
                since,
                next: next.map(|(tick, _)| tick),
            }
        })
}

/// Why the changes of a real variable are not samples a measurement can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealSampleError {
    /// The tick of this change is not a whole number as `f64`.
    Precision { index: usize, tick: u64 },
    /// This change does not write a real number.
    NotReal { index: usize },
}

/// The samples of a real variable from its `changes`: the ticks and values,
/// which [`Waveform::new`](crate::analog::Waveform::new) then validates.
pub fn real_samples(changes: &[Transition]) -> Result<(Vec<f64>, Vec<f64>), RealSampleError> {
    let mut time = Vec::with_capacity(changes.len());
    let mut value = Vec::with_capacity(changes.len());
    for (index, change) in changes.iter().enumerate() {
        let Value::Real(real) = change.value else {
            return Err(RealSampleError::NotReal { index });
        };
        let tick = change.time as f64;
        if tick as u128 != u128::from(change.time) {
            return Err(RealSampleError::Precision {
                index,
                tick: change.time,
            });
        }
        time.push(tick);
        value.push(real);
    }
    Ok((time, value))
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

/// The most samples [`clocked_samples`] gathers, so a spectrum over them stays
/// bounded however long the window is.
pub const MAX_REAL_SAMPLES: usize = crate::spectrum::MAX_POINTS;

/// Why the samples of a word on a clock are not a real signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleError {
    /// The signal holds a string, a value with an `x` or `z` digit, or no
    /// value yet at this tick.
    Unknown(u64),
    /// A tick that has no exact floating-point time.
    InexactTick(u64),
    /// The word at this tick is outside the precision or range of a finite
    /// floating-point number.
    InexactWord(u64),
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
            Self::InexactWord(at) => write!(
                f,
                "the word at tick {at} cannot be represented exactly as a number"
            ),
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
/// `0` or `1` unsigned and `0` or `−1` signed, and a real value is itself.
/// `None` for a string, an `x` or `z` digit, or a number outside exact `f64`
/// representation.
pub fn real_value(value: &Value, signed: bool) -> Option<f64> {
    number(value, signed).ok()
}

/// Why [`real_value`] has no number for a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoNumber {
    Unknown,
    Inexact,
}

fn number(value: &Value, signed: bool) -> Result<f64, NoNumber> {
    match value {
        Value::Real(real) => Ok(*real),
        Value::String(_) => Err(NoNumber::Unknown),
        Value::Scalar(logic) => match logic {
            Logic::Zero => Ok(0.0),
            Logic::One => Ok(if signed { -1.0 } else { 1.0 }),
            Logic::X | Logic::Z => Err(NoNumber::Unknown),
        },
        Value::Vector(bits) => {
            let width = bits.width();
            // Only the stored digits are walked: the rest repeat one digit,
            // which is never a one.
            let (stored, extension) = bits.stored();
            if (stored < width && extension != Logic::Zero)
                || (0..stored)
                    .any(|index| !matches!(bits.bit(index), Some(Logic::Zero | Logic::One)))
            {
                return Err(NoNumber::Unknown);
            }
            let negative = signed && width > 0 && bits.bit(width - 1) == Some(Logic::One);
            // The magnitude of a negative two's complement word keeps its
            // low bits through the first one and inverts every bit above it.
            let mut invert = false;
            // A negative word has a one at the top, so all of it is stored.
            let mut set_bits = (0..stored).filter(|&index| {
                let bit = bits.bit(index) == Some(Logic::One);
                let set = bit ^ invert;
                invert |= negative && bit;
                set
            });
            let Some(lowest) = set_bits.next() else {
                return Ok(0.0);
            };
            let mut significand = 1_u64;
            let max_exp = f64::MAX_EXP as usize;
            if lowest >= max_exp {
                return Err(NoNumber::Inexact);
            }
            for index in set_bits {
                let digit = index - lowest;
                if index >= max_exp || digit >= f64::MANTISSA_DIGITS as usize {
                    return Err(NoNumber::Inexact);
                }
                significand |= 1 << digit;
            }
            let magnitude = significand as f64 * 2.0_f64.powi(lowest as i32);
            Ok(if negative { -magnitude } else { magnitude })
        }
    }
}

/// The time and number of `signal` at the edge at tick `at`.
fn real_sample(
    trace: &Trace,
    signal: SignalId,
    at: u64,
    reading: Reading,
    signed: bool,
) -> Result<(f64, f64), SampleError> {
    let tick = at as f64;
    if tick as u128 != u128::from(at) {
        return Err(SampleError::InexactTick(at));
    }
    let value = value_at_edge(trace, signal, at, reading).ok_or(SampleError::Unknown(at))?;
    match number(value, signed) {
        Ok(found) => Ok((tick, found)),
        Err(NoNumber::Unknown) => Err(SampleError::Unknown(at)),
        Err(NoNumber::Inexact) => Err(SampleError::InexactWord(at)),
    }
}

/// The samples that [`clocked_samples`] would give at the last edge before
/// `start` and at the first edge from the exclusive `end` on, if supplied.
/// These let a resampler interpolate up to the ends of a window. An entry
/// is `None` when there is no such edge, and the error when that edge has no
/// exact sample, for a caller whose window needs it.
#[allow(clippy::too_many_arguments)]
pub fn neighbouring_samples(
    trace: &Trace,
    clock: SignalId,
    signal: SignalId,
    edge: Edge,
    reading: Reading,
    start: u64,
    end: Option<u64>,
    signed: bool,
) -> [Option<Result<(f64, f64), SampleError>>; 2] {
    let before = start
        .checked_sub(1)
        .and_then(|last| clock_edges(trace, clock, edge, 0, last).last());
    let after = end.and_then(|end| clock_edges(trace, clock, edge, end, trace.end_time).next());
    [before, after].map(|at| at.map(|at| real_sample(trace, signal, at.time, reading, signed)))
}

/// The values of `signal` at the edges of `clock` from `start` inclusive to
/// `end` exclusive, or through the capture's last tick when `end` is `None`.
/// Returns each edge tick and its value under [`real_value`], using the
/// edge selection and reading rules of [`sample`].
#[allow(clippy::too_many_arguments)]
pub fn clocked_samples(
    trace: &Trace,
    clock: SignalId,
    signal: SignalId,
    edge: Edge,
    reading: Reading,
    start: u64,
    end: Option<u64>,
    signed: bool,
) -> Result<(Vec<f64>, Vec<f64>), SampleError> {
    let mut time = Vec::new();
    let mut value = Vec::new();
    let edges = clock_edges(trace, clock, edge, start, end.unwrap_or(trace.end_time));
    for at in edges.take_while(|at| end.is_none_or(|end| at.time < end)) {
        if time.len() == MAX_REAL_SAMPLES {
            return Err(SampleError::TooManySamples);
        }
        let (tick, found) = real_sample(trace, signal, at.time, reading, signed)?;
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
    fn real_value_refuses_strings_with_numeric_text() {
        let string = Value::String(crate::model::StringValue::new(b"123"));
        assert_eq!(real_value(&string, false), None);
        assert_eq!(real_value(&string, true), None);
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
        // One bit is its own sign.
        assert_eq!(real_value(&Value::Scalar(Logic::One), true), Some(-1.0));
        assert_eq!(real_value(&Value::Scalar(Logic::One), false), Some(1.0));
        // A word with more than 53 significant digits has no exact number.
        let long = format!("b1{}1", "0".repeat(59));
        let long = format!("$var wire 64 ! w $end $enddefinitions $end {long} !");
        let long = parse_vcd(long.as_bytes()).unwrap();
        let long = &long.transitions(SignalId::from_index(0)).unwrap()[0].value;
        assert_eq!(real_value(long, false), None);
        assert_eq!(real_value(&Value::Scalar(Logic::Z), false), None);
        assert_eq!(real_value(&Value::Real(-2.5), true), Some(-2.5));
    }

    #[test]
    fn wide_words_use_the_full_finite_floating_point_range() {
        let number = |digits: String, signed| {
            let vcd = format!(
                "$var wire {} ! w $end $enddefinitions $end b{digits} !",
                digits.len()
            );
            let trace = parse_vcd(vcd.as_bytes()).unwrap();
            real_value(
                &trace.transitions(SignalId::from_index(0)).unwrap()[0].value,
                signed,
            )
        };
        let signed_min = format!("1{}", "0".repeat(129));
        assert_eq!(number(signed_min, true), Some(-2.0_f64.powi(129)));
        let negative = format!("11{}", "0".repeat(128));
        assert_eq!(number(negative, true), Some(-2.0_f64.powi(128)));
        let largest = format!("{}{}", "1".repeat(53), "0".repeat(971));
        assert_eq!(number(largest, false), Some(f64::MAX));
        let overflow = format!("1{}", "0".repeat(1024));
        assert_eq!(number(overflow, false), None);
    }

    #[test]
    fn clocked_samples_read_the_word_at_each_edge_up_to_the_end() {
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
            clocked_samples(
                &trace,
                clock,
                code,
                Edge::Rising,
                Reading::Before,
                start,
                Some(end),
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
        let after = clocked_samples(
            &trace,
            clock,
            code,
            Edge::Rising,
            Reading::After,
            15,
            Some(30),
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

    #[test]
    fn implicit_padding_is_not_walked() {
        // A walk of the declared width would never finish.
        let number_of = |digits: &[u8], signed| {
            let bits = crate::model::PackedVector::parse(digits, 1 << 60).unwrap();
            real_value(&Value::Vector(bits), signed)
        };
        for signed in [false, true] {
            assert_eq!(number_of(b"101", signed), Some(5.0));
            assert_eq!(number_of(b"0", signed), Some(0.0));
            assert_eq!(number_of(b"x", signed), None);
            assert_eq!(number_of(b"z01", signed), None);
        }
    }
}
