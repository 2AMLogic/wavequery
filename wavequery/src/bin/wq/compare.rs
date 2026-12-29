//! `wq diff`: compare a candidate trace with a reference within tolerances.
//! The comparison rules are those of [`wavequery::diff`]; this module selects
//! what is compared, spells the names and bounds the report.

use crate::args::{read_path, Diff};
use crate::diagnostic::{Code, Diagnostic};
use crate::json::{sample, Context, Number};
use crate::source::{Data, Raw, Source, Vcd};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use wavequery::diff::{
    diff_raw_plots, diff_vcd_with_capture, AnalogDiffOptions, CaptureOptions, DiffError,
    VcdDiffOptions, VcdMismatchKind,
};

/// The verdict on two traces: one JSON document.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Comparison<'a> {
    Vcd(VcdReport<'a>),
    Raw(RawReport<'a>),
}

impl Comparison<'_> {
    /// Whether the candidate matches the reference.
    pub fn pass(&self) -> bool {
        match self {
            Self::Vcd(report) => report.pass,
            Self::Raw(report) => report.pass,
        }
    }
}

#[derive(Serialize)]
pub struct VcdReport<'a> {
    format: &'static str,
    reference: VcdSide<'a>,
    candidate: VcdSide<'a>,
    pass: bool,
    time_tol_fs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    edge_tol_fs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shift_fs: Option<i128>,
    abs_tol: Number,
    rel_tol: Number,
    /// The half-open range compared: up to the earlier end of the two files.
    range: RangeFs,
    limit: usize,
    signal_count: usize,
    total_mismatches: usize,
    signals: Vec<Count>,
    mismatches: Vec<VcdEntry>,
    truncated: bool,
}

#[derive(Serialize)]
struct VcdSide<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    /// The last timestamp of this file on the reference axis, in femtoseconds.
    end_fs: u128,
}

#[derive(Serialize)]
struct RangeFs {
    start_fs: u128,
    end_fs: u128,
}

#[derive(Serialize)]
struct Count {
    name: String,
    mismatches: usize,
    // Omit in ordinary comparisons. In edge mode null means no pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_edge_offset_fs: Option<Option<i128>>,
}

#[derive(Serialize)]
struct VcdEntry {
    signal: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_width: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_width: Option<usize>,
    /// Half-open; `null` for a difference between the declarations.
    start_fs: Option<u128>,
    end_fs: Option<u128>,
}

#[derive(Serialize)]
pub struct RawReport<'a> {
    format: &'static str,
    reference: RawSide<'a>,
    candidate: RawSide<'a>,
    pass: bool,
    abs_tol: Number,
    rel_tol: Number,
    /// The closed range compared: what both scales and the window cover.
    range: Range,
    limit: usize,
    signal_count: usize,
    total_mismatches: usize,
    signals: Vec<Count>,
    mismatches: Vec<RawEntry>,
    truncated: bool,
}

#[derive(Serialize)]
struct RawSide<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    /// The first and last coordinate of this plot.
    start: Option<Number>,
    end: Option<Number>,
}

#[derive(Serialize)]
struct Range {
    start: Number,
    end: Number,
}

#[derive(Serialize)]
struct RawEntry {
    signal: String,
    kind: &'static str,
    /// Inclusive; `null` for a variable only one plot has.
    start: Option<Number>,
    end: Option<Number>,
}

pub fn run<'a>(
    reference: &'a Source,
    candidate: &'a Source,
    request: &Diff,
) -> Result<Comparison<'a>, Diagnostic> {
    match (&reference.data, &candidate.data) {
        (Data::Vcd(a), Data::Vcd(b)) => {
            vcd(reference, a, candidate, b, request).map(Comparison::Vcd)
        }
        (Data::Raw(a), Data::Raw(b)) => {
            raw(reference, a, candidate, b, request).map(Comparison::Raw)
        }
        _ => Err(Code::Unsupported.with(format!(
            "`diff` compares two VCD files or two rawfiles; `{}` and `{}` differ in format",
            reference.file, candidate.file
        ))),
    }
}

fn failure(reference: &Source, candidate: &Source, error: &DiffError) -> Diagnostic {
    let code = match error {
        DiffError::SkippedSignal { .. }
        | DiffError::StringSignal(_)
        | DiffError::MissingTimescale
        | DiffError::KindMismatch => Code::Unsupported,
        DiffError::InvalidTolerance | DiffError::InvalidCaptureOptions(_) => Code::InvalidArguments,
        DiffError::InvalidMarker(_) => Code::InvalidMeasurement,
        DiffError::InvalidWindow | DiffError::NoOverlap => Code::InvalidWindow,
        DiffError::UnknownSignal(_) => Code::UnknownSignal,
        DiffError::AmbiguousSignal(_) => Code::AmbiguousSignal,
        DiffError::InvalidSamples(_) => Code::InvalidWaveform,
    };
    code.with(format!(
        "comparing `{}` with `{}`: {error}",
        reference.file, candidate.file
    ))
}

/// A VCD name as `--signals` takes it: the path the library compares, with
/// each comma escaped too.
fn spell_path(path: &str) -> String {
    path.replace(',', "\\,")
}

/// A variable name as `--signals` takes it.
fn spell_variable(name: &str) -> String {
    name.replace('\\', "\\\\").replace(',', "\\,")
}

/// The variable name a `--signals` item stands for. A backslash before
/// anything but a comma or a backslash is part of the name.
fn read_variable(item: &str) -> String {
    let mut name = String::with_capacity(item.len());
    let mut chars = item.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&next @ (',' | '\\')) if c == '\\' => {
                name.push(next);
                chars.next();
            }
            _ => name.push(c),
        }
    }
    name
}

fn signal_map(request: &Diff) -> Result<Option<Vec<(String, String)>>, Diagnostic> {
    let from_file: Vec<(String, String)>;
    let entries = if let Some(path) = &request.map_file {
        let bytes = std::fs::read(path).map_err(|err| {
            Code::CannotReadFile.with(format!("reading signal map `{}`: {err}", path.display()))
        })?;
        from_file = serde_json::from_slice(&bytes).map_err(|err| {
            Diagnostic::usage(format!("invalid signal map `{}`: {err}", path.display()))
        })?;
        &from_file
    } else if request.map.is_empty() {
        return Ok(None);
    } else {
        &request.map
    };
    Ok(Some(
        entries
            .iter()
            .map(|(a, b)| (read_path(a), read_path(b)))
            .collect(),
    ))
}

fn vcd<'a>(
    reference: &'a Source,
    a: &'a Vcd,
    candidate: &'a Source,
    b: &'a Vcd,
    request: &Diff,
) -> Result<VcdReport<'a>, Diagnostic> {
    if request.start.is_some() || request.end.is_some() {
        return Err(Code::Unsupported
            .with("`diff` takes `--start` and `--end` for SPICE rawfiles only, not VCD files"));
    }
    let time_tol_fs = request.time_tol_fs.unwrap_or(0);
    let options = VcdDiffOptions {
        time_tol_fs,
        real_abs_tol: request.abs_tol,
        real_rel_tol: request.rel_tol,
        max_mismatches: request.limit,
        signals: request
            .signals
            .as_ref()
            .map(|items| items.iter().map(|item| read_path(item)).collect()),
    };
    let capture = CaptureOptions {
        alignment: request.alignment.clone(),
        signal_map: signal_map(request)?,
        edge_tol_fs: request.edge_tol_fs,
    };
    let report = diff_vcd_with_capture(&a.trace, &b.trace, &options, &capture)
        .map_err(|error| failure(reference, candidate, &error))?;
    // `diff_vcd` has rejected a file without a timescale.
    let side = |source: &'a Source, vcd: &Vcd| VcdSide {
        context: source.context(),
        end_fs: u128::from(vcd.trace.end_time)
            * vcd.trace.timescale.map_or(0, |scale| scale.tick_fs()),
    };
    let (left, mut right) = (side(reference, a), side(candidate, b));
    right.end_fs = (right.end_fs as i128 + report.shift_fs.unwrap_or(0)) as u128;
    let range = RangeFs {
        start_fs: report.range.start,
        end_fs: report.range.end,
    };
    let signal_count = report.per_signal.len();
    Ok(VcdReport {
        format: "vcd",
        reference: left,
        candidate: right,
        pass: report.pass,
        time_tol_fs,
        edge_tol_fs: request.edge_tol_fs,
        shift_fs: report.shift_fs,
        abs_tol: Number(request.abs_tol),
        rel_tol: Number(request.rel_tol),
        range,
        limit: request.limit,
        signal_count,
        total_mismatches: report.total_mismatches,
        signals: report
            .per_signal
            .iter()
            .take(request.limit)
            .map(|(path, &mismatches)| Count {
                name: spell_path(path),
                mismatches,
                max_edge_offset_fs: request
                    .edge_tol_fs
                    .map(|_| report.max_edge_offsets_fs.get(path).copied()),
            })
            .collect(),
        truncated: report.truncated || signal_count > request.limit,
        mismatches: report
            .mismatches
            .into_iter()
            .map(|mismatch| {
                let (kind, expected_width, actual_width) = match mismatch.kind {
                    VcdMismatchKind::Missing => ("missing", None, None),
                    VcdMismatchKind::Extra => ("extra", None, None),
                    VcdMismatchKind::Width { expected, actual } => {
                        ("width", Some(expected), Some(actual))
                    }
                    VcdMismatchKind::Kind => ("kind", None, None),
                    VcdMismatchKind::Undefined => ("undefined", None, None),
                    VcdMismatchKind::Value => ("value", None, None),
                };
                VcdEntry {
                    signal: spell_path(&mismatch.signal),
                    kind,
                    expected_width,
                    actual_width,
                    start_fs: mismatch.window.map(|window| window.start),
                    end_fs: mismatch.window.map(|window| window.end),
                }
            })
            .collect(),
    })
}

/// The first and last coordinate of the plot's scale, by its real part.
fn extent(raw: &Raw) -> Option<(f64, f64)> {
    let scale = raw.plot().scale();
    let last = scale.len().checked_sub(1)?;
    Some((sample(scale, 0)?.re(), sample(scale, last)?.re()))
}

fn scale_name(raw: &Raw) -> &str {
    raw.plot().variables().first().map_or("", |v| v.name())
}

/// The names of the variables plotted against the scale, each once.
fn dependents(raw: &Raw) -> BTreeSet<&str> {
    raw.plot()
        .variables()
        .iter()
        .skip(1)
        .map(|variable| variable.name())
        .collect()
}

fn raw<'a>(
    reference: &'a Source,
    a: &'a Raw,
    candidate: &'a Source,
    b: &'a Raw,
    request: &Diff,
) -> Result<RawReport<'a>, Diagnostic> {
    if request.time_tol_fs.is_some() {
        return Err(Code::Unsupported
            .with("`diff` takes `--time-tol` for VCD files only, not SPICE rawfiles"));
    }
    if request.edge_tol_fs.is_some()
        || request.alignment.is_some()
        || !request.map.is_empty()
        || request.map_file.is_some()
    {
        return Err(Code::Unsupported
            .with("alignment, signal maps and edge tolerance require VCD or FST traces"));
    }
    let fail = |error| failure(reference, candidate, &error);
    if a.plot().is_complex() != b.plot().is_complex() {
        return Err(fail(DiffError::KindMismatch));
    }
    let scale = scale_name(a);
    if scale != scale_name(b) {
        return Err(Code::Unsupported.with(format!(
            "the plot of `{}` is scaled by `{scale}` and that of `{}` by `{}`",
            reference.file,
            candidate.file,
            scale_name(b)
        )));
    }
    let (left, right) = (dependents(a), dependents(b));
    let names: BTreeSet<&str> = match &request.signals {
        None => left.union(&right).copied().collect(),
        Some(items) => {
            let mut names = BTreeSet::new();
            for item in items {
                let name = read_variable(item);
                match left.get(name.as_str()).or_else(|| right.get(name.as_str())) {
                    Some(&found) => {
                        names.insert(found);
                    }
                    None if name == scale => {
                        return Err(Code::Unsupported.with(format!(
                            "`{name}` is the scale the other variables are compared along"
                        )));
                    }
                    None => return Err(fail(DiffError::UnknownSignal(name))),
                }
            }
            names
        }
    };

    let (start, end) = (request.start, request.end);
    if start.zip(end).is_some_and(|(start, end)| start > end) {
        return Err(fail(DiffError::InvalidWindow));
    }
    let (first, second) = (extent(a), extent(b));
    let ((a0, a1), (b0, b1)) = first
        .zip(second)
        .ok_or_else(|| fail(DiffError::NoOverlap))?;
    let range = Range {
        start: Number(start.unwrap_or(a0).max(a0).max(b0)),
        end: Number(end.unwrap_or(a1).min(a1).min(b1)),
    };
    if range.start.0 > range.end.0 {
        return Err(fail(DiffError::NoOverlap));
    }

    let mut counts = BTreeMap::new();
    let mut mismatches = Vec::new();
    let mut total_mismatches = 0;
    for name in names {
        let spelled = spell_variable(name);
        let count = match (left.contains(name), right.contains(name)) {
            (true, true) => {
                let options = AnalogDiffOptions {
                    abs_tol: request.abs_tol,
                    rel_tol: request.rel_tol,
                    start,
                    end,
                    max_mismatches: request.limit - mismatches.len(),
                };
                let report = diff_raw_plots(a.plot(), b.plot(), name, &options).map_err(fail)?;
                mismatches.extend(report.mismatches.iter().map(|interval| RawEntry {
                    signal: spelled.clone(),
                    kind: "value",
                    start: Some(Number(interval.start)),
                    end: Some(Number(interval.end)),
                }));
                report.total_mismatches
            }
            (in_reference, _) => {
                if mismatches.len() < request.limit {
                    mismatches.push(RawEntry {
                        signal: spelled.clone(),
                        kind: if in_reference { "missing" } else { "extra" },
                        start: None,
                        end: None,
                    });
                }
                1
            }
        };
        total_mismatches += count;
        counts.insert(name, (spelled, count));
    }

    let signal_count = counts.len();
    let side = |source: &'a Source, extent: (f64, f64)| RawSide {
        context: source.context(),
        start: Some(Number(extent.0)),
        end: Some(Number(extent.1)),
    };
    Ok(RawReport {
        format: "raw",
        reference: side(reference, (a0, a1)),
        candidate: side(candidate, (b0, b1)),
        pass: total_mismatches == 0,
        abs_tol: Number(request.abs_tol),
        rel_tol: Number(request.rel_tol),
        range,
        limit: request.limit,
        signal_count,
        total_mismatches,
        signals: counts
            .into_values()
            .take(request.limit)
            .map(|(name, mismatches)| Count {
                name,
                mismatches,
                max_edge_offset_fs: None,
            })
            .collect(),
        truncated: total_mismatches > mismatches.len() || signal_count > request.limit,
        mismatches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spelled_name_reads_back_as_itself() {
        for name in ["v(out)", "v(a,b)", r"a\", r"a\,b", r"\pulse[7]"] {
            assert_eq!(read_variable(&spell_variable(name)), name);
        }
        // A lone backslash is taken as `wq signals` writes it.
        assert_eq!(read_variable(r"a\b"), r"a\b");
        for path in [r"top.a\.b", r"top.a\\", r"top.x\,y", "top.x,y"] {
            assert_eq!(read_path(&spell_path(path)), path);
        }
    }
}
