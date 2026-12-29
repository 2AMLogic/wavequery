//! End-to-end tests of `wq spectrum`: the document and its figures against
//! known components, the clocked word in a VCD and an FST, the typed
//! refusals, and the differential comparison with ngspice's `fourier`.

mod common;

use common::fst_writer as w;
use common::{raw_file, Sample, Scratch};
use serde_json::{json, Value};
use std::f64::consts::TAU;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn wq(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wq"))
        .args(args)
        .output()
        .expect("wq runs")
}

/// Runs a query that must succeed and returns its stdout and its document.
fn ok(args: &[&str]) -> (String, Value) {
    let output = wq(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{args:?}: {stderr}");
    assert!(output.stderr.is_empty(), "{args:?}: {stderr}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(
        stdout.ends_with('\n') && !stdout[..stdout.len() - 1].contains('\n'),
        "{args:?}: stdout is one JSON line:\n{stdout}"
    );
    let document = serde_json::from_str(&stdout).expect("stdout is JSON");
    (stdout, document)
}

/// Runs a query that must fail and returns the message of its diagnostic.
fn err(args: &[&str], status: i32, code: &str) -> String {
    let output = wq(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(status), "{args:?}: {stderr}");
    assert!(
        output.stdout.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let diagnostic: Value =
        serde_json::from_str(&stderr).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert_eq!(diagnostic["error"]["code"], code, "{args:?}: {stderr}");
    diagnostic["error"]["message"]
        .as_str()
        .expect("a message")
        .to_owned()
}

/// Whether the fields of the document on `stdout` come in this order.
fn in_order(stdout: &str, fields: &[&str]) -> bool {
    let positions: Vec<usize> = fields
        .iter()
        .map(|field| stdout.find(&format!("\"{field}\":")).expect("a field"))
        .collect();
    positions.windows(2).all(|pair| pair[0] < pair[1])
}

fn decibels(ratio: f64) -> f64 {
    10.0 * ratio.log10()
}

/// Checks a JSON number: within `tolerance` of `expected`, scaled by the
/// size of `expected` when it exceeds one.
fn near(actual: &Value, expected: f64, tolerance: f64, what: &str) {
    let actual = actual.as_f64().expect("a number");
    assert!(
        (actual - expected).abs() <= tolerance * expected.abs().max(1.0),
        "{what}: {actual} is not within {tolerance} of {expected}"
    );
}

/// A unit cosine of frequency `hz`, with two more tones around it: its
/// third harmonic at a tenth and a tone at 2.5 times the fundamental at a
/// fifth, over a DC offset of 0.5. At 6 kHz over the millisecond record the
/// tones lie at bins 6, 18 and 15: every tone three bins from the others.
fn tones(hz: f64) -> impl Fn(f64) -> f64 {
    move |t| {
        0.5 + (TAU * hz * t).cos()
            + 0.1 * (TAU * 3.0 * hz * t + 1.0).cos()
            + 0.2 * (TAU * 2.5 * hz * t).cos()
    }
}

/// A rawfile of 1001 samples of `signal` a microsecond apart from 0.
fn raw(signal: impl Fn(f64) -> f64) -> Scratch {
    let points: Vec<Vec<Sample>> = (0..=1000)
        .map(|k| {
            let t = f64::from(k) * 1e-6;
            vec![Sample::Real(t), Sample::Real(signal(t)), Sample::Real(0.0)]
        })
        .collect();
    Scratch::write(
        "tones.raw",
        raw_file(
            "Transient Analysis",
            &[
                ("time", "time"),
                ("v(out)", "voltage"),
                ("i(v1)", "current"),
            ],
            &points,
            false,
        ),
    )
}

#[test]
fn a_raw_record_reports_its_tones_and_figures_in_a_fixed_field_order() {
    // One millisecond of it: 1000 samples at 1 MHz, six cycles of 6 kHz.
    let file = raw(tones(6000.0));
    let path = file.arg();
    let (stdout, document) = ok(&[
        "spectrum", &path, "--signal", "v(out)", "--start", "0", "--end", "1e-3",
    ]);
    assert!(in_order(
        &stdout,
        &[
            "format",
            "file",
            "plot",
            "scale",
            "signal",
            "start",
            "end",
            "limit",
            "taper",
            "points",
            "interval",
            "nyquist_hz",
            "fundamental_hz",
            "fundamental_source",
            "cycles",
            "warning",
            "dc",
            "harmonics",
            "truncated",
            "harmonic_count",
            "signal_power",
            "harmonic_power",
            "noise_power",
            "spur",
            "thd_db",
            "snr_db",
            "sinad_db",
            "sfdr_db",
            "enob",
            "resample",
        ]
    ));
    for (field, expected) in [
        ("signal", json!({"index": 1, "name": "v(out)"})),
        ("start", json!(0.0)),
        ("end", json!(1e-3)),
        ("limit", json!(1000)),
        ("taper", json!("rectangular")),
        ("points", json!(1000)),
        ("fundamental_hz", json!(6000.0)),
        ("fundamental_source", json!("detected")),
        ("cycles", json!(6.0)),
        ("warning", Value::Null),
        ("truncated", json!(false)),
        ("harmonic_count", json!(83)),
        (
            "resample",
            json!({"method": "linear", "interpolated": 0, "estimated_error": 0.0}),
        ),
    ] {
        assert_eq!(document[field], expected, "{field}");
    }
    // The harmonics: the fundamental, nothing at the second, the third at a
    // tenth and phase 1 rad; the tone at 10 kHz is the spur.
    let harmonics = document["harmonics"].as_array().expect("harmonics");
    assert_eq!(harmonics.len(), 83);
    assert_eq!(
        (harmonics[0]["n"].as_u64(), harmonics[0]["bin"].as_u64()),
        (Some(1), Some(6))
    );
    near(&harmonics[0]["amplitude"], 1.0, 1e-12, "amplitude 1");
    near(&harmonics[0]["phase_rad"], 0.0, 1e-12, "phase 1");
    near(&harmonics[1]["amplitude"], 0.0, 1e-12, "amplitude 2");
    assert_eq!(harmonics[2]["n"], 3);
    assert_eq!(harmonics[2]["bin"], 18);
    near(&harmonics[2]["amplitude"], 0.1, 1e-12, "amplitude 3");
    near(&harmonics[2]["phase_rad"], 1.0, 1e-12, "phase 3");
    near(&harmonics[2]["hz"], 18000.0, 1e-12, "hz 3");
    for (field, expected) in [
        ("bin", json!(15)),
        ("hz", json!(15000.0)),
        ("harmonic", Value::Null),
    ] {
        assert_eq!(document["spur"][field], expected, "spur {field}");
    }
    near(&document["spur"]["amplitude"], 0.2, 1e-12, "spur amplitude");
    // The figures follow from the component powers.
    near(&document["dc"], 0.5, 1e-12, "dc");
    near(&document["signal_power"], 0.5, 1e-12, "signal power");
    near(&document["harmonic_power"], 0.005, 1e-12, "harmonic power");
    near(&document["noise_power"], 0.02, 1e-12, "noise power");
    near(&document["thd_db"], decibels(0.01), 1e-9, "thd");
    near(&document["snr_db"], decibels(25.0), 1e-9, "snr");
    near(&document["sinad_db"], decibels(20.0), 1e-9, "sinad");
    near(&document["sfdr_db"], decibels(25.0), 1e-9, "sfdr");
    near(
        &document["enob"],
        (decibels(20.0) - 1.76) / 6.02,
        1e-9,
        "enob",
    );
    near(&document["interval"], 1e-6, 1e-12, "interval");
    near(&document["nyquist_hz"], 500000.0, 1e-12, "nyquist");
    // The same query gives the same bytes.
    assert_eq!(
        ok(&["spectrum", &path, "--signal", "v(out)", "--start", "0", "--end", "1e-3"]).0,
        stdout
    );
}

#[test]
fn a_given_fundamental_flags_fractional_cycles_and_the_hann_taper_agrees() {
    let file = raw(tones(6000.0));
    let path = file.arg();
    let at = |extra: &[&str]| -> Value {
        let mut args = vec!["spectrum", path.as_str(), "--signal", "v(out)"];
        args.extend(extra.iter().copied());
        ok(&args).1
    };
    // Six cycles given as 6 kHz: whole, the same measurements as detected.
    let whole = at(&["--start", "0", "--end", "1e-3", "--fundamental", "6000"]);
    assert_eq!(whole["fundamental_source"], "supplied");
    assert_eq!(whole["warning"], Value::Null);
    near(
        &whole["harmonics"][0]["amplitude"],
        1.0,
        1e-12,
        "amplitude 1",
    );
    // Without the tone at 10 kHz, the third harmonic is the spur.
    let harmonic_only = Scratch::write(
        "harmonic.raw",
        raw_file(
            "Transient Analysis",
            &[("time", "time"), ("v(out)", "voltage")],
            &(0..=1000)
                .map(|k| {
                    let t = f64::from(k) * 1e-6;
                    vec![
                        Sample::Real(t),
                        Sample::Real(
                            0.5 + (TAU * 6000.0 * t).cos() + 0.1 * (TAU * 18000.0 * t + 1.0).cos(),
                        ),
                    ]
                })
                .collect::<Vec<_>>(),
            false,
        ),
    );
    let (_, third) = ok(&[
        "spectrum",
        &harmonic_only.arg(),
        "--signal",
        "v(out)",
        "--start",
        "0",
        "--end",
        "1e-3",
    ]);
    assert_eq!(third["spur"]["harmonic"], 3);
    near(&third["sfdr_db"], decibels(100.0), 1e-9, "sfdr");
    assert!(
        third["snr_db"].as_f64().unwrap() > 200.0,
        "{}",
        third["snr_db"]
    );
    // 5.4 cycles of the same record: the window does not hold the period a
    // whole number of times, and the document says so.
    let fractional = at(&["--start", "0", "--end", "9e-4", "--fundamental", "6000"]);
    assert_eq!(fractional["warning"], "fractional_cycles");
    near(&fractional["cycles"], 5.4, 1e-12, "cycles");
    assert_eq!(fractional["points"], 900);
    // The rectangular taper's scalloping: the tone lies 0.6 bin off bin 6,
    // and its leakage into bin 5 is a few decibels down.
    let amplitude = fractional["harmonics"][0]["amplitude"].as_f64().unwrap();
    assert!((0.7..0.8).contains(&amplitude), "{amplitude}");
    assert!(fractional["sfdr_db"].as_f64().unwrap() < 6.0);
    // The hann taper measures the same tones, with the fundamental at bin 6.
    let hann = at(&["--start", "0", "--end", "1e-3", "--taper", "hann"]);
    assert_eq!(hann["taper"], "hann");
    near(
        &hann["harmonics"][0]["amplitude"],
        1.0,
        1e-12,
        "amplitude 1",
    );
    near(&hann["harmonics"][0]["phase_rad"], 0.0, 1e-12, "phase 1");
    near(
        &hann["harmonics"][2]["amplitude"],
        0.1,
        1e-12,
        "amplitude 3",
    );
    near(&hann["harmonics"][2]["phase_rad"], 1.0, 1e-12, "phase 3");
    near(&hann["sinad_db"], decibels(20.0), 1e-9, "sinad");
    // The limit bounds the list and nothing else.
    let limited = at(&["--start", "0", "--end", "1e-3", "--limit", "2"]);
    assert_eq!(limited["harmonics"].as_array().unwrap().len(), 2);
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["harmonic_count"], 83);
    let full = at(&["--start", "0", "--end", "1e-3"]);
    for field in [
        "thd_db",
        "snr_db",
        "sinad_db",
        "sfdr_db",
        "enob",
        "spur",
        "signal_power",
        "harmonic_power",
        "noise_power",
    ] {
        assert_eq!(limited[field], full[field], "{field}");
    }
    // A window that ends between samples resamples every point past the first.
    let between = at(&["--start", "0", "--end", "0.9995e-3"]);
    assert_eq!(between["points"], 1000);
    assert_eq!(between["resample"]["interpolated"], 999);
    assert!(between["resample"]["estimated_error"].as_f64().unwrap() > 0.0);
    // Without a window the whole signal is the period.
    let whole_record = at(&[]);
    assert_eq!(whole_record["points"], 1000);
}

#[test]
fn unusable_records_and_fundamentals_are_refused_with_a_reason() {
    let file = raw(|t| 1.0 + 0.0 * t);
    let (constant, message) = (file.arg(), "constant");
    assert!(err(
        &["spectrum", &constant, "--signal", "v(out)"],
        1,
        "invalid_measurement"
    )
    .contains(message));
    let file = raw(tones(6000.0));
    let path = file.arg();
    // Fifteen points in the window: fewer than a record needs.
    let message = err(
        &[
            "spectrum", &path, "--signal", "v(out)", "--start", "0", "--end", "14.5e-6",
        ],
        1,
        "invalid_measurement",
    );
    assert!(
        message.contains("15 samples; a spectrum needs at least 16"),
        "{message}"
    );
    // A fundamental above Nyquist, and one too low for the hann taper.
    let message = err(
        &[
            "spectrum",
            &path,
            "--signal",
            "v(out)",
            "--fundamental",
            "600000",
        ],
        1,
        "invalid_measurement",
    );
    assert_eq!(
        message,
        format!(
            "`v(out)` of `{path}`: fundamental 600000 is at or above the Nyquist frequency 500000"
        )
    );
    let message = err(
        &[
            "spectrum",
            &path,
            "--signal",
            "v(out)",
            "--taper",
            "hann",
            "--fundamental",
            "2000",
        ],
        1,
        "invalid_measurement",
    );
    assert!(
        message.contains("is too low; the hann taper measures from 3000"),
        "{message}"
    );
    // The window must lie inside the sampled range.
    let message = err(
        &[
            "spectrum", &path, "--signal", "v(out)", "--start", "0", "--end", "2e-3",
        ],
        1,
        "invalid_window",
    );
    assert!(
        message.contains("window [0, 0.002] must lie inside the sampled time range"),
        "{message}"
    );
    // A sweep has no time to make a spectrum of.
    for name in ["dc_ascii.raw", "ac_binary.raw"] {
        let message = err(
            &["spectrum", &fixture(name), "--signal", "v(in)"],
            1,
            "unsupported",
        );
        assert!(message.contains("needs a time scale"), "{message}");
    }
    // A complex signal is refused once the scale is time.
    let points: Vec<Vec<Sample>> = (0..40)
        .map(|k| vec![Sample::Real(f64::from(k)), Sample::Complex(0.0, 0.0)])
        .collect();
    let complex = Scratch::write(
        "ac.raw",
        raw_file(
            "AC Analysis",
            &[("time", "time"), ("v(out)", "voltage")],
            &points,
            false,
        ),
    );
    err(
        &["spectrum", &complex.arg(), "--signal", "v(out)"],
        1,
        "complex_signal",
    );
    // A signal without samples.
    let empty = Scratch::write(
        "empty.raw",
        raw_file(
            "Transient Analysis",
            &[("time", "time"), ("v(out)", "voltage")],
            &[],
            false,
        ),
    );
    let message = err(
        &["spectrum", &empty.arg(), "--signal", "v(out)"],
        1,
        "invalid_window",
    );
    assert!(message.contains("holds no samples"), "{message}");
}

/// The trace of 8-bit codes on a clock with a 10 ns timescale: the code of
/// cycle `k` from 1 is written 16 ticks before the rising edge at tick
/// `32k` that samples it, where the clock also falls from cycle 2 on;
/// `None` writes `x`. The trace ends at tick `32 (cycles + 1)`. The VCD
/// text, and the same trace as an FST file laid out by hand.
fn clocked(codes: &[Option<i16>]) -> (String, Vec<u8>) {
    let cycles = codes.len() as u64;
    let end = 32 * (cycles + 1);
    let digits = |code: &Option<i16>| match code {
        Some(code) => format!("{:08b}", *code as u8),
        None => "xxxxxxxx".to_owned(),
    };
    let mut vcd = String::from(
        "$timescale 10 ns $end\n$scope module top $end\n$var wire 1 ! clk $end\n\
         $var reg 8 \" code [7:0] $end\n$upscope $end\n$enddefinitions $end\n\
         $dumpvars 0! bx \" $end\n",
    );
    let widths = [1u32, 8];
    let mut hierarchy = Vec::new();
    w::scope(&mut hierarchy, 0, "top");
    w::var(&mut hierarchy, 16, "clk", 1, 0);
    w::var(&mut hierarchy, 5, "code [7:0]", 8, 0);
    w::upscope(&mut hierarchy);
    // Ticks 16, 32, 48, ...: each code, then the rising edge after it.
    let times: Vec<u64> = (1..=2 * cycles + 2).map(|j| 16 * j).collect();
    let mut clock = Vec::new();
    let mut word = Vec::new();
    for (index, code) in codes.iter().enumerate() {
        let cycle = index as u64 + 1;
        let fall = if cycle >= 2 { "0! " } else { "" };
        vcd.push_str(&format!(
            "#{} {fall}b{} \"\n#{} 1!\n",
            32 * cycle - 16,
            digits(code),
            32 * cycle
        ));
        // Each code follows the one before by two table entries.
        word.push(w::vector(
            if index == 0 { 0 } else { 2 },
            digits(code).as_bytes(),
        ));
    }
    vcd.push_str(&format!("#{} 0!\n#{end}\n", end - 16));
    // The clock rises at the index after each code and falls at the next
    // code's index, from the first rise at index 1 to the last fall.
    for index in 1..=2 * cycles {
        clock.push(w::one_bit(1, if index % 2 == 1 { b'1' } else { b'0' }));
    }
    let frame: &[u8] = b"0xxxxxxxx";
    let records: Vec<(usize, Vec<u8>)> = vec![(0, clock.concat()), (1, word.concat())];
    let data = w::section(0, end, &widths, &times, Some(frame), &records);
    let mut file = w::header(end, -8, "writer", "");
    file.extend(data);
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hierarchy));
    (vcd, w::finish(file))
}

/// 256 codes of an ideal 8-bit quantizer over eight cycles of a cosine: 32
/// samples a cycle, so the fundamental lies at bin 8 of 256.
fn quantized_codes() -> Vec<Option<i16>> {
    (0..256)
        .map(|k| Some((127.0 * (TAU * k as f64 / 32.0 + 0.3).cos()).round() as i16))
        .collect()
}

#[test]
fn a_clocked_word_reads_the_same_in_a_vcd_and_an_fst_signed_or_unsigned() {
    let (vcd, fst) = clocked(&quantized_codes());
    let vcd_file = Scratch::write("code.vcd", vcd);
    let fst_file = Scratch::write("code.fst", fst);
    let run = |file: &Scratch, extra: &[&str]| -> (String, Value) {
        let path = file.arg();
        let mut args = vec![
            "spectrum",
            &path,
            "--clock",
            "top.clk",
            "--signal",
            "top.code[7:0]",
            "--start",
            "32",
        ];
        args.extend(extra.iter().copied());
        ok(&args)
    };
    let (vcd_out, vcd_doc) = run(&vcd_file, &["--signed"]);
    let (fst_out, fst_doc) = run(&fst_file, &["--signed"]);
    assert_eq!(
        (vcd_doc["format"].as_str(), fst_doc["format"].as_str()),
        (Some("vcd"), Some("fst"))
    );
    // The same samples give the same document, the file and the format aside.
    let stripped = |out: &str, file: &Scratch| {
        out.replace(file.arg().as_str(), "FILE")
            .replace("\"format\":\"fst\"", "\"format\":\"vcd\"")
    };
    assert_eq!(stripped(&vcd_out, &vcd_file), stripped(&fst_out, &fst_file));
    for (field, expected) in [
        ("clock", json!({"index": 0, "name": "top.clk"})),
        ("signal", json!({"index": 1, "name": "top.code[7:0]"})),
        ("edge", json!("rising")),
        ("reading", json!("before")),
        ("signed", json!(true)),
        ("start", json!(32)),
        ("end", json!(8224)),
        ("points", json!(256)),
        ("interval", json!(32.0)),
        ("nyquist_hz", json!(1562500.0)),
        // Eight cycles of 32 samples of 32 ticks: 8 / 8192 ticks.
        ("fundamental_hz", json!(97656.25)),
        ("fundamental_source", json!("detected")),
        ("cycles", json!(8.0)),
        ("warning", Value::Null),
        (
            "resample",
            json!({"method": "linear", "interpolated": 0, "estimated_error": 0.0}),
        ),
        ("harmonic_count", json!(16)),
    ] {
        assert_eq!(vcd_doc[field], expected, "{field}");
    }
    assert!(in_order(
        &vcd_out,
        &[
            "format",
            "file",
            "timescale",
            "clock",
            "signal",
            "edge",
            "reading",
            "signed",
            "start",
            "end",
            "limit",
            "taper",
            "points"
        ],
    ));
    assert!(vcd_doc["dc"].as_f64().unwrap().abs() < 1.0);
    // The fundamental of the quantized cosine is the full-scale amplitude,
    // at the phase of the cosine, to within a quantization step.
    near(
        &vcd_doc["harmonics"][0]["amplitude"],
        127.0,
        5e-3,
        "amplitude",
    );
    near(&vcd_doc["harmonics"][0]["phase_rad"], 0.3, 5e-3, "phase");
    near(&vcd_doc["harmonics"][0]["hz"], 97656.25, 1e-12, "hz");
    assert_eq!(vcd_doc["harmonics"][0]["bin"], 8);
    // An ideal 8-bit quantizer: SINAD at the 6.02 N + 1.76 dB figure.
    near(&vcd_doc["sinad_db"], 49.92, 0.5, "sinad");
    near(&vcd_doc["enob"], 8.0, 0.1, "enob");
    assert!(
        vcd_doc["thd_db"].as_f64().unwrap() < -40.0,
        "{}",
        vcd_doc["thd_db"]
    );
    // Unsigned, the negative codes read 128 and more: the waveform wraps at
    // the sign bit, and its harmonics are those of the wrap.
    let (_, unsigned) = run(&vcd_file, &[]);
    assert_eq!(unsigned["signed"], false);
    // The wrap is still periodic with the codes: its greatest tone is a
    // harmonic of their period, and not the cosine's fundamental.
    assert_eq!(unsigned["harmonics"][0]["bin"].as_u64().unwrap() % 8, 0);
    assert_ne!(unsigned["harmonics"][0]["bin"], 8);
    assert!(
        unsigned["dc"].as_f64().unwrap() > 100.0,
        "{}",
        unsigned["dc"]
    );
    assert!(
        unsigned["thd_db"].as_f64().unwrap() > -20.0,
        "{}",
        unsigned["thd_db"]
    );
    let (signed_amplitude, unsigned_amplitude) = (
        vcd_doc["harmonics"][0]["amplitude"].as_f64().unwrap(),
        unsigned["harmonics"][0]["amplitude"].as_f64().unwrap(),
    );
    assert!(
        (signed_amplitude - unsigned_amplitude).abs() > 10.0,
        "{signed_amplitude} vs {unsigned_amplitude}"
    );
    // The edge and the reading are those of `sample`: after each falling
    // edge the code written at that tick is in force. With one more code in
    // the trace, the falling edges from tick 48 to 8208 read the same codes
    // one cycle on: the same spectrum, its phases one sample ahead.
    let mut longer = quantized_codes();
    longer.push(longer[0]);
    let (vcd, fst) = clocked(&longer);
    let vcd_file = Scratch::write("longer.vcd", vcd);
    let fst_file = Scratch::write("longer.fst", fst);
    let (vcd_path, fst_path) = (vcd_file.arg(), fst_file.arg());
    let args = [
        "spectrum",
        &vcd_path,
        "--clock",
        "top.clk",
        "--signal",
        "top.code[7:0]",
        "--edge",
        "falling",
        "--reading",
        "after",
        "--signed",
        "--end",
        "8240",
    ];
    let (after_out, after) = ok(&args);
    for (field, expected) in [
        ("edge", json!("falling")),
        ("reading", json!("after")),
        ("signed", json!(true)),
        ("start", json!(48)),
        ("end", json!(8240)),
        ("points", json!(256)),
        ("interval", json!(32.0)),
    ] {
        assert_eq!(after[field], expected, "{field}");
    }
    near(
        &after["sinad_db"],
        vcd_doc["sinad_db"].as_f64().unwrap(),
        1e-9,
        "sinad",
    );
    near(
        &after["harmonics"][0]["amplitude"],
        vcd_doc["harmonics"][0]["amplitude"].as_f64().unwrap(),
        1e-9,
        "amplitude",
    );
    let ahead = vcd_doc["harmonics"][0]["phase_rad"].as_f64().unwrap() + TAU / 32.0;
    assert!((after["harmonics"][0]["phase_rad"].as_f64().unwrap() - ahead).abs() < 1e-9);
    let mut fst_args = args.to_vec();
    fst_args[1] = &fst_path;
    assert_eq!(
        ok(&fst_args)
            .0
            .replace(&fst_file.arg(), "FILE")
            .replace("\"format\":\"fst\"", "\"format\":\"vcd\""),
        after_out.replace(&vcd_file.arg(), "FILE")
    );
    // Codes that never reach the sign bit read the same either way.
    let positive: Vec<Option<i16>> = (0..256)
        .map(|k| Some((63.5 * (1.0 + (TAU * k as f64 / 32.0).cos())).round() as i16))
        .collect();
    let (vcd, fst) = clocked(&positive);
    let vcd_file = Scratch::write("positive.vcd", vcd);
    let fst_file = Scratch::write("positive.fst", fst);
    let (_, signed) = run(&vcd_file, &["--signed"]);
    let (plain_out, plain) = run(&vcd_file, &[]);
    let (fst_out, _) = run(&fst_file, &[]);
    assert_eq!(signed["signed"], true);
    assert_eq!(plain["signed"], false);
    for field in [
        "dc",
        "harmonics",
        "thd_db",
        "snr_db",
        "sinad_db",
        "sfdr_db",
        "enob",
        "fundamental_hz",
    ] {
        assert_eq!(signed[field], plain[field], "{field}");
    }
    assert_eq!(
        plain_out
            .replace(&vcd_file.arg(), "FILE")
            .replace("\"format\":\"vcd\"", "\"format\":\"fst\""),
        fst_out.replace(&fst_file.arg(), "FILE")
    );
}

#[test]
fn clocked_spectra_report_skipped_fst_inputs() {
    let path = fixture("fst/port/port.fst");
    for (clock, signal, skipped) in [
        ("top.clk", "top.w", "top.clk"),
        ("top.w", "top.bus[1:0]", "top.bus[1:0]"),
    ] {
        let message = err(
            &["spectrum", &path, "--clock", clock, "--signal", signal],
            1,
            "unsupported",
        );
        assert!(
            message.contains(skipped) && message.contains("port_strength"),
            "{message}"
        );
    }
}

#[test]
fn a_clocked_word_is_refused_when_it_is_unknown_or_its_clock_is_not_one_bit() {
    let mut codes = quantized_codes();
    codes[100] = None;
    let (vcd, fst) = clocked(&codes);
    for file in [
        Scratch::write("code.vcd", vcd),
        Scratch::write("code.fst", fst),
    ] {
        let path = file.arg();
        // The edge at tick 32 × 101 reads the `x` written 16 ticks before.
        let message = err(
            &[
                "spectrum",
                &path,
                "--clock",
                "top.clk",
                "--signal",
                "top.code[7:0]",
                "--start",
                "32",
            ],
            1,
            "invalid_waveform",
        );
        assert_eq!(
            message,
            format!("`top.code[7:0]` of `{path}`: has no known value at tick 3232")
        );
        // A window before it measures what is known.
        ok(&[
            "spectrum",
            &path,
            "--clock",
            "top.clk",
            "--signal",
            "top.code[7:0]",
            "--start",
            "32",
            "--end",
            "1600",
        ]);
    }
    // The counter fixture: a real monitor is no clock, a bus is no clock.
    let counter = Scratch::write("counter.vcd", common::counter_trace(4));
    let path = counter.arg();
    let message = err(
        &[
            "spectrum",
            &path,
            "--clock",
            "top.monitor",
            "--signal",
            "top.count[7:0]",
        ],
        1,
        "unsupported",
    );
    assert!(
        message.contains("is a real signal; a clock is a one-bit signal"),
        "{message}"
    );
    let message = err(
        &[
            "spectrum",
            &path,
            "--clock",
            "top.count[7:0]",
            "--signal",
            "top.count[7:0]",
        ],
        1,
        "unsupported",
    );
    assert!(
        message.contains("is 8 bits wide; a clock is a one-bit signal"),
        "{message}"
    );
    // Two edges in the whole trace: not a record.
    let message = err(
        &[
            "spectrum",
            &path,
            "--clock",
            "top.clk",
            "--signal",
            "top.count[7:0]",
        ],
        1,
        "invalid_measurement",
    );
    assert!(
        message.contains("2 samples; a spectrum needs at least 16"),
        "{message}"
    );
    // A logic signal without a clock is no real signal; a clock on a rawfile.
    err(
        &["spectrum", &path, "--signal", "top.count[7:0]"],
        1,
        "not_a_real_signal",
    );
    let raw = raw(tones(4000.0));
    let message = err(
        &[
            "spectrum",
            &raw.arg(),
            "--clock",
            "time",
            "--signal",
            "v(out)",
        ],
        1,
        "unsupported",
    );
    assert!(message.contains("`spectrum` reads VCD files"), "{message}");
    // A VCD without a timescale has no hertz.
    let samples: String = (0..40)
        .map(|k| format!("#{} r{} $\n", k, (k as f64).sin()))
        .collect();
    let plain = Scratch::write(
        "plain.vcd",
        format!("$var real 64 $ m $end $enddefinitions $end {samples}"),
    );
    let message = err(
        &["spectrum", &plain.arg(), "--signal", "m"],
        1,
        "unsupported",
    );
    assert_eq!(
        message,
        format!("`spectrum` needs a timescale; `{}` has none", plain.arg())
    );
}

#[test]
fn a_vcd_real_signal_is_resampled_at_its_ticks() {
    // Four cycles of a unit cosine over 256 ticks of 10 ns, a sample a tick.
    let mut text =
        String::from("$timescale 10 ns $end\n$var real 64 $ m $end\n$enddefinitions $end\n");
    for k in 0..=256u32 {
        text.push_str(&format!(
            "#{} r{} $\n",
            k,
            (TAU * f64::from(k) / 64.0 + 0.7).cos()
        ));
    }
    let file = Scratch::write("sine.vcd", text);
    let path = file.arg();
    let (stdout, document) = ok(&[
        "spectrum", &path, "--signal", "m", "--start", "0", "--end", "256",
    ]);
    assert_eq!(
        stdout,
        ok(&["spectrum", &path, "--signal", "m", "--start", "0", "--end", "256"]).0
    );
    for (field, expected) in [
        ("start", json!(0.0)),
        ("end", json!(256.0)),
        ("points", json!(256)),
        ("interval", json!(1.0)),
        ("fundamental_hz", json!(1562500.0)),
        ("cycles", json!(4.0)),
        (
            "harmonics",
            json!([{"n": 1, "bin": 4, "hz": 1562500.0, "amplitude": 1.0, "phase_rad": 0.7}]),
        ),
        (
            "resample",
            json!({"method": "linear", "interpolated": 0, "estimated_error": 0.0}),
        ),
    ] {
        if field == "harmonics" {
            let harmonic = &document["harmonics"][0];
            near(&harmonic["amplitude"], 1.0, 1e-12, "amplitude");
            near(&harmonic["phase_rad"], 0.7, 1e-12, "phase");
        } else {
            assert_eq!(document[field], expected, "{field}");
        }
    }
    // A fractional bound keeps its decimal spelling; the harmonics are the same.
    let (_, window) = ok(&[
        "spectrum", &path, "--signal", "m", "--start", "0.5", "--end", "128.5",
    ]);
    assert_eq!(window["start"], 0.5);
    assert_eq!(window["points"], 128);
    // Every grid point lies half a tick past a sample: the two-point
    // average, which scales the tone by cos(π f Δ); the phase is the one at
    // the window start, half a tick into the sine.
    near(
        &window["harmonics"][0]["amplitude"],
        (std::f64::consts::PI / 64.0).cos(),
        1e-9,
        "amplitude",
    );
    near(
        &window["harmonics"][0]["phase_rad"],
        0.7 + std::f64::consts::PI / 64.0,
        1e-9,
        "phase",
    );
    assert_eq!(window["resample"]["interpolated"], 128);
    assert!(window["resample"]["estimated_error"].as_f64().unwrap() > 0.0);
    // A fundamental given in hertz is checked against the Nyquist frequency in hertz.
    let message = err(
        &["spectrum", &path, "--signal", "m", "--fundamental", "6e7"],
        1,
        "invalid_measurement",
    );
    assert_eq!(
        message,
        format!(
            "`m` of `{path}`: fundamental 60000000 is at or above the Nyquist frequency 50000000"
        )
    );
}

#[test]
fn spectrum_takes_its_own_options() {
    let file = raw(tones(6000.0));
    let path = file.arg();
    for (args, message) in [
        (vec!["spectrum", &path], "`spectrum` needs `--signal`"),
        (
            vec!["spectrum", &path, "--signal", ""],
            "`--signal` needs a name",
        ),
        (
            vec![
                "spectrum", &path, "--signal", "v(out)", "--taper", "blackman",
            ],
            "`--taper` expects rectangular or hann, got `blackman`",
        ),
        (
            vec![
                "spectrum",
                &path,
                "--signal",
                "v(out)",
                "--fundamental",
                "0",
            ],
            "`--fundamental` expects a finite positive number, got `0`",
        ),
        (
            vec![
                "spectrum",
                &path,
                "--signal",
                "v(out)",
                "--fundamental",
                "-4k",
            ],
            "`--fundamental` expects a finite positive number, got `-4k`",
        ),
        (
            vec![
                "spectrum",
                &path,
                "--signal",
                "v(out)",
                "--fundamental",
                "nan",
            ],
            "`--fundamental` expects a finite positive number, got `nan`",
        ),
        (
            vec!["spectrum", &path, "--signal", "v(out)", "--edge", "either"],
            "`--edge` of `spectrum` goes with `--clock`",
        ),
        (
            vec![
                "spectrum",
                &path,
                "--signal",
                "v(out)",
                "--reading",
                "after",
            ],
            "`--reading` of `spectrum` goes with `--clock`",
        ),
        (
            vec!["spectrum", &path, "--signal", "v(out)", "--signed"],
            "`--signed` of `spectrum` goes with `--clock`",
        ),
        (
            vec!["spectrum", &path, "--signal", "v(out)", "--limit", "-1"],
            "`--limit` expects a non-negative whole number, got `-1`",
        ),
        (
            vec!["spectrum", &path, "--signal", "v(out)", "--threshold", "1"],
            "`spectrum` takes no `--threshold`",
        ),
    ] {
        assert_eq!(err(&args, 2, "invalid_arguments"), message, "{args:?}");
    }
    // A window that ends where it starts or before is the verb's refusal.
    let message = err(
        &[
            "spectrum", &path, "--signal", "v(out)", "--start", "1e-3", "--end", "0",
        ],
        1,
        "invalid_window",
    );
    assert_eq!(message, "`--start` 0.001 is after `--end` 0");
    // Inline values and the help text.
    let (_, document) = ok(&[
        "--limit=3",
        "spectrum",
        &path,
        "--signal=v(out)",
        "--start",
        "0",
        "--end",
        "1e-3",
    ]);
    assert_eq!(document["limit"], 3);
    let help = String::from_utf8(wq(&["--help"]).stdout).unwrap();
    assert!(help.contains("wq [options] spectrum <file>"));
    assert!(help.contains("`spectrum` measures the harmonics of a fundamental over one period,"));
}

/// `ngspice`, from `NGSPICE` or the path, where the simulator is installed.
fn ngspice() -> Option<&'static PathBuf> {
    static TOOL: OnceLock<Option<PathBuf>> = OnceLock::new();
    TOOL.get_or_init(|| {
        if let Some(path) = std::env::var_os("NGSPICE") {
            return Some(PathBuf::from(path));
        }
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("ngspice"))
                .find(|candidate| candidate.is_file())
        })
    })
    .as_ref()
}

/// The lines of ngspice's `fourier` table: `(frequency, magnitude, phase in
/// degrees)` from harmonic 0 up, and its THD in percent.
fn fourier(text: &str) -> (Vec<(f64, f64, f64)>, f64) {
    let rows = text
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields.as_slice() {
                [n, hz, magnitude, phase, ..] if n.parse::<usize>().is_ok() => Some((
                    hz.parse().ok()?,
                    magnitude.parse().ok()?,
                    phase.parse().ok()?,
                )),
                _ => None,
            }
        })
        .collect();
    let thd = text
        .lines()
        .find_map(|line| {
            line.split("THD: ")
                .nth(1)?
                .split('%')
                .next()?
                .trim()
                .parse()
                .ok()
        })
        .expect("a THD");
    (rows, thd)
}

#[test]
fn the_harmonics_match_ngspice_fourier_on_the_last_period() {
    // ngspice-47 ran `spectrum.cir`: a 1 V 100 kHz sine through a 1N914
    // diode into 1 kΩ, `.tran 0.01u 20u 0 0.01u`. `spectrum.fourier` is the
    // log of `ngspice -b -o spectrum.fourier spectrum_fourier.cir` in
    // `tests/fixtures`, which loads `spectrum_ascii.raw` and runs
    // `fourier 100k v(out)`: ngspice resamples the last period onto its own
    // grid and prints peak amplitudes with the sine phases in degrees at the
    // start of the period.
    let (recorded, recorded_thd) =
        fourier(&std::fs::read_to_string(fixture("spectrum.fourier")).expect("the record"));
    assert_eq!(recorded.len(), 10);
    let mut references = vec![("recorded", recorded, recorded_thd)];
    if let Some(tool) = ngspice() {
        // ngspice exits 1 for a netlist that holds no analysis line; the
        // command still runs, and its log is compared like the record.
        let log = std::env::temp_dir().join(format!("wavequery-{}.fourier", std::process::id()));
        let _ = Command::new(tool)
            .current_dir(Path::new(&fixture("")))
            .args(["-b", "-o", &log.to_string_lossy(), "spectrum_fourier.cir"])
            .output();
        let live = std::fs::read_to_string(&log).expect("the live log");
        let _ = std::fs::remove_file(&log);
        let (live, live_thd) = fourier(&live);
        assert_eq!(live.len(), 10, "{live:?}");
        references.push(("live", live, live_thd));
    }
    for name in ["spectrum_ascii.raw", "spectrum_binary.raw"] {
        let path = fixture(name);
        let (stdout, document) = ok(&[
            "spectrum",
            &path,
            "--signal",
            "v(out)",
            "--start",
            "10e-6",
            "--fundamental",
            "100000",
            "--limit",
            "9",
        ]);
        assert_eq!(document["points"], 1000);
        // ngspice's solver steps are uneven: every grid point is interpolated.
        assert_eq!(document["resample"]["interpolated"], 1000);
        assert!(document["resample"]["estimated_error"].as_f64().unwrap() > 0.0);
        assert_eq!(
            ok(&[
                "spectrum",
                &path,
                "--signal",
                "v(out)",
                "--start",
                "10e-6",
                "--fundamental",
                "100000",
                "--limit",
                "9"
            ])
            .0,
            stdout
        );
        for (what, reference, thd) in &references {
            let harmonics = document["harmonics"].as_array().expect("harmonics");
            assert_eq!(harmonics.len(), 9);
            for (harmonic, (hz, magnitude, phase)) in harmonics.iter().zip(reference.iter().skip(1))
            {
                near(&harmonic["hz"], *hz, 1e-12, "frequency");
                // The bound: 0.01 % of each amplitude.
                let amplitude = harmonic["amplitude"].as_f64().expect("an amplitude");
                assert!(
                    (amplitude - magnitude).abs() <= 1e-4 * magnitude.abs(),
                    "{what}: amplitude {amplitude} at {hz} Hz is not within 0.01 % of {magnitude}"
                );
                // ngspice's phase is the sine's at the window start, `wq`'s
                // the cosine's: 90° apart, here within 0.01°.
                let cosine = harmonic["phase_rad"]
                    .as_f64()
                    .expect("a phase")
                    .to_degrees()
                    + 90.0;
                let turn = (cosine - phase).rem_euclid(360.0);
                assert!(
                    turn.min(360.0 - turn) <= 0.01,
                    "{what}: phase at {hz} Hz is {cosine}° against ngspice's {phase}°"
                );
            }
            // The DC and the THD over the nine harmonics.
            near(&document["dc"], reference[0].1, 1e-4, &format!("{what} dc"));
            let fundamental = harmonics[0]["amplitude"].as_f64().unwrap();
            let nine: f64 = harmonics[1..]
                .iter()
                .map(|h| h["amplitude"].as_f64().unwrap().powi(2))
                .sum();
            near(
                &json!(100.0 * (nine / (fundamental * fundamental)).sqrt()),
                *thd,
                1e-4,
                &format!("{what} thd"),
            );
        }
    }
}

#[test]
fn a_capture_ending_on_an_edge_samples_it_unless_an_end_excludes_it() {
    // Sixteen rising edges, the last at the last tick of the trace.
    let mut vcd = String::from(
        "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 2 \" code $end \
         $enddefinitions $end #0 0! b00 \" ",
    );
    for k in 0..16 {
        let at = 10 * k + 5;
        let code = ["b00", "b01", "b10", "b01"][k % 4];
        vcd.push_str(&format!("#{} {code} \" #{at} 1! ", at - 2));
        if k < 15 {
            vcd.push_str(&format!("#{} 0! ", at + 5));
        }
    }
    let file = Scratch::write("last_edge.vcd", vcd.into_bytes());
    let path = file.arg();
    let args = ["spectrum", &path, "--clock", "clk", "--signal", "code"];
    let (_, document) = ok(&args);
    assert_eq!(document["points"], 16);
    let excluded = [&args[..], &["--end", "155"]].concat();
    let message = err(&excluded, 1, "invalid_measurement");
    assert!(message.contains("holds 15 samples"), "{message}");
}

#[test]
fn the_default_window_checks_the_edge_at_the_maximum_tick() {
    let mut vcd = String::from(
        "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 2 \" code $end $enddefinitions $end\n",
    );
    for k in 0..16 {
        writeln!(vcd, "#{} 0! b{:b} \"\n#{} 1!", 2 * k, k % 4, 2 * k + 1).unwrap();
    }
    let last = u64::MAX;
    writeln!(vcd, "#32 0!\n#{last} 1!").unwrap();
    let file = Scratch::write("max_tick.vcd", vcd);
    let path = file.arg();
    let args = ["spectrum", &path, "--clock", "clk", "--signal", "code"];
    let message = err(&args, 1, "coordinate_precision");
    assert!(
        message.contains(&format!("tick {last} cannot be represented")),
        "{message}"
    );

    let end = last.to_string();
    let explicit = [&args[..], &["--end", &end]].concat();
    let message = err(&explicit, 1, "coordinate_precision");
    assert!(
        message.contains(&format!("`--end` tick {last}")),
        "{message}"
    );
}

#[test]
fn clocked_record_size_errors_report_the_sample_limits() {
    use wavequery::spectrum::{MAX_POINTS, MIN_POINTS};

    for (count, expected) in [
        (
            1,
            format!("holds 1 samples; a spectrum needs at least {MIN_POINTS}"),
        ),
        (
            MAX_POINTS + 1,
            format!("holds more than {MAX_POINTS} clock edges"),
        ),
    ] {
        let mut vcd = String::from(
            "$timescale 1 ns $end $var wire 1 ! clk $end $var wire 1 \" code $end \
             $enddefinitions $end #0 0\"\n",
        );
        for k in 0..count {
            writeln!(vcd, "#{} 0!\n#{} 1!", 2 * k, 2 * k + 1).unwrap();
        }
        let file = Scratch::write("sample_count.vcd", vcd);
        let path = file.arg();
        let message = err(
            &["spectrum", &path, "--clock", "clk", "--signal", "code"],
            1,
            "invalid_measurement",
        );
        assert!(message.contains(&expected), "{message}");
    }
}

fn irregular_clock(edges: impl Iterator<Item = u64>, unknown: Option<u64>) -> Scratch {
    let mut vcd = String::from(
        "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 2 \" code $end $enddefinitions $end\n",
    );
    for (k, tick) in edges.enumerate() {
        let word = if Some(tick) == unknown {
            "x"
        } else {
            ["01", "10", "11", "10"][k % 4]
        };
        writeln!(vcd, "#{} 0! b{word} \"\n#{tick} 1!", tick - 1).unwrap();
    }
    Scratch::write("irregular.vcd", vcd)
}

#[test]
fn translating_a_jittered_clock_preserves_the_relative_grid() {
    let [plain, shifted, far] = [0, 1000, 1 << 48].map(|offset| {
        let edges = (1..=29).step_by(2).chain([32]).map(|tick| tick + offset);
        let file = irregular_clock(edges, None);
        let (_, doc) = ok(&[
            "spectrum",
            &file.arg(),
            "--clock",
            "clk",
            "--signal",
            "code",
        ]);
        assert_eq!(doc["end"], (offset + 34) as f64 + 1.0 / 15.0);
        assert_eq!(doc["interval"].as_f64(), Some(31.0 / 15.0));
        doc
    });
    for key in ["resample", "fundamental_hz", "harmonics", "signal_power"] {
        assert_eq!(plain[key], shifted[key], "{key}");
        assert_eq!(plain[key], far[key], "{key}");
    }
}

#[test]
fn a_readable_left_edge_does_not_hide_an_unknown_right_edge() {
    for unknown in [None, Some(41)] {
        let file = irregular_clock((1..=33).step_by(2).chain([41]), unknown);
        let path = file.arg();
        let args = [
            "spectrum", &path, "--clock", "clk", "--signal", "code", "--start", "2", "--end", "39",
        ];
        if unknown.is_some() {
            let message = err(&args, 1, "invalid_waveform");
            assert!(message.contains("tick 41"), "{message}");
        } else {
            assert_eq!(ok(&args).1["points"], 16);
        }
    }
}

#[test]
fn the_implicit_clocked_window_preserves_its_last_interval() {
    for offset in [0, (1u64 << 53) - 33, (1u64 << 53) - 32, (1u64 << 53) - 1] {
        let mut vcd = String::from(
            "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 2 \" code $end $enddefinitions $end\n",
        );
        for k in 0..16 {
            let low = offset + 2 * k;
            vcd.push_str(&format!("#{low} 0! b{:b} \"\n#{} 1!\n", k % 4, low + 1));
        }
        let file = Scratch::write("clock.vcd", vcd);
        let path = file.arg();
        let args = ["spectrum", &path, "--clock", "clk", "--signal", "code"];
        let end = offset + 33;
        let end_arg = end.to_string();
        let explicit = [&args[..], &["--end", end_arg.as_str()]].concat();
        if end == (1u64 << 53) + 1 {
            err(&args, 1, "coordinate_precision");
            err(&explicit, 1, "coordinate_precision");
        } else {
            let (_, doc) = ok(&args);
            assert_eq!(doc, ok(&explicit).1);
            assert_eq!(doc["end"], end);
            assert_eq!(doc["interval"], 2.0);
            assert_eq!(doc["fundamental_hz"], 125_000_000.0);
            assert_eq!(doc["resample"]["interpolated"], 0);
        }
    }
}

#[test]
fn a_window_interpolates_towards_the_edges_outside_it() {
    // Rising edges at ticks 1, 3, ..., 127, each reading the word before it.
    let mut vcd = String::from(
        "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 8 \" code $end $enddefinitions $end\n",
    );
    for k in 0..64u32 {
        vcd.push_str(&format!(
            "#{} 0! b{:b} \"\n#{} 1!\n",
            2 * k,
            [1, 2, 3, 2][k as usize % 4],
            2 * k + 1
        ));
    }
    let file = Scratch::write("interior.vcd", vcd.into_bytes());
    let path = file.arg();
    for (start, end) in [("7", "71"), ("8", "72"), ("9", "73")] {
        let (_, doc) = ok(&[
            "spectrum", &path, "--clock", "clk", "--signal", "code", "--start", start, "--end", end,
        ]);
        assert_eq!(doc["points"], 32, "[{start}, {end})");
    }
}

#[test]
fn exact_clocked_codes_keep_their_ac_amplitude_across_offsets_and_word_sizes() {
    let offset = (1_u128 << 52) + 32;
    let control = ["0", "1", "10", "1"].map(str::to_owned);
    let shifted = [0, 1, 2, 1].map(|code| format!("{:b}", offset + code));
    let high = format!("1{}", "0".repeat(128));
    let wide = ["0".to_owned(), high.clone(), format!("{high}0"), high];
    for (width, codes, mean, amplitude) in [
        (2, control, 1.0, 1.0),
        (53, shifted, (offset + 1) as f64, 1.0),
        (130, wide, 2.0_f64.powi(128), 2.0_f64.powi(128)),
    ] {
        let mut vcd = format!(
            "$timescale 1 ns $end $var wire 1 ! clk $end $var reg {width} \" code $end $enddefinitions $end\n"
        );
        for k in 0..128 {
            let code = &codes[k % codes.len()];
            vcd.push_str(&format!("#{} 0! b{code} \"\n#{} 1!\n", 2 * k, 2 * k + 1));
        }
        let file = Scratch::write("exact_codes.vcd", vcd.into_bytes());
        let path = file.arg();
        for taper in ["rectangular", "hann"] {
            let (_, doc) = ok(&[
                "spectrum", &path, "--clock", "clk", "--signal", "code", "--taper", taper,
            ]);
            assert_eq!(doc["dc"].as_f64(), Some(mean), "{width} bits, {taper}");
            assert_eq!(doc["warning"], Value::Null);
            assert_eq!(doc["harmonics"][0]["bin"], 32);
            near(&doc["fundamental_hz"], 125e6, 1e-12, "fundamental");
            near(
                &doc["harmonics"][0]["amplitude"],
                amplitude,
                1e-12,
                "amplitude",
            );
        }
    }
}

#[test]
fn a_dc_offset_does_not_change_a_record_interpolated_between_edges() {
    let offset = (1_u64 << 52) + 32;
    // Every grid point of [2, 130) lies halfway between two rising edges.
    for codes in [[0, 1, 2, 1], [0, 1, 0, 0]] {
        for taper in ["rectangular", "hann"] {
            let [plain, shifted] = [0, offset].map(|offset| {
                let mut vcd = String::from(
                    "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 53 \" code $end $enddefinitions $end\n",
                );
                for k in 0..68 {
                    let code = offset + codes[k % codes.len()];
                    vcd.push_str(&format!("#{} 0! b{code:b} \"\n#{} 1!\n", 2 * k, 2 * k + 1));
                }
                let file = Scratch::write("offset.vcd", vcd.into_bytes());
                ok(&[
                    "spectrum",
                    &file.arg(),
                    "--clock",
                    "clk",
                    "--signal",
                    "code",
                    "--start",
                    "2",
                    "--end",
                    "130",
                    "--taper",
                    taper,
                ])
                .1
            });
            assert_eq!(plain["resample"]["interpolated"], 64);
            for key in ["signal_power", "harmonic_power", "harmonics", "warning"] {
                assert_eq!(shifted[key], plain[key], "{key}, {codes:?}, {taper}");
            }
            let dc = plain["dc"].as_f64().expect("a dc") + offset as f64;
            assert_eq!(shifted["dc"].as_f64(), Some(dc), "{codes:?}, {taper}");
        }
    }
}

#[test]
fn an_unreadable_edge_the_grid_interpolates_towards_is_named() {
    // Rising edges at ticks 1, 3, ..., 131; the word at one of them is `x`.
    let capture = |unknown: u32| {
        let mut vcd = String::from(
            "$timescale 1 ns $end $var wire 1 ! clk $end $var reg 8 \" code $end $enddefinitions $end\n",
        );
        for k in 0..66u32 {
            let code = if 2 * k + 1 == unknown {
                "x".to_owned()
            } else {
                format!("{:b}", [1, 2, 3, 2][k as usize % 4])
            };
            vcd.push_str(&format!("#{} 0! b{code} \"\n#{} 1!\n", 2 * k, 2 * k + 1));
        }
        Scratch::write("unknown_edge.vcd", vcd.into_bytes())
    };
    for (unknown, start, end) in [(1, "2", "130"), (129, "2", "130")] {
        let file = capture(unknown);
        let message = err(
            &[
                "spectrum",
                &file.arg(),
                "--clock",
                "clk",
                "--signal",
                "code",
                "--start",
                start,
                "--end",
                end,
            ],
            1,
            "invalid_waveform",
        );
        assert!(
            message.to_string().contains(&format!("tick {unknown}")),
            "{message}"
        );
    }
    // A window on the edges needs no neighbour.
    let file = capture(1);
    ok(&[
        "spectrum",
        &file.arg(),
        "--clock",
        "clk",
        "--signal",
        "code",
        "--start",
        "3",
        "--end",
        "131",
    ]);
}

#[test]
fn a_vcd_bound_that_a_float_cannot_hold_is_refused() {
    let origin = 1u64 << 52;
    let mut vcd = String::from("$timescale 1 ns $end $var real 64 ! v $end $enddefinitions $end\n");
    for k in 0..=130u64 {
        let value = (TAU * k as f64 / 8.0).cos();
        vcd.push_str(&format!("#{} r{value} !\n", origin + k));
    }
    let file = Scratch::write("far.vcd", vcd.into_bytes());
    let path = file.arg();
    let start = format!("{origin}.5");
    let end = (origin + 128).to_string();
    err(
        &[
            "spectrum", &path, "--signal", "v", "--start", &start, "--end", &end,
        ],
        1,
        "coordinate_precision",
    );
}
