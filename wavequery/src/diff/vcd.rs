use super::{validate_tolerances, DiffError, Interval};
use crate::analog::Edge;
use crate::model::{Declaration, Timescale, Trace};
use crate::sample::clock_edges;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

mod timeline;
use timeline::{compare_timelines, Axis};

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
    /// Within names, escape each literal dot, bracket and backslash with a
    /// backslash, as [`Trace::diff_path`](crate::model::Trace::diff_path) does.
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

/// A one-bit marker edge used to align a digital trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdgeMarker {
    /// Declaration name as spelled by `Trace::diff_path`.
    pub signal: String,
    pub edge: Edge,
    /// One-based occurrence in the selected direction.
    pub count: NonZeroUsize,
}

/// Optional alignment, channel mapping and sample-time uncertainty for a capture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureOptions {
    /// Reference marker followed by candidate marker.
    pub alignment: Option<[EdgeMarker; 2]>,
    /// Compare only these (reference, candidate) paths. Each side must be unique.
    pub signal_map: Option<Vec<(String, String)>>,
    /// Pair changes at most this many femtoseconds apart, inclusively.
    pub edge_tol_fs: Option<u64>,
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
    /// Half-open overlap on the reference axis, in femtoseconds.
    pub range: Interval<u128>,
    /// Added to candidate times to align the two markers, when requested.
    pub shift_fs: Option<i128>,
    /// Largest-magnitude signed offset (aligned candidate minus reference).
    /// Contains only signals with at least one pair in edge tolerance mode.
    pub max_edge_offsets_fs: BTreeMap<String, i128>,
    pub total_mismatches: usize,
    /// Exact counts for every selected path, including matching paths.
    pub per_signal: BTreeMap<String, usize>,
    pub mismatches: Vec<VcdMismatch>,
    pub truncated: bool,
}

/// One tick of `trace`, in femtoseconds. A trace without a `$timescale`
/// cannot be placed on a physical axis.
fn tick_fs(trace: &Trace) -> Result<u128, DiffError> {
    trace
        .timescale
        .map(Timescale::tick_fs)
        .ok_or(DiffError::MissingTimescale)
}

/// Compare declarations and effective signal values through the earlier trace end.
/// At a shared timestamp only the last write to each signal takes effect.
/// A maximal run of unequal values is one window, classified at its start.
/// Results are ordered by path and then start time.
/// A selected declaration whose values were skipped by the reader returns
/// [`DiffError::SkippedSignal`]. A selected variable-length string returns
/// [`DiffError::StringSignal`].
pub fn diff_vcd(
    reference: &Trace,
    candidate: &Trace,
    opts: &VcdDiffOptions,
) -> Result<VcdDiff, DiffError> {
    diff_vcd_with_capture(reference, candidate, opts, &CaptureOptions::default())
}

/// Compare two VCD or FST traces on the reference time axis.
/// The existing interval tolerance and the edge-pair tolerance are exclusive.
/// A selected signal or marker whose values were skipped by the reader
/// returns [`DiffError::SkippedSignal`]. A variable-length string returns
/// [`DiffError::StringSignal`].
pub fn diff_vcd_with_capture(
    reference: &Trace,
    candidate: &Trace,
    opts: &VcdDiffOptions,
    capture: &CaptureOptions,
) -> Result<VcdDiff, DiffError> {
    diff_vcd_with_ticks(reference, candidate, opts, capture).map(|(report, _)| report)
}

/// [`diff_vcd_with_capture`], also returning the validated tick sizes of
/// `[reference, candidate]` in femtoseconds.
pub(crate) fn diff_vcd_with_ticks(
    reference: &Trace,
    candidate: &Trace,
    opts: &VcdDiffOptions,
    capture: &CaptureOptions,
) -> Result<(VcdDiff, [u128; 2]), DiffError> {
    let ticks = [tick_fs(reference)?, tick_fs(candidate)?];
    validate_tolerances(opts.real_abs_tol, opts.real_rel_tol)?;
    if capture.edge_tol_fs.is_some() && opts.time_tol_fs != 0 {
        return Err(DiffError::InvalidCaptureOptions(
            "edge tolerance and interval tolerance cannot be combined".into(),
        ));
    }
    let shift_fs = match &capture.alignment {
        Some([a, b]) => {
            Some(marker_time(reference, a, ticks[0])? - marker_time(candidate, b, ticks[1])?)
        }
        None => None,
    };
    let axes = [
        Axis::new(ticks[0], 0),
        Axis::new(ticks[1], shift_fs.unwrap_or(0)),
    ];
    let range = overlap(
        axes,
        [reference.end_time, candidate.end_time],
        shift_fs.is_some(),
    )?;
    let pairs = signal_pairs(
        [reference, candidate],
        opts.signals.as_deref(),
        capture.signal_map.as_deref(),
    )?;
    let mut max_edge_offsets_fs = BTreeMap::new();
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
                let offset = compare_timelines(
                    [
                        reference.transitions(a.signal).unwrap(),
                        candidate.transitions(b.signal).unwrap(),
                    ],
                    axes,
                    range,
                    capture.edge_tol_fs,
                    opts,
                    |kind, window| record(kind, Some(window)),
                );
                if let Some(offset) = offset {
                    max_edge_offsets_fs.insert(signal.clone(), offset);
                }
            }
            [None, None] => unreachable!("a path came from at least one trace"),
        }
        per_signal.insert(signal, count);
        total_mismatches += count;
    }
    let report = VcdDiff {
        pass: total_mismatches == 0,
        range,
        shift_fs,
        max_edge_offsets_fs,
        total_mismatches,
        per_signal,
        truncated: total_mismatches > mismatches.len(),
        mismatches,
    };
    Ok((report, ticks))
}

fn overlap(axes: [Axis; 2], ends: [u64; 2], aligned: bool) -> Result<Interval<u128>, DiffError> {
    let start = axes[1].at(0).max(0);
    let end = axes[0].at(ends[0]).min(axes[1].at(ends[1]));
    // Unaligned comparisons have historically allowed an empty range at zero.
    if end < start || (aligned && end == start) {
        return Err(DiffError::NoOverlap);
    }
    Ok(Interval {
        start: start as u128,
        end: end as u128,
    })
}

fn marker_time(trace: &Trace, marker: &EdgeMarker, tick_fs: u128) -> Result<i128, DiffError> {
    let name = marker.signal.as_str();
    let declarations = declarations(trace, Some(&BTreeSet::from([name])))?;
    let decl = declarations
        .get(name)
        .ok_or_else(|| DiffError::UnknownSignal(name.into()))?;
    if decl.kind.is_real() || decl.width != 1 {
        return Err(DiffError::InvalidMarker(format!(
            "marker {name} must be a one-bit logic signal"
        )));
    }
    clock_edges(trace, decl.signal, marker.edge, 0, trace.end_time)
        .nth(marker.count.get() - 1)
        .map(|edge| (u128::from(edge.time) * tick_fs) as i128)
        .ok_or_else(|| {
            DiffError::InvalidMarker(format!(
                "marker {name} has no {:?} edge number {}",
                marker.edge, marker.count
            ))
        })
}

fn declarations<'a>(
    trace: &'a Trace,
    selected: Option<&BTreeSet<&str>>,
) -> Result<BTreeMap<String, &'a Declaration>, DiffError> {
    let mut index = BTreeMap::new();
    for decl in trace.declarations() {
        let path = trace.diff_path(decl);
        if selected.is_some_and(|names| !names.contains(path.as_str())) {
            continue;
        }
        if decl.is_variable_length_string() {
            return Err(DiffError::StringSignal(path));
        }
        if let Some(reason) = decl.skipped {
            return Err(DiffError::SkippedSignal { path, reason });
        }
        if let Some(previous) = index.insert(path.clone(), decl) {
            if previous.signal != decl.signal {
                return Err(DiffError::AmbiguousSignal(path));
            }
        }
    }
    Ok(index)
}

type Pairs<'a> = BTreeMap<String, [Option<&'a Declaration>; 2]>;

fn signal_pairs<'a>(
    traces: [&'a Trace; 2],
    signals: Option<&[String]>,
    mapping: Option<&[(String, String)]>,
) -> Result<Pairs<'a>, DiffError> {
    let mut pairs = Pairs::new();
    if let Some(mapping) = mapping {
        if signals.is_some() || mapping.is_empty() {
            return Err(DiffError::InvalidCaptureOptions(
                "supply a nonempty signal map without a separate signal list".into(),
            ));
        }
        let mut names = [BTreeSet::new(), BTreeSet::new()];
        for (a, b) in mapping {
            for (side, path) in [a, b].into_iter().enumerate() {
                if !names[side].insert(path.as_str()) {
                    return Err(DiffError::InvalidCaptureOptions(format!(
                        "repeated map name {path}"
                    )));
                }
            }
        }
        let left = declarations(traces[0], Some(&names[0]))?;
        let right = declarations(traces[1], Some(&names[1]))?;
        for (a, b) in mapping {
            let reference = left
                .get(a)
                .ok_or_else(|| DiffError::UnknownSignal(a.clone()))?;
            let candidate = right
                .get(b)
                .ok_or_else(|| DiffError::UnknownSignal(b.clone()))?;
            pairs.insert(a.clone(), [Some(reference), Some(candidate)]);
        }
    } else {
        let selected = signals.map(|paths| paths.iter().map(String::as_str).collect());
        for (side, trace) in traces.into_iter().enumerate() {
            for (name, decl) in declarations(trace, selected.as_ref())? {
                pairs.entry(name).or_default()[side] = Some(decl);
            }
        }
        if let Some(selected) = selected {
            for name in selected {
                if !pairs.contains_key(name) {
                    return Err(DiffError::UnknownSignal(name.into()));
                }
            }
        }
    }
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_ranges_must_share_a_positive_duration() {
        for shift in [-101, -100, 50, 51] {
            assert_eq!(
                overlap([Axis::new(1, 0), Axis::new(1, shift)], [50, 100], true),
                Err(DiffError::NoOverlap)
            );
        }
    }
}
