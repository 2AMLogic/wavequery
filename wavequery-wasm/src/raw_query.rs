//! SPICE `.raw` query execution, `wavequery::analog::Waveform` measurements
//! (interpolated crossings, time-weighted statistics, 10%-90% slew, and exact
//! segment settling time), plus optional differential verification via
//! `wavequery::diff::diff_raw_plots`.

use crate::protocol::Request;
use crate::response::{embedded, error_envelope, to_json, DiffOut, TokenMetrics};
use serde::Serialize;
use serde_json::value::RawValue;
use wavequery::analog::{self, Edge, Stats, Waveform};
use wavequery::diff::{diff_raw_plots, AnalogDiffOptions};
use wavequery::spice_raw::{Complex, Plot, RawFile, Signal};

pub fn execute_raw(req: &Request) -> String {
    let raw = match RawFile::parse(&req.data) {
        Ok(r) => r,
        Err(err) => return error_envelope(&err.to_string()),
    };

    let ref_raw = match &req.ref_data {
        Some(bytes) => match RawFile::parse(bytes) {
            Ok(r) => Some(r),
            Err(err) => return error_envelope(&format!("reference rawfile: {err}")),
        },
        None => None,
    };

    let plot_idx = if req.plot_index < raw.plots().len() {
        req.plot_index
    } else {
        0
    };
    let Some(plot) = raw.plot(plot_idx) else {
        return error_envelope("rawfile contains no plots");
    };

    if plot.is_complex() {
        return execute_complex_plot(req, &raw, plot, plot_idx, ref_raw.as_ref());
    }

    execute_real_plot(req, &raw, plot, plot_idx, ref_raw.as_ref())
}

struct PreparedRealSignal {
    name: String,
    kind: String,
    times: Vec<f64>,
    values: Vec<f64>,
}

#[derive(Serialize)]
struct CrossingEvent {
    #[serde(rename = "t")]
    time: f64,
    edge: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SlewMetrics {
    direction: &'static str,
    v10: f64,
    v50: f64,
    v90: f64,
    t10: Option<f64>,
    t50: Option<f64>,
    t90: Option<f64>,
    transition_time: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettlingMetrics {
    target: f64,
    pct: f64,
    tolerance: f64,
    band_low: f64,
    band_high: f64,
    settled_at: Option<f64>,
    settled_at_1_pct: Option<f64>,
    settled_at_2_pct: Option<f64>,
    settled_at_5_pct: Option<f64>,
}

struct FocusMeasurements {
    signal_name: String,
    stats: Stats,
    initial_value: f64,
    final_value: f64,
    min_at: f64,
    max_at: f64,
    droop_from_initial: f64,
    overshoot_above_final: f64,
    threshold: f64,
    hysteresis: f64,
    rising_count: usize,
    falling_count: usize,
    crossings: Vec<CrossingEvent>,
    crossings_truncated: bool,
    slew: Option<SlewMetrics>,
    settling: SettlingMetrics,
}

fn execute_real_plot(
    req: &Request,
    raw: &RawFile,
    plot: &Plot,
    plot_idx: usize,
    ref_raw: Option<&RawFile>,
) -> String {
    let scale_var = &plot.variables()[0];
    let Some(raw_axis) = plot.scale().as_real() else {
        return error_envelope("expected real scale column");
    };
    if raw_axis.is_empty() {
        return error_envelope("SPICE plot contains 0 sample points");
    }

    // Prepare strictly-increasing columns for Waveform::new (handles rawfiles as-is,
    // and sanitizes duplicate restart timestamps if a third-party deck wrote any).
    let mut prepared: Vec<PreparedRealSignal> = Vec::new();
    for (idx, var) in plot.variables().iter().enumerate().skip(1) {
        let Some(Signal::Real(col)) = plot.signal_at(idx) else {
            continue;
        };
        let (times, values) = ensure_strictly_increasing(raw_axis, col);
        if !times.is_empty() {
            prepared.push(PreparedRealSignal {
                name: var.name().to_owned(),
                kind: var.kind().to_owned(),
                times,
                values,
            });
        }
    }

    // If the plot has only 1 variable (the scale itself), expose it so it still renders.
    if prepared.is_empty() {
        let (times, values) = ensure_strictly_increasing(raw_axis, raw_axis);
        prepared.push(PreparedRealSignal {
            name: scale_var.name().to_owned(),
            kind: scale_var.kind().to_owned(),
            times,
            values,
        });
    }

    let focus_idx = req
        .signal
        .as_deref()
        .and_then(|wanted| prepared.iter().position(|s| s.name == wanted))
        .unwrap_or(0);
    let focus_sig = &prepared[focus_idx];

    let axis_min = *focus_sig.times.first().unwrap_or(&0.0);
    let axis_max = *focus_sig.times.last().unwrap_or(&axis_min);
    let w_start = req.t_start.unwrap_or(axis_min).clamp(axis_min, axis_max);
    let w_end = req.t_end.unwrap_or(axis_max).clamp(w_start, axis_max);

    let focus_wf = match Waveform::new(&focus_sig.times, &focus_sig.values) {
        Ok(wf) => wf,
        Err(err) => return error_envelope(&err.to_string()),
    };

    let measurements = match measure_focus(
        req,
        &focus_sig.name,
        &focus_wf,
        &focus_sig.times,
        &focus_sig.values,
        w_start,
        w_end,
    ) {
        Ok(m) => m,
        Err(err) => return error_envelope(&err.to_string()),
    };

    let ref_plot = ref_raw.and_then(|rr| rr.plot(plot_idx).or_else(|| rr.plot(0)));
    let diff_result = ref_plot.map(|rp| {
        let opts = AnalogDiffOptions {
            abs_tol: req.diff_abs_tol,
            rel_tol: req.diff_rel_tol,
            start: Some(w_start),
            end: Some(w_end),
            max_mismatches: req.max_events.min(128),
        };
        diff_raw_plots(rp, plot, &focus_sig.name, &opts)
    });

    // Build compact agent summary JSON first to measure true token savings.
    let summary = RawSummary {
        format: "spice_raw",
        plotname: plot.plotname(),
        title: plot.title(),
        scale: scale_var.name(),
        window: [w_start, w_end],
        focus_signal: &measurements.signal_name,
        measurements: MeasurementsOut::new(&measurements, 12),
        diff: diff_result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|report| RawSummaryDiff {
                pass: report.pass,
                max_abs_error: report.max_abs_error,
                max_rel_error: report.max_rel_error,
                worst_at: report.worst_at,
                total_mismatches: report.total_mismatches,
            }),
    };
    let summary = match embedded(&summary) {
        Ok(summary) => summary,
        Err(message) => return error_envelope(&message),
    };
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    let mut signals = Vec::with_capacity(prepared.len());
    for sig in &prepared {
        let Ok(wf) = Waveform::new(&sig.times, &sig.values) else {
            continue;
        };
        let s_min = *sig.times.first().unwrap_or(&w_start);
        let s_max = *sig.times.last().unwrap_or(&w_end);
        let cs = w_start.clamp(s_min, s_max);
        let ce = w_end.clamp(cs, s_max);
        let Ok(stats) = wf.stats(cs, ce) else {
            continue;
        };
        let (samples, truncated) =
            sample_window_points(&wf, &sig.times, &sig.values, cs, ce, req.max_events);

        // Include reference curve samples when diffing SPICE plots.
        let reference_samples = ref_plot.and_then(|rp| {
            let axis_r = rp.scale().as_real()?;
            let Signal::Real(vals_r) = rp.signal(&sig.name)? else {
                return None;
            };
            let (rt, rv) = ensure_strictly_increasing(axis_r, vals_r);
            let rwf = Waveform::new(&rt, &rv).ok()?;
            let rmin = *rt.first().unwrap_or(&cs);
            let rmax = *rt.last().unwrap_or(&ce);
            let rcs = cs.clamp(rmin, rmax);
            let rce = ce.clamp(rcs, rmax);
            let (samples, _) = sample_window_points(&rwf, &rt, &rv, rcs, rce, req.max_events);
            Some(samples)
        });

        signals.push(RealSignalOut {
            name: &sig.name,
            kind: &sig.kind,
            is_focus: sig.name == focus_sig.name,
            total_points: sig.times.len(),
            truncated,
            stats: StatsOut::from(stats),
            samples,
            reference_samples,
        });
    }

    to_json(&RealEnvelope {
        ok: true,
        format: "spice_raw",
        is_complex: false,
        plot_index: plot_idx,
        title: plot.title(),
        date: plot.date(),
        plotname: plot.plotname(),
        num_points: plot.num_points(),
        scale: ScaleOut {
            name: scale_var.name(),
            kind: scale_var.kind(),
            min: axis_min,
            max: axis_max,
        },
        window_start: w_start,
        window_end: w_end,
        focus_signal: &focus_sig.name,
        max_events: req.max_events,
        plots: plots_catalog(raw),
        token_metrics: TokenMetrics::new(raw_bytes, &summary),
        agent_summary: &summary,
        measurements: MeasurementsOut::new(&measurements, req.max_events),
        signals,
        diff: DiffOut::compared(diff_result.as_ref(), |report| RealDiffOut {
            pass: report.pass,
            variable: &focus_sig.name,
            abs_tol: req.diff_abs_tol,
            rel_tol: req.diff_rel_tol,
            max_abs_error: report.max_abs_error,
            max_rel_error: report.max_rel_error,
            worst_at: report.worst_at,
            total_mismatches: report.total_mismatches,
            truncated: report.truncated,
            mismatches: report
                .mismatches
                .iter()
                .map(|interval| IntervalOut {
                    start: interval.start,
                    end: interval.end,
                })
                .collect(),
        }),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RealEnvelope<'a> {
    ok: bool,
    format: &'static str,
    is_complex: bool,
    plot_index: usize,
    title: &'a str,
    date: Option<&'a str>,
    plotname: &'a str,
    num_points: usize,
    scale: ScaleOut<'a>,
    window_start: f64,
    window_end: f64,
    focus_signal: &'a str,
    max_events: usize,
    plots: Vec<PlotOut<'a>>,
    token_metrics: TokenMetrics,
    agent_summary: &'a RawValue,
    measurements: MeasurementsOut<'a>,
    signals: Vec<RealSignalOut<'a>>,
    diff: Option<DiffOut<RealDiffOut<'a>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexEnvelope<'a> {
    ok: bool,
    format: &'static str,
    is_complex: bool,
    plot_index: usize,
    title: &'a str,
    date: Option<&'a str>,
    plotname: &'a str,
    num_points: usize,
    scale: ScaleOut<'a>,
    window_start: f64,
    window_end: f64,
    focus_signal: &'a str,
    plots: Vec<PlotOut<'a>>,
    token_metrics: TokenMetrics,
    agent_summary: &'a RawValue,
    measurements: Option<MeasurementsOut<'a>>,
    signals: Vec<ComplexSignalOut<'a>>,
    diff: Option<DiffOut<ComplexDiffOut<'a>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RawSummary<'a> {
    format: &'static str,
    plotname: &'a str,
    title: &'a str,
    scale: &'a str,
    window: [f64; 2],
    focus_signal: &'a str,
    measurements: MeasurementsOut<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<RawSummaryDiff>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexSummary<'a> {
    format: &'static str,
    plotname: &'a str,
    is_complex: bool,
    scale: &'a str,
    num_points: usize,
    focus_signal: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScaleOut<'a> {
    name: &'a str,
    kind: &'a str,
    min: f64,
    max: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlotOut<'a> {
    index: usize,
    title: &'a str,
    plotname: &'a str,
    is_complex: bool,
    num_points: usize,
    num_variables: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RealSignalOut<'a> {
    name: &'a str,
    kind: &'a str,
    is_focus: bool,
    total_points: usize,
    truncated: bool,
    stats: StatsOut,
    samples: Vec<(f64, f64)>,
    reference_samples: Option<Vec<(f64, f64)>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexSignalOut<'a> {
    name: &'a str,
    kind: &'a str,
    is_focus: bool,
    total_points: usize,
    truncated: bool,
    stats: ComplexStatsOut,
    samples: Vec<(f64, f64, f64)>,
    reference_samples: Option<Vec<(f64, f64)>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatsOut {
    min: f64,
    max: f64,
    peak_to_peak: f64,
    mean: f64,
    rms: f64,
}

impl From<Stats> for StatsOut {
    fn from(stats: Stats) -> Self {
        Self {
            min: stats.min,
            max: stats.max,
            peak_to_peak: stats.peak_to_peak,
            mean: stats.mean,
            rms: stats.rms,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexStatsOut {
    min: f64,
    max: f64,
    peak_to_peak: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MeasurementsOut<'a> {
    stats: StatsOut,
    extrema: ExtremaOut,
    crossings: CrossingsOut<'a>,
    slew: Option<&'a SlewMetrics>,
    settling: &'a SettlingMetrics,
}

impl<'a> MeasurementsOut<'a> {
    fn new(m: &'a FocusMeasurements, max_crossings: usize) -> Self {
        Self {
            stats: StatsOut::from(m.stats),
            extrema: ExtremaOut {
                initial_value: m.initial_value,
                final_value: m.final_value,
                min_at: m.min_at,
                max_at: m.max_at,
                droop_from_initial: m.droop_from_initial,
                overshoot_above_final: m.overshoot_above_final,
            },
            crossings: CrossingsOut {
                threshold: m.threshold,
                hysteresis: m.hysteresis,
                total_count: m.rising_count + m.falling_count,
                rising_count: m.rising_count,
                falling_count: m.falling_count,
                truncated: m.crossings_truncated || m.crossings.len() > max_crossings,
                events: m.crossings.iter().take(max_crossings).collect(),
            },
            slew: m.slew.as_ref(),
            settling: &m.settling,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExtremaOut {
    initial_value: f64,
    final_value: f64,
    min_at: f64,
    max_at: f64,
    droop_from_initial: f64,
    overshoot_above_final: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CrossingsOut<'a> {
    threshold: f64,
    hysteresis: f64,
    total_count: usize,
    rising_count: usize,
    falling_count: usize,
    truncated: bool,
    events: Vec<&'a CrossingEvent>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RealDiffOut<'a> {
    pass: bool,
    variable: &'a str,
    abs_tol: f64,
    rel_tol: f64,
    max_abs_error: f64,
    max_rel_error: f64,
    worst_at: f64,
    total_mismatches: usize,
    truncated: bool,
    mismatches: Vec<IntervalOut>,
}

#[derive(Serialize)]
struct IntervalOut {
    start: f64,
    end: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexDiffOut<'a> {
    pass: bool,
    variable: &'a str,
    max_abs_error: f64,
    max_rel_error: f64,
    worst_at: f64,
    total_mismatches: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RawSummaryDiff {
    pass: bool,
    max_abs_error: f64,
    max_rel_error: f64,
    worst_at: f64,
    total_mismatches: usize,
}

fn measure_focus(
    req: &Request,
    signal_name: &str,
    wf: &Waveform<'_>,
    times: &[f64],
    values: &[f64],
    w_start: f64,
    w_end: f64,
) -> Result<FocusMeasurements, analog::Error> {
    let stats = wf.stats(w_start, w_end)?;
    let initial_value = wf.value_at(w_start).unwrap_or(stats.min);
    let final_value = wf.value_at(w_end).unwrap_or(stats.max);

    let (min_at, max_at) =
        find_window_extrema_times(wf, times, values, w_start, w_end, initial_value);
    let droop_from_initial = (initial_value - stats.min).max(0.0);
    let overshoot_above_final = (stats.max - final_value).max(0.0);

    let threshold = req.threshold.unwrap_or(0.5 * (stats.min + stats.max));
    let hysteresis = req.hysteresis;

    let rising_times: Vec<f64> = wf
        .crossings(threshold)
        .edge(Edge::Rising)
        .hysteresis(hysteresis)
        .iter()?
        .filter(|&t| t >= w_start && t <= w_end)
        .collect();
    let falling_times: Vec<f64> = wf
        .crossings(threshold)
        .edge(Edge::Falling)
        .hysteresis(hysteresis)
        .iter()?
        .filter(|&t| t >= w_start && t <= w_end)
        .collect();

    let rising_count = rising_times.len();
    let falling_count = falling_times.len();
    let mut merged = merge_crossings(&rising_times, &falling_times);
    let crossings_truncated = merged.len() > req.max_events;
    if crossings_truncated {
        merged.truncate(req.max_events);
    }

    // 10% - 50% - 90% step slew when start and end differ meaningfully.
    let delta = final_value - initial_value;
    let slew = if delta.abs() > 1e-9 && delta.abs() >= 0.15 * stats.peak_to_peak {
        let v10 = initial_value + 0.1 * delta;
        let v50 = initial_value + 0.5 * delta;
        let v90 = initial_value + 0.9 * delta;
        let edge = if delta > 0.0 {
            Edge::Rising
        } else {
            Edge::Falling
        };
        let first_in_window = |level: f64| -> Result<Option<f64>, analog::Error> {
            Ok(wf
                .crossings(level)
                .edge(edge)
                .iter()?
                .find(|&t| t >= w_start && t <= w_end))
        };
        let t10 = first_in_window(v10)?;
        let t50 = first_in_window(v50)?;
        let t90 = first_in_window(v90)?;
        let transition_time = match (t10, t90) {
            (Some(a), Some(b)) if b >= a => Some(b - a),
            _ => None,
        };
        Some(SlewMetrics {
            direction: if delta > 0.0 { "rising" } else { "falling" },
            v10,
            v50,
            v90,
            t10,
            t50,
            t90,
            transition_time,
        })
    } else {
        None
    };

    let target = req.settle_target.unwrap_or(final_value);
    let ref_span = if target.abs() > 1e-12 {
        target.abs()
    } else {
        stats.peak_to_peak.max(1e-12)
    };
    let tol_for = |pct: f64| ref_span * (pct / 100.0);
    let tolerance = tol_for(req.settle_pct);
    let settled_at = wf.settling_time(w_start, w_end, target, tolerance)?;
    let settled_at_1pct = wf.settling_time(w_start, w_end, target, tol_for(1.0))?;
    let settled_at_2pct = wf.settling_time(w_start, w_end, target, tol_for(2.0))?;
    let settled_at_5pct = wf.settling_time(w_start, w_end, target, tol_for(5.0))?;

    Ok(FocusMeasurements {
        signal_name: signal_name.to_owned(),
        stats,
        initial_value,
        final_value,
        min_at,
        max_at,
        droop_from_initial,
        overshoot_above_final,
        threshold,
        hysteresis,
        rising_count,
        falling_count,
        crossings: merged,
        crossings_truncated,
        slew,
        settling: SettlingMetrics {
            target,
            pct: req.settle_pct,
            tolerance,
            band_low: target - tolerance,
            band_high: target + tolerance,
            settled_at,
            settled_at_1_pct: settled_at_1pct,
            settled_at_2_pct: settled_at_2pct,
            settled_at_5_pct: settled_at_5pct,
        },
    })
}

fn execute_complex_plot(
    req: &Request,
    raw: &RawFile,
    plot: &Plot,
    plot_idx: usize,
    ref_raw: Option<&RawFile>,
) -> String {
    let scale_var = &plot.variables()[0];
    let Some(scale_complex) = plot.scale().as_complex() else {
        return error_envelope("expected complex scale column");
    };
    if scale_complex.is_empty() {
        return error_envelope("AC plot contains 0 points");
    }
    let freqs: Vec<f64> = scale_complex.iter().map(|z| z.re).collect();
    let f_min = *freqs.first().unwrap_or(&0.0);
    let f_max = *freqs.last().unwrap_or(&f_min);
    let w_start = req.t_start.unwrap_or(f_min).clamp(f_min, f_max);
    let w_end = req.t_end.unwrap_or(f_max).clamp(w_start, f_max);

    let focus_name = req
        .signal
        .clone()
        .or_else(|| plot.variables().get(1).map(|v| v.name().to_owned()))
        .unwrap_or_else(|| scale_var.name().to_owned());

    let ref_plot = ref_raw.and_then(|rr| rr.plot(plot_idx).or_else(|| rr.plot(0)));
    let diff_result = ref_plot.map(|rp| {
        let opts = AnalogDiffOptions {
            abs_tol: req.diff_abs_tol,
            rel_tol: req.diff_rel_tol,
            start: Some(w_start),
            end: Some(w_end),
            max_mismatches: req.max_events.min(128),
        };
        diff_raw_plots(rp, plot, &focus_name, &opts)
    });

    let summary = ComplexSummary {
        format: "spice_raw",
        plotname: plot.plotname(),
        is_complex: true,
        scale: scale_var.name(),
        num_points: plot.num_points(),
        focus_signal: &focus_name,
    };
    let summary = match embedded(&summary) {
        Ok(summary) => summary,
        Err(message) => return error_envelope(&message),
    };
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    let mut signals = Vec::new();
    for (idx, var) in plot.variables().iter().enumerate().skip(1) {
        let Some(Signal::Complex(col)) = plot.signal_at(idx) else {
            continue;
        };
        let pts: Vec<(f64, Complex)> = freqs
            .iter()
            .copied()
            .zip(col.iter().copied())
            .filter(|&(f, _)| f >= w_start && f <= w_end)
            .collect();
        let truncated = pts.len() > req.max_events;
        let mut min_mag = f64::INFINITY;
        let mut max_mag = f64::NEG_INFINITY;
        for &(_, c) in &pts {
            let mag = c.re.hypot(c.im);
            min_mag = min_mag.min(mag);
            max_mag = max_mag.max(mag);
        }
        if !min_mag.is_finite() {
            min_mag = 0.0;
            max_mag = 0.0;
        }
        signals.push(ComplexSignalOut {
            name: var.name(),
            kind: var.kind(),
            is_focus: var.name() == focus_name,
            total_points: col.len(),
            truncated,
            stats: ComplexStatsOut {
                min: min_mag,
                max: max_mag,
                peak_to_peak: max_mag - min_mag,
            },
            samples: pts
                .iter()
                .take(req.max_events)
                .map(|&(f, c)| (f, c.re.hypot(c.im), c.im.atan2(c.re).to_degrees()))
                .collect(),
            reference_samples: None,
        });
    }

    to_json(&ComplexEnvelope {
        ok: true,
        format: "spice_raw",
        is_complex: true,
        plot_index: plot_idx,
        title: plot.title(),
        date: plot.date(),
        plotname: plot.plotname(),
        num_points: plot.num_points(),
        scale: ScaleOut {
            name: scale_var.name(),
            kind: scale_var.kind(),
            min: f_min,
            max: f_max,
        },
        window_start: w_start,
        window_end: w_end,
        focus_signal: &focus_name,
        plots: plots_catalog(raw),
        token_metrics: TokenMetrics::new(raw_bytes, &summary),
        agent_summary: &summary,
        measurements: None,
        signals,
        diff: DiffOut::compared(diff_result.as_ref(), |report| ComplexDiffOut {
            pass: report.pass,
            variable: &focus_name,
            max_abs_error: report.max_abs_error,
            max_rel_error: report.max_rel_error,
            worst_at: report.worst_at,
            total_mismatches: report.total_mismatches,
        }),
    })
}

fn plots_catalog(raw: &RawFile) -> Vec<PlotOut<'_>> {
    raw.plots()
        .iter()
        .enumerate()
        .map(|(index, plot)| PlotOut {
            index,
            title: plot.title(),
            plotname: plot.plotname(),
            is_complex: plot.is_complex(),
            num_points: plot.num_points(),
            num_variables: plot.variables().len(),
        })
        .collect()
}

fn ensure_strictly_increasing(times: &[f64], values: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let mut out_t = Vec::with_capacity(times.len());
    let mut out_v = Vec::with_capacity(values.len());
    let mut prev = f64::NEG_INFINITY;
    for (&t, &v) in times.iter().zip(values) {
        if !t.is_finite() || !v.is_finite() {
            continue;
        }
        if t > prev {
            out_t.push(t);
            out_v.push(v);
            prev = t;
        } else if (t - prev).abs() == 0.0 {
            if let Some(last_v) = out_v.last_mut() {
                *last_v = v;
            }
        }
    }
    (out_t, out_v)
}

fn find_window_extrema_times(
    wf: &Waveform<'_>,
    times: &[f64],
    values: &[f64],
    w_start: f64,
    w_end: f64,
    initial_val: f64,
) -> (f64, f64) {
    let mut min_v = initial_val;
    let mut max_v = initial_val;
    let mut min_t = w_start;
    let mut max_t = w_start;

    let first = times.partition_point(|&t| t < w_start);
    let last = times.partition_point(|&t| t <= w_end);
    for idx in first..last {
        let (t, v) = (times[idx], values[idx]);
        if v < min_v {
            min_v = v;
            min_t = t;
        }
        if v > max_v {
            max_v = v;
            max_t = t;
        }
    }
    if let Some(end_val) = wf.value_at(w_end) {
        if end_val < min_v {
            min_t = w_end;
        }
        if end_val > max_v {
            max_t = w_end;
        }
    }
    (min_t, max_t)
}

fn merge_crossings(rising: &[f64], falling: &[f64]) -> Vec<CrossingEvent> {
    let mut out = Vec::with_capacity(rising.len() + falling.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < rising.len() && j < falling.len() {
        if rising[i] <= falling[j] {
            out.push(CrossingEvent {
                time: rising[i],
                edge: "rising",
            });
            i += 1;
        } else {
            out.push(CrossingEvent {
                time: falling[j],
                edge: "falling",
            });
            j += 1;
        }
    }
    while i < rising.len() {
        out.push(CrossingEvent {
            time: rising[i],
            edge: "rising",
        });
        i += 1;
    }
    while j < falling.len() {
        out.push(CrossingEvent {
            time: falling[j],
            edge: "falling",
        });
        j += 1;
    }
    out
}

/// Returns up to `max_events` `(t, v)` points across `[w_start, w_end]`,
/// preserving interpolated window boundaries and bucket extrema when downsampled.
fn sample_window_points(
    wf: &Waveform<'_>,
    times: &[f64],
    values: &[f64],
    w_start: f64,
    w_end: f64,
    max_events: usize,
) -> (Vec<(f64, f64)>, bool) {
    let first = times.partition_point(|&t| t < w_start);
    let last = times.partition_point(|&t| t <= w_end);
    let mut raw_pts = Vec::with_capacity((last - first) + 2);
    if first == last || times[first] > w_start {
        if let Some(v0) = wf.value_at(w_start) {
            raw_pts.push((w_start, v0));
        }
    }
    for idx in first..last {
        raw_pts.push((times[idx], values[idx]));
    }
    if w_end > w_start && raw_pts.last().is_none_or(|&(t, _)| t < w_end) {
        if let Some(v1) = wf.value_at(w_end) {
            raw_pts.push((w_end, v1));
        }
    }

    let limit = max_events.max(8);
    if raw_pts.len() <= limit {
        return (raw_pts, false);
    }

    // Extrema-preserving min/max bucket decimation so glitches/spikes stay visible.
    let buckets = (limit.saturating_sub(2) / 2).max(2);
    let mut decimated = Vec::with_capacity(buckets * 2 + 2);
    decimated.push(raw_pts[0]);
    let interior = &raw_pts[1..raw_pts.len() - 1];
    let chunk_len = interior.len().div_ceil(buckets).max(1);
    for chunk in interior.chunks(chunk_len) {
        let mut min_pt = chunk[0];
        let mut max_pt = chunk[0];
        for &pt in chunk.iter().skip(1) {
            if pt.1 < min_pt.1 {
                min_pt = pt;
            }
            if pt.1 > max_pt.1 {
                max_pt = pt;
            }
        }
        if min_pt.0 <= max_pt.0 {
            decimated.push(min_pt);
            if max_pt.0 != min_pt.0 {
                decimated.push(max_pt);
            }
        } else {
            decimated.push(max_pt);
            decimated.push(min_pt);
        }
    }
    if let Some(&tail) = raw_pts.last() {
        if decimated.last().is_none_or(|&p| p.0 < tail.0) {
            decimated.push(tail);
        }
    }
    (decimated, true)
}
