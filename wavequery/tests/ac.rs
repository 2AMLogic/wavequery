//! The committed corner-spanning AC fixture, read through the public API
//! and `wq ac`: `tests/fixtures/ac_corner_{ascii,binary}.raw` are what
//! ngspice-47 wrote for `ac_corner.cir`, an RC low-pass swept at 50 points
//! per decade from 1 Hz to 1 kHz, across its 159.15494 Hz corner.
//! `tests/fixtures/generate.sh` regenerates them.

mod common;

use serde_json::Value;
use std::f64::consts::{LN_10, PI};
use std::process::Command;
use wavequery::ac::Response;
use wavequery::analog::Edge;
use wavequery::spice_raw::{Complex, RawFile, Signal};

/// `1 / (2πRC)` for 1 kΩ and 1 µF, in Hz.
const CORNER: f64 = 1.0 / (2.0 * PI * 1e3 * 1e-6);

/// The step between adjacent samples of the fixture in `ln f`.
const H: f64 = LN_10 / 50.0;

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// The frequency scale and `v(out)` of the fixture, as the reader gives them.
fn samples(name: &str) -> (Vec<f64>, Vec<Complex>) {
    let raw = RawFile::open(fixture(name)).expect("the fixture parses");
    let plot = &raw.plots()[0];
    assert_eq!(plot.plotname(), "AC Analysis");
    assert_eq!(plot.variables()[0].kind(), "frequency");
    assert_eq!(plot.num_points(), 151);
    let Signal::Complex(frequency) = plot.scale() else {
        panic!("the frequency scale is complex")
    };
    let Signal::Complex(out) = plot.signal("v(out)").expect("v(out)") else {
        panic!("v(out) is complex")
    };
    // The imaginary part of the scale is uninitialised memory and is ignored.
    (
        frequency.iter().map(|sample| sample.re).collect(),
        out.to_vec(),
    )
}

/// Runs `wq` with `args`, which must answer with one JSON line, and
/// returns the line and its document.
fn ok(args: &[&str]) -> (String, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .args(args)
        .output()
        .expect("wq runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{args:?}: {stderr}");
    assert!(stderr.is_empty(), "{args:?}: {stderr}");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    assert_eq!(stdout.find('\n'), Some(stdout.len() - 1), "{stdout}");
    let document = serde_json::from_str(&stdout).expect("JSON");
    (stdout, document)
}

#[test]
fn the_committed_rc_fixture_puts_its_upper_half_power_edge_at_the_corner() {
    let (fa, oa) = samples("ac_corner_ascii.raw");
    let (fb, ob) = samples("ac_corner_binary.raw");
    let ascii = Response::new(&fa, &oa, None).expect("a usable sweep");
    let binary = Response::new(&fb, &ob, None).expect("a usable sweep");
    for response in [&ascii, &binary] {
        // Samples `H` apart in `ln f` are interpolated within `H²/8·10/ln 10`
        // dB of the one-pole curve, and the corner moves by that over the
        // slope `10/ln 10` there: within `H²/8` in `ln f`, which is 0.04 Hz.
        let tolerance = H * H / 8.0;
        let bandwidth = response.bandwidth();
        let upper = bandwidth.upper.expect("the sweep spans the corner");
        assert_eq!(upper.edge, Edge::Falling);
        assert!(
            ((upper.at - CORNER) / CORNER).abs() < tolerance,
            "{} vs {CORNER}",
            upper.at
        );
        // The sweep starts in the passband: there is no lower edge to measure.
        assert_eq!(bandwidth.lower, Err(wavequery::ac::Reason::BelowSweep));
        assert_eq!(response.edges().count(), 1);
        let peak = response.peak();
        assert_eq!(peak.at, 1.0);
        assert!(peak.db.abs() < 1e-3);
        let at_corner = response.gain(Some(CORNER)).expect("inside the sweep");
        assert!(
            (at_corner.db + wavequery::ac::HALF_POWER_DB).abs() < tolerance * 10.0 / LN_10 * 8.0
        );
        assert!((at_corner.phase_deg + 45.0).abs() < 0.01);
    }
    // The two payloads of one run agree on the edge to well within the
    // interpolation bound.
    let (a, b) = (
        ascii.bandwidth().upper.unwrap().at,
        binary.bandwidth().upper.unwrap().at,
    );
    assert!((a - b).abs() < 1e-6);
}

#[test]
fn wq_ac_reports_the_fixture_edge_and_gain() {
    for name in ["ac_corner_ascii.raw", "ac_corner_binary.raw"] {
        let file = fixture(name);
        let (_, page) = ok(&["ac", &file, "--signal", "v(out)"]);
        let upper = &page["bandwidth"]["upper"];
        assert_eq!(upper["edge"], "falling");
        let at = upper["at"].as_f64().expect("a frequency");
        assert!(((at - CORNER) / CORNER).abs() < H * H / 8.0, "{at}");
        assert_eq!(page["bandwidth"]["lower"]["reason"], "below_sweep");
        assert_eq!(page["bandwidth"]["hz"], Value::Null);
        assert_eq!(page["points"], 151);
        assert_eq!(page["edges"].as_array().unwrap().len(), 1);
        // The gain at the corner is half power at -45 degrees.
        let (_, page) = ok(&[
            "ac",
            &file,
            "--signal",
            "v(out)",
            "--at",
            &CORNER.to_string(),
        ]);
        let db = page["gain"]["db"].as_f64().unwrap();
        assert!((db + wavequery::ac::HALF_POWER_DB).abs() < 1e-3, "{db}");
        let phase = page["gain"]["phase_deg"].as_f64().unwrap();
        assert!((phase + 45.0).abs() < 0.01, "{phase}");
        // The reference is flat, so dividing by it changes nothing.
        let (alone, _) = ok(&["ac", &file, "--signal", "v(out)", "--at", "10"]);
        let (divided, _) = ok(&[
            "ac",
            &file,
            "--signal",
            "v(out)",
            "--reference",
            "v(in)",
            "--at",
            "10",
        ]);
        assert_ne!(alone, divided);
        assert_eq!(
            alone.replace("\"reference\":null", "\"reference\":\"v(in)\""),
            divided
        );
    }
}
