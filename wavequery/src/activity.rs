//! Switching activity of a logic signal over a closed window of ticks: how
//! many times its value changed and when, and how long each bit sat at `0`,
//! `1`, `x` and `z`. One pass over the timeline, whatever the number of
//! changes, holding a fixed amount of state per bit and at most the capacity
//! of distinct values.
//!
//! A value is in force from its write until the next one that differs: a
//! repeated value is inert. The first write of a signal initialises it and is
//! no change; time before it is `x`. Writes at one tick count in the order
//! the reader exposes them, so a value another write replaces at the same
//! tick is a **zero-width** change. The value in force just before the window
//! classifies a write at its start; no time before the window is measured.

use crate::model::{Logic, PackedVector, Transition, Value};
use std::collections::HashSet;
use std::fmt;

/// The most distinct values one signal counts unless told otherwise.
pub const DEFAULT_MAX_DISTINCT: usize = 1024;

/// A window whose `start` is after its `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReversedWindow {
    pub start: u64,
    pub end: u64,
}

impl fmt::Display for ReversedWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { start, end } = self;
        write!(f, "the window starts at {start}, after its end at {end}")
    }
}

impl std::error::Error for ReversedWindow {}

/// Why a bit-activity summary could not be computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    ReversedWindow(ReversedWindow),
    UnsupportedSignal,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReversedWindow(window) => window.fmt(f),
            Self::UnsupportedSignal => f.write_str("activity requires a signal with logic bits"),
        }
    }
}

impl std::error::Error for Error {}

/// What one bit did over the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitActivity {
    /// Changes from `0` to `1`.
    pub rising: u64,
    /// Changes from `1` to `0`.
    pub falling: u64,
    /// Elapsed ticks at `0`, `1`, `x` and `z`, in that order. They sum to the
    /// duration of the window; a bit the signal has no value for yet is `x`.
    pub dwell: [u64; 4],
}

impl BitActivity {
    const NOTHING: Self = Self {
        rising: 0,
        falling: 0,
        dwell: [0; 4],
    };
}

/// What one signal did over the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Changes of its value inside the window, zero-width ones included.
    pub changes: u64,
    /// The changes whose value another change at the same tick replaced.
    pub zero_width: u64,
    /// The tick of the first zero-width change; `None` without any.
    pub first_zero_width: Option<u64>,
    /// The ticks of the first and the last change; `None` without any.
    pub first_change: Option<u64>,
    pub last_change: Option<u64>,
    /// The rising and falling edges of every bit, summed.
    pub known_toggles: u64,
    /// The distinct values held or written inside the window, counted up to
    /// `max_distinct`: a lower bound once `distinct_values_lower_bound` is
    /// set. The other measurements stay exact.
    pub distinct_values: usize,
    pub distinct_values_lower_bound: bool,
    /// One per bit, least significant first.
    pub bits: Vec<BitActivity>,
}

/// Summarises the timeline `changes` of a signal `width` bits wide over the
/// closed window `[start, end]`, counting at most `max_distinct` distinct
/// values. Every change inside the window counts, at `start` and `end` too;
/// dwell is elapsed time, so a window without duration has none. A `start`
/// after `end` gives [`Error::ReversedWindow`]. A zero-width or string signal
/// gives [`Error::UnsupportedSignal`].
///
/// ```
/// use wavequery::activity::summarize;
/// use wavequery::parse_vcd;
///
/// let trace = parse_vcd(
///     &b"$var wire 2 ! bus $end $enddefinitions $end b00 ! #5 b01 ! b00 ! b10 ! \
///        #7 bxz ! #10 b11 !"[..],
/// )
/// .unwrap();
/// let signal = trace.declarations()[0].signal;
/// let summary = summarize(trace.transitions(signal).unwrap(), 2, 2, 10, 1024).unwrap();
/// assert_eq!(summary.changes, 5);
/// assert_eq!((summary.first_change, summary.last_change), (Some(5), Some(10)));
/// assert_eq!(summary.bits[1].dwell, [3, 2, 3, 0]);
/// assert_eq!(summary.bits[0].dwell, [5, 0, 0, 3]);
/// ```
pub fn summarize(
    changes: &[Transition],
    width: usize,
    start: u64,
    end: u64,
    max_distinct: usize,
) -> Result<Summary, Error> {
    if start > end {
        return Err(Error::ReversedWindow(ReversedWindow { start, end }));
    }
    if width == 0
        || changes
            .first()
            .is_some_and(|change| matches!(change.value, Value::String(_)))
    {
        return Err(Error::UnsupportedSignal);
    }
    let mut bits = vec![BitActivity::NOTHING; width];
    let mut distinct = Distinct {
        seen: HashSet::new(),
        capacity: max_distinct,
        exceeded: false,
    };
    let (mut count, mut zero_width) = (0, 0);
    let mut first_zero_width = None;
    let (mut first_change, mut last_change) = (None, None);
    // The value in force and the tick it has held from, which the start of
    // the window clamps. A change put it there, rather than the window or
    // the first write, when `by_change` is set.
    let first = changes.partition_point(|change| change.time < start);
    let mut current: Option<&Value> = first.checked_sub(1).map(|at| &changes[at].value);
    let mut since = start;
    let mut by_change = false;
    for change in &changes[first..] {
        if change.time > end {
            break;
        }
        // A repeated value changes nothing and starts no new stretch of time.
        if current.is_some_and(|value| value == &change.value) {
            continue;
        }
        let at = change.time;
        // The stretch of the value in force ends here. One that lasted was
        // held in the window; one replaced at the start was only the baseline.
        dwell(&mut bits, current, at - since);
        if since < at {
            distinct.insert(current, width);
        }
        // The first write initialises the signal, without a change; every
        // later one is a change, and every value written inside is observed.
        if let Some(value) = current {
            count += 1;
            if by_change && since == at {
                zero_width += 1;
                first_zero_width.get_or_insert(at);
            }
            first_change.get_or_insert(at);
            last_change = Some(at);
            edges(&mut bits, value, &change.value);
        }
        distinct.insert(Some(&change.value), width);
        by_change = current.is_some();
        current = Some(&change.value);
        since = at;
    }
    dwell(&mut bits, current, end - since);
    distinct.insert(current, width);
    Ok(Summary {
        changes: count,
        zero_width,
        first_zero_width,
        first_change,
        last_change,
        known_toggles: bits.iter().map(|bit| bit.rising + bit.falling).sum(),
        distinct_values: distinct.seen.len(),
        distinct_values_lower_bound: distinct.exceeded,
        bits,
    })
}

/// The digit of `bit`, counting from the right; `None` for a bit the value
/// does not have, which includes a signal not written yet.
pub(crate) fn digit(value: Option<&Value>, bit: usize) -> Option<Logic> {
    match value {
        None => None,
        Some(Value::Scalar(logic)) => (bit == 0).then_some(*logic),
        Some(Value::Vector(bits)) => bits.bit(bit),
        Some(Value::Real(_) | Value::String(_)) => None,
    }
}

/// Adds `elapsed` ticks to the state at `value` of every bit.
fn dwell(bits: &mut [BitActivity], value: Option<&Value>, elapsed: u64) {
    for (bit, activity) in bits.iter_mut().enumerate() {
        let state = digit(value, bit).unwrap_or(Logic::X);
        activity.dwell[state as usize] += elapsed;
    }
}

/// Counts the edges from `from` to `to`: `0` to `1` rises, `1` to `0` falls.
fn edges(bits: &mut [BitActivity], from: &Value, to: &Value) {
    for (bit, activity) in bits.iter_mut().enumerate() {
        match (digit(Some(from), bit), digit(Some(to), bit)) {
            (Some(Logic::Zero), Some(Logic::One)) => activity.rising += 1,
            (Some(Logic::One), Some(Logic::Zero)) => activity.falling += 1,
            _ => {}
        }
    }
}

/// The distinct values seen so far, up to a capacity.
struct Distinct {
    seen: HashSet<PackedVector>,
    capacity: usize,
    /// Whether a value beyond the capacity occurred.
    exceeded: bool,
}

impl Distinct {
    fn insert(&mut self, value: Option<&Value>, width: usize) {
        let Some(value) = value.filter(|_| !self.exceeded) else {
            return;
        };
        let key = key(value, width);
        if self.seen.contains(&key) {
            return;
        }
        if self.seen.len() < self.capacity {
            self.seen.insert(key);
        } else {
            self.exceeded = true;
        }
    }
}

/// The digits of `value` at `width` bits as the model packs them, so two
/// spellings of one value share a key.
fn key(value: &Value, width: usize) -> PackedVector {
    match value {
        Value::Vector(bits) if bits.width() == width => bits.clone(),
        _ => {
            let mut digits = String::with_capacity(width);
            for bit in (0..width).rev() {
                digits.push_str(digit(Some(value), bit).unwrap_or(Logic::X).name());
            }
            PackedVector::parse(digits.as_bytes(), width).expect("four-state digits at the width")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Trace;
    use crate::parse_vcd;

    /// The trace of `vcd`, whose first declaration is the signal under test.
    fn trace(vcd: &str) -> Trace {
        parse_vcd(vcd.as_bytes()).expect("a valid VCD")
    }

    fn changes(trace: &Trace) -> &[Transition] {
        trace.transitions(trace.declarations()[0].signal).unwrap()
    }

    /// [`super::summarize`] over a window the test knows to be ordered.
    fn summarize(
        changes: &[Transition],
        width: usize,
        start: u64,
        end: u64,
        max_distinct: usize,
    ) -> Summary {
        super::summarize(changes, width, start, end, max_distinct).expect("an ordered window")
    }

    #[test]
    fn a_reversed_window_is_refused() {
        assert_eq!(
            super::summarize(&[], 1, 10, 9, 4),
            Err(Error::ReversedWindow(ReversedWindow { start: 10, end: 9 }))
        );
    }

    fn dwell(summary: &Summary) -> [u64; 4] {
        summary.bits[0].dwell
    }

    #[test]
    fn a_scalar_counts_changes_at_both_ends_and_ignores_identical_writes() {
        // Written at 3, then 5 (twice), 8, 10, 12 (repeated) and 15.
        let trace = trace(
            "$var wire 1 ! s $end $enddefinitions $end #3 0! #5 1! #5 1! #8 0! #10 1! #12 1! \
             #15 0! #20",
        );
        let changes = changes(&trace);
        // Changes at both closed ends; the first write is no change.
        let summary = summarize(changes, 1, 5, 15, 1024);
        assert_eq!(
            (
                summary.changes,
                summary.zero_width,
                summary.first_change,
                summary.last_change,
            ),
            (4, 0, Some(5), Some(15))
        );
        assert_eq!((summary.bits[0].rising, summary.bits[0].falling), (2, 2));
        assert_eq!(dwell(&summary), [2, 8, 0, 0]);
        assert_eq!((summary.distinct_values, summary.known_toggles), (2, 4));
        // A start between writes reads the value in force, 1 since 5.
        let summary = summarize(changes, 1, 6, 15, 1024);
        assert_eq!((summary.changes, summary.first_change), (3, Some(8)));
        assert_eq!(dwell(&summary), [2, 7, 0, 0]);
        // A window before the first write: unknown throughout.
        let summary = summarize(changes, 1, 0, 2, 1024);
        assert_eq!(
            (summary.changes, summary.first_change, summary.last_change),
            (0, None, None)
        );
        assert_eq!(dwell(&summary), [0, 0, 2, 0]);
        assert_eq!(summary.distinct_values, 0);
        // The first write, at the end of a window, initialises without a change.
        let summary = summarize(changes, 1, 0, 3, 1024);
        assert_eq!(summary.changes, 0);
        assert_eq!(dwell(&summary), [0, 0, 3, 0]);
        assert_eq!(summary.distinct_values, 1);
    }

    #[test]
    fn a_window_without_duration_has_no_dwell_and_counts_a_change_at_its_tick() {
        let trace =
            trace("$var wire 1 ! s $end $enddefinitions $end #3 0! #5 1! #8 0! #10 1! #12 1! #15");
        let changes = changes(&trace);
        let summary = summarize(changes, 1, 8, 8, 1024);
        assert_eq!(
            (summary.changes, summary.first_change, summary.last_change),
            (1, Some(8), Some(8))
        );
        assert_eq!(dwell(&summary), [0, 0, 0, 0]);
        // A repeated value at the tick is no change there either.
        let summary = summarize(changes, 1, 12, 12, 1024);
        assert_eq!(summary.changes, 0);
        assert_eq!(dwell(&summary), [0, 0, 0, 0]);
    }

    #[test]
    fn a_bus_counts_zero_width_changes_values_and_known_toggles() {
        // Held at 00, then 01, 00, 10 at 5, xz at 7 and 11 at 10.
        let trace = trace(
            "$var wire 2 ! bus $end $enddefinitions $end b00 ! #5 b01 ! b00 ! b10 ! #7 bxz ! \
             #10 b11 !",
        );
        let changes = changes(&trace);
        let summary = summarize(changes, 2, 2, 10, 1024);
        assert_eq!(
            (
                summary.changes,
                summary.zero_width,
                summary.first_change,
                summary.last_change,
            ),
            (5, 2, Some(5), Some(10))
        );
        assert_eq!((summary.known_toggles, summary.distinct_values), (3, 5));
        assert_eq!(summary.first_zero_width, Some(5));
        assert!(!summary.distinct_values_lower_bound);
        let [low, high] = [&summary.bits[0], &summary.bits[1]];
        assert_eq!(
            (high.rising, high.falling, high.dwell),
            (1, 0, [3, 2, 3, 0])
        );
        assert_eq!((low.rising, low.falling, low.dwell), (1, 1, [5, 0, 0, 3]));
        // Without the baseline the two writes at 5 initialise, then change;
        // the time before is x.
        let summary = summarize(&changes[1..], 2, 0, 10, 1024);
        assert_eq!((summary.changes, summary.zero_width), (4, 1));
        assert_eq!(summary.bits[1].dwell, [0, 2, 8, 0]);
        assert_eq!(summary.bits[0].dwell, [2, 0, 5, 3]);
    }

    #[test]
    fn only_the_baseline_used_to_classify_the_start_is_outside_the_window() {
        // 01 and 10 replace the baseline 00 at the start of the window.
        let trace = trace("$var wire 2 ! bus $end $enddefinitions $end b00 ! #5 b01 ! b10 !");
        let changes = changes(&trace);
        let summary = summarize(changes, 2, 5, 5, 1024);
        assert_eq!((summary.changes, summary.zero_width), (2, 1));
        assert_eq!(summary.distinct_values, 2);
        // Held over a window, the baseline is a value observed.
        let summary = summarize(changes, 2, 0, 4, 1024);
        assert_eq!((summary.changes, summary.distinct_values), (0, 1));
        assert_eq!(summary.bits[0].dwell, [4, 0, 0, 0]);
    }

    #[test]
    fn a_change_into_or_out_of_x_or_z_counts_but_is_no_edge() {
        let trace = trace("$var wire 1 ! s $end $enddefinitions $end 0! #1 x! #2 1! #3 z! #4 0!");
        let summary = summarize(changes(&trace), 1, 0, 4, 1024);
        assert_eq!(summary.changes, 4);
        assert_eq!((summary.bits[0].rising, summary.bits[0].falling), (0, 0));
        assert_eq!(dwell(&summary), [1, 1, 1, 1]);
        assert_eq!(summary.distinct_values, 4);
    }

    #[test]
    fn a_short_literal_extends_its_left_digit_to_every_declared_bit() {
        let trace = trace(
            "$var wire 9 ! bus [8:0] $end $enddefinitions $end #1 b0 ! #2 bx ! #3 bZ ! #4 b10 !",
        );
        let summary = summarize(changes(&trace), 9, 0, 6, 1024);
        assert_eq!(summary.changes, 3);
        // `b10` sets bit 1; every other bit takes its left digit, 0.
        assert_eq!(summary.bits[8].dwell, [3, 0, 2, 1]);
        assert_eq!(summary.bits[1].dwell, [1, 2, 2, 1]);
        assert_eq!(summary.distinct_values, 4);
    }

    #[test]
    fn distinct_values_are_exact_up_to_the_capacity_then_a_lower_bound() {
        let trace = trace(
            "$var reg 4 ! v [3:0] $end $enddefinitions $end #0 b0000 ! #1 b0001 ! #2 b0010 ! \
             #3 b0011 ! #4 b0100 !",
        );
        let changes = changes(&trace);
        for (capacity, count, lower_bound) in [
            (1024, 5, false),
            (5, 5, false),
            (4, 4, true),
            (1, 1, true),
            (0, 0, true),
        ] {
            let summary = summarize(changes, 4, 0, 4, capacity);
            assert_eq!(
                (summary.distinct_values, summary.distinct_values_lower_bound,),
                (count, lower_bound),
                "capacity {capacity}"
            );
            // The other measurements stay exact: 0000, 0001, 0010, 0011, 0100.
            assert_eq!(summary.changes, 4);
            assert_eq!(summary.known_toggles, 7);
        }
    }

    #[test]
    fn a_value_seen_again_is_no_new_distinct_value() {
        let trace = trace("$var wire 1 ! s $end $enddefinitions $end 0! #1 1! #2 0! #3 1!");
        assert_eq!(summarize(changes(&trace), 1, 0, 3, 2).distinct_values, 2);
    }

    #[test]
    fn every_bit_partitions_the_window_however_many_changes() {
        let mut vcd = String::from("$var reg 16 ! v [15:0] $end $enddefinitions $end #0 b0 !");
        // An odd multiplier permutes the 16-bit values, so each write differs.
        for i in 1..=2000u32 {
            let value = (i as u16).wrapping_mul(7919);
            vcd.push_str(&format!("\n#{i} b{value:016b} !"));
        }
        let summary = summarize(changes(&trace(&vcd)), 16, 500, 1500, 64);
        assert_eq!(summary.changes, 1001);
        assert_eq!(summary.distinct_values, 64);
        assert!(summary.distinct_values_lower_bound);
        assert_eq!(summary.bits.len(), 16);
        for bit in &summary.bits {
            assert_eq!(bit.dwell.iter().sum::<u64>(), 1000);
        }
    }
}
