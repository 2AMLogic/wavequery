//! Digital (VCD and FST) query execution, signal timeline summarization,
//! glitch/pulse detection, and optional Golden-vs-Revised differential
//! verification via `wavequery::diff::diff_vcd`.
//!
//! The format hint selects the reader of the primary payload. The reference is
//! read as FST or VCD according to its own bytes.
//!
//! A signal carries `enum` (a position in `enums`), `nine_value` and `skipped`
//! where the file gives them. Declarations that share a timeline can be typed
//! differently: `enum` belongs to `path`, and `aliasEnums` names the table of
//! each alias that has one. The response holds at most `MAX_EVENTS` enum
//! labels, counted over all tables; a table that lost labels says
//! `"truncated": true`.

use crate::protocol::{FormatHint, Request};
use crate::response::{embedded, error_envelope, to_json, DiffOut, TokenMetrics};
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::io::Cursor;
use wavequery::diff::{diff_vcd, VcdDiff, VcdDiffOptions, VcdMismatch, VcdMismatchKind};
use wavequery::fst::{is_fst, parse_fst};
use wavequery::model::{
    Declaration, Logic, PackedVector, ScopeKind, SignalId, SkipReason, StringValue, Timescale,
    Trace, Transition, Value,
};
use wavequery::parse_vcd;

pub fn execute_digital(req: &Request) -> String {
    let (format, parsed) = if req.resolved_format() == FormatHint::Fst {
        ("fst", parse_fst(&req.data).map_err(|err| err.to_string()))
    } else {
        (
            "vcd",
            parse_vcd(Cursor::new(&req.data)).map_err(|err| err.to_string()),
        )
    };
    let trace = match parsed {
        Ok(t) => t,
        Err(err) => return error_envelope(&err),
    };

    let ref_trace = match &req.ref_data {
        Some(bytes) if is_fst(bytes) => match parse_fst(bytes) {
            Ok(t) => Some(t),
            Err(err) => return error_envelope(&format!("reference FST: {err}")),
        },
        Some(bytes) => match parse_vcd(Cursor::new(bytes)) {
            Ok(t) => Some(t),
            Err(err) => return error_envelope(&format!("reference VCD: {err}")),
        },
        None => None,
    };

    let end_time = match &ref_trace {
        Some(rt) => trace.end_time.max(rt.end_time),
        None => trace.end_time,
    };
    let w_start = req
        .t_start
        .map(|v| v.max(0.0).round() as u64)
        .unwrap_or(0)
        .min(end_time);
    let w_end = req
        .t_end
        .map(|v| v.max(0.0).round() as u64)
        .unwrap_or(end_time)
        .clamp(w_start, end_time);

    let tick_fs = trace.timescale.map_or(1_000_000u128, Timescale::tick_fs);

    // Group declarations by physical SignalId so aliases share a single timeline row.
    let mut signal_groups: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut seen: BTreeMap<SignalId, usize> = BTreeMap::new();
    for (idx, decl) in trace.declarations().iter().enumerate() {
        if let Some(&group_idx) = seen.get(&decl.signal) {
            signal_groups[group_idx].1.push(idx);
        } else {
            let group_idx = signal_groups.len();
            seen.insert(decl.signal, group_idx);
            signal_groups.push((idx, Vec::new()));
        }
    }

    // Index reference declarations by diff path when diffing.
    let mut ref_by_path: BTreeMap<String, (&Trace, &Declaration, u128)> = BTreeMap::new();
    if let Some(rt) = &ref_trace {
        let rt_fs = rt.timescale.map_or(tick_fs, Timescale::tick_fs);
        for decl in rt.declarations() {
            ref_by_path
                .entry(rt.diff_path(decl))
                .or_insert((rt, decl, rt_fs));
        }
    }

    let diff_result = ref_trace.as_ref().map(|rt| {
        let opts = VcdDiffOptions {
            time_tol_fs: req.diff_time_tol_fs,
            real_abs_tol: req.diff_abs_tol,
            real_rel_tol: req.diff_rel_tol,
            max_mismatches: req.max_events.min(256),
            signals: None,
        };
        diff_vcd(rt, &trace, &opts)
    });

    let (enums, declaration_enums) = enum_tables(&trace, &signal_groups, req.max_events);

    let rows: Vec<SignalRow<'_>> = signal_groups
        .iter()
        .map(|group| {
            let (primary_idx, alias_indices) = group;
            let decl = &trace.declarations()[*primary_idx];
            let timeline = trace.transitions(decl.signal).unwrap_or(&[]);
            SignalRow {
                decl,
                alias_indices,
                metadata: Metadata::new(&trace, *primary_idx, alias_indices, &declaration_enums),
                stats: analyze_digital_timeline(&trace, decl, timeline, w_start, w_end),
            }
        })
        .collect();
    let window_total: usize = rows.iter().map(|row| row.stats.window_changes).sum();
    let window_events = WindowEvents {
        count: window_total.min(req.max_events),
        truncated: window_total > req.max_events,
    };
    let timescale = trace.timescale.map(TimescaleOut::new);

    // Build the compact agent summary JSON first so we can report its exact byte size.
    let summary = VcdSummary {
        format,
        timescale: timescale.as_ref(),
        window_ticks: [w_start as f64, w_end as f64],
        window_event_count: window_events.count,
        window_truncated: window_events.truncated,
        signals: rows
            .iter()
            .map(|row| SummarySignal::new(&trace, row, w_end))
            .collect(),
        enums: &enums,
        diff: DiffOut::compared(diff_result.as_ref(), |report| VcdSummaryDiff {
            pass: report.pass,
            total_mismatches: report.total_mismatches,
            time_tol_fs: req.diff_time_tol_fs,
            truncated: report.truncated,
            mismatches: report
                .mismatches
                .iter()
                .take(16)
                .map(SummaryMismatch::from)
                .collect(),
        }),
    };
    let summary = match embedded(&summary) {
        Ok(summary) => summary,
        Err(message) => return error_envelope(&message),
    };
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    to_json(&VcdEnvelope {
        ok: true,
        format,
        date: trace.date.as_deref(),
        version: trace.version.as_deref(),
        timescale,
        end_time,
        window_start: w_start,
        window_end: w_end,
        max_events: req.max_events,
        scope_count: trace.scopes().len(),
        declaration_count: trace.declarations().len(),
        window_events,
        token_metrics: TokenMetrics::new(raw_bytes, &summary),
        agent_summary: &summary,
        scopes: trace
            .scopes()
            .iter()
            .enumerate()
            .map(|(id, scope)| ScopeOut {
                id,
                name: &scope.name,
                kind: scope_kind_name(scope.kind),
                parent: scope.parent,
            })
            .collect(),
        signals: rows
            .iter()
            .map(|row| signal_out(&trace, row, &ref_by_path, req, w_start, w_end, tick_fs))
            .collect(),
        enums: &enums,
        diff: DiffOut::compared(diff_result.as_ref(), |report| {
            VcdDiffOut::new(report, req, tick_fs)
        }),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VcdEnvelope<'a> {
    ok: bool,
    format: &'static str,
    date: Option<&'a str>,
    version: Option<&'a str>,
    timescale: Option<TimescaleOut>,
    end_time: u64,
    window_start: u64,
    window_end: u64,
    max_events: usize,
    scope_count: usize,
    declaration_count: usize,
    window_events: WindowEvents,
    token_metrics: TokenMetrics,
    agent_summary: &'a RawValue,
    scopes: Vec<ScopeOut<'a>>,
    signals: Vec<SignalOut>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    enums: &'a [EnumOut<'a>],
    diff: Option<DiffOut<VcdDiffOut<'a>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VcdSummary<'a> {
    format: &'static str,
    timescale: Option<&'a TimescaleOut>,
    window_ticks: [f64; 2],
    window_event_count: usize,
    window_truncated: bool,
    signals: Vec<SummarySignal>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    enums: &'a [EnumOut<'a>],
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<DiffOut<VcdSummaryDiff<'a>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TimescaleOut {
    magnitude: u64,
    unit: &'static str,
    tick_fs: u128,
    label: String,
}

impl TimescaleOut {
    fn new(scale: Timescale) -> Self {
        let unit = scale.unit.name();
        Self {
            magnitude: u64::from(scale.magnitude),
            unit,
            tick_fs: scale.tick_fs(),
            label: format!("{}{}", scale.magnitude, unit),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowEvents {
    count: usize,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopeOut<'a> {
    id: usize,
    name: &'a str,
    kind: &'static str,
    parent: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummarySignal {
    path: String,
    kind: &'static str,
    width: usize,
    #[serde(skip_serializing_if = "is_zero")]
    alias_count: usize,
    window_transitions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    rising_edges: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    falling_edges: Option<usize>,
    #[serde(skip_serializing_if = "is_zero")]
    xz_transitions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortest_pulse: Option<MinPulse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value_at_end: Option<SummaryValue>,
    #[serde(flatten)]
    metadata: Metadata,
}

impl SummarySignal {
    fn new(trace: &Trace, row: &SignalRow<'_>, w_end: u64) -> Self {
        let decl = row.decl;
        let stats = &row.stats;
        let scalar = decl.width == 1 && !decl.kind.is_real();
        Self {
            path: trace.display_path(decl),
            kind: decl.kind.name(),
            width: decl.width,
            alias_count: row.alias_indices.len(),
            window_transitions: stats.window_changes,
            rising_edges: scalar.then_some(stats.rising),
            falling_edges: scalar.then_some(stats.falling),
            xz_transitions: stats.hazards,
            shortest_pulse: if scalar { stats.min_pulse } else { None },
            value_at_end: trace.value_at(decl.signal, w_end).map(compact_value_label),
            metadata: row.metadata.clone(),
        }
    }
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SignalOut {
    path: String,
    diff_path: String,
    name: String,
    scope: String,
    kind: &'static str,
    width: usize,
    is_real: bool,
    total_transitions: usize,
    aliases: Vec<String>,
    edge_counts: EdgeCounts,
    min_pulse: Option<MinPulse>,
    initial_value: Option<ValueOut>,
    truncated: bool,
    transitions: Vec<TransitionOut>,
    reference: Option<ReferenceOut>,
    #[serde(flatten)]
    metadata: Metadata,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EdgeCounts {
    rising: usize,
    falling: usize,
    hazards: usize,
    window_changes: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReferenceOut {
    initial_value: Option<ValueOut>,
    truncated: bool,
    transitions: Vec<TransitionOut>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ValueOut {
    Scalar {
        kind: &'static str,
        state: &'static str,
    },
    Vector {
        kind: &'static str,
        bits: String,
        hex: String,
        #[serde(rename = "hasXz")]
        has_xz: bool,
    },
    Real {
        kind: &'static str,
        real: f64,
    },
    String {
        kind: &'static str,
        #[serde(flatten)]
        value: StringValue,
    },
}

impl ValueOut {
    fn new(value: &Value) -> Self {
        match value {
            Value::Scalar(logic) => Self::Scalar {
                kind: "scalar",
                state: logic.name(),
            },
            Value::Vector(vec) => {
                let (bits, hex, has_xz) = format_vector(vec);
                Self::Vector {
                    kind: "vector",
                    bits,
                    hex,
                    has_xz,
                }
            }
            Value::String(value) => Self::String {
                kind: "string",
                value: value.clone(),
            },
            Value::Real(real) => Self::Real {
                kind: "real",
                real: *real,
            },
        }
    }
}

#[derive(Serialize)]
struct TransitionOut {
    t: f64,
    #[serde(flatten)]
    value: ValueOut,
}

impl TransitionOut {
    fn new(t: f64, value: &Value) -> Self {
        Self {
            t,
            value: ValueOut::new(value),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VcdDiffOut<'a> {
    pass: bool,
    total_mismatches: usize,
    truncated: bool,
    time_tol_fs: u64,
    per_signal: Vec<SignalCount<'a>>,
    mismatches: Vec<VcdMismatchOut<'a>>,
}

#[derive(Serialize)]
struct SignalCount<'a> {
    signal: &'a str,
    count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VcdMismatchOut<'a> {
    signal: &'a str,
    kind: String,
    start_fs: Option<u128>,
    end_fs: Option<u128>,
    start_ticks: Option<f64>,
    end_ticks: Option<f64>,
}

impl<'a> VcdDiffOut<'a> {
    fn new(report: &'a VcdDiff, req: &Request, tick_fs: u128) -> Self {
        Self {
            pass: report.pass,
            total_mismatches: report.total_mismatches,
            truncated: report.truncated,
            time_tol_fs: req.diff_time_tol_fs,
            per_signal: report
                .per_signal
                .iter()
                .map(|(signal, count)| SignalCount {
                    signal,
                    count: *count,
                })
                .collect(),
            mismatches: report
                .mismatches
                .iter()
                .map(|mismatch| VcdMismatchOut {
                    signal: &mismatch.signal,
                    kind: mismatch_kind_label(&mismatch.kind),
                    start_fs: mismatch.window.map(|window| window.start),
                    end_fs: mismatch.window.map(|window| window.end),
                    start_ticks: mismatch
                        .window
                        .map(|window| (window.start as f64) / (tick_fs as f64)),
                    end_ticks: mismatch
                        .window
                        .map(|window| (window.end as f64) / (tick_fs as f64)),
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VcdSummaryDiff<'a> {
    pass: bool,
    total_mismatches: usize,
    time_tol_fs: u64,
    truncated: bool,
    mismatches: Vec<SummaryMismatch<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryMismatch<'a> {
    signal: &'a str,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_fs: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_fs: Option<u128>,
}

impl<'a> From<&'a VcdMismatch> for SummaryMismatch<'a> {
    fn from(mismatch: &'a VcdMismatch) -> Self {
        Self {
            signal: &mismatch.signal,
            kind: mismatch_kind_label(&mismatch.kind),
            start_fs: mismatch.window.map(|window| window.start),
            end_fs: mismatch.window.map(|window| window.end),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct MinPulse {
    duration_ticks: u64,
    start_tick: u64,
    end_tick: u64,
    polarity: &'static str,
}

#[derive(Default)]
struct TimelineStats {
    rising: usize,
    falling: usize,
    hazards: usize,
    window_changes: usize,
    min_pulse: Option<MinPulse>,
}

struct SignalRow<'a> {
    decl: &'a Declaration,
    alias_indices: &'a [usize],
    stats: TimelineStats,
    metadata: Metadata,
}

/// What a file says about how to read a signal's values. Each member is left
/// out where it has nothing to say.
#[derive(Clone, Serialize)]
struct Metadata {
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    enumeration: Option<usize>,
    #[serde(rename = "aliasEnums", skip_serializing_if = "Vec::is_empty")]
    alias_enums: Vec<AliasEnum>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    nine_value: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<&'static str>,
}

impl Metadata {
    /// The metadata of a row: the enumeration of each of its declarations, and
    /// the flags taken over all of them.
    fn new(trace: &Trace, primary: usize, aliases: &[usize], enums: &[Option<usize>]) -> Self {
        let declarations = || {
            std::iter::once(primary)
                .chain(aliases.iter().copied())
                .map(|index| &trace.declarations()[index])
        };
        Self {
            enumeration: enums[primary],
            alias_enums: aliases
                .iter()
                .filter_map(|&index| {
                    Some(AliasEnum {
                        path: trace.display_path(&trace.declarations()[index]),
                        enumeration: enums[index]?,
                    })
                })
                .collect(),
            nine_value: declarations().any(|decl| decl.nine_value),
            skipped: declarations()
                .find_map(|decl| decl.skipped)
                .map(SkipReason::name),
        }
    }
}

/// The enumeration table of one alias of a row.
#[derive(Clone, Serialize)]
struct AliasEnum {
    path: String,
    #[serde(rename = "enum")]
    enumeration: usize,
}

#[derive(Serialize)]
struct EnumOut<'a> {
    name: &'a str,
    /// Each value with its label, in the file's order.
    labels: Vec<EnumLabelOut<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

#[derive(Serialize)]
struct EnumLabelOut<'a> {
    value: &'a str,
    label: &'a str,
}

/// The enumeration tables the declarations of the signal groups refer to, each
/// once, in the order first referred to, and each declaration's position in that
/// list. `limit` bounds the labels of all tables together.
fn enum_tables<'a>(
    trace: &'a Trace,
    groups: &[(usize, Vec<usize>)],
    limit: usize,
) -> (Vec<EnumOut<'a>>, Vec<Option<usize>>) {
    let mut positions = BTreeMap::new();
    let mut tables = Vec::new();
    let mut budget = limit;
    let mut declaration_enums = vec![None; trace.declarations().len()];
    for &index in groups
        .iter()
        .flat_map(|(primary, aliases)| std::iter::once(primary).chain(aliases))
    {
        let Some(at) = trace.declarations()[index].enum_table else {
            continue;
        };
        declaration_enums[index] = Some(*positions.entry(at).or_insert_with(|| {
            let table = &trace.enums[at];
            let labels: Vec<_> = table
                .labels
                .iter()
                .take(budget)
                .map(|label| EnumLabelOut {
                    value: &label.value,
                    label: &label.label,
                })
                .collect();
            budget -= labels.len();
            tables.push(EnumOut {
                name: &table.name,
                truncated: labels.len() < table.labels.len(),
                labels,
            });
            tables.len() - 1
        }));
    }
    (tables, declaration_enums)
}

fn signal_out(
    trace: &Trace,
    row: &SignalRow<'_>,
    ref_by_path: &BTreeMap<String, (&Trace, &Declaration, u128)>,
    req: &Request,
    w_start: u64,
    w_end: u64,
    tick_fs: u128,
) -> SignalOut {
    let decl = row.decl;
    let stats = &row.stats;
    let diff_path = trace.diff_path(decl);
    let timeline = trace.transitions(decl.signal).unwrap_or(&[]);
    let (transitions, truncated) = slice_transitions(timeline, w_start, w_end, req.max_events);

    // Attach reference timeline scaled into candidate tick coordinates when diffing.
    let reference = ref_by_path.get(&diff_path).map(|&(rt, rdecl, rt_fs)| {
        let scale = rt_fs as f64 / tick_fs as f64;
        let ref_start_tick = ((w_start as f64) / scale).floor().max(0.0) as u64;
        let ref_end_tick = ((w_end as f64) / scale).ceil().max(0.0) as u64;
        let (rsliced, rtrunc) = slice_transitions(
            rt.transitions(rdecl.signal).unwrap_or(&[]),
            ref_start_tick,
            ref_end_tick,
            req.max_events,
        );
        ReferenceOut {
            initial_value: rt.value_at(rdecl.signal, ref_start_tick).map(ValueOut::new),
            truncated: rtrunc,
            transitions: rsliced
                .iter()
                .map(|tr| TransitionOut::new((tr.time as f64) * scale, &tr.value))
                .collect(),
        }
    });

    SignalOut {
        path: trace.display_path(decl),
        diff_path,
        name: short_name(decl),
        scope: trace.scope_path(decl.scope),
        kind: decl.kind.name(),
        width: decl.width,
        is_real: decl.kind.is_real(),
        total_transitions: timeline.len(),
        aliases: row
            .alias_indices
            .iter()
            .map(|&alias_idx| trace.display_path(&trace.declarations()[alias_idx]))
            .collect(),
        edge_counts: EdgeCounts {
            rising: stats.rising,
            falling: stats.falling,
            hazards: stats.hazards,
            window_changes: stats.window_changes,
        },
        min_pulse: stats.min_pulse,
        initial_value: trace.value_at(decl.signal, w_start).map(ValueOut::new),
        truncated,
        transitions: transitions
            .iter()
            .map(|tr| TransitionOut::new(tr.time as f64, &tr.value))
            .collect(),
        reference,
        metadata: row.metadata.clone(),
    }
}

fn analyze_digital_timeline(
    trace: &Trace,
    decl: &Declaration,
    timeline: &[Transition],
    w_start: u64,
    w_end: u64,
) -> TimelineStats {
    let mut stats = TimelineStats::default();
    let start_idx = timeline.partition_point(|tr| tr.time < w_start);
    let end_idx = timeline.partition_point(|tr| tr.time <= w_end);
    stats.window_changes = end_idx.saturating_sub(start_idx);

    if decl.width != 1 || decl.kind.is_real() {
        return stats;
    }

    let mut prev: Option<Logic> = match trace.value_at(decl.signal, w_start) {
        Some(Value::Scalar(l)) if start_idx > 0 => Some(*l),
        _ => None,
    };
    let mut active_pulse: Option<(Logic, u64)> = None;

    for tr in &timeline[start_idx..end_idx] {
        let Value::Scalar(curr) = tr.value else {
            continue;
        };
        if prev == Some(curr) {
            continue;
        }
        if let Some((pulse_level, entered_at)) = active_pulse {
            if curr != pulse_level && tr.time > entered_at {
                let dur = tr.time - entered_at;
                let polarity = if pulse_level == Logic::One {
                    "high"
                } else {
                    "low"
                };
                let replace = match stats.min_pulse {
                    Some(existing) => dur < existing.duration_ticks,
                    None => true,
                };
                if replace {
                    stats.min_pulse = Some(MinPulse {
                        duration_ticks: dur,
                        start_tick: entered_at,
                        end_tick: tr.time,
                        polarity,
                    });
                }
            }
        }
        match (prev, curr) {
            (Some(Logic::Zero), Logic::One) => {
                stats.rising += 1;
                active_pulse = Some((Logic::One, tr.time));
            }
            (Some(Logic::One), Logic::Zero) => {
                stats.falling += 1;
                active_pulse = Some((Logic::Zero, tr.time));
            }
            (_, Logic::X | Logic::Z) => {
                if prev.is_some() {
                    stats.hazards += 1;
                }
                active_pulse = None;
            }
            (Some(Logic::X | Logic::Z), Logic::Zero | Logic::One) => {
                stats.hazards += 1;
                active_pulse = Some((curr, tr.time));
            }
            (None, _) => {
                active_pulse = None;
            }
            _ => {}
        }
        prev = Some(curr);
    }

    stats
}

fn slice_transitions(
    timeline: &[Transition],
    w_start: u64,
    w_end: u64,
    max_events: usize,
) -> (&[Transition], bool) {
    let start_idx = timeline.partition_point(|tr| tr.time < w_start);
    let end_idx = timeline.partition_point(|tr| tr.time <= w_end);
    let window = &timeline[start_idx..end_idx];
    // Collapse same-timestamp intermediate writes on the client side or return bounded slice.
    if window.len() > max_events {
        (&window[..max_events], true)
    } else {
        (window, false)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum SummaryValue {
    Label(String),
    String(StringValue),
}

fn compact_value_label(value: &Value) -> SummaryValue {
    match value {
        Value::Scalar(l) => SummaryValue::Label(l.name().to_owned()),
        Value::Vector(v) => SummaryValue::Label(format_vector(v).1),
        Value::Real(r) => SummaryValue::Label(format!("{r}")),
        Value::String(value) => SummaryValue::String(value.clone()),
    }
}

fn format_vector(vec: &PackedVector) -> (String, String, bool) {
    let width = vec.width();
    let shown = width.min(128);
    let mut bits = String::with_capacity(shown + 3);
    for i in (0..shown).rev() {
        let digit = vec.bit(i).unwrap_or(Logic::X);
        bits.push_str(digit.name());
    }
    if width > shown {
        bits.push_str("...");
    }

    let nibbles = shown.div_ceil(4).max(1);
    let mut hex = String::with_capacity(nibbles + 2);
    hex.push_str("0x");
    let mut has_xz = false;
    for nib in (0..nibbles).rev() {
        let lo = nib * 4;
        let hi = (lo + 4).min(shown);
        let mut any_x = false;
        let mut any_z = false;
        let mut accum = 0u8;
        for bit_idx in lo..hi {
            match vec.bit(bit_idx).unwrap_or(Logic::X) {
                Logic::Zero => {}
                Logic::One => accum |= 1u8 << (bit_idx - lo),
                Logic::X => any_x = true,
                Logic::Z => any_z = true,
            }
        }
        if any_x {
            has_xz = true;
            hex.push('X');
        } else if any_z {
            has_xz = true;
            hex.push('Z');
        } else {
            hex.push(char::from(b"0123456789ABCDEF"[usize::from(accum)]));
        }
    }

    (bits, hex, has_xz)
}

fn scope_kind_name(kind: ScopeKind) -> &'static str {
    kind.name()
}

fn short_name(decl: &Declaration) -> String {
    match decl.range {
        Some(range) => format!("{}{range}", decl.reference),
        None => decl.reference.clone(),
    }
}

fn mismatch_kind_label(kind: &VcdMismatchKind) -> String {
    match kind {
        VcdMismatchKind::Missing => String::from("missing"),
        VcdMismatchKind::Extra => String::from("extra"),
        VcdMismatchKind::Width { expected, actual } => {
            format!("width({expected}!={actual})")
        }
        VcdMismatchKind::Kind => String::from("kind"),
        VcdMismatchKind::Undefined => String::from("undefined"),
        VcdMismatchKind::Value => String::from("value"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn femtosecond_coordinates_keep_every_digit() {
        let mismatch = VcdMismatchOut {
            signal: "top.a",
            kind: String::from("value"),
            start_fs: Some(u128::MAX),
            end_fs: Some(u128::MAX),
            start_ticks: None,
            end_ticks: None,
        };
        assert!(to_json(&mismatch).contains(r#""startFs":340282366920938463463374607431768211455"#));
    }
}
