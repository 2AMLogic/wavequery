//! VCD query execution, signal timeline summarization, glitch/pulse detection,
//! and optional Golden-vs-Revised differential verification via `wavequery::diff::diff_vcd`.

use crate::json::{error_envelope, Json, Obj};
use crate::protocol::Request;
use std::collections::BTreeMap;
use std::io::Cursor;
use wavequery::diff::{diff_vcd, VcdDiffOptions, VcdMismatchKind};
use wavequery::model::{
    BitRange, Declaration, Logic, PackedVector, ScopeKind, SignalId, TimeUnit, Timescale, Trace,
    Transition, Value, VarKind,
};
use wavequery::parse_vcd;

pub fn execute_vcd(req: &Request) -> String {
    let trace = match parse_vcd(Cursor::new(&req.data)) {
        Ok(t) => t,
        Err(err) => return error_envelope(&err.to_string()),
    };

    let ref_trace = match &req.ref_data {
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

    let tick_fs = trace.timescale.map_or(1_000_000u128, timescale_fs);
    let window_merged = trace.window(w_start, w_end, req.max_events);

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

    // Index reference declarations by canonical diff path when diffing.
    let mut ref_by_path: BTreeMap<String, (&Trace, &Declaration, u128)> = BTreeMap::new();
    if let Some(rt) = &ref_trace {
        let rt_fs = rt.timescale.map_or(tick_fs, timescale_fs);
        for decl in rt.declarations() {
            ref_by_path
                .entry(canonical_diff_path(rt, decl))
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

    // Build the compact agent summary JSON first so we can report its exact byte size.
    let mut summary_json = Json::new();
    summary_json.object(|o| {
        o.field_str("format", "vcd");
        write_timescale_field(o, trace.timescale);
        o.field_array("windowTicks", |a| {
            a.elem_f64(w_start as f64);
            a.elem_f64(w_end as f64);
        });
        o.field_usize("windowEventCount", window_merged.events.len());
        o.field_bool("windowTruncated", window_merged.truncated);
        o.field_array("signals", |arr| {
            for &(primary_idx, ref alias_indices) in &signal_groups {
                let decl = &trace.declarations()[primary_idx];
                let timeline = trace.transitions(decl.signal).unwrap_or(&[]);
                let stats = analyze_digital_timeline(&trace, decl, timeline, w_start, w_end);
                arr.elem_object(|so| {
                    so.field_str("path", &display_path(&trace, decl));
                    so.field_str("kind", var_kind_name(decl.kind));
                    so.field_usize("width", decl.width);
                    if !alias_indices.is_empty() {
                        so.field_usize("aliasCount", alias_indices.len());
                    }
                    so.field_usize("windowTransitions", stats.window_changes);
                    if decl.width == 1 && !is_real_kind(decl.kind) {
                        so.field_usize("risingEdges", stats.rising);
                        so.field_usize("fallingEdges", stats.falling);
                        if stats.hazards > 0 {
                            so.field_usize("xzTransitions", stats.hazards);
                        }
                        if let Some(pulse) = stats.min_pulse {
                            so.field_object("shortestPulse", |po| {
                                po.field_u64("durationTicks", pulse.duration);
                                po.field_u64("startTick", pulse.start);
                                po.field_u64("endTick", pulse.end);
                                po.field_str("polarity", pulse.polarity);
                            });
                        }
                    }
                    if let Some(v) = trace.value_at(decl.signal, w_end) {
                        so.field_str("valueAtEnd", &compact_value_label(v));
                    }
                });
            }
        });
        if let Some(Ok(report)) = &diff_result {
            o.field_object("diff", |d| {
                d.field_bool("pass", report.pass);
                d.field_usize("totalMismatches", report.total_mismatches);
                d.field_u64("timeTolFs", req.diff_time_tol_fs);
                d.field_bool("truncated", report.truncated);
                d.field_array("mismatches", |ma| {
                    for m in report.mismatches.iter().take(16) {
                        ma.elem_object(|mo| {
                            mo.field_str("signal", &m.signal);
                            mo.field_str("kind", &mismatch_kind_label(&m.kind));
                            if let Some(win) = m.window {
                                mo.field_u128("startFs", win.start);
                                mo.field_u128("endFs", win.end);
                            }
                        });
                    }
                });
            });
        }
    });
    let summary_str = summary_json.into_string();
    let summary_bytes = summary_str.len();
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    let mut out = Json::new();
    out.object(|o| {
        o.field_bool("ok", true);
        o.field_str("format", "vcd");
        o.field_opt_str("date", trace.date.as_deref());
        o.field_opt_str("version", trace.version.as_deref());
        write_timescale_field(o, trace.timescale);
        o.field_u64("endTime", end_time);
        o.field_u64("windowStart", w_start);
        o.field_u64("windowEnd", w_end);
        o.field_usize("maxEvents", req.max_events);
        o.field_usize("scopeCount", trace.scopes().len());
        o.field_usize("declarationCount", trace.declarations().len());

        o.field_object("windowEvents", |we| {
            we.field_usize("count", window_merged.events.len());
            we.field_bool("truncated", window_merged.truncated);
        });

        write_token_metrics(o, raw_bytes, summary_bytes);
        o.field_raw("agentSummary", &summary_str);

        o.field_array("scopes", |sa| {
            for (idx, scope) in trace.scopes().iter().enumerate() {
                sa.elem_object(|so| {
                    so.field_usize("id", idx);
                    so.field_str("name", &scope.name);
                    so.field_str("kind", scope_kind_name(scope.kind));
                    match scope.parent {
                        Some(p) => so.field_usize("parent", p),
                        None => so.field_null("parent"),
                    }
                });
            }
        });

        o.field_array("signals", |sa| {
            for &(primary_idx, ref alias_indices) in &signal_groups {
                let decl = &trace.declarations()[primary_idx];
                let timeline = trace.transitions(decl.signal).unwrap_or(&[]);
                let stats = analyze_digital_timeline(&trace, decl, timeline, w_start, w_end);
                let diff_path = canonical_diff_path(&trace, decl);

                sa.elem_object(|so| {
                    so.field_str("path", &display_path(&trace, decl));
                    so.field_str("diffPath", &diff_path);
                    so.field_str("name", &short_name(decl));
                    so.field_str("scope", &scope_path(&trace, decl.scope));
                    so.field_str("kind", var_kind_name(decl.kind));
                    so.field_usize("width", decl.width);
                    so.field_bool("isReal", is_real_kind(decl.kind));
                    so.field_usize("totalTransitions", timeline.len());
                    so.field_array("aliases", |aa| {
                        for &alias_idx in alias_indices {
                            let alias_decl = &trace.declarations()[alias_idx];
                            aa.elem_str(&display_path(&trace, alias_decl));
                        }
                    });
                    so.field_object("edgeCounts", |eo| {
                        eo.field_usize("rising", stats.rising);
                        eo.field_usize("falling", stats.falling);
                        eo.field_usize("hazards", stats.hazards);
                        eo.field_usize("windowChanges", stats.window_changes);
                    });
                    match stats.min_pulse {
                        Some(pulse) => so.field_object("minPulse", |po| {
                            po.field_u64("durationTicks", pulse.duration);
                            po.field_u64("startTick", pulse.start);
                            po.field_u64("endTick", pulse.end);
                            po.field_str("polarity", pulse.polarity);
                        }),
                        None => so.field_null("minPulse"),
                    }

                    write_optional_value_field(
                        so,
                        "initialValue",
                        trace.value_at(decl.signal, w_start),
                    );
                    let (sliced, truncated) =
                        slice_transitions(timeline, w_start, w_end, req.max_events);
                    so.field_bool("truncated", truncated);
                    so.field_array("transitions", |ta| {
                        for tr in sliced {
                            ta.elem_object(|to| {
                                to.field_f64("t", tr.time as f64);
                                write_value_fields(to, &tr.value);
                            });
                        }
                    });

                    // Attach reference timeline scaled into candidate tick coordinates when diffing.
                    if let Some(&(rt, rdecl, rt_fs)) = ref_by_path.get(&diff_path) {
                        let scale = rt_fs as f64 / tick_fs as f64;
                        let ref_start_tick = ((w_start as f64) / scale).floor().max(0.0) as u64;
                        let ref_end_tick = ((w_end as f64) / scale).ceil().max(0.0) as u64;
                        let rtimeline = rt.transitions(rdecl.signal).unwrap_or(&[]);
                        let (rsliced, rtrunc) = slice_transitions(
                            rtimeline,
                            ref_start_tick,
                            ref_end_tick,
                            req.max_events,
                        );
                        so.field_object("reference", |ro| {
                            write_optional_value_field(
                                ro,
                                "initialValue",
                                rt.value_at(rdecl.signal, ref_start_tick),
                            );
                            ro.field_bool("truncated", rtrunc);
                            ro.field_array("transitions", |rta| {
                                for tr in rsliced {
                                    rta.elem_object(|to| {
                                        to.field_f64("t", (tr.time as f64) * scale);
                                        write_value_fields(to, &tr.value);
                                    });
                                }
                            });
                        });
                    } else {
                        so.field_null("reference");
                    }
                });
            }
        });

        match &diff_result {
            Some(Ok(report)) => {
                o.field_object("diff", |d| {
                    d.field_bool("pass", report.pass);
                    d.field_usize("totalMismatches", report.total_mismatches);
                    d.field_bool("truncated", report.truncated);
                    d.field_u64("timeTolFs", req.diff_time_tol_fs);
                    d.field_array("perSignal", |psa| {
                        for (sig, count) in &report.per_signal {
                            psa.elem_object(|po| {
                                po.field_str("signal", sig);
                                po.field_usize("count", *count);
                            });
                        }
                    });
                    d.field_array("mismatches", |ma| {
                        for m in &report.mismatches {
                            ma.elem_object(|mo| {
                                mo.field_str("signal", &m.signal);
                                mo.field_str("kind", &mismatch_kind_label(&m.kind));
                                match m.window {
                                    Some(win) => {
                                        mo.field_u128("startFs", win.start);
                                        mo.field_u128("endFs", win.end);
                                        mo.field_f64(
                                            "startTicks",
                                            (win.start as f64) / (tick_fs as f64),
                                        );
                                        mo.field_f64(
                                            "endTicks",
                                            (win.end as f64) / (tick_fs as f64),
                                        );
                                    }
                                    None => {
                                        mo.field_null("startFs");
                                        mo.field_null("endFs");
                                        mo.field_null("startTicks");
                                        mo.field_null("endTicks");
                                    }
                                }
                            });
                        }
                    });
                });
            }
            Some(Err(err)) => {
                o.field_object("diff", |d| {
                    d.field_bool("pass", false);
                    d.field_str("error", &err.to_string());
                });
            }
            None => o.field_null("diff"),
        }
    });
    out.into_string()
}

pub fn write_token_metrics(o: &mut Obj<'_>, raw_bytes: usize, summary_bytes: usize) {
    let raw_tokens = raw_bytes.div_ceil(4);
    let summary_tokens = summary_bytes.div_ceil(4);
    let ratio = if summary_bytes > 0 {
        raw_bytes as f64 / summary_bytes as f64
    } else {
        1.0
    };
    o.field_object("tokenMetrics", |tm| {
        tm.field_usize("rawBytes", raw_bytes);
        tm.field_usize("summaryJsonBytes", summary_bytes);
        tm.field_usize("estimatedRawTokens", raw_tokens);
        tm.field_usize("estimatedSummaryTokens", summary_tokens);
        tm.field_f64("compressionRatio", ratio);
    });
}

#[derive(Clone, Copy)]
struct MinPulse {
    duration: u64,
    start: u64,
    end: u64,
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

    if decl.width != 1 || is_real_kind(decl.kind) {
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
                    Some(existing) => dur < existing.duration,
                    None => true,
                };
                if replace {
                    stats.min_pulse = Some(MinPulse {
                        duration: dur,
                        start: entered_at,
                        end: tr.time,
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

fn write_optional_value_field(o: &mut Obj<'_>, key: &str, value: Option<&Value>) {
    match value {
        Some(v) => o.field_object(key, |vo| write_value_fields(vo, v)),
        None => o.field_null(key),
    }
}

fn write_value_fields(o: &mut Obj<'_>, value: &Value) {
    match value {
        Value::Scalar(logic) => {
            o.field_str("kind", "scalar");
            o.field_str("state", logic_char(*logic));
        }
        Value::Vector(vec) => {
            let (bits, hex, has_xz) = format_vector(vec);
            o.field_str("kind", "vector");
            o.field_str("bits", &bits);
            o.field_str("hex", &hex);
            o.field_bool("hasXz", has_xz);
        }
        Value::Real(num) => {
            o.field_str("kind", "real");
            o.field_f64("real", *num);
        }
    }
}

fn compact_value_label(value: &Value) -> String {
    match value {
        Value::Scalar(l) => logic_char(*l).to_owned(),
        Value::Vector(v) => format_vector(v).1,
        Value::Real(r) => format!("{r}"),
    }
}

fn format_vector(vec: &PackedVector) -> (String, String, bool) {
    let width = vec.width();
    let shown = width.min(128);
    let mut bits = String::with_capacity(shown + 3);
    for i in (0..shown).rev() {
        let digit = vec.bit(i).unwrap_or(Logic::X);
        bits.push_str(logic_char(digit));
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

fn logic_char(logic: Logic) -> &'static str {
    match logic {
        Logic::Zero => "0",
        Logic::One => "1",
        Logic::X => "x",
        Logic::Z => "z",
    }
}

fn is_real_kind(kind: VarKind) -> bool {
    matches!(kind, VarKind::Real | VarKind::Realtime)
}

fn timescale_fs(ts: Timescale) -> u128 {
    let unit = match ts.unit {
        TimeUnit::S => 1_000_000_000_000_000,
        TimeUnit::Ms => 1_000_000_000_000,
        TimeUnit::Us => 1_000_000_000,
        TimeUnit::Ns => 1_000_000,
        TimeUnit::Ps => 1_000,
        TimeUnit::Fs => 1,
    };
    u128::from(ts.magnitude) * unit
}

fn time_unit_name(unit: TimeUnit) -> &'static str {
    match unit {
        TimeUnit::S => "s",
        TimeUnit::Ms => "ms",
        TimeUnit::Us => "us",
        TimeUnit::Ns => "ns",
        TimeUnit::Ps => "ps",
        TimeUnit::Fs => "fs",
    }
}

fn write_timescale_field(o: &mut Obj<'_>, ts: Option<Timescale>) {
    match ts {
        Some(scale) => {
            let unit_str = time_unit_name(scale.unit);
            let label = format!("{}{}", scale.magnitude, unit_str);
            o.field_object("timescale", |to| {
                to.field_u64("magnitude", u64::from(scale.magnitude));
                to.field_str("unit", unit_str);
                to.field_u128("tickFs", timescale_fs(scale));
                to.field_str("label", &label);
            });
        }
        None => o.field_null("timescale"),
    }
}

fn scope_kind_name(kind: ScopeKind) -> &'static str {
    match kind {
        ScopeKind::Module => "module",
        ScopeKind::Task => "task",
        ScopeKind::Function => "function",
        ScopeKind::Begin => "begin",
        ScopeKind::Fork => "fork",
    }
}

fn var_kind_name(kind: VarKind) -> &'static str {
    match kind {
        VarKind::Wire => "wire",
        VarKind::Reg => "reg",
        VarKind::Logic => "logic",
        VarKind::Integer => "integer",
        VarKind::Real => "real",
        VarKind::Parameter => "parameter",
        VarKind::Event => "event",
        VarKind::Time => "time",
        VarKind::Realtime => "realtime",
        VarKind::Supply0 => "supply0",
        VarKind::Supply1 => "supply1",
        VarKind::Tri => "tri",
        VarKind::Tri0 => "tri0",
        VarKind::Tri1 => "tri1",
        VarKind::Triand => "triand",
        VarKind::Trior => "trior",
        VarKind::Trireg => "trireg",
        VarKind::Wand => "wand",
        VarKind::Wor => "wor",
    }
}

fn scope_path(trace: &Trace, mut scope: Option<usize>) -> String {
    let mut parts = Vec::new();
    while let Some(idx) = scope {
        let s = &trace.scopes()[idx];
        parts.push(s.name.as_str());
        scope = s.parent;
    }
    parts.reverse();
    parts.join(".")
}

fn short_name(decl: &Declaration) -> String {
    let mut out = decl.reference.clone();
    append_range(&mut out, decl.range);
    out
}

fn display_path(trace: &Trace, decl: &Declaration) -> String {
    let sp = scope_path(trace, decl.scope);
    let mut out = if sp.is_empty() {
        decl.reference.clone()
    } else {
        format!("{sp}.{}", decl.reference)
    };
    append_range(&mut out, decl.range);
    out
}

/// Matches the path escaping used by `wavequery::diff::diff_vcd`.
fn canonical_diff_path(trace: &Trace, decl: &Declaration) -> String {
    let mut names = vec![decl.reference.as_str()];
    let mut parent = decl.scope;
    while let Some(idx) = parent {
        let s = &trace.scopes()[idx];
        names.push(s.name.as_str());
        parent = s.parent;
    }
    let mut path = String::new();
    for (i, name) in names.into_iter().rev().enumerate() {
        if i > 0 {
            path.push('.');
        }
        for ch in name.chars() {
            if matches!(ch, '.' | '[' | ']' | '\\') {
                path.push('\\');
            }
            path.push(ch);
        }
    }
    append_range(&mut path, decl.range);
    path
}

fn append_range(out: &mut String, range: Option<BitRange>) {
    match range {
        Some(BitRange::Index(i)) => out.push_str(&format!("[{i}]")),
        Some(BitRange::Range(l, r)) => out.push_str(&format!("[{l}:{r}]")),
        None => {}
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
