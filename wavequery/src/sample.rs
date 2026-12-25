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
