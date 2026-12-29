//! Analytical finite-record eyes, exercised through the library and both CLI entry points.
mod common;

use common::fst_writer as fst;
use common::{raw_file, wq, Sample::Real, Scratch};
use num_traits::ToPrimitive;
use serde_json::{json, Value};
use wavequery::analog::Waveform;
use wavequery::eye::{measure, Eye, Reason};

/// Ten 100-tick bits. Exactly four changes, centered on nominal boundaries
/// 200, 400, 600 and 800, with a linear ramp on each side of each center.
fn serial(shifts: [i32; 4], half_ramp: i32) -> (Vec<f64>, Vec<f64>) {
    let times: Vec<f64> = (0..=1000).step_by(2).map(f64::from).collect();
    let values = times
        .iter()
        .map(|&t| {
            let mut v = 0.;
            for (i, shift) in shifts.iter().enumerate() {
                let center = (200 * (i as i32 + 1) + shift) as f64;
                let ramp = ((t - center + half_ramp as f64) / (2 * half_ramp) as f64).clamp(0., 1.);
                v += if i % 2 == 0 { ramp } else { -ramp };
            }
            v
        })
        .collect();
    (times, values)
}

fn measured(times: &[f64], values: &[f64], ui: f64, phase: Option<f64>) -> Eye {
    measure(&Waveform::new(times, values).unwrap(), ui, phase, None).unwrap()
}

#[test]
fn finite_ramps_remove_only_their_20_to_80_percent_time_from_the_ui() {
    let (times, values) = serial([0; 4], 10);
    let e = measured(&times, &values, 100., None);
    assert_eq!((e.bits_used, e.low_level.0, e.high_level.0), (10, 0., 1.));
    assert_eq!(e.phase_origin.to_f64(), Some(0.));
    assert_eq!(e.crossing_threshold.0, 0.5);
    assert_eq!(
        (e.width_low_threshold.0, e.width_high_threshold.0),
        (0.2, 0.8)
    );
    assert_eq!(e.width.to_f64(), Some(100. - 0.6 * 20.));
    assert_eq!(e.best_phase.unwrap().0, 50.);
    assert_eq!(e.sample_phase.0, 50.);
    assert_eq!(e.height.to_f64(), Some(1.));
    assert_eq!((e.jitter_peak_to_peak.0, e.jitter_rms.0), (0., 0.));
    assert!(!e.closed);
}

#[test]
fn peak_to_peak_and_population_rms_follow_the_injected_offsets() {
    // Mean +2. Residuals -6, -2, +2 and +6 have mean square 20.
    let (times, values) = serial([-4, 0, 4, 8], 2);
    let e = measured(&times, &values, 100., Some(50.));
    assert_eq!(e.jitter_peak_to_peak.0, 12.);
    assert!((e.jitter_rms.0 - 20_f64.sqrt()).abs() < 1e-14);

    // Across the half-UI cut, the two populations are 96 ticks apart.
    // Adjacent nominal edges carry the offsets even though the crossing
    // phases on the unit circle are only four ticks apart.
    let (times, values) = serial([-48, 48, -48, 48], 2);
    let e = measured(&times, &values, 100., Some(50.));
    assert_eq!(e.jitter_peak_to_peak.0, 96.);
    assert!((e.jitter_rms.0 - 48.).abs() < 1e-13);
}

#[test]
fn recovered_grid_keeps_jitter_unchanged_after_a_half_ui_shift() {
    // The shifted crossings straddle the half-UI cut of a grid at tick zero.
    let measure_shifted = |shift| {
        let (times, values) = serial([-1, 1, -1, 1].map(|offset| offset + shift), 4);
        measured(&times, &values, 100., None)
    };
    let aligned = measure_shifted(0);
    let shifted = measure_shifted(50);
    assert_eq!(aligned.jitter_peak_to_peak.0, 2.);
    assert_eq!(shifted.jitter_peak_to_peak.0, aligned.jitter_peak_to_peak.0);
    assert!((aligned.jitter_rms.0 - 1.).abs() < 1e-14);
    assert_eq!(shifted.jitter_rms.0, aligned.jitter_rms.0);
    assert_eq!(shifted.phase_origin.to_f64(), Some(49.));
    assert_eq!(shifted.jitter_origin, shifted.phase_origin);
}

/// Each bit starts at the previous bit's final voltage. Long runs in both
/// polarities precede isolated opposite bits, which set the vertical extremes.
fn rc(tau: f64) -> (Vec<f64>, Vec<f64>) {
    let bits = [vec![0.; 16], vec![1., 0.], vec![1.; 16], vec![0., 1.]].concat();
    let (mut times, mut values) = (vec![0.], vec![0.]);
    for (n, drive) in bits.iter().enumerate() {
        let initial = *values.last().unwrap();
        for k in 1..=16 {
            let t = k as f64 / 16.;
            times.push(n as f64 + t);
            values.push(drive + (initial - drive) * (-t / tau).exp());
        }
    }
    (times, values)
}

#[test]
fn rc_signed_height_uses_time_after_the_drive_edge_even_when_the_eye_closes() {
    let t = 0.35;
    for tau in [0.2, 0.6] {
        let (times, values) = rc(tau);
        let e = measured(&times, &values, 1., Some(t));
        let expected = 1. - 2. * (-t / tau).exp();
        // Per rail, linear interpolation error <= max |v''| * h² / 8,
        // with |v''| <= 1/tau². Rail startup error <= exp(-16/tau).
        let tolerance = 2. * ((1. / 16_f64).powi(2) / (8. * tau * tau) + (-16. / tau).exp());
        let height = e.height.to_f64().unwrap();
        assert!(
            (height - expected).abs() <= tolerance,
            "{height} vs {expected}"
        );
        assert_eq!(height <= 0., expected <= 0.);
        assert_eq!(e.closed, expected <= 0.);
        assert_eq!(e.bits_used, 36);
    }
}

#[test]
fn distinguishes_inadequate_duration_sample_density_and_missing_transitions() {
    let w = Waveform::new(&[0., 1., 3., 6.], &[0.; 4]).unwrap();
    for (ui, reason) in [
        (4., Reason::TooFewBits),
        (1.5, Reason::UiBelowSampleStep),
        (2., Reason::NoTransitions),
    ] {
        assert_eq!(measure(&w, ui, None, None).unwrap_err(), reason);
    }
}

fn raw(times: &[f64], values: &[f64]) -> Scratch {
    let rows = times
        .iter()
        .zip(values)
        .map(|(&t, &v)| {
            vec![
                Real(t),
                Real(v),
                Real(2. + v / 2.),
                Real(2. - v / 2.),
                Real(-2. + 1.5 * v),
            ]
        })
        .collect::<Vec<_>>();
    Scratch::write(
        "serial.raw",
        raw_file(
            "Transient Analysis",
            &[
                ("time", "time"),
                ("data", "voltage"),
                ("p", "voltage"),
                ("n", "voltage"),
                ("q", "voltage"),
            ],
            &rows,
            true,
        ),
    )
}

fn report(args: &[&str]) -> Value {
    let (status, r) = wq(args);
    assert_eq!(status, 0, "{r}");
    r
}

fn gate(file: &Scratch, fields: Value) -> (i32, Value) {
    let mut check = json!({"kind":"eye","id":"receiver","signal":"data","ui":100.});
    check
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    let manifest =
        json!({"targets":[{"source":"files","paths":[file.arg()]}],"assertions":[check]});
    let schema = Scratch::write("eye.json", manifest.to_string());
    wq(&["assert", &schema.arg()])
}

#[test]
fn single_difference_and_mean_agree_and_assert_gates_the_verb_figures() {
    // Dyadic 1/8 increments through each ramp keep all three series exact.
    let (times, values) = serial([0; 4], 8);
    let file = raw(&times, &values);
    let path = file.arg();
    let base = report(&["eye", &path, "--signal", "data", "--ui", "100"]);
    assert_eq!(base["closed"], false);
    for (option, other, combine) in [("--minus", "n", "difference"), ("--mean", "q", "mean")] {
        let mut paired = report(&["eye", &path, "--signal", "p", option, other, "--ui", "100"]);
        assert_eq!(paired["with"], other);
        assert_eq!(paired["combine"], combine);
        paired.as_object_mut().unwrap().remove("with");
        paired.as_object_mut().unwrap().remove("combine");
        paired["signal"] = json!("data");
        assert_eq!(paired, base);
    }
    assert_eq!(
        gate(
            &file,
            json!({"signal":"p", "with":"n", "min_height":1., "min_width":90.})
        )
        .0,
        0
    );
    let (status, fail) = gate(&file, json!({"min_height":1.1,"min_width":91.}));
    assert_eq!(status, 3, "{fail}");
    let violations = fail["records"].as_array().unwrap();
    assert_eq!(violations[0]["reason"], "eye_too_low");
    assert_eq!(violations[0]["actual"], base["height"]);
    assert_eq!(violations[1]["reason"], "eye_too_narrow");
    assert_eq!(violations[1]["actual"], base["width"]);
}

#[test]
fn eye_and_integral_checks_share_a_manifest_on_both_time_axes() {
    // Four UIs with two linear ramps centered at 4 and 12. The high
    // plateau and the two half-ramps enclose 6 + 1 + 1 units of area.
    let transient = raw(&[0., 3., 5., 11., 13., 16.], &[0., 0., 1., 1., 0., 0.]);
    let trace = Scratch::write(
        "serial.vcd",
        "$var real 64 ! data $end $enddefinitions $end \
         #0 r0 ! #3 r0 ! #5 r1 ! #11 r1 ! #13 r0 ! #16 r0 !",
    );
    let manifest = json!({
        "targets": [{"source": "files", "paths": [transient.arg(), trace.arg()]}],
        "assertions": [
            {"id": "receiver", "kind": "eye", "signal": "data", "ui": 4, "phase": 2, "min_height": 1},
            {"id": "area", "kind": "integral", "signal": "data", "min": 8, "max": 8}
        ]
    });
    let schema = Scratch::write("serial.json", manifest.to_string());
    let result = report(&["assert", &schema.arg()]);
    assert_eq!(result["passed"], 4);
}

#[test]
fn closed_fails_even_at_zero_minima_and_unmeasurable_is_unchecked() {
    let (times, values) = rc(0.6);
    let file = raw(&times, &values);
    let (status, closed) = gate(
        &file,
        json!({"ui":1., "phase":0.35, "min_height":0., "min_width":0.}),
    );
    assert_eq!(status, 3, "{closed}");
    assert_eq!(closed["records"][0]["reason"], "eye_closed");
    for (ui, reason) in [(100., "too_few_bits"), (0.025, "ui_below_sample_step")] {
        let r = report(&[
            "eye",
            &file.arg(),
            "--signal",
            "data",
            "--ui",
            &ui.to_string(),
        ]);
        assert_eq!(r["reason"], reason);
        let (status, err) = gate(&file, json!({"ui":ui,"min_width":0.}));
        assert_eq!(status, 1, "{err}");
        assert_eq!(err["records"][0]["reason"], "unavailable");
        assert_eq!(err["records"][0]["message"], reason);
    }
    let flat = raw(&[0., 1., 2., 3., 4.], &[3.; 5]);
    assert_eq!(
        report(&["eye", &flat.arg(), "--signal", "data", "--ui", "1"])["reason"],
        "no_transitions"
    );
}

#[test]
fn first_clean_digital_rise_and_interpolated_real_clock_set_the_same_grid() {
    use std::fmt::Write;
    let (times, values) = serial([0; 4], 10);
    let mut trace = String::from("$scope module top $end $var real 64 ! data $end $var wire 1 # clk $end $var real 64 % ref $end $upscope $end $enddefinitions $end\n");
    // The x -> 1 at tick 2 is not a clean rising edge. The first clean rise
    // and the midpoint of the real clock's [8,12] ramp both land at 10.
    for (t, value) in times.iter().zip(&values) {
        writeln!(trace, "#{} r{value} !", *t as u64).unwrap();
        trace.push_str(match *t as u64 {
            0 => "x# r0 %\n",
            2 => "1#\n",
            8 => "0# r0 %\n",
            10 => "1#\n",
            12 => "r2 %\n",
            22 => "0#\n",
            42 => "1#\n",
            _ => "",
        });
    }
    let file = Scratch::write("clock.vcd", trace);
    for clock in ["top.clk", "top.ref"] {
        let r = report(&[
            "eye",
            &file.arg(),
            "--signal",
            "top.data",
            "--ui",
            "100",
            "--clock",
            clock,
        ]);
        assert_eq!(r["phase_origin"], 10.);
        assert_eq!(r["jitter_origin"], 10.);
        assert_eq!(r["bits_used"], 9);
        assert_eq!(r["height"], 1.);
        assert_eq!(
            gate(
                &file,
                json!({"signal":"top.data","clock":clock,"min_height":1.})
            )
            .0,
            0
        );
    }
}

#[test]
fn fst_eye_accepts_a_bit_clock_and_rejects_a_string_clock() {
    let widths = [0, 1, u32::MAX];
    let mut hierarchy = Vec::new();
    fst::scope(&mut hierarchy, 0, "top");
    fst::var(&mut hierarchy, 3, "data", 8, 0);
    fst::var(&mut hierarchy, 16, "clk", 1, 0);
    fst::var(&mut hierarchy, 21, "text", 0, 0);
    fst::upscope(&mut hierarchy);
    let times = [0, 2, 4, 6, 8, 10, 12, 14, 16];
    let data = [0.5, 0., 0.5, 1., 0.5, 0., 0.5, 1., 0.5]
        .into_iter()
        .enumerate()
        .flat_map(|(index, value)| fst::real(u32::from(index > 0), value))
        .collect();
    let frame = [0.5_f64.to_le_bytes().as_slice(), b"0"].concat();
    let records = [
        (0, data),
        (1, [fst::one_bit(0, b'0'), fst::one_bit(2, b'1')].concat()),
        (2, fst::string(0, b"ready")),
    ];
    let mut bytes = fst::header(16, -9, "writer", "");
    bytes.extend(fst::section(0, 16, &widths, &times, Some(&frame), &records));
    bytes.extend(fst::geometry(&widths));
    bytes.extend(fst::hierarchy(&hierarchy));
    let trace = Scratch::write("clock.fst", fst::finish(bytes));

    let query = |clock| {
        wq(&[
            "eye",
            &trace.arg(),
            "--signal",
            "top.data",
            "--ui",
            "4",
            "--phase",
            "2",
            "--clock",
            clock,
        ])
    };
    let assert_eye = |clock| {
        gate(
            &trace,
            json!({"signal":"top.data","clock":clock,"ui":4,"phase":2,"min_height":1}),
        )
    };
    let (status, eye) = query("top.clk");
    assert_eq!(status, 0, "{eye}");
    assert_eq!(eye["phase_origin"], 4, "{eye}");
    assert_eq!(eye["height"], 1.);
    let (status, result) = assert_eye("top.clk");
    assert_eq!(status, 0, "{result}");
    assert_eq!(result["passed"], 1);

    let (status, query_error) = query("top.text");
    assert_eq!(status, 1, "{query_error}");
    assert_eq!(query_error["error"]["code"], "unsupported");
    let (status, result) = assert_eye("top.text");
    assert_eq!(status, 1, "{result}");
    let record = &result["records"][0];
    assert_eq!(record["reason"], "unsupported");
    assert_eq!(record["signal"], "top.text");
    for message in [&query_error["error"]["message"], &record["message"]] {
        assert!(message.as_str().unwrap().contains("variable-length string"));
    }
}

#[test]
fn width_accounts_for_an_interior_dip_and_a_bit_that_never_reaches_its_rail() {
    let times = [
        0., 90., 110., 130., 140., 150., 190., 210., 290., 310., 390., 400.,
    ];
    let values = [0., 0., 1., 1., 0.5, 1., 1., 0., 0., 1., 1., 1.];
    // The rail-valid phase range [6,94] loses (34,46) on the first one.
    let eye = measured(&times, &values, 100., None);
    assert_eq!(eye.width.to_f64(), Some(48.));
    assert_eq!(eye.best_phase.unwrap().0, 70.);

    let values = [0., 0., 0.7, 0.7, 0.7, 0.7, 0.7, 0., 0., 1., 1., 1.];
    let eye = measured(&times, &values, 100., Some(50.));
    assert_eq!(eye.height.to_f64(), Some(0.7));
    assert_eq!(eye.width.to_f64(), Some(0.));
    assert!(eye.best_phase.is_none());
    assert!(eye.closed);
}

#[test]
fn requires_a_positive_ui_a_phase_inside_it_and_an_assertion_bound() {
    let data = raw(&[0., 1., 2., 3., 4.], &[0., 1., 0., 1., 0.]);
    for flags in [vec![], vec!["--ui", "0"], vec!["--ui", "1", "--phase", "1"]] {
        let path = data.arg();
        let mut args = vec!["eye", &path, "--signal", "data"];
        args.extend(flags);
        let (status, err) = wq(&args);
        assert_eq!(status, 2, "{err}");
        assert_eq!(err["error"]["code"], "invalid_arguments");
    }
    for fields in [
        json!({}),
        json!({"ui":-1., "min_width":0.}),
        json!({"phase":100., "min_height":0.}),
    ] {
        let (status, err) = gate(&data, fields);
        assert_eq!(status, 2, "{err}");
        assert_eq!(err["error"]["code"], "invalid_manifest");
    }
}

#[test]
fn missing_clock_edge_and_single_symbol_are_unavailable() {
    let times = [0., 1., 2., 3., 4., 5., 6., 7., 8.];
    // Two narrow pulses centered on boundaries. Both interior probes are low.
    let values = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    let wave = Waveform::new(&times, &values).unwrap();
    assert_eq!(
        measure(&wave, 4., Some(2.), None).unwrap_err(),
        Reason::OneSymbol
    );
    let file = raw(&times, &[1.; 9]);
    let r = report(&[
        "eye",
        &file.arg(),
        "--signal",
        "data",
        "--ui",
        "2",
        "--clock",
        "p",
    ]);
    assert_eq!(r["reason"], "no_clock_edge");
    let (status, err) = gate(&file, json!({"ui":2.,"clock":"p","min_width":0.}));
    assert_eq!(status, 1, "{err}");
    assert_eq!(err["records"][0]["reason"], "unavailable");
    assert_eq!(err["records"][0]["message"], "no_clock_edge");
}

#[test]
fn vcd_grid_keeps_odd_digital_clock_ticks_above_binary64_integer_precision() {
    use std::fmt::Write;
    let base = 1u64 << 53;
    let (times, values) = serial([0; 4], 10);
    let mut trace = String::from("$scope module top $end $var real 64 ! data $end $var wire 1 # clk $end $var real 64 % ref $end $upscope $end $enddefinitions $end\n");
    for (t, v) in times.iter().zip(values) {
        writeln!(trace, "#{} r{v} !", base + *t as u64).unwrap();
        match *t as u64 {
            0 => writeln!(trace, "0# r0 % #{} 1#", base + 1).unwrap(),
            2 => trace.push_str("r0.75 %\n"),
            4 => trace.push_str("r1 %\n"),
            _ => {}
        }
    }
    let file = Scratch::write("late.vcd", trace);
    let path = file.arg();
    let run = |clock| {
        wq(&[
            "eye", &path, "--signal", "top.data", "--ui", "100", "--clock", clock,
        ])
    };
    let (status, r) = run("top.clk");
    assert_eq!(status, 0, "{r}");
    assert_eq!(r["phase_origin"].as_u64(), Some(base + 1));
    assert_eq!(r["jitter_origin"].as_u64(), Some(base + 1));
    assert_eq!(r["height"], 1.);
    let (status, err) = run("top.ref");
    assert_eq!(status, 1, "{err}");
    assert_eq!(err["error"]["code"], "coordinate_precision");
    let (status, err) = gate(
        &file,
        json!({"signal":"top.data", "clock":"top.ref","min_width":0.}),
    );
    assert_eq!(status, 1, "{err}");
    assert_eq!(err["records"][0]["reason"], "invalid_waveform");
}

#[test]
fn a_pair_retains_a_swing_smaller_than_one_rounded_rail_step() {
    let (times, values) = serial([0; 4], 8);
    let common = (1u64 << 53) as f64;
    let rows: Vec<_> = times
        .iter()
        .zip(values)
        .map(|(&t, v)| vec![Real(t), Real(common), Real(-v)])
        .collect();
    let file = Scratch::write(
        "small-swing.raw",
        raw_file(
            "Transient Analysis",
            &[("time", "time"), ("p", "voltage"), ("n", "voltage")],
            &rows,
            true,
        ),
    );
    let r = report(&[
        "eye",
        &file.arg(),
        "--ui",
        "100",
        "--signal",
        "p",
        "--minus",
        "n",
    ]);
    assert_eq!(r["low_level"], r["high_level"]); // Only their JSON representations tie.
    assert_eq!(r["height"], 1.);
    assert_eq!(r["width"], 90.4);
    assert_eq!(
        gate(&file, json!({"signal":"p", "with":"n", "min_height":1.})).0,
        0
    );
}

#[test]
fn assertion_evidence_keeps_exact_ticks_beyond_binary64_integer_precision() {
    use std::fmt::Write;
    // Samples every two ticks, so all inputs stay exact above 2^53. The
    // limiting one and zero are sampled at the odd offsets 1 and 5.
    let run = |base: u64, fields: Value| {
        let mut trace = String::from("$var real 64 ! data $end $enddefinitions $end\n");
        let values = [0.5, 0., 0.5, 1., 0.5, 0., 0.5, 1., 0.5];
        for (i, v) in values.iter().enumerate() {
            writeln!(trace, "#{} r{v} !", base + 2 * i as u64).unwrap();
        }
        let file = Scratch::write("exact.vcd", trace);
        let (status, mut r) = gate(&file, fields);
        assert_eq!(status, 3, "{r}");
        let record = r["records"][0].take();
        let offset = |v: &Value| v.as_u64().expect("integer tick") - base;
        let window = (
            offset(&record["window"]["start"]),
            offset(&record["window"]["end"]),
        );
        let samples = record["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (offset(&s["at"]), s["value"].as_f64().unwrap()))
            .collect::<Vec<_>>();
        (window, samples)
    };
    let height = json!({"ui":4, "phase":1, "min_height":0.75});
    let width = json!({"ui":4, "phase":1, "min_width":4});
    for base in [0, 1 << 53] {
        let (window, samples) = run(base, height.clone());
        assert_eq!(window, (1, 5));
        assert_eq!(samples, [(1, 0.25), (2, 0.), (4, 0.5), (5, 0.75)]);
        let (window, samples) = run(base, width.clone());
        assert_eq!(window, (0, 16));
        assert_eq!(samples.first(), Some(&(0, 0.5)));
        assert_eq!(samples.last(), Some(&(16, 0.5)));
    }
}
