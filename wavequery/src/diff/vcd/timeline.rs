use super::{Interval, VcdDiffOptions, VcdMismatchKind};
use crate::diff::ErrorAtPoint;
use crate::model::{Transition, Value};
use crate::sample::effective_changes;
use crate::spice_raw::Complex;

/// Places one file's ticks on the reference time axis.
#[derive(Clone, Copy)]
pub(super) struct Axis {
    tick_fs: u128,
    shift_fs: i128,
}

impl Axis {
    pub(super) fn new(tick_fs: u128, shift_fs: i128) -> Self {
        Self { tick_fs, shift_fs }
    }

    pub(super) fn at(self, tick: u64) -> i128 {
        // Even u64::MAX ticks at 255 s/tick (u8 magnitude) fit in i128,
        // including a shift of another entire trace in either direction.
        (u128::from(tick) * self.tick_fs) as i128 + self.shift_fs
    }
}

fn disagreement(values: [Option<&Value>; 2], opts: &VcdDiffOptions) -> Option<VcdMismatchKind> {
    match values {
        [None, Some(_)] | [Some(_), None] => Some(VcdMismatchKind::Undefined),
        [Some(Value::Real(a)), Some(Value::Real(b))] => {
            // Like infinities agree; NaN is an unordered value.
            let equal = a == b
                || (a.is_finite()
                    && b.is_finite()
                    && ErrorAtPoint::between(
                        Complex::new(*a, 0.),
                        Complex::new(*b, 0.),
                        opts.real_abs_tol,
                        opts.real_rel_tol,
                    )
                    .passes);
            (!equal).then_some(VcdMismatchKind::Value)
        }
        [a, b] => (a != b).then_some(VcdMismatchKind::Value),
    }
}

/// The starting value and the effective changes in the half-open overlap.
/// An initial assignment at the left boundary establishes the starting value.
/// A transition there from a previously held value is eligible for pairing.
fn timeline(
    writes: &[Transition],
    axis: Axis,
    range: Interval<u128>,
) -> (Option<&Value>, impl Iterator<Item = (u128, &Value)>) {
    let start = range.start as i128;
    let mut first = writes.partition_point(|w| axis.at(w.time) < start);
    if first == 0 {
        first = writes.partition_point(|w| axis.at(w.time) == start);
    }
    let initial = writes[..first].last().map(|w| &w.value);
    let mut previous = initial;
    let changes = effective_changes(&writes[first..])
        .map(move |w| (axis.at(w.time) as u128, &w.value))
        .take_while(move |&(at, _)| at < range.end)
        .filter(move |&(_, value)| previous.replace(value) != Some(value));
    (initial, changes)
}

pub(super) fn compare_timelines(
    writes: [&[Transition]; 2],
    axes: [Axis; 2],
    range: Interval<u128>,
    edge_tol_fs: Option<u64>,
    opts: &VcdDiffOptions,
    mut record: impl FnMut(VcdMismatchKind, Interval<u128>),
) -> Option<i128> {
    let (a, reference) = timeline(writes[0], axes[0], range);
    let (b, candidate) = timeline(writes[1], axes[1], range);
    let (mut reference, mut candidate) = (reference.peekable(), candidate.peekable());
    let mut values = [a, b];
    let mut time = range.start;
    let mut open = None;
    let mut finish = |open: &mut Option<(u128, VcdMismatchKind)>, end: u128| {
        if let Some((start, kind)) = open.take() {
            if end - start > u128::from(opts.time_tol_fs) {
                record(kind, Interval { start, end });
            }
        }
    };
    let mut largest: Option<i128> = None;
    loop {
        let left = reference.peek().copied();
        let right = candidate.peek().copied();
        let a = left.map_or(range.end, |(at, _)| at);
        let b = right.map_or(range.end, |(at, _)| at);
        let next = a.min(b);
        if time < next {
            if let Some(kind) = disagreement(values, opts) {
                open.get_or_insert((time, kind));
            } else {
                finish(&mut open, time);
            }
        }
        if next == range.end {
            finish(&mut open, next);
            return largest;
        }
        time = next;
        // Consume in order. Applying a pair at the earlier time preserves the
        // order of all remaining changes, even with several inside one sample.
        let paired = match (edge_tol_fs, left, right) {
            (Some(tol), Some((_, va)), Some((_, vb))) => {
                a.abs_diff(b) <= u128::from(tol)
                    && disagreement([Some(va), Some(vb)], opts).is_none()
            }
            _ => false,
        };
        if paired {
            let offset = b as i128 - a as i128;
            if largest.is_none_or(|old| offset.unsigned_abs() > old.unsigned_abs()) {
                largest = Some(offset);
            }
        }
        if let Some((_, value)) = reference.next_if(|(at, _)| paired || *at == time) {
            values[0] = Some(value);
        }
        if let Some((_, value)) = candidate.next_if(|(at, _)| paired || *at == time) {
            values[1] = Some(value);
        }
    }
}
