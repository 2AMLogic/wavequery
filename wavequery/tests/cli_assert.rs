//! End-to-end tests of `wq assert`: the report and the exit status of a
//! passed, a failed and an unchecked run, paths relative to the manifest,
//! and the bounds on what it prints.

mod common;

use common::{close, raw_file, Sample};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const PASSED: i32 = 0;
const UNCHECKED: i32 = 1;
const INVALID: i32 = 2;
const FAILED: i32 = 3;

/// `clk` rises at 5, 15, 25 and 35 and falls at 10, 20 and 30; `rst_n` is
/// released at 15; `bus` is unknown before 15, `1010` until 34 and `0000`
/// from 35.
const VCD: &str = "$timescale 1ns $end $scope module top $end $var wire 1 ! clk $end \
     $var reg 1 \" rst_n $end $var wire 4 # bus [3:0] $end $upscope $end \
     $enddefinitions $end $dumpvars 0! 0\" bxxxx # $end #5 1! #10 0! #15 1! 1\" b1010 # \
     #20 0! #25 1! #30 0! #35 1! 1\" b0000 # #40";

/// Holds once the reset is released: sampled after the clock edge at 35.
fn released() -> Value {
    json!({
        "id": "released", "kind": "equals", "signal": "top.rst_n",
        "expected": "1", "clock": "top.clk", "start": 26
    })
}

/// Holds while the bus carries `1010`.
fn known() -> Value {
    json!({ "id": "known", "kind": "no_x_z", "signal": "top.bus[3:0]", "start": 15, "end": 34 })
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A private directory under the system temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "wavequery-cli-assert-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("create a temp dir");
        Self(path)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A transient plot of `v(out)`, one sample per microsecond.
fn tran(out: &[f64]) -> Vec<u8> {
    let points: Vec<Vec<Sample>> = out
        .iter()
        .enumerate()
        .map(|(index, &value)| vec![Sample::Real(1e-6 * index as f64), Sample::Real(value)])
        .collect();
    raw_file(
        "Transient Analysis",
        &[("time", "time"), ("v(out)", "voltage")],
        &points,
        false,
    )
}

const STEP: [f64; 10] = [0.0, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 0.0];
const RAMP: [f64; 10] = [0.0, 0.1, 0.3, 0.6, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];

fn files(paths: &[&str]) -> Value {
    json!([{ "source": "files", "paths": paths }])
}

fn bound(max: f64) -> Value {
    json!({ "id": "vout_max", "kind": "bounds", "signal": "v(out)", "max": max })
}

/// The failure of [`bound`] on [`STEP`]: the first sample above the bound,
/// with the samples around it.
fn above_max() -> Value {
    json!({
        "status": "failed", "trace_path": "step.raw", "plot_index": 0,
        "assertion": "vout_max", "signal": "v(out)", "reason": "above_max",
        "at": 1e-6, "expected": 1.0, "actual": 1.5,
        "window": { "start": 0.0, "end": 2e-6 },
        "samples": [
            { "at": 0.0, "signal": "v(out)", "value": 0.0 },
            { "at": 1e-6, "signal": "v(out)", "value": 1.5 },
            { "at": 2e-6, "signal": "v(out)", "value": 1.5 }
        ],
        "truncated": false
    })
}

fn assert_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wq"))
        .arg("assert")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("wq runs")
}

/// Runs a check from `dir` that must complete with `status`. The report is
/// one line on stdout, the same on a second run, and says `pass` for 0.
fn verdict(dir: &Path, args: &[&str], status: i32) -> Value {
    let output = assert_in(dir, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(status), "{args:?}: {stderr}");
    assert!(output.stderr.is_empty(), "{args:?}: {stderr}");
    assert_eq!(
        assert_in(dir, args).stdout,
        output.stdout,
        "{args:?}: not repeatable"
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert_eq!(stdout.find('\n'), Some(stdout.len() - 1), "{stdout}");
    let document: Value = serde_json::from_str(&stdout).expect("stdout is JSON");
    assert_eq!(document["pass"], status == PASSED, "{stdout}");
    document
}

/// Runs a check from `dir` that must not complete, and returns its message.
fn err(dir: &Path, args: &[&str], status: i32, code: &str) -> String {
    let output = assert_in(dir, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(status), "{args:?}: {stderr}");
    assert!(output.stdout.is_empty(), "{args:?}");
    assert_eq!(stderr.lines().count(), 1, "{args:?}: {stderr}");
    let diagnostic: Value = serde_json::from_str(&stderr).expect("a diagnostic");
    assert_eq!(diagnostic["error"]["code"], code, "{args:?}: {stderr}");
    diagnostic["error"]["message"]
        .as_str()
        .expect("a message")
        .to_owned()
}

#[test]
fn a_passing_manifest_exits_zero_with_exact_counts() {
    let dir = Dir::new();
    dir.write("corners/a.vcd", VCD);
    dir.write("corners/b.vcd", VCD);
    dir.write(
        "digital.json",
        json!({
            "targets": [
                { "source": "directory", "path": "corners" },
                { "source": "files", "paths": ["corners/a.vcd"] }
            ],
            "assertions": [
                released(),
                known(),
                { "id": "bus_value", "kind": "equals", "signal": "top.bus[3:0]", "expected": "1010", "times": [15, 20, 24] }
            ]
        })
        .to_string(),
    );
    let empty = json!({
        "pass": true, "failed": 0, "errored": 0, "total_records": 0, "truncated": false, "records": []
    });
    let mut expected = empty.clone();
    expected["total_traces"] = json!(2);
    expected["total_assertions"] = json!(6);
    expected["passed"] = json!(6);
    assert_eq!(verdict(&dir.0, &["digital.json"], PASSED), expected);

    dir.write("ramp.raw", tran(&RAMP));
    dir.write(
        "analog.json",
        json!({
            "targets": files(&["ramp.raw"]),
            "assertions": [
                { "id": "one_rise", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "max_count": 1 },
                { "id": "settles", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.02, "max_settle_time": 6e-6 },
                { "id": "in_range", "kind": "bounds", "signal": "v(out)", "min": 0.0, "max": 1.0 },
                { "id": "low", "kind": "rms", "signal": "v(out)", "max": 0.9 }
            ]
        })
        .to_string(),
    );
    let mut expected = empty;
    expected["total_traces"] = json!(1);
    expected["total_assertions"] = json!(4);
    expected["passed"] = json!(4);
    assert_eq!(
        verdict(&dir.0, &["analog.json", "--limit", "1"], PASSED),
        expected
    );
}

#[test]
fn a_failed_check_exits_three_with_its_counterexample_window() {
    let dir = Dir::new();
    dir.write("step.raw", tran(&STEP));
    dir.write(
        "m.json",
        json!({ "targets": files(&["step.raw"]), "assertions": [bound(1.0)] }).to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], FAILED);
    assert_eq!(
        report,
        json!({
            "pass": false, "total_traces": 1, "total_assertions": 1, "passed": 0,
            "failed": 1, "errored": 0, "total_records": 1, "truncated": false,
            "records": [above_max()]
        })
    );
}

#[test]
fn digital_failures_name_the_tick_the_value_and_the_window() {
    let dir = Dir::new();
    dir.write("corners/a.vcd", VCD);
    dir.write("corners/b.vcd", VCD);
    dir.write(
        "m.json",
        json!({
            "targets": [{ "source": "directory", "path": "corners" }],
            "assertions": [
                { "id": "bus_known", "kind": "no_x_z", "signal": "top.bus[3:0]", "start": 0, "end": 10 },
                known(),
                { "id": "wrong", "kind": "equals", "signal": "top.bus[3:0]", "expected": "0101", "times": [15] }
            ]
        })
        .to_string(),
    );
    let unknown = json!({
        "status": "failed", "trace_path": "corners/a.vcd", "plot_index": null,
        "assertion": "bus_known", "signal": "top.bus[3:0]", "reason": "unknown_state",
        "at": 0, "expected": null, "actual": "xxxx",
        "window": { "start": 0, "end": 10 },
        "samples": [{ "at": 0, "signal": "top.bus[3:0]", "value": "xxxx" }],
        "truncated": false
    });
    let mismatch = json!({
        "status": "failed", "trace_path": "corners/a.vcd", "plot_index": null,
        "assertion": "wrong", "signal": "top.bus[3:0]", "reason": "value_mismatch",
        "at": 15, "expected": "0101", "actual": "1010",
        "window": { "start": 15, "end": 15 },
        "samples": [{ "at": 15, "signal": "top.bus[3:0]", "value": "1010" }],
        "truncated": false
    });
    let report = verdict(&dir.0, &["m.json"], FAILED);
    assert_eq!(
        (
            report["total_traces"].clone(),
            report["passed"].clone(),
            report["failed"].clone()
        ),
        (json!(2), json!(2), json!(4))
    );
    for (record, trace) in report["records"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["a", "a", "b", "b"])
    {
        let expected = match record["assertion"].as_str().unwrap() {
            "bus_known" => &unknown,
            _ => &mismatch,
        };
        let mut expected = expected.clone();
        expected["trace_path"] = json!(format!("corners/{trace}.vcd"));
        assert_eq!(record, &expected);
    }
}

#[test]
fn a_check_on_a_missing_signal_cannot_be_evaluated() {
    let dir = Dir::new();
    dir.write("step.raw", tran(&STEP));
    dir.write(
        "m.json",
        json!({
            "targets": files(&["step.raw"]),
            "assertions": [
                { "id": "nope", "kind": "bounds", "signal": "v(nope)", "max": 1.0 },
                { "id": "digital_on_raw", "kind": "no_x_z", "signal": "top.clk" }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(
        (
            report["total_assertions"].clone(),
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone(),
            report["total_records"].clone(),
            report["truncated"].clone(),
        ),
        (
            json!(2),
            json!(0),
            json!(0),
            json!(2),
            json!(2),
            json!(false)
        )
    );
    assert_eq!(
        report["records"][0],
        json!({
            "status": "errored", "trace_path": "step.raw", "plot_index": 0,
            "assertion": "nope", "signal": "v(nope)", "reason": "unknown_signal",
            "message": "no variable named `v(nope)` in plot 0 of `step.raw`"
        })
    );
    let second = &report["records"][1];
    assert_eq!(
        (
            second["status"].clone(),
            second["assertion"].clone(),
            second["reason"].clone()
        ),
        (
            json!("errored"),
            json!("digital_on_raw"),
            json!("unsupported")
        )
    );
}

#[test]
fn a_run_with_a_failure_and_an_error_is_one_that_could_not_be_checked() {
    let dir = Dir::new();
    dir.write("step.raw", tran(&STEP));
    dir.write(
        "m.json",
        json!({
            "targets": files(&["step.raw"]),
            "assertions": [bound(1.0), { "id": "nope", "kind": "bounds", "signal": "v(nope)", "max": 1.0 }]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(
        (
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone(),
            report["total_records"].clone(),
        ),
        (json!(0), json!(1), json!(1), json!(2))
    );
    assert_eq!(report["records"][0]["status"], "failed");
    assert_eq!(report["records"][1]["status"], "errored");
    // The error wins whatever order the report lists them in.
    dir.write(
        "m.json",
        json!({
            "targets": files(&["step.raw"]),
            "assertions": [{ "id": "nope", "kind": "bounds", "signal": "v(nope)", "max": 1.0 }, bound(1.0)]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(report["records"][0]["status"], "errored");
    assert_eq!(report["records"][1]["status"], "failed");
}

#[test]
fn an_unreadable_trace_is_an_error_for_every_check() {
    let dir = Dir::new();
    dir.write("a.vcd", VCD);
    dir.write(
        "m.json",
        json!({
            "targets": files(&["a.vcd", "missing.vcd", "a.vcd"]),
            "assertions": [released(), known()]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(
        (
            report["total_traces"].clone(),
            report["total_assertions"].clone(),
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone(),
            report["total_records"].clone(),
        ),
        (json!(2), json!(4), json!(2), json!(0), json!(2), json!(1))
    );
    let fault = &report["records"][0];
    assert_eq!(
        (
            fault["status"].clone(),
            fault["trace_path"].clone(),
            fault["plot_index"].clone(),
            fault["assertion"].clone(),
            fault["reason"].clone(),
        ),
        (
            json!("errored"),
            json!("missing.vcd"),
            Value::Null,
            Value::Null,
            json!("cannot_read")
        )
    );
    assert!(
        fault["message"]
            .as_str()
            .unwrap()
            .starts_with("cannot read `missing.vcd`: "),
        "{fault}"
    );
}

#[test]
fn targets_that_name_no_trace_cannot_pass() {
    let dir = Dir::new();
    dir.write("empty/notes.txt", "no trace here");
    dir.write(
        "m.json",
        json!({
            "targets": [{ "source": "directory", "path": "empty" }],
            "assertions": [released()]
        })
        .to_string(),
    );
    assert_eq!(
        verdict(&dir.0, &["m.json"], UNCHECKED),
        json!({
            "pass": false, "total_traces": 0, "total_assertions": 0, "passed": 0,
            "failed": 0, "errored": 0, "total_records": 1, "truncated": false,
            "records": [{
                "status": "errored", "trace_path": null, "plot_index": null,
                "assertion": null, "signal": null, "reason": "no_traces",
                "message": "the targets name no trace: list trace files, or a directory that holds `.vcd`, `.fst` or `.raw` files directly inside it"
            }]
        })
    );
}

#[test]
fn an_unsweepable_directory_is_an_error_even_beside_passing_traces() {
    let dir = Dir::new();
    dir.write("corners/a.vcd", VCD);
    dir.write("corners/b.vcd", VCD);
    dir.write(
        "passing.json",
        json!({
            "targets": [{ "source": "directory", "path": "corners" }, { "source": "directory", "path": "z_missing" }],
            "assertions": [released(), known()]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["passing.json"], UNCHECKED);
    assert_eq!(
        (
            report["total_traces"].clone(),
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone(),
            report["total_records"].clone(),
        ),
        (json!(2), json!(4), json!(0), json!(0), json!(1))
    );
    let fault = &report["records"][0];
    assert_eq!(
        (
            fault["trace_path"].clone(),
            fault["assertion"].clone(),
            fault["reason"].clone(),
        ),
        (json!("z_missing"), Value::Null, json!("cannot_read"))
    );
    assert!(
        fault["message"]
            .as_str()
            .unwrap()
            .starts_with("cannot read directory `z_missing`: "),
        "{fault}"
    );

    // Failures that fill the record limit hide the error from the retained
    // records, and the status still says the run could not be checked.
    dir.write(
        "failing.json",
        json!({
            "targets": [{ "source": "directory", "path": "corners" }, { "source": "directory", "path": "z_missing" }],
            "assertions": [
                { "id": "wrong", "kind": "equals", "signal": "top.bus[3:0]", "expected": "0101", "times": [15] },
                { "id": "still_wrong", "kind": "equals", "signal": "top.rst_n", "expected": "0", "times": [16] }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["failing.json", "--limit", "4"], UNCHECKED);
    assert_eq!(
        (
            report["failed"].clone(),
            report["errored"].clone(),
            report["total_records"].clone(),
            report["truncated"].clone(),
        ),
        (json!(4), json!(0), json!(5), json!(true))
    );
    let records = report["records"].as_array().unwrap();
    assert_eq!(records.len(), 4);
    assert!(
        records.iter().all(|record| record["status"] == "failed"),
        "{records:?}"
    );
    let full = verdict(&dir.0, &["failing.json"], UNCHECKED);
    assert_eq!(full["records"][4]["trace_path"], "z_missing");
    assert_eq!(full["records"][4]["reason"], "cannot_read");
}

#[test]
fn a_manifest_that_cannot_be_used_is_a_diagnostic() {
    let dir = Dir::new();
    dir.write("step.raw", tran(&STEP));
    dir.write("empty.json", "");
    for (text, message) in [
        ("", "EOF while parsing a value at line 1 column 0"),
        ("{", "EOF while parsing an object at line 1 column 1"),
        ("not json", "expected ident at line 1 column 2"),
        (
            "{}",
            "missing field `targets` at line 1 column 2",
        ),
        (
            r#"{"targets": [], "assertions": []}"#,
            "a manifest names at least one target",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["step.raw"]}], "assertions": []}"#,
            "a manifest holds at least one assertion",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": []}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "top.clk"}]}"#,
            "a files target lists at least one path",
        ),
        (
            r#"{"nope": 1}"#,
            "unknown field `nope`, expected one of `targets`, `assertions`, `max_events`, \
             `max_counterexamples`, `max_records` at line 1 column 7",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["step.raw"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "top.clk", "expected": "2", "times": [1]}]}"#,
            "assertion `a`: `expected` \"2\" is not a four-state literal of `0`, `1`, `x` and `z` digits",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["step.raw"]}], "assertions": [{"id": "a", "kind": "bounds", "signal": "v(out)", "max": 1.0}], "max_records": 0}"#,
            "max_records is at least 1",
        ),
    ] {
        dir.write("bad.json", text);
        assert_eq!(
            err(&dir.0, &["bad.json"], INVALID, "invalid_manifest"),
            format!("`bad.json`: invalid manifest: {message}"),
            "{text:?}"
        );
    }
    assert_eq!(
        err(&dir.0, &["nowhere.json"], INVALID, "cannot_read_file"),
        "`nowhere.json`: cannot read file: No such file or directory (os error 2)"
    );
    assert!(err(&dir.0, &["corners"], INVALID, "cannot_read_file")
        .starts_with("`corners`: cannot read file: "));
    #[cfg(unix)]
    {
        let raw = dir.0.join("raw.json");
        std::fs::write(&raw, [0xff, 0xfe, b'{']).unwrap();
        let message = err(
            &dir.0,
            &[raw.to_str().unwrap()],
            INVALID,
            "cannot_read_file",
        );
        assert!(
            message.starts_with(&format!("`{}`: cannot read file: ", raw.display())),
            "{message}"
        );
    }
}

#[test]
fn relative_paths_resolve_from_the_manifest_not_the_working_directory() {
    let dir = Dir::new();
    dir.write("regress/corners/tt.raw", tran(&STEP));
    dir.write("regress/corners/ff.raw", tran(&RAMP));
    dir.write("regress/golden.raw", tran(&RAMP));
    let mut manifest = json!({
        "targets": [
            { "source": "directory", "path": "corners" },
            { "source": "files", "paths": ["corners/tt.raw"] }
        ],
        "assertions": [
            { "id": "golden", "kind": "diff", "reference": "golden.raw", "signals": ["v(out)"], "abs_tol": 1e-3 },
            { "id": "nope", "kind": "bounds", "signal": "v(nope)", "max": 1.0 }
        ]
    });
    dir.write("regress/m.json", manifest.to_string());
    let absolute = dir.path("regress/m.json");

    // From the manifest's directory: the paths spell as the manifest does.
    let inside = verdict(Path::new(&dir.path("regress")), &["m.json"], UNCHECKED);
    assert_eq!(inside["records"][0]["trace_path"], "corners/ff.raw");
    assert_eq!(
        inside["records"][0]["message"],
        "no variable named `v(nope)` in plot 0 of `corners/ff.raw`"
    );

    // From its parent: resolved against the manifest's directory, which is
    // not the working directory.
    let parent = verdict(&dir.0, &["regress/m.json"], UNCHECKED);
    assert_eq!(parent["records"][0]["trace_path"], "regress/corners/ff.raw");
    assert_eq!(
        parent["records"][0]["message"],
        "no variable named `v(nope)` in plot 0 of `regress/corners/ff.raw`"
    );

    // From anywhere else, by absolute path: the same report every time.
    let elsewhere = verdict(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &[&absolute],
        UNCHECKED,
    );
    assert_eq!(
        elsewhere,
        verdict(&std::env::temp_dir(), &[&absolute], UNCHECKED)
    );
    for report in [&inside, &parent, &elsewhere] {
        for key in [
            "pass",
            "total_traces",
            "total_assertions",
            "passed",
            "failed",
            "errored",
            "total_records",
            "truncated",
        ] {
            assert_eq!(report[key], elsewhere[key], "{key}");
        }
        let records = report["records"].as_array().unwrap();
        let named: Vec<(&str, &str, &str)> = records
            .iter()
            .map(|record| {
                (
                    record["trace_path"]
                        .as_str()
                        .unwrap()
                        .rsplit('/')
                        .next()
                        .unwrap(),
                    record["assertion"].as_str().unwrap(),
                    record["status"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            named,
            [
                ("ff.raw", "nope", "errored"),
                ("tt.raw", "golden", "failed"),
                ("tt.raw", "nope", "errored")
            ]
        );
    }
    assert_eq!(
        (
            elsewhere["total_traces"].clone(),
            elsewhere["passed"].clone(),
            elsewhere["failed"].clone(),
            elsewhere["errored"].clone(),
            elsewhere["total_records"].clone(),
        ),
        (json!(2), json!(1), json!(1), json!(2), json!(3))
    );
    assert_eq!(
        elsewhere["records"][0]["trace_path"],
        dir.path("regress/corners/ff.raw")
    );
    assert_eq!(
        elsewhere["records"][1]["trace_path"],
        dir.path("regress/corners/tt.raw")
    );
    assert_eq!(elsewhere["records"][1]["reason"], "reference_mismatch");

    // The reference was found through the manifest: with the check that
    // cannot run gone, the run is a failure and not an error.
    let mut assertions = manifest["assertions"].as_array().unwrap().clone();
    assertions.pop();
    manifest["assertions"] = Value::Array(assertions);
    dir.write("regress/m.json", manifest.to_string());
    let clean = verdict(&dir.0, &["regress/m.json"], FAILED);
    assert_eq!(
        (
            clean["passed"].clone(),
            clean["failed"].clone(),
            clean["errored"].clone()
        ),
        (json!(1), json!(1), json!(0))
    );
}

#[test]
fn limit_and_max_events_bound_the_report_and_keep_the_counts() {
    let dir = Dir::new();
    dir.write("ramp.raw", tran(&RAMP));
    let quiet = json!({ "id": "quiet", "kind": "rms", "signal": "v(out)", "max": 0.5 });
    dir.write(
        "stats.json",
        json!({ "targets": files(&["ramp.raw"]), "assertions": [quiet, bound(0.5)] }).to_string(),
    );
    let window = |report: &Value, samples: usize, truncated: bool| {
        let record = &report["records"][0];
        assert_eq!(record["reason"], "above_max");
        assert_eq!(record["at"], Value::Null);
        assert_eq!(record["expected"], json!(0.5));
        assert_eq!(record["window"], json!({ "start": 0.0, "end": 9e-6 }));
        // The integral of RAMP squared is 0.91 V²·µs over the rise and 5 V²·µs at 1 V.
        close(&record["actual"], (5.91_f64 / 9.0).sqrt());
        assert_eq!(
            record["samples"].as_array().unwrap().len(),
            samples,
            "{record}"
        );
        assert_eq!(record["truncated"], truncated, "{record}");
        assert_eq!(
            report["truncated"], false,
            "a cut window is not a cut record list"
        );
    };
    window(&verdict(&dir.0, &["stats.json"], FAILED), 10, false);
    window(
        &verdict(&dir.0, &["stats.json", "--max-events", "3"], FAILED),
        3,
        true,
    );
    window(
        &verdict(&dir.0, &["stats.json", "--max-events", "10"], FAILED),
        10,
        false,
    );
    window(
        &verdict(&dir.0, &["stats.json", "--max-events", "16"], FAILED),
        10,
        false,
    );

    dir.write(
        "quiet.json",
        json!({
            "targets": files(&["ramp.raw"]),
            "assertions": [quiet],
            "max_events": 2,
            "max_records": 1
        })
        .to_string(),
    );
    window(&verdict(&dir.0, &["quiet.json"], FAILED), 2, true);
    window(
        &verdict(&dir.0, &["quiet.json", "--max-events", "7"], FAILED),
        7,
        true,
    );

    dir.write("corners/a.vcd", VCD);
    dir.write("corners/b.vcd", VCD);
    let wrong = json!([
        { "id": "wrong", "kind": "equals", "signal": "top.bus[3:0]", "expected": "0101", "times": [15] },
        { "id": "unknown", "kind": "no_x_z", "signal": "top.bus[3:0]", "start": 0, "end": 10 }
    ]);
    dir.write(
        "records.json",
        json!({ "targets": [{ "source": "directory", "path": "corners" }], "assertions": wrong })
            .to_string(),
    );
    for (args, kept, truncated) in [
        (vec!["records.json"], 4, false),
        (vec!["records.json", "--limit", "1"], 1, true),
        (vec!["records.json", "--limit", "3"], 3, true),
        (vec!["records.json", "--limit", "4"], 4, false),
        (vec!["records.json", "--limit", "5000"], 4, false),
    ] {
        let report = verdict(&dir.0, &args, FAILED);
        assert_eq!(
            report["records"].as_array().unwrap().len(),
            kept,
            "{args:?}"
        );
        assert_eq!(report["truncated"], truncated, "{args:?}");
        assert_eq!(report["total_records"], 4, "{args:?}");
        assert_eq!(report["failed"], 4, "{args:?}");
        assert_eq!(report["passed"], 0, "{args:?}");
    }
    dir.write(
        "records.json",
        json!({
            "targets": [{ "source": "directory", "path": "corners" }],
            "assertions": wrong,
            "max_records": 2
        })
        .to_string(),
    );
    for (extra, kept, truncated) in [
        (vec!["--limit", "1"], 1, true),
        (vec!["--limit", "3"], 3, true),
        (vec![], 2, true),
    ] {
        let args: Vec<&str> = ["records.json"]
            .iter()
            .chain(extra.iter())
            .copied()
            .collect();
        let report = verdict(&dir.0, &args, FAILED);
        assert_eq!(
            report["records"].as_array().unwrap().len(),
            kept,
            "{args:?}"
        );
        assert_eq!(report["truncated"], truncated, "{args:?}");
        assert_eq!(report["total_records"], 4, "{args:?}");
    }

    // Without a limit of its own, a report keeps 1000 records and counts the rest.
    let paths: Vec<String> = (0..1005)
        .map(|index| format!("missing{index}.raw"))
        .collect();
    dir.write(
        "many.json",
        json!({ "targets": [{ "source": "files", "paths": paths }], "assertions": [released()] })
            .to_string(),
    );
    let report = verdict(&dir.0, &["many.json"], UNCHECKED);
    assert_eq!(report["records"].as_array().unwrap().len(), 1000);
    assert_eq!(
        (report["total_records"].clone(), report["truncated"].clone()),
        (json!(1005), json!(true))
    );
    assert_eq!(
        (report["total_traces"].clone(), report["errored"].clone()),
        (json!(1005), json!(1005))
    );
    let cut = verdict(&dir.0, &["many.json", "--limit", "5"], UNCHECKED);
    assert_eq!(cut["records"].as_array().unwrap().len(), 5);
    assert_eq!(
        (cut["total_records"].clone(), cut["truncated"].clone()),
        (json!(1005), json!(true))
    );
}

#[test]
fn options_that_do_not_apply_are_refused() {
    let dir = Dir::new();
    dir.write("step.raw", tran(&STEP));
    let m = "m.json";
    dir.write(
        m,
        json!({ "targets": files(&["step.raw"]), "assertions": [bound(2.0)] }).to_string(),
    );
    for flag in [
        "format", "plot", "scope", "filter", "signals", "signal", "start", "end", "edge",
    ] {
        assert_eq!(
            err(
                &dir.0,
                &[m, &format!("--{flag}"), "x"],
                INVALID,
                "invalid_arguments"
            ),
            format!("`assert` takes no `--{flag}`"),
            "{flag}"
        );
    }
    for flag in ["format", "plot"] {
        assert_eq!(
            err(
                &dir.0,
                &[m, &format!("--{flag}=auto")],
                INVALID,
                "invalid_arguments"
            ),
            format!("`assert` takes no `--{flag}`"),
            "{flag}"
        );
    }
    for (flag, value) in [
        ("limit", "0"),
        ("max-events", "0"),
        ("limit", "-1"),
        ("limit", "x"),
        ("max-events", "1.5"),
    ] {
        assert_eq!(
            err(
                &dir.0,
                &[m, &format!("--{flag}={value}")],
                INVALID,
                "invalid_arguments"
            ),
            format!("`--{flag}` expects a whole number of at least 1, got `{value}`"),
            "{flag} {value}"
        );
    }
    for flag in ["limit", "max-events"] {
        assert_eq!(
            err(
                &dir.0,
                &[m, &format!("--{flag}")],
                INVALID,
                "invalid_arguments"
            ),
            format!("`--{flag}` needs a value")
        );
    }
    assert_eq!(
        err(&dir.0, &[m, "--nope", "1"], INVALID, "invalid_arguments"),
        "unrecognized option `--nope`"
    );
    // Both spellings and positions are accepted.
    for args in [
        vec![m, "--limit=2", "--max-events=2"],
        vec!["--limit", "2", m, "--max-events", "2"],
    ] {
        verdict(&dir.0, &args, PASSED);
    }
}

#[test]
fn the_command_line_names_one_manifest() {
    let dir = Dir::new();
    assert_eq!(
        err(&dir.0, &[], INVALID, "invalid_arguments"),
        "`assert` needs a file"
    );
    assert_eq!(
        err(&dir.0, &["a.json", "b.json"], INVALID, "invalid_arguments"),
        "unexpected argument `b.json`"
    );
    assert_eq!(
        err(&dir.0, &["--helpx"], INVALID, "invalid_arguments"),
        "unrecognized option `--helpx`"
    );
}

#[test]
fn help_documents_the_verb_and_its_exit_statuses() {
    for args in [vec!["--help"], vec!["-h"], vec!["assert", "--help"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_wq"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let help = String::from_utf8(output.stdout).unwrap();
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        for text in [
            "wq assert <manifest> [--limit <n>] [--max-events <n>]",
            "`assert` runs an assertion manifest",
            "taken from the manifest's own directory",
            "for `assert`: and every check passed",
            "1 it could not be (for `assert`: a check could not be evaluated, a trace could not be read or the targets name no trace, even when another check failed; the report is on stdout)",
            "3 `diff` found differences or `assert` has a failed check, printed on stdout",
            "`--format` and `--plot` do not apply",
        ] {
            assert!(flat.contains(text), "missing {text:?} in:\n{help}");
        }
    }
}

#[test]
fn the_readme_example_is_reproducible() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    let lines: Vec<&str> = readme.lines().collect();
    let command = lines
        .iter()
        .position(|line| line == &"    wq assert tests/fixtures/assert.json")
        .expect("the README runs the fixture");

    // The manifest the README shows is the fixture.
    let shown: Vec<String> = readme
        .lines()
        .skip_while(|line| *line != "    {")
        .take_while(|line| *line != "    }")
        .map(|line| line.strip_prefix("    ").expect("indented").to_owned())
        .collect();
    let fixture = std::fs::read_to_string(root.join("tests/fixtures/assert.json")).unwrap();
    assert_eq!(format!("{}\n}}", shown.join("\n")), fixture.trim_end());

    let output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .args(["assert", "tests/fixtures/assert.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(FAILED));
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n", lines[command + 1].strip_prefix("    ").unwrap())
    );
}

/// An AC plot of a measured loop gain: `v(fb)` is `-1000 / ((1 + jf/1k)(1 + jf/10M))`
/// and `v(in)` is unity, at 100 points per decade from 100 kHz to 100 MHz.
fn loop_gain() -> Vec<u8> {
    let points: Vec<Vec<Sample>> = (0..=300)
        .map(|i| {
            let f = 1e5 * 1e3f64.powf(i as f64 / 300.0);
            let (a, b) = (f / 1e3, f / 1e7);
            let denominator = (1.0 - a * b).powi(2) + (a + b).powi(2);
            vec![
                Sample::Complex(f, 0.0),
                Sample::Complex(
                    -1000.0 * (1.0 - a * b) / denominator,
                    1000.0 * (a + b) / denominator,
                ),
                Sample::Complex(1.0, 0.0),
            ]
        })
        .collect();
    raw_file(
        "AC Analysis",
        &[
            ("frequency", "frequency"),
            ("v(fb)", "voltage"),
            ("v(in)", "voltage"),
        ],
        &points,
        false,
    )
}

/// A `gain` check of the loop gain at `at` Hz.
fn gain(at: f64, min: f64, max: f64) -> Value {
    json!({
        "id": "gain", "kind": "gain", "signal": "v(fb)", "reference": "v(in)",
        "at": at, "min": min, "max": max
    })
}

/// A `phase_margin` check of the loop gain of at least `min` degrees.
fn margin(min: f64) -> Value {
    json!({
        "id": "pm", "kind": "phase_margin", "signal": "v(fb)", "reference": "v(in)", "min": min
    })
}

#[test]
fn frequency_checks_decide_as_wq_ac_and_exit_zero_three_or_one() {
    let dir = Dir::new();
    dir.write("loop.raw", loop_gain());
    let check = |assertions: Value| {
        dir.write(
            "m.json",
            json!({ "targets": files(&["loop.raw"]), "assertions": assertions }).to_string(),
        );
    };

    // Passing bounds exit 0.
    check(json!([
        { "id": "dc", "kind": "gain", "signal": "v(fb)", "min": 19.9 },
        gain(1e6, -0.1, 0.05),
        margin(80.0),
        { "id": "far", "kind": "gain", "signal": "v(fb)", "at": 3e7, "max": -39.0 }
    ]));
    let report = verdict(&dir.0, &["m.json"], PASSED);
    assert_eq!(
        (
            report["passed"].as_u64(),
            report["failed"].as_u64(),
            report["errored"].as_u64()
        ),
        (Some(4), Some(0), Some(0))
    );

    // A measurable violation exits 3, and the counterexample carries the
    // same numbers `wq ac` measures.
    let (violated, tight) = (gain(1e6, -0.1, -0.05), margin(89.0));
    check(json!([violated, tight]));
    let report = verdict(&dir.0, &["m.json"], FAILED);
    let failed = report["failed"].as_u64();
    let errored = report["errored"].as_u64();
    assert_eq!((failed, errored), (Some(2), Some(0)));
    let output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .args([
            "ac",
            &dir.path("loop.raw"),
            "--signal",
            "v(fb)",
            "--reference",
            "v(in)",
            "--at",
            "1e6",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let ac: Value = serde_json::from_slice(&output.stdout).unwrap();
    let records = report["records"].as_array().unwrap();
    assert_eq!(records[0]["assertion"], "gain");
    assert_eq!(records[0]["reason"], "above_max");
    assert_eq!(records[0]["at"], ac["gain"]["at"]);
    assert_eq!(records[0]["actual"], ac["gain"]["db"]);
    assert_eq!(records[0]["expected"], -0.05);
    assert_eq!(
        records[0]["samples"].as_array().unwrap().len(),
        4,
        "the response and the reference on either side: {}",
        records[0]
    );
    assert_eq!(records[1]["assertion"], "pm");
    assert_eq!(records[1]["reason"], "below_min");
    assert_eq!(records[1]["actual"], ac["phase_margin"]["deg"]);
    assert_eq!(records[1]["at"], ac["phase_margin"]["unity_hz"]);
    assert_eq!(records[1]["expected"], 89.0);
    assert_eq!(records[1]["signal"], "v(fb)");
    close(&records[1]["window"]["end"], 1e6);

    // A required result the sweep does not hold exits 1 with a typed
    // reason, even beside a passing check.
    let (far, band) = (
        gain(2e8, -1.0, 1.0),
        json!({ "id": "band", "kind": "bandwidth", "signal": "v(fb)", "min": 1.0 }),
    );
    check(json!([margin(45.0), far, band]));
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(
        (
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone()
        ),
        (json!(1), json!(0), json!(2))
    );
    let records = report["records"].as_array().unwrap();
    assert_eq!(records[0]["assertion"], "gain");
    assert_eq!(records[0]["reason"], "unavailable");
    assert!(records[0]["message"]
        .as_str()
        .unwrap()
        .contains("at 200000000 Hz is outside the sweep"));
    assert_eq!(records[1]["assertion"], "band");
    assert_eq!(records[1]["reason"], "unavailable");
    assert!(records[1]["message"]
        .as_str()
        .unwrap()
        .contains("half-power edge below the peak"));
}

/// An AC plot of a three-pole loop gain: `v(fb)` is
/// `-1000 / ((1 + jf/1k)(1 + jf/1M)(1 + jf/10M))` and `v(in)` is unity, at
/// 100 points per decade from 100 Hz to 1 GHz.
fn three_pole_loop() -> Vec<u8> {
    let points: Vec<Vec<Sample>> = (0..=700)
        .map(|i| {
            let f = 1e2 * 1e7f64.powf(i as f64 / 700.0);
            let (mut re, mut im) = (1.0, 0.0);
            for pole in [1e3, 1e6, 1e7] {
                let (next_re, next_im) = (re - im * f / pole, im + re * f / pole);
                re = next_re;
                im = next_im;
            }
            let norm = re * re + im * im;
            vec![
                Sample::Complex(f, 0.0),
                Sample::Complex(-1000.0 * re / norm, 1000.0 * im / norm),
                Sample::Complex(1.0, 0.0),
            ]
        })
        .collect();
    raw_file(
        "AC Analysis",
        &[
            ("frequency", "frequency"),
            ("v(fb)", "voltage"),
            ("v(in)", "voltage"),
        ],
        &points,
        false,
    )
}

#[test]
fn gain_margin_and_unity_frequency_checks_decide_as_wq_ac() {
    let dir = Dir::new();
    dir.write("loop.raw", three_pole_loop());
    let ac = measured(&[
        "ac",
        &dir.path("loop.raw"),
        "--signal",
        "v(fb)",
        "--reference",
        "v(in)",
    ]);
    let (gm, fu) = (
        number(&ac["gain_margin"]["db"]),
        number(&ac["phase_margin"]["unity_hz"]),
    );
    assert!(gm > 20.0 && gm < 22.0, "{gm}");
    assert!(fu > 7e5 && fu < 9e5, "{fu}");

    // Violated bounds carry the numbers `wq ac` measured, at the crossings.
    dir.write(
        "m.json",
        json!({
            "targets": files(&["loop.raw"]),
            "assertions": [
                { "id": "gm", "kind": "gain_margin", "signal": "v(fb)", "reference": "v(in)", "min": gm + 1.0 },
                { "id": "fu", "kind": "unity_frequency", "signal": "v(fb)", "reference": "v(in)", "max": fu * 0.99 }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], FAILED);
    assert_eq!(
        (report["failed"].as_u64(), report["errored"].as_u64()),
        (Some(2), Some(0))
    );
    let records = report["records"].as_array().unwrap();
    assert_eq!(records[0]["assertion"], "gm");
    assert_eq!(records[0]["reason"], "below_min");
    assert_eq!(records[0]["actual"], ac["gain_margin"]["db"]);
    assert_eq!(records[0]["at"], ac["gain_margin"]["phase_crossover_hz"]);
    assert_eq!(records[0]["expected"], gm + 1.0);
    assert_eq!(records[0]["signal"], "v(fb)");
    let crossover = number(&ac["gain_margin"]["phase_crossover_hz"]);
    let (start, end) = (
        number(&records[0]["window"]["start"]),
        number(&records[0]["window"]["end"]),
    );
    assert!(
        start < crossover && crossover < end,
        "{start} {crossover} {end}"
    );
    assert_eq!(
        records[0]["samples"].as_array().unwrap().len(),
        4,
        "the response and the reference on either side: {}",
        records[0]
    );
    assert_eq!(records[1]["assertion"], "fu");
    assert_eq!(records[1]["reason"], "above_max");
    assert_eq!(records[1]["actual"], ac["phase_margin"]["unity_hz"]);
    assert_eq!(records[1]["at"], ac["phase_margin"]["unity_hz"]);
    let (start, end) = (
        number(&records[1]["window"]["start"]),
        number(&records[1]["window"]["end"]),
    );
    assert!(start < fu && fu < end, "{start} {fu} {end}");

    // Passing bounds exit 0, in either convention.
    dir.write(
        "m.json",
        json!({
            "targets": files(&["loop.raw"]),
            "assertions": [
                { "id": "gm", "kind": "gain_margin", "signal": "v(fb)", "min": gm - 0.01, "max": gm + 0.01 },
                { "id": "fu", "kind": "unity_frequency", "signal": "v(fb)", "loop_gain": "direct", "min": fu * 0.999, "max": fu * 1.001 }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], PASSED);
    assert_eq!(report["passed"].as_u64(), Some(2));

    // The two-pole loop has no phase crossover: `wq ac` says so, the gain
    // margin errors with that reason however wide its bounds, and the
    // unity-gain frequency still evaluates.
    dir.write("two.raw", loop_gain());
    let ac = measured(&[
        "ac",
        &dir.path("two.raw"),
        "--signal",
        "v(fb)",
        "--reference",
        "v(in)",
    ]);
    assert_eq!(ac["gain_margin"]["reason"], "no_phase_crossover");
    assert!(ac["phase_margin"]["unity_hz"].is_number());
    dir.write(
        "two.json",
        json!({
            "targets": files(&["two.raw"]),
            "assertions": [
                { "id": "gm", "kind": "gain_margin", "signal": "v(fb)", "min": -1e9, "max": 1e9 },
                { "id": "fu", "kind": "unity_frequency", "signal": "v(fb)", "min": 1.0 }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["two.json"], UNCHECKED);
    assert_eq!(
        (
            report["passed"].clone(),
            report["failed"].clone(),
            report["errored"].clone()
        ),
        (json!(1), json!(0), json!(1))
    );
    let records = report["records"].as_array().unwrap();
    assert_eq!(records[0]["assertion"], "gm");
    assert_eq!(records[0]["reason"], "unavailable");
    assert!(records[0]["message"]
        .as_str()
        .unwrap()
        .contains("crossing of the critical phase"));
}

/// `wq` run on `args`, which must succeed.
fn measured(args: &[&str]) -> Value {
    let (status, document) = common::wq(args);
    assert_eq!(status, 0, "{args:?}: {document}");
    document
}

/// The report of one assertion on `trace`.
fn checked(dir: &Dir, trace: &str, assertion: Value, status: i32) -> Value {
    dir.write(
        "m.json",
        json!({ "targets": files(&[trace]), "assertions": [assertion] }).to_string(),
    );
    verdict(&dir.0, &["m.json"], status)
}

fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("{value} is no number"))
}

/// The next `f64` below a positive one.
fn below(value: f64) -> f64 {
    f64::from_bits(value.to_bits() - 1)
}

/// `clk` with uneven periods and `v`, a real square wave with uneven ramps.
const TIMING: &str = "$timescale 10ps $end $scope module top $end $var wire 1 ! clk $end \
     $var wire 1 \" d $end $var real 64 % v $end $upscope $end $enddefinitions $end \
     #0 0! 0\" r0 % #7 1\" r0 % #10 1! r0.2 % #13 r1.1 % #20 0! r1 % #31 1! r0 % #33 0\" \
     #41 0! r0 % #48 r0.9 % #55 1! r1 % #60 r0 % #70";

#[test]
fn a_period_check_decides_on_the_numbers_wq_period_prints() {
    let dir = Dir::new();
    dir.write("t.vcd", TIMING);
    dir.write(
        "ramp.raw",
        tran(&[0.0, 0.7, 1.0, 0.1, 0.0, 0.3, 1.0, 1.0, 0.0, 0.0, 0.9, 0.0]),
    );
    let fst = format!(
        "{}/tests/fixtures/fst/counter.fst",
        env!("CARGO_MANIFEST_DIR")
    );
    for (trace, signal, threshold) in [
        ("t.vcd", "top.clk", None),
        ("t.vcd", "top.v", Some("0.33")),
        ("ramp.raw", "v(out)", Some("0.45")),
        (fst.as_str(), "top.clk", None),
    ] {
        let path = if trace == fst {
            trace.to_owned()
        } else {
            dir.path(trace)
        };
        let mut args = vec!["period", path.as_str(), "--signal", signal];
        let mut base = json!({ "id": "p", "kind": "period", "signal": signal });
        if let Some(threshold) = threshold {
            args.extend(["--threshold", threshold]);
            base["threshold"] = json!(threshold.parse::<f64>().unwrap());
        }
        let printed = measured(&args);
        let with = |fields: &[(&str, f64)]| {
            let mut check = base.clone();
            for (name, value) in fields {
                check[*name] = json!(value);
            }
            check
        };
        let mut bounds = vec![
            ("min_period", number(&printed["period"]["min"])),
            ("max_period", number(&printed["period"]["max"])),
            ("min_freq_hz", number(&printed["frequency_hz"])),
            ("max_freq_hz", number(&printed["frequency_hz"])),
            ("min_duty_cycle", number(&printed["duty_cycle"])),
            ("max_duty_cycle", number(&printed["duty_cycle"])),
            (
                "max_jitter_stddev",
                number(&printed["period_population_stddev"]),
            ),
        ];
        if let Some(change) = printed["max_adjacent_period_change"].as_f64() {
            bounds.push(("max_cycle_to_cycle_jitter", change));
        }
        checked(&dir, trace, with(&bounds), PASSED);

        // Just inside the frequency the record repeats what was printed.
        let frequency = number(&printed["frequency_hz"]);
        let report = checked(
            &dir,
            trace,
            with(&[("max_freq_hz", below(frequency))]),
            FAILED,
        );
        assert_eq!(report["records"][0]["actual"], printed["frequency_hz"]);
        let longest = number(&printed["period"]["max"]);
        let report = checked(&dir, trace, with(&[("max_period", below(longest))]), FAILED);
        assert_eq!(number(&report["records"][0]["actual"]), longest, "{report}");
        assert_eq!(report["records"][0]["at"], printed["longest_period_start"]);
    }
}

#[test]
fn the_first_transition_of_a_slew_check_is_the_one_wq_slew_prints() {
    let dir = Dir::new();
    dir.write("t.vcd", TIMING);
    dir.write("ramp.raw", tran(&[0.0, 0.7, 1.0, 0.1, 0.0, 0.3, 1.0]));
    // One edge, so the levels of the window ends leave one transition.
    dir.write("edge.raw", tran(&[0.0, 0.7, 1.0]));
    for (trace, signal, levels) in [
        ("t.vcd", "top.v", true),
        ("ramp.raw", "v(out)", true),
        ("edge.raw", "v(out)", false),
    ] {
        let path = dir.path(trace);
        let mut args = vec!["slew", path.as_str(), "--signal", signal];
        let mut check = json!({ "id": "s", "kind": "slew", "signal": signal });
        if levels {
            args.extend(["--low", "0", "--high", "1"]);
            check["low"] = json!(0.0);
            check["high"] = json!(1.0);
        }
        let printed = measured(&args);
        let time = number(&printed["transition_time"]);
        check["max"] = json!(below(time));
        let report = checked(&dir, trace, check.clone(), FAILED);
        let first = &report["records"][0];
        assert_eq!(first["actual"], printed["transition_time"], "{report}");
        close(&first["at"], number(&printed["from_time"]));
        close(&first["window"]["end"], number(&printed["to_time"]));

        // Alone in its window, the transition meets bounds equal to it.
        check["min"] = json!(time);
        check["max"] = json!(time);
        if levels {
            // A rounded end can fall just short of the crossing.
            check["end"] = json!(number(&printed["to_time"]) * (1.0 + 1e-12));
        }
        checked(&dir, trace, check, PASSED);
    }
}

#[test]
fn a_margin_check_decides_on_the_numbers_wq_margin_prints() {
    let dir = Dir::new();
    dir.write("t.vcd", TIMING);
    let fst = format!(
        "{}/tests/fixtures/fst/counter.fst",
        env!("CARGO_MANIFEST_DIR")
    );
    for (trace, clock, data) in [
        ("t.vcd", "top.clk", "top.d"),
        (fst.as_str(), "top.clk", "top.valid"),
    ] {
        let path = if trace == fst {
            trace.to_owned()
        } else {
            dir.path(trace)
        };
        let printed = measured(&["margin", &path, "--clock", clock, "--data", data]);
        let setup = printed["setup"]["min"].as_u64().expect("a setup time");
        // `valid` never changes again, and the trace runs 5 past its last edge.
        let hold = printed["hold"]["min"].as_u64().unwrap_or(5);
        let check = |setup: u64, hold: u64| {
            json!({ "id": "m", "kind": "margin", "signal": data, "clock": clock,
                    "min_setup": setup, "min_hold": hold })
        };
        checked(&dir, trace, check(setup, hold), PASSED);
        let report = checked(&dir, trace, check(setup + 1, hold), FAILED);
        assert_eq!(report["records"][0]["actual"], setup);
        assert_eq!(report["records"][0]["at"], printed["setup"]["min_at"]);
        let report = checked(&dir, trace, check(setup, hold + 1), FAILED);
        assert_eq!(report["records"][0]["actual"], hold);
    }
}

#[test]
fn timing_checks_on_a_pair_match_the_verbs_and_report_a_missing_edge() {
    let dir = Dir::new();
    let points: Vec<Vec<Sample>> = [0.0, 0.8, 1.0, 0.1, 0.0, 0.9, 1.0, 0.0, 0.7]
        .iter()
        .enumerate()
        .map(|(index, &value)| {
            vec![
                Sample::Real(1e-6 * index as f64),
                Sample::Real(value),
                Sample::Real(0.1),
            ]
        })
        .collect();
    let variables = [("time", "time"), ("v(p)", "voltage"), ("v(n)", "voltage")];
    dir.write(
        "corners/tt.raw",
        raw_file("Transient Analysis", &variables, &points, false),
    );
    let path = dir.path("corners/tt.raw");
    let printed = measured(&[
        "period",
        &path,
        "--signal",
        "v(p)",
        "--mean",
        "v(n)",
        "--threshold",
        "0.3",
    ]);
    dir.write(
        "m.json",
        json!({
            "targets": [{ "source": "directory", "path": "corners" }],
            "assertions": [
                { "id": "p", "kind": "period", "signal": "v(p)", "with": "v(n)", "combine": "mean",
                  "threshold": 0.3, "min_period": printed["period"]["min"],
                  "max_period": printed["period"]["max"] },
                { "id": "none", "kind": "period", "signal": "v(p)", "with": "v(n)",
                  "threshold": 5.0, "max_period": 1.0 }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], FAILED);
    assert_eq!(report["passed"], 1, "{report}");
    assert_eq!(report["records"][0]["reason"], "too_few_periods");
    assert_eq!(report["records"][0]["with"], "v(n)");
}

#[test]
fn an_activity_check_decides_on_the_numbers_wq_activity_prints() {
    let dir = Dir::new();
    dir.write("t.vcd", TIMING);
    let fst = format!(
        "{}/tests/fixtures/fst/counter.fst",
        env!("CARGO_MANIFEST_DIR")
    );
    for (trace, signal) in [("t.vcd", "top.clk"), (fst.as_str(), "top.count[7:0]")] {
        let path = if trace == fst {
            trace.to_owned()
        } else {
            dir.path(trace)
        };
        let printed = measured(&["activity", &path, "--signals", signal]);
        let changes = printed["signals"][0]["changes"].as_u64().unwrap();
        assert!(changes > 0, "{signal}");
        let check = |bound: u64| {
            json!({ "id": "a", "kind": "activity", "signal": signal,
                    "min_changes": bound, "max_changes": bound })
        };
        checked(&dir, trace, check(changes), PASSED);
        let report = checked(&dir, trace, check(changes - 1), FAILED);
        assert_eq!(report["records"][0]["reason"], "too_many_changes");
        assert_eq!(report["records"][0]["actual"], changes);
        assert_eq!(
            report["records"][0]["at"],
            printed["signals"][0]["first_change"]
        );
        // A window the trace does not hold, and a reversed one, are errors
        // of the check rather than of the manifest.
        for (start, end) in [(2, 1), (0, u64::from(u32::MAX))] {
            let mut windowed = check(changes);
            windowed["start"] = json!(start);
            windowed["end"] = json!(end);
            let report = checked(&dir, trace, windowed, UNCHECKED);
            assert_eq!(report["records"][0]["reason"], "invalid_window");
        }
    }
}

#[test]
fn activity_width_limit_errors_only_the_oversized_check() {
    let dir = Dir::new();
    dir.write(
        "wide.vcd",
        "$var wire 65536 ! fits $end $var wire 65537 @ wide $end \
         $enddefinitions $end b0 ! b0 @ #1",
    );
    dir.write(
        "m.json",
        json!({
            "targets": files(&["wide.vcd"]),
            "assertions": [
                { "id": "wide", "kind": "activity", "signal": "wide", "max_changes": 0 },
                { "id": "fits", "kind": "activity", "signal": "fits", "max_changes": 0 }
            ]
        })
        .to_string(),
    );
    let report = verdict(&dir.0, &["m.json"], UNCHECKED);
    assert_eq!(report["errored"], 1);
    assert_eq!(report["passed"], 1);
    let fault = &report["records"][0];
    assert_eq!(fault["signal"], "wide");
    assert_eq!(fault["reason"], "unsupported");
    let message = fault["message"].as_str().unwrap();
    assert!(
        message.contains("65537") && message.contains("65536"),
        "{message}"
    );
}

#[test]
fn activity_dwell_counts_keep_all_64_bits_in_json() {
    let dir = Dir::new();
    dir.write(
        "long.vcd",
        "$var wire 1 ! s $end $enddefinitions $end x! #5000000000",
    );
    let report = checked(
        &dir,
        "long.vcd",
        json!({ "id": "x", "kind": "activity", "signal": "s", "max_x_dwell": 4_500_000_000u64 }),
        FAILED,
    );
    let failure = &report["records"][0];
    assert_eq!(failure["expected"].as_u64(), Some(4_500_000_000));
    assert_eq!(failure["actual"].as_u64(), Some(5_000_000_000));
}

#[test]
fn integral_assertions_share_the_exact_product_and_limit_failure_evidence() {
    let dir = Dir::new();
    // Distinct grids. The product is -t² on [0,1] and -t on [1,2].
    dir.write(
        "p.vcd",
        "$var real 64 ! v $end $var real 64 % i $end \
        $enddefinitions $end #0 r0 ! r0 % #1 r-1 % #2 r2 ! r-1 %",
    );
    let check = json!({"id":"energy", "kind":"integral", "signal":"i", "times":"v", "negate":true, "min":1.8, "max":2});
    checked(&dir, "p.vcd", check.clone(), PASSED);
    let mut average = check;
    average["quantity"] = json!("average");
    let report = checked(&dir, "p.vcd", average, FAILED);
    let record = &report["records"][0];
    assert_eq!(record["reason"], "below_min");
    assert_eq!(record["expected"], 1.8);
    assert_eq!(record["actual"], 11.0 / 12.0);
    assert_eq!(
        record["integration"],
        json!({"times":"v","negate":true,"quantity":"average"})
    );
    assert_eq!(record["window"], json!({"start":0,"end":2}));

    // The reported nearest float equals this max, but 1/3 exceeds it.
    let third =
        json!({"id":"third", "kind":"integral", "signal":"v", "times":"v", "end":1, "max":1.0/3.0});
    dir.write(
        "third.json",
        json!({"targets":files(&["p.vcd"]), "assertions":[third]}).to_string(),
    );
    let report = verdict(&dir.0, &["third.json", "--max-events", "1"], FAILED);
    let record = &report["records"][0];
    assert_eq!(record["reason"], "above_max");
    assert_eq!(record["expected"], record["actual"]);
    assert_eq!(record["samples"].as_array().unwrap().len(), 1);
    assert_eq!(record["truncated"], true);
}

#[test]
fn integral_assertions_accept_a_point_and_report_unusable_inputs() {
    let dir = Dir::new();
    dir.write("a.raw", tran(&[2.0, 4.0, 6.0]));
    checked(
        &dir,
        "a.raw",
        json!({"id":"area", "kind":"integral", "signal":"v(out)", "start":1e-6, "end":1e-6, "min":0, "max":0}),
        PASSED,
    );
    checked(
        &dir,
        "a.raw",
        json!({"id":"point", "kind":"integral", "quantity":"average", "signal":"v(out)", "start":1e-6, "end":1e-6, "min":4, "max":4}),
        PASSED,
    );
    let base = json!({"id":"area", "kind":"integral", "signal":"v(out)", "min":0});
    for (field, value, reason) in [
        ("end", json!(1.0), "invalid_window"),
        ("times", json!("missing"), "unknown_signal"),
    ] {
        let mut check = base.clone();
        check[field] = value;
        assert_eq!(
            checked(&dir, "a.raw", check, UNCHECKED)["records"][0]["reason"],
            reason
        );
    }
    dir.write("ac.raw", include_bytes!("fixtures/ac_binary.raw"));
    assert_eq!(
        checked(&dir, "ac.raw", base, UNCHECKED)["records"][0]["reason"],
        "complex_signal"
    );
    for fields in [
        json!({}),
        json!({"min": 2, "max": 1}),
        json!({"quantity":"peak","min":1}),
        json!({"times":"","min":0}),
    ] {
        let mut check = json!({"id":"bad","kind":"integral","signal":"v(out)"});
        check
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        dir.write(
            "bad.json",
            json!({"targets":files(&["a.raw"]),"assertions":[check]}).to_string(),
        );
        err(&dir.0, &["bad.json"], INVALID, "invalid_manifest");
    }
}
