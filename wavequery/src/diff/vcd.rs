use super::{validate_tolerances, DiffError, ErrorAtPoint, Interval};
use crate::model::{BitRange, Declaration, TimeUnit, Trace, Transition, Value};
use crate::spice_raw::Complex;
use std::collections::{BTreeMap, BTreeSet};

/// Exact comparison by default, retaining the first 100 counterexamples.
#[derive(Clone, Debug, PartialEq)]
pub struct VcdDiffOptions {
    /// Discard entire disagreement intervals of this duration or less,
    /// including short glitches and differences at a single instant.
    pub time_tol_fs: u64,
    pub real_abs_tol: f64,
    pub real_rel_tol: f64,
    pub max_mismatches: usize,
    /// Paths to compare, or all declarations when absent. Separate scope names
    /// with dots and append the optional `[index]` or `[left:right]` select.
    /// Within names, escape each literal dot, bracket and backslash with a backslash.
    pub signals: Option<Vec<String>>,
}

impl Default for VcdDiffOptions {
    fn default() -> Self {
        Self {
            time_tol_fs: 0,
            real_abs_tol: 0.0,
            real_rel_tol: 0.0,
            max_mismatches: 100,
            signals: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VcdMismatchKind {
    /// A reference declaration is absent from the candidate.
    Missing,
    /// A candidate declaration is absent from the reference.
    Extra,
    Width {
        expected: usize,
        actual: usize,
    },
    /// One declaration is real and the other is digital.
    Kind,
    /// Only one signal has been written at the start of the interval.
    Undefined,
    Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcdMismatch {
    pub signal: String,
    pub kind: VcdMismatchKind,
    /// Half-open physical interval in fs. Declaration differences have no window.
    pub window: Option<Interval<u128>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VcdDiff {
    pub pass: bool,
    pub total_mismatches: usize,
    /// Exact counts for every selected path, including matching paths.
    pub per_signal: BTreeMap<String, usize>,
    pub mismatches: Vec<VcdMismatch>,
    pub truncated: bool,
}

pub(crate) fn tick_fs(trace: &Trace) -> Result<u128, DiffError> {
    let scale = trace.timescale.ok_or(DiffError::MissingTimescale)?;
    let unit = match scale.unit {
        TimeUnit::S => 1_000_000_000_000_000,
        TimeUnit::Ms => 1_000_000_000_000,
        TimeUnit::Us => 1_000_000_000,
        TimeUnit::Ns => 1_000_000,
        TimeUnit::Ps => 1_000,
        TimeUnit::Fs => 1,
    };
    Ok(u128::from(scale.magnitude) * unit)
}

pub(crate) fn path(trace: &Trace, decl: &Declaration) -> String {
    let mut names = vec![decl.reference.as_str()];
    let mut parent = decl.scope;
    while let Some(index) = parent {
        let scope = &trace.scopes()[index];
        names.push(&scope.name);
        parent = scope.parent;
    }
    let mut path = String::new();
    for (i, name) in names.into_iter().rev().enumerate() {
        if i > 0 {
            path.push('.');
        }
        for c in name.chars() {
            if matches!(c, '.' | '[' | ']' | '\\') {
                path.push('\\');
            }
            path.push(c);
        }
    }
    match decl.range {
        Some(BitRange::Index(i)) => path.push_str(&format!("[{i}]")),
        Some(BitRange::Range(l, r)) => path.push_str(&format!("[{l}:{r}]")),
        None => {}
    }
    path
}

/// Compare declarations and effective signal values through the earlier trace end.
/// At a shared timestamp only the last write to each signal takes effect.
/// A maximal run of unequal values is one window, classified at its start.
/// Results are ordered by path and then start time.
pub fn diff_vcd(
    reference: &Trace,
    candidate: &Trace,
    opts: &VcdDiffOptions,
) -> Result<VcdDiff, DiffError> {
    let ticks = [tick_fs(reference)?, tick_fs(candidate)?];
    validate_tolerances(opts.real_abs_tol, opts.real_rel_tol)?;
    let end =
        (u128::from(reference.end_time) * ticks[0]).min(u128::from(candidate.end_time) * ticks[1]);
    let selected = opts
        .signals
        .as_ref()
        .map(|s| s.iter().collect::<BTreeSet<_>>());
    let mut pairs = BTreeMap::new();
    for (side, trace) in [reference, candidate].into_iter().enumerate() {
        for decl in trace.declarations() {
            let path = path(trace, decl);
            if selected.as_ref().is_some_and(|s| !s.contains(&path)) {
                continue;
            }
            let pair = pairs.entry(path.clone()).or_insert([None, None]);
            if let Some(prev) = pair[side].replace(decl) {
                if prev.signal != decl.signal {
                    return Err(DiffError::AmbiguousSignal(path));
                }
            }
        }
    }
    if let Some(selected) = selected {
        for name in selected {
            if !pairs.contains_key(name) {
                return Err(DiffError::UnknownSignal(name.clone()));
            }
        }
    }
    let mut per_signal = BTreeMap::new();
    let mut mismatches = Vec::new();
    let mut total_mismatches = 0;
    for (signal, pair) in pairs {
        let mut count = 0;
        let mut record = |kind, window| {
            count += 1;
            if mismatches.len() < opts.max_mismatches {
                mismatches.push(VcdMismatch {
                    signal: signal.clone(),
                    kind,
                    window,
                });
            }
        };
        match pair {
            [Some(_), None] => record(VcdMismatchKind::Missing, None),
            [None, Some(_)] => record(VcdMismatchKind::Extra, None),
            [Some(a), Some(b)] if a.kind.is_real() != b.kind.is_real() => {
                record(VcdMismatchKind::Kind, None);
            }
            [Some(a), Some(b)] if a.width != b.width => {
                record(
                    VcdMismatchKind::Width {
                        expected: a.width,
                        actual: b.width,
                    },
                    None,
                );
            }
            [Some(a), Some(b)] => {
                compare_timelines(
                    [
                        reference.transitions(a.signal).unwrap(),
                        candidate.transitions(b.signal).unwrap(),
                    ],
                    ticks,
                    end,
                    opts,
                    |kind, window| record(kind, Some(window)),
                );
            }
            [None, None] => unreachable!("a path came from at least one trace"),
        }
        per_signal.insert(signal, count);
        total_mismatches += count;
    }
    Ok(VcdDiff {
        pass: total_mismatches == 0,
        total_mismatches,
        per_signal,
        truncated: total_mismatches > mismatches.len(),
        mismatches,
    })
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

fn compare_timelines(
    mut changes: [&[Transition]; 2],
    ticks: [u128; 2],
    end: u128,
    opts: &VcdDiffOptions,
    mut record: impl FnMut(VcdMismatchKind, Interval<u128>),
) {
    let mut time = 0;
    let mut values = [None; 2];
    let mut open = None;
    loop {
        let mut next = end;
        for side in 0..2 {
            while let Some((event, rest)) = changes[side].split_first() {
                let at = u128::from(event.time) * ticks[side];
                if at > time {
                    next = next.min(at);
                    break;
                }
                values[side] = Some(&event.value);
                changes[side] = rest;
            }
        }
        if let Some(kind) = disagreement(values, opts).filter(|_| time < end) {
            open.get_or_insert((time, kind));
        } else if let Some((start, kind)) = open.take() {
            if time - start > u128::from(opts.time_tol_fs) {
                record(kind, Interval { start, end: time });
            }
        }
        if time == end {
            break;
        }
        time = next;
    }
}
