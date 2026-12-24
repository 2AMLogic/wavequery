//! SPICE `.raw` query execution, `wavequery::analog::Waveform` measurements
//! (interpolated crossings, time-weighted statistics, 10%-90% slew, and exact
//! segment settling time), plus optional differential verification via
//! `wavequery::diff::diff_raw_plots`.

use crate::json::{error_envelope, Json, Obj};
use crate::protocol::Request;
use crate::vcd_query::write_token_metrics;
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

struct CrossingEvent {
    time: f64,
    edge: &'static str,
}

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

struct SettlingMetrics {
    target: f64,
    pct: f64,
    tolerance: f64,
    band_low: f64,
    band_high: f64,
    settled_at: Option<f64>,
    settled_at_1pct: Option<f64>,
    settled_at_2pct: Option<f64>,
    settled_at_5pct: Option<f64>,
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
    let mut summary_json = Json::new();
    summary_json.object(|o| {
        o.field_str("format", "spice_raw");
        o.field_str("plotname", plot.plotname());
        o.field_str("title", plot.title());
        o.field_str("scale", scale_var.name());
        o.field_array("window", |a| {
            a.elem_f64(w_start);
            a.elem_f64(w_end);
        });
        o.field_str("focusSignal", &measurements.signal_name);
        write_measurements_object(o, "measurements", &measurements, 12);
        if let Some(Ok(report)) = &diff_result {
            o.field_object("diff", |d| {
                d.field_bool("pass", report.pass);
                d.field_f64("maxAbsError", report.max_abs_error);
                d.field_f64("maxRelError", report.max_rel_error);
                d.field_f64("worstAt", report.worst_at);
                d.field_usize("totalMismatches", report.total_mismatches);
            });
        }
    });
    let summary_str = summary_json.into_string();
    let summary_bytes = summary_str.len();
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    let mut out = Json::new();
    out.object(|o| {
        o.field_bool("ok", true);
        o.field_str("format", "spice_raw");
        o.field_bool("isComplex", false);
        o.field_usize("plotIndex", plot_idx);
        o.field_str("title", plot.title());
        o.field_opt_str("date", plot.date());
        o.field_str("plotname", plot.plotname());
        o.field_usize("numPoints", plot.num_points());
        o.field_object("scale", |so| {
            so.field_str("name", scale_var.name());
            so.field_str("kind", scale_var.kind());
            so.field_f64("min", axis_min);
            so.field_f64("max", axis_max);
        });
        o.field_f64("windowStart", w_start);
        o.field_f64("windowEnd", w_end);
        o.field_str("focusSignal", &focus_sig.name);
        o.field_usize("maxEvents", req.max_events);

        write_plots_catalog(o, raw);
        write_token_metrics(o, raw_bytes, summary_bytes);
        o.field_raw("agentSummary", &summary_str);
        write_measurements_object(o, "measurements", &measurements, req.max_events);

        o.field_array("signals", |sa| {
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

                sa.elem_object(|so| {
                    so.field_str("name", &sig.name);
                    so.field_str("kind", &sig.kind);
                    so.field_bool("isFocus", sig.name == focus_sig.name);
                    so.field_usize("totalPoints", sig.times.len());
                    so.field_bool("truncated", truncated);
                    so.field_object("stats", |sto| {
                        sto.field_f64("min", stats.min);
                        sto.field_f64("max", stats.max);
                        sto.field_f64("peakToPeak", stats.peak_to_peak);
                        sto.field_f64("mean", stats.mean);
                        sto.field_f64("rms", stats.rms);
                    });
                    so.field_array("samples", |pa| {
                        for (t, v) in samples {
                            pa.elem_array(|pt| {
                                pt.elem_f64(t);
                                pt.elem_f64(v);
                            });
                        }
                    });

                    // Include reference curve samples when diffing SPICE plots.
                    if let Some(rp) = ref_plot {
                        if let (Some(axis_r), Some(Signal::Real(vals_r))) =
                            (rp.scale().as_real(), rp.signal(&sig.name))
                        {
                            let (rt, rv) = ensure_strictly_increasing(axis_r, vals_r);
                            if let Ok(rwf) = Waveform::new(&rt, &rv) {
                                let rmin = *rt.first().unwrap_or(&cs);
                                let rmax = *rt.last().unwrap_or(&ce);
                                let rcs = cs.clamp(rmin, rmax);
                                let rce = ce.clamp(rcs, rmax);
                                let (rsamples, _) =
                                    sample_window_points(&rwf, &rt, &rv, rcs, rce, req.max_events);
                                so.field_array("referenceSamples", |rpa| {
                                    for (t, v) in rsamples {
                                        rpa.elem_array(|pt| {
                                            pt.elem_f64(t);
                                            pt.elem_f64(v);
                                        });
                                    }
                                });
                            } else {
                                so.field_null("referenceSamples");
                            }
                        } else {
                            so.field_null("referenceSamples");
                        }
                    } else {
                        so.field_null("referenceSamples");
                    }
                });
            }
        });

        match &diff_result {
            Some(Ok(report)) => {
                o.field_object("diff", |d| {
                    d.field_bool("pass", report.pass);
                    d.field_str("variable", &focus_sig.name);
                    d.field_f64("absTol", req.diff_abs_tol);
                    d.field_f64("relTol", req.diff_rel_tol);
                    d.field_f64("maxAbsError", report.max_abs_error);
                    d.field_f64("maxRelError", report.max_rel_error);
                    d.field_f64("worstAt", report.worst_at);
                    d.field_usize("totalMismatches", report.total_mismatches);
                    d.field_bool("truncated", report.truncated);
                    d.field_array("mismatches", |ma| {
                        for interval in &report.mismatches {
                            ma.elem_object(|mo| {
                                mo.field_f64("start", interval.start);
                                mo.field_f64("end", interval.end);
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
            settled_at_1pct,
            settled_at_2pct,
            settled_at_5pct,
        },
    })
}

fn write_measurements_object(
    o: &mut Obj<'_>,
    key: &str,
    m: &FocusMeasurements,
    max_crossings: usize,
) {
    o.field_object(key, |mo| {
        mo.field_object("stats", |so| {
            so.field_f64("min", m.stats.min);
            so.field_f64("max", m.stats.max);
            so.field_f64("peakToPeak", m.stats.peak_to_peak);
            so.field_f64("mean", m.stats.mean);
            so.field_f64("rms", m.stats.rms);
        });
        mo.field_object("extrema", |eo| {
            eo.field_f64("initialValue", m.initial_value);
            eo.field_f64("finalValue", m.final_value);
            eo.field_f64("minAt", m.min_at);
            eo.field_f64("maxAt", m.max_at);
            eo.field_f64("droopFromInitial", m.droop_from_initial);
            eo.field_f64("overshootAboveFinal", m.overshoot_above_final);
        });
        mo.field_object("crossings", |co| {
            co.field_f64("threshold", m.threshold);
            co.field_f64("hysteresis", m.hysteresis);
            co.field_usize("totalCount", m.rising_count + m.falling_count);
            co.field_usize("risingCount", m.rising_count);
            co.field_usize("fallingCount", m.falling_count);
            co.field_bool(
                "truncated",
                m.crossings_truncated || m.crossings.len() > max_crossings,
            );
            co.field_array("events", |ea| {
                for ev in m.crossings.iter().take(max_crossings) {
                    ea.elem_object(|eo| {
                        eo.field_f64("t", ev.time);
                        eo.field_str("edge", ev.edge);
                    });
                }
            });
        });
        match &m.slew {
            Some(slew) => mo.field_object("slew", |so| {
                so.field_str("direction", slew.direction);
                so.field_f64("v10", slew.v10);
                so.field_f64("v50", slew.v50);
                so.field_f64("v90", slew.v90);
                so.field_opt_f64("t10", slew.t10);
                so.field_opt_f64("t50", slew.t50);
                so.field_opt_f64("t90", slew.t90);
                so.field_opt_f64("transitionTime", slew.transition_time);
            }),
            None => mo.field_null("slew"),
        }
        mo.field_object("settling", |so| {
            so.field_f64("target", m.settling.target);
            so.field_f64("pct", m.settling.pct);
            so.field_f64("tolerance", m.settling.tolerance);
            so.field_f64("bandLow", m.settling.band_low);
            so.field_f64("bandHigh", m.settling.band_high);
            so.field_opt_f64("settledAt", m.settling.settled_at);
            so.field_opt_f64("settledAt1Pct", m.settling.settled_at_1pct);
            so.field_opt_f64("settledAt2Pct", m.settling.settled_at_2pct);
            so.field_opt_f64("settledAt5Pct", m.settling.settled_at_5pct);
        });
    });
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

    let mut summary_json = Json::new();
    summary_json.object(|o| {
        o.field_str("format", "spice_raw");
        o.field_str("plotname", plot.plotname());
        o.field_bool("isComplex", true);
        o.field_str("scale", scale_var.name());
        o.field_usize("numPoints", plot.num_points());
        o.field_str("focusSignal", &focus_name);
    });
    let summary_str = summary_json.into_string();
    let summary_bytes = summary_str.len();
    let raw_bytes = req.data.len() + req.ref_data.as_ref().map_or(0, Vec::len);

    let mut out = Json::new();
    out.object(|o| {
        o.field_bool("ok", true);
        o.field_str("format", "spice_raw");
        o.field_bool("isComplex", true);
        o.field_usize("plotIndex", plot_idx);
        o.field_str("title", plot.title());
        o.field_opt_str("date", plot.date());
        o.field_str("plotname", plot.plotname());
        o.field_usize("numPoints", plot.num_points());
        o.field_object("scale", |so| {
            so.field_str("name", scale_var.name());
            so.field_str("kind", scale_var.kind());
            so.field_f64("min", f_min);
            so.field_f64("max", f_max);
        });
        o.field_f64("windowStart", w_start);
        o.field_f64("windowEnd", w_end);
        o.field_str("focusSignal", &focus_name);
        write_plots_catalog(o, raw);
        write_token_metrics(o, raw_bytes, summary_bytes);
        o.field_raw("agentSummary", &summary_str);
        o.field_null("measurements");

        o.field_array("signals", |sa| {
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
                sa.elem_object(|so| {
                    so.field_str("name", var.name());
                    so.field_str("kind", var.kind());
                    so.field_bool("isFocus", var.name() == focus_name);
                    so.field_usize("totalPoints", col.len());
                    so.field_bool("truncated", truncated);
                    so.field_object("stats", |sto| {
                        sto.field_f64("min", min_mag);
                        sto.field_f64("max", max_mag);
                        sto.field_f64("peakToPeak", max_mag - min_mag);
                        sto.field_f64("mean", 0.5 * (min_mag + max_mag));
                        sto.field_f64("rms", max_mag);
                    });
                    so.field_array("samples", |pa| {
                        for &(f, c) in pts.iter().take(req.max_events) {
                            let mag = c.re.hypot(c.im);
                            let phase_deg = c.im.atan2(c.re).to_degrees();
                            pa.elem_array(|pt| {
                                pt.elem_f64(f);
                                pt.elem_f64(mag);
                                pt.elem_f64(phase_deg);
                            });
                        }
                    });
                    so.field_null("referenceSamples");
                });
            }
        });

        match &diff_result {
            Some(Ok(report)) => {
                o.field_object("diff", |d| {
                    d.field_bool("pass", report.pass);
                    d.field_str("variable", &focus_name);
                    d.field_f64("maxAbsError", report.max_abs_error);
                    d.field_f64("maxRelError", report.max_rel_error);
                    d.field_f64("worstAt", report.worst_at);
                    d.field_usize("totalMismatches", report.total_mismatches);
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

fn write_plots_catalog(o: &mut Obj<'_>, raw: &RawFile) {
    o.field_array("plots", |pa| {
        for (idx, p) in raw.plots().iter().enumerate() {
            pa.elem_object(|po| {
                po.field_usize("index", idx);
                po.field_str("title", p.title());
                po.field_str("plotname", p.plotname());
                po.field_bool("isComplex", p.is_complex());
                po.field_usize("numPoints", p.num_points());
                po.field_usize("numVariables", p.variables().len());
            });
        }
    });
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
