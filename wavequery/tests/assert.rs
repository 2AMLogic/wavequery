//! Batch assertion manifests: `wavequery::assert` over VCD traces, SPICE
//! rawfiles and synthetic corner directories. Fixtures come from
//! `tests/fixtures` and from traces written into a temporary directory, so
//! the public reader, measurement and diff modules are exercised end to end.

mod common;

use common::fst_writer as w;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use wavequery::assert::{
    Check, Combine, Edge, Failure, Fault, Manifest, ManifestError, PlotSelector, Problem, Record,
    Report, Sample, Target, Time, Violation, Window,
};

/// One tick is one nanosecond. `clk` rises at 5, 15, 25 and 35 and falls at
/// 10, 20 and 30; `rst_n` is released at 15 and unknown from 25 to 34; `bus`
/// is unknown before 15, known until 24 and unknown again until 34; `idle`
/// is never written; `v` is a real variable.
const VCD: &str = "$timescale 1ns $end
$scope module top $end
$var wire 1 ! clk $end
$var wire 1 \" rst_n $end
$var wire 4 # bus $end
$var wire 1 & idle $end
$var real 1 % v $end
$upscope $end
$enddefinitions $end
$dumpvars 0! 0\" bxxxx # r1.5 % $end
#5 1!
#10 0!
#15 1! 1\" b0101 #
#20 0!
#25 1! x\" bzzzz #
#30 0!
#35 1! 1\" b0000 #
#40
";

/// `v(in)` ramps up over the first microsecond, holds, ramps down over the
/// fourth; `v(out)` answers one microsecond later with the same shape.
const STEP: [(f64, f64, f64); 6] = [
    (0.0, 0.0, 0.0),
    (1e-6, 1.0, 0.0),
    (2e-6, 1.0, 1.0),
    (3e-6, 1.0, 1.0),
    (4e-6, 0.0, 1.0),
    (5e-6, 0.0, 0.0),
];

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A private directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        Self::under(&std::env::temp_dir())
    }

    fn under(root: &Path) -> Self {
        std::fs::create_dir_all(root).expect("create the temp dir parent");
        let path = root.join(format!(
            "wavequery-assert-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("create a temp dir");
        Self(path)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> String {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(points: &[(f64, f64, f64)]) -> String {
    let mut text = format!(
        "Title: synthetic step\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 3\nNo. Points: {}\nVariables:\n0 time time\n1 v(in) voltage\n2 v(out) voltage\nValues:\n",
        points.len()
    );
    for (index, point) in points.iter().enumerate() {
        text.push_str(&format!(
            "{index} {}\n\t{}\n\t{}\n",
            point.0, point.1, point.2
        ));
    }
    text
}

fn manifest(value: &Value) -> Manifest {
    Manifest::from_json(&value.to_string()).expect("a valid manifest")
}

fn run(value: &Value) -> Report {
    manifest(value).run()
}

fn files(paths: &[&str]) -> Value {
    json!([{ "source": "files", "paths": paths }])
}

fn failures(report: &Report) -> Vec<&Failure> {
    report
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Failed(failure) => Some(failure),
            Record::Errored(_) => None,
        })
        .collect()
}

fn faults(report: &Report) -> Vec<&Fault> {
    report
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Errored(fault) => Some(fault),
            Record::Failed(_) => None,
        })
        .collect()
}

/// The file name of the trace path a record carries.
fn file(path: Option<&str>) -> &str {
    let path = path.unwrap_or_default();
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

fn real(sample: Option<Sample>) -> f64 {
    match sample {
        Some(Sample::Real(value)) => value,
        other => panic!("not a real sample: {other:?}"),
    }
}

fn at(failure: &Failure) -> f64 {
    match failure.at {
        Some(Time::Real(value)) => value,
        other => panic!("not a rawfile coordinate: {other:?}"),
    }
}

fn logic(text: &str) -> Option<Sample> {
    Some(Sample::Logic(text.into()))
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0)
}

fn slice(failure: &Failure) -> Vec<(Time, &str, Sample)> {
    failure
        .samples
        .iter()
        .map(|e| (e.at, e.signal.as_str(), e.value.clone()))
        .collect()
}

#[test]
fn a_passing_manifest_reports_counts_and_one_deterministic_line() {
    let dir = TempDir::new();
    let vcd = dir.write("ok.vcd", VCD);
    let value = json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "rst_high_at_edges", "kind": "equals", "signal": "top.rst_n", "expected": "1", "clock": "top.clk", "start": 26 },
            { "id": "bus_at_times", "kind": "equals", "signal": "top.bus", "expected": "101", "times": [15, 20, 24] },
            { "id": "bus_known", "kind": "no_x_z", "signal": "top.bus", "start": 15, "end": 24 },
            { "id": "clk_clean", "kind": "no_x_z", "signal": "top.clk" }
        ]
    });
    let report = run(&value);
    assert_eq!(
        (report.pass, report.total_traces, report.total_assertions),
        (true, 1, 4)
    );
    assert_eq!((report.passed, report.failed, report.errored), (4, 0, 0));
    assert_eq!((report.total_records, report.truncated), (0, false));
    assert!(report.records.is_empty());
    assert_eq!(
        serde_json::from_str::<Value>(&report.to_json().unwrap()).unwrap(),
        json!({
            "pass": true, "total_traces": 1, "total_assertions": 4, "passed": 4,
            "failed": 0, "errored": 0, "total_records": 0, "truncated": false, "records": []
        })
    );
    assert_eq!(report.to_json().unwrap().find('\n'), None);
    assert_eq!(report, run(&value));
}

#[test]
fn equals_reports_each_wrong_sample_with_the_change_that_set_it() {
    let dir = TempDir::new();
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "rst", "kind": "equals", "signal": "top.rst_n", "expected": "1", "clock": "top.clk" },
            { "id": "bus", "kind": "equals", "signal": "top.bus", "expected": "1", "times": [10, 40] },
            { "id": "fall", "kind": "equals", "signal": "top.bus", "expected": "zzzz", "clock": "top.clk", "edge": "falling", "start": 20 }
        ]
    }));
    assert!(!report.pass);
    assert_eq!(
        (
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored
        ),
        (3, 0, 3, 0)
    );
    assert_eq!(
        (report.total_records, report.truncated, report.records.len()),
        (5, false, 5)
    );
    let failures = failures(&report);
    let at = |i: usize| failures[i].at;
    let values = |i: usize| (failures[i].expected.clone(), failures[i].actual.clone());
    let one = logic("1");
    assert_eq!(
        (
            failures[0].assertion.as_str(),
            failures[0].reason,
            failures[0].trace_path.as_str(),
            failures[0].plot_index,
            failures[0].signal.as_deref()
        ),
        (
            "rst",
            Violation::ValueMismatch,
            vcd.as_str(),
            None,
            Some("top.rst_n")
        )
    );
    assert_eq!(
        (at(0), values(0)),
        (Some(Time::Tick(5)), (one.clone(), logic("0")))
    );
    assert_eq!(
        failures[0].window,
        Some(Window {
            start: Time::Tick(0),
            end: Time::Tick(5)
        })
    );
    assert_eq!(
        slice(failures[0]),
        [(Time::Tick(0), "top.rst_n", Sample::Logic("0".into()))]
    );
    assert_eq!(
        (at(1), values(1)),
        (Some(Time::Tick(25)), (one.clone(), logic("x")))
    );
    assert_eq!(
        failures[1].window,
        Some(Window {
            start: Time::Tick(25),
            end: Time::Tick(25)
        })
    );
    assert_eq!(
        slice(failures[1]),
        [(Time::Tick(25), "top.rst_n", Sample::Logic("x".into()))]
    );
    assert_eq!(failures[2].assertion, "bus");
    assert_eq!(
        (at(2), values(2), failures[2].window),
        (
            Some(Time::Tick(10)),
            (logic("0001"), logic("xxxx")),
            Some(Window {
                start: Time::Tick(0),
                end: Time::Tick(10)
            })
        )
    );
    assert_eq!(
        slice(failures[2]),
        [(Time::Tick(0), "top.bus", Sample::Logic("xxxx".into()))]
    );
    assert_eq!(
        (at(3), values(3), failures[3].window),
        (
            Some(Time::Tick(40)),
            (logic("0001"), logic("0000")),
            Some(Window {
                start: Time::Tick(35),
                end: Time::Tick(40)
            })
        )
    );
    assert_eq!(
        (failures[4].assertion.as_str(), at(4), values(4)),
        ("fall", Some(Time::Tick(20)), (logic("zzzz"), logic("0101")))
    );
    assert_eq!(
        slice(failures[4]),
        [(Time::Tick(15), "top.bus", Sample::Logic("0101".into()))]
    );
    let json: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
    assert_eq!(
        json["records"][0],
        json!({
            "status": "failed", "trace_path": vcd, "plot_index": null, "assertion": "rst",
            "signal": "top.rst_n", "reason": "value_mismatch", "at": 5, "expected": "1",
            "actual": "0", "window": { "start": 0, "end": 5 },
            "samples": [{ "at": 0, "signal": "top.rst_n", "value": "0" }], "truncated": false
        })
    );
}

#[test]
fn a_signal_without_a_value_is_a_wrong_sample() {
    let dir = TempDir::new();
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "idle_low", "kind": "equals", "signal": "top.idle", "expected": "0", "times": [0] },
            { "id": "idle_known", "kind": "no_x_z", "signal": "top.idle", "start": 10 }
        ]
    }));
    assert_eq!(
        (report.failed, report.errored, report.total_records),
        (2, 0, 2)
    );
    let failures = failures(&report);
    assert_eq!(
        (
            failures[0].reason,
            failures[0].at,
            failures[0].expected.clone(),
            failures[0].actual.clone()
        ),
        (
            Violation::ValueMismatch,
            Some(Time::Tick(0)),
            logic("0"),
            None
        )
    );
    assert_eq!(
        (failures[0].window, failures[0].samples.len()),
        (
            Some(Window {
                start: Time::Tick(0),
                end: Time::Tick(0)
            }),
            0
        )
    );
    assert_eq!(
        (
            failures[1].reason,
            failures[1].at,
            failures[1].actual.clone()
        ),
        (Violation::UnknownState, Some(Time::Tick(10)), None)
    );
    assert_eq!(
        failures[1].window,
        Some(Window {
            start: Time::Tick(10),
            end: Time::Tick(40)
        })
    );
}

#[test]
fn no_x_z_reports_each_run_of_unknown_values_with_its_slice() {
    let dir = TempDir::new();
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "bus", "kind": "no_x_z", "signal": "top.bus" },
            { "id": "rst", "kind": "no_x_z", "signal": "top.rst_n", "start": 15 },
            { "id": "short", "kind": "no_x_z", "signal": "top.bus", "end": 30 }
        ]
    }));
    assert_eq!(
        (
            report.pass,
            report.passed,
            report.failed,
            report.total_records
        ),
        (false, 0, 3, 5)
    );
    let failures = failures(&report);
    assert_eq!(
        (
            failures[0].assertion.as_str(),
            failures[0].reason,
            failures[0].at
        ),
        ("bus", Violation::UnknownState, Some(Time::Tick(0)))
    );
    assert_eq!(failures[0].actual, logic("xxxx"));
    assert_eq!(
        failures[0].window,
        Some(Window {
            start: Time::Tick(0),
            end: Time::Tick(15)
        })
    );
    assert_eq!(
        slice(failures[0]),
        [
            (Time::Tick(0), "top.bus", Sample::Logic("xxxx".into())),
            (Time::Tick(15), "top.bus", Sample::Logic("0101".into()))
        ]
    );
    assert_eq!(
        (failures[1].at, failures[1].actual.clone()),
        (Some(Time::Tick(25)), logic("zzzz"))
    );
    assert_eq!(
        failures[1].window,
        Some(Window {
            start: Time::Tick(25),
            end: Time::Tick(35)
        })
    );
    assert_eq!(slice(failures[1]).len(), 2);
    assert_eq!(
        (
            failures[2].assertion.as_str(),
            failures[2].at,
            failures[2].actual.clone()
        ),
        ("rst", Some(Time::Tick(25)), logic("x"))
    );
    assert_eq!(
        failures[2].window,
        Some(Window {
            start: Time::Tick(25),
            end: Time::Tick(35)
        })
    );
    assert_eq!(
        slice(failures[2]),
        [
            (Time::Tick(25), "top.rst_n", Sample::Logic("x".into())),
            (Time::Tick(35), "top.rst_n", Sample::Logic("1".into()))
        ]
    );
    assert_eq!(
        (failures[3].assertion.as_str(), failures[3].at),
        ("short", Some(Time::Tick(0)))
    );
    assert_eq!(
        failures[4].window,
        Some(Window {
            start: Time::Tick(25),
            end: Time::Tick(30)
        })
    );
    assert_eq!(
        slice(failures[4]),
        [(Time::Tick(25), "top.bus", Sample::Logic("zzzz".into()))]
    );
}

#[test]
fn a_value_that_goes_unknown_at_the_last_tick_still_counts() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "edge.vcd",
        "$timescale 1ns $end $scope module top $end $var wire 1 ! a $end $upscope $end $enddefinitions $end #0 0! #4 1! #10 x! #10",
    );
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "through", "kind": "no_x_z", "signal": "top.a", "end": 9 },
            { "id": "closed", "kind": "no_x_z", "signal": "top.a" },
            { "id": "instant", "kind": "no_x_z", "signal": "top.a", "start": 10 }
        ]
    }));
    assert_eq!((report.passed, report.failed), (1, 2));
    let failures = failures(&report);
    assert_eq!(
        (
            failures[0].assertion.as_str(),
            failures[0].at,
            failures[0].window
        ),
        (
            "closed",
            Some(Time::Tick(10)),
            Some(Window {
                start: Time::Tick(10),
                end: Time::Tick(10)
            })
        )
    );
    assert_eq!(failures[1].assertion, "instant");
}

#[test]
fn no_x_z_samples_the_held_value_at_the_window_start() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "held.vcd",
        "$timescale 1ns $end $var wire 1 ! q $end $enddefinitions $end #0 x! #10 0! #12",
    );
    for (end, truncated) in [(7, false), (12, true)] {
        let report = run(&json!({
            "targets": files(&[&vcd]), "max_events": 1,
            "assertions": [{"id":"known","kind":"no_x_z","signal":"q","start":3,"end":end}]
        }));
        let failure = failures(&report)[0];
        assert_eq!(
            slice(failure),
            [(Time::Tick(3), "q", Sample::Logic("x".into()))]
        );
        assert_eq!(failure.truncated, truncated);
    }
}

#[test]
fn no_x_z_keeps_both_unknown_runs_with_or_without_a_redundant_write() {
    let dir = TempDir::new();
    let header = "$timescale 1ns $end\n$var wire 1 ! q $end\n$enddefinitions $end\n#0 x!\n";
    let tail = "#5 0!\n#10 x!\n#15 1!\n";
    for (name, extra) in [("changes.vcd", ""), ("redundant.vcd", "#2 x!\n")] {
        let path = dir.write(name, format!("{header}{extra}{tail}"));
        let report = run(&json!({
            "targets": files(&[&path]),
            "max_counterexamples": 2,
            "assertions": [{"id":"known","kind":"no_x_z","signal":"q"}]
        }));
        assert_eq!((report.failed, report.total_records), (1, 2), "{name}");
        assert!(!report.truncated, "{name}");
        let intervals: Vec<_> = failures(&report)
            .iter()
            .map(|failure| {
                assert_eq!(failure.reason, Violation::UnknownState);
                assert_eq!(failure.actual, logic("x"));
                let window = failure.window.unwrap();
                (failure.at, window.start, window.end)
            })
            .collect();
        assert_eq!(
            intervals,
            [
                (Some(Time::Tick(0)), Time::Tick(0), Time::Tick(5)),
                (Some(Time::Tick(10)), Time::Tick(10), Time::Tick(15)),
            ],
            "{name}"
        );
    }
}

#[test]
fn no_x_z_uses_the_final_write_at_each_tick_throughout_the_window() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "same_tick.vcd",
        "$timescale 1ns $end $scope module top $end $var wire 1 ! q $end $upscope $end $enddefinitions $end #0 0! #5 x! 0! #10 0! z!",
    );
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "max_events": 1,
        "assertions": [
            {"id":"known_end","kind":"no_x_z","signal":"top.q","start":4,"end":5},
            {"id":"known_start","kind":"no_x_z","signal":"top.q","start":5,"end":5},
            {"id":"unknown_end","kind":"no_x_z","signal":"top.q","start":9,"end":10},
            {"id":"unknown_start","kind":"no_x_z","signal":"top.q","start":10,"end":10}
        ]
    }));
    assert_eq!((report.passed, report.failed, report.errored), (2, 2, 0));
    let failures = failures(&report);
    assert_eq!(failures[0].assertion, "unknown_end");
    assert_eq!(failures[1].assertion, "unknown_start");
    for failure in failures {
        assert_eq!(failure.at, Some(Time::Tick(10)));
        assert_eq!(failure.actual, logic("z"));
        assert_eq!(
            slice(failure),
            [(Time::Tick(10), "top.q", Sample::Logic("z".into()))]
        );
        assert!(!failure.truncated);
    }
}

#[test]
fn clock_edges_use_the_final_write_at_each_tick() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "clock.vcd",
        "$timescale 1ns $end
$scope module top $end $var wire 1 ! clk $end $var wire 1 ? ready $end
$upscope $end $enddefinitions $end
#0 0! 0?
#5 1! 0!
#10 1! 1?
#15 0! 1! 0?
#20 0! 1?",
    );
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            {"id":"rise","kind":"equals","signal":"top.clk","clock":"top.clk","expected":"1"},
            {"id":"fall","kind":"equals","signal":"top.clk","clock":"top.clk","edge":"falling","expected":"0"},
            {"id":"either","kind":"equals","signal":"top.ready","clock":"top.clk","edge":"either","expected":"1"},
            {"id":"boundary","kind":"equals","signal":"top.clk","clock":"top.clk","start":10,"end":10,"expected":"1"}
        ]
    }));
    assert!(report.pass, "{report:?}");
    assert_eq!(report.passed, 4);
}

#[test]
fn explicit_sample_times_reject_clock_options() {
    let dir = TempDir::new();
    let vcd = dir.write("sample.vcd", VCD);
    for options in [
        json!({"start": 50}),
        json!({"end": 60}),
        json!({"start": 50, "end": 60}),
        json!({"edge": "rising"}),
    ] {
        let mut check = json!({
            "id":"sample","kind":"equals","signal":"top.clk","expected":"0","times":[0]
        });
        check
            .as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let value = json!({"targets": files(&[&vcd]), "assertions": [check]});
        let message = Manifest::from_json(&value.to_string())
            .unwrap_err()
            .to_string();
        assert!(message.contains("`sample`") && message.contains("`clock`"));
        assert!(options
            .as_object()
            .unwrap()
            .keys()
            .all(|key| message.contains(key)));
        let decoded: Manifest = serde_json::from_value(value).unwrap();
        let report = decoded.run();
        assert!(!report.pass);
        assert_eq!(report.total_traces, 0);
        assert_eq!(faults(&report)[0].reason, Problem::InvalidManifest);
    }
}

#[test]
fn digital_checks_need_a_digital_signal_a_known_one_and_a_reachable_clock() {
    let dir = TempDir::new();
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            { "id": "real", "kind": "no_x_z", "signal": "top.v" },
            { "id": "missing", "kind": "equals", "signal": "top.nope", "expected": "0", "times": [0] },
            { "id": "wide", "kind": "equals", "signal": "top.bus", "expected": "01010", "times": [15] },
            { "id": "late", "kind": "equals", "signal": "top.clk", "expected": "0", "times": [41] },
            { "id": "past_end", "kind": "no_x_z", "signal": "top.clk", "end": 41 },
            { "id": "quiet", "kind": "equals", "signal": "top.rst_n", "expected": "1", "clock": "top.clk", "start": 38 },
            { "id": "bus_clock", "kind": "equals", "signal": "top.rst_n", "expected": "1", "clock": "top.bus" }
        ]
    }));
    assert_eq!(
        (report.pass, report.passed, report.failed, report.errored),
        (false, 0, 0, 7)
    );
    let faults = faults(&report);
    assert_eq!(
        faults.iter().map(|f| f.reason).collect::<Vec<_>>(),
        [
            Problem::Unsupported,
            Problem::UnknownSignal,
            Problem::Unsupported,
            Problem::InvalidWindow,
            Problem::InvalidWindow,
            Problem::NoSamples,
            Problem::Unsupported
        ]
    );
    assert!(faults[1].message.contains("top.nope"));
    assert!(faults[3].message.contains("41"));
    assert!(faults[6].message.contains("top.bus"));
    for fault in &faults {
        assert_eq!(
            (fault.trace_path.as_deref(), fault.plot_index),
            (Some(vcd.as_str()), None)
        );
        assert!(fault.signal.is_some());
        assert!(!fault.message.is_empty());
    }
    let json: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
    assert_eq!(json["records"][1]["assertion"], "missing");
    assert_eq!(json["records"][1]["status"], "errored");
    assert_eq!(json["records"][1]["reason"], "unknown_signal");
    assert_eq!(json["records"][1]["signal"], "top.nope");
}

#[test]
fn a_signal_two_declarations_share_is_ambiguous() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "twin.vcd",
        "$timescale 1ns $end $scope module top $end $var wire 1 a data $end $var wire 1 b data $end $upscope $end $enddefinitions $end #3",
    );
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [{ "id": "twin", "kind": "no_x_z", "signal": "top.data" }]
    }));
    assert_eq!(faults(&report)[0].reason, Problem::AmbiguousSignal);
}

#[test]
fn analog_measurements_on_a_transient_report_the_offending_sample() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "inside", "kind": "bounds", "signal": "v(out)", "min": 0.0, "max": 1.0 },
            { "id": "both", "kind": "bounds", "signal": "v(out)", "min": 0.5, "max": 0.5 },
            { "id": "held", "kind": "overshoot", "signal": "v(out)", "target": 1.0, "max": 0.2, "start": 2e-6, "end": 4e-6 },
            { "id": "swing", "kind": "overshoot", "signal": "v(out)", "target": 1.0, "max": 0.2, "start": 1e-6 },
            { "id": "band", "kind": "overshoot", "signal": "v(out)", "target": 1.0, "tolerance": 0.3, "max": 0.5, "start": 1e-6 },
            { "id": "settles", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.1, "max_settle_time": 2e-6, "end": 4e-6 },
            { "id": "slow", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.1, "max_settle_time": 1e-6, "end": 4e-6 },
            { "id": "leaves", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.1, "max_settle_time": 2e-6 }
        ]
    }));
    assert_eq!(
        (
            report.pass,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (false, 3, 5, 0, 6)
    );
    let failures = failures(&report);
    let first = &failures[0];
    assert_eq!(
        (
            first.assertion.as_str(),
            first.reason,
            first.signal.as_deref(),
            first.trace_path.as_str(),
            first.plot_index
        ),
        (
            "both",
            Violation::BelowMin,
            Some("v(out)"),
            raw.as_str(),
            Some(0)
        )
    );
    assert_eq!(
        (first.at, first.expected.clone(), first.actual.clone()),
        (
            Some(Time::Real(0.0)),
            Some(Sample::Real(0.5)),
            Some(Sample::Real(0.0))
        )
    );
    assert_eq!(
        first.window,
        Some(Window {
            start: Time::Real(0.0),
            end: Time::Real(1e-6)
        })
    );
    assert_eq!(
        slice(first),
        [
            (Time::Real(0.0), "v(out)", Sample::Real(0.0)),
            (Time::Real(1e-6), "v(out)", Sample::Real(0.0))
        ]
    );
    assert_eq!(
        (failures[1].reason, failures[1].at, failures[1].window),
        (
            Violation::AboveMax,
            Some(Time::Real(2e-6)),
            Some(Window {
                start: Time::Real(1e-6),
                end: Time::Real(3e-6)
            })
        )
    );
    assert_eq!(slice(failures[1]).len(), 3);
    assert_eq!(
        (
            failures[2].assertion.as_str(),
            failures[2].at,
            failures[2].expected.clone(),
            failures[2].actual.clone()
        ),
        (
            "swing",
            Some(Time::Real(1e-6)),
            Some(Sample::Real(0.2)),
            Some(Sample::Real(1.0))
        )
    );
    assert_eq!(
        slice(failures[2]),
        [
            (Time::Real(1e-6), "v(out)", Sample::Real(0.0)),
            (Time::Real(2e-6), "v(out)", Sample::Real(1.0))
        ]
    );
    assert_eq!(
        (failures[3].assertion.as_str(), failures[3].reason),
        ("band", Violation::AboveMax)
    );
    assert!(close(real(failures[3].actual.clone()), 0.7));
    assert_eq!(
        (failures[4].assertion.as_str(), failures[4].reason),
        ("slow", Violation::LateSettle)
    );
    assert!(close(real(failures[4].actual.clone()), 1.9e-6));
    assert_eq!(failures[4].expected, Some(Sample::Real(1e-6)));
    assert!(close(at(failures[4]), 1.9e-6));
    assert_eq!(
        failures[4].window,
        Some(Window {
            start: Time::Real(1e-6),
            end: Time::Real(2e-6)
        })
    );
    assert_eq!(failures[4].samples.len(), 3);
    assert_eq!(
        (
            failures[5].assertion.as_str(),
            failures[5].reason,
            failures[5].at,
            failures[5].expected.clone()
        ),
        (
            "leaves",
            Violation::NeverSettled,
            Some(Time::Real(5e-6)),
            None
        )
    );
    assert_eq!(failures[5].actual, Some(Sample::Real(0.0)));
    assert_eq!(
        (failures[5].window, failures[5].samples.len()),
        (
            Some(Window {
                start: Time::Real(4e-6),
                end: Time::Real(5e-6)
            }),
            2
        )
    );
}

#[test]
fn crossings_delay_and_window_statistics_bound_their_measure() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "two", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "min_count": 2, "max_count": 2 },
            { "id": "extra", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "max_count": 1 },
            { "id": "one_edge", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "edge": "rising", "min_count": 2 },
            { "id": "muted", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "hysteresis": 0.6, "min_count": 1 },
            { "id": "late", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "min_count": 2, "start": 2e-6 },
            { "id": "delay", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "from_edge": "either", "to": "v(out)", "to_threshold": 0.5, "to_edge": "either", "min": 0.9e-6, "max": 1.1e-6 },
            { "id": "tight", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "from_edge": "either", "to": "v(out)", "to_threshold": 0.5, "to_edge": "either", "max": 0.9e-6 },
            { "id": "back", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "to": "v(out)", "to_threshold": 0.5, "min": 0.5e-6, "max": 2e-6, "start": 0.0, "end": 2e-6 },
            { "id": "average", "kind": "mean", "signal": "v(out)", "min": 0.5 },
            { "id": "noise", "kind": "rms", "signal": "v(out)", "min": 1.0 }
        ]
    }));
    assert_eq!(
        (
            report.pass,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (false, 4, 6, 0, 7)
    );
    let failures = failures(&report);
    let ids: Vec<&str> = failures.iter().map(|f| f.assertion.as_str()).collect();
    assert_eq!(
        ids,
        ["extra", "one_edge", "muted", "late", "tight", "tight", "noise"]
    );
    assert_eq!(
        (
            failures[0].reason,
            failures[0].at,
            failures[0].expected.clone(),
            failures[0].actual.clone()
        ),
        (
            Violation::TooManyCrossings,
            Some(Time::Real(4.5e-6)),
            Some(Sample::Count(1)),
            Some(Sample::Count(2))
        )
    );
    assert_eq!(
        (failures[0].window, failures[0].samples.len()),
        (
            Some(Window {
                start: Time::Real(4e-6),
                end: Time::Real(5e-6)
            }),
            3
        )
    );
    assert_eq!(
        (
            failures[1].reason,
            failures[1].at,
            failures[1].expected.clone(),
            failures[1].actual.clone()
        ),
        (
            Violation::TooFewCrossings,
            None,
            Some(Sample::Count(2)),
            Some(Sample::Count(1))
        )
    );
    assert_eq!(failures[2].actual, Some(Sample::Count(0)));
    assert_eq!(
        (failures[3].reason, failures[3].actual.clone()),
        (Violation::TooFewCrossings, Some(Sample::Count(1)))
    );
    assert_eq!(
        (
            failures[4].reason,
            failures[4].at,
            failures[4].expected.clone()
        ),
        (
            Violation::AboveMax,
            Some(Time::Real(5e-7)),
            Some(Sample::Real(0.9e-6))
        )
    );
    assert!(close(real(failures[4].actual.clone()), 1e-6));
    assert_eq!(
        failures[4].window,
        Some(Window {
            start: Time::Real(5e-7),
            end: Time::Real(1.5e-6)
        })
    );
    assert_eq!(failures[4].samples.len(), 4);
    for (sample, time, signal, value) in [
        (&failures[4].samples[0], 5e-7, "v(in)", 0.5),
        (&failures[4].samples[1], 1e-6, "v(in)", 1.0),
        (&failures[4].samples[2], 1e-6, "v(out)", 0.0),
        (&failures[4].samples[3], 1.5e-6, "v(out)", 0.5),
    ] {
        assert_eq!(
            (sample.at, sample.signal.as_str()),
            (Time::Real(time), signal)
        );
        assert!(close(real(Some(sample.value.clone())), value));
    }
    assert_eq!(
        (failures[5].at, failures[5].window),
        (
            Some(Time::Real(3.5e-6)),
            Some(Window {
                start: Time::Real(3.5e-6),
                end: Time::Real(4.5e-6)
            })
        )
    );
    assert_eq!(
        (
            failures[6].reason,
            failures[6].at,
            failures[6].expected.clone()
        ),
        (Violation::BelowMin, None, Some(Sample::Real(1.0)))
    );
    assert!(close(
        real(failures[6].actual.clone()),
        (8.0_f64 / 15.0).sqrt()
    ));
    assert_eq!(
        (
            failures[6].window,
            failures[6].samples.len(),
            failures[6].truncated
        ),
        (
            Some(Window {
                start: Time::Real(0.0),
                end: Time::Real(5e-6)
            }),
            6,
            false
        )
    );
}

#[test]
fn bounded_analog_counterexamples_retain_the_interpolated_events() {
    let dir = TempDir::new();
    let raw = dir.write(
        "pulses.raw",
        text(&[
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (2.0, 0.0, 0.0),
            (3.0, 1.0, 0.0),
            (4.0, 0.0, 0.0),
            (5.0, 1.0, 0.0),
        ]),
    );
    for max_events in [1, 2] {
        let report = run(&json!({
            "targets": files(&[&raw]),
            "max_events": max_events,
            "assertions": [
                {"id":"extra","kind":"crossings","signal":"v(in)","threshold":0.5,"edge":"rising","max_count":1},
                {"id":"late","kind":"settling","signal":"v(in)","target":1.0,"tolerance":0.1,"max_settle_time":4.0},
                {"id":"missing","kind":"delay","from":"v(in)","from_threshold":0.5,"to":"v(out)","to_threshold":0.5,"max":1.0},
                {"id":"short","kind":"delay","from":"v(in)","from_threshold":0.5,"to":"v(in)","to_threshold":0.75,"min":0.5,"end":3.0}
            ]
        }));
        assert_eq!(
            (report.failed, report.errored, report.total_records),
            (4, 0, 5)
        );
        assert!(!report.truncated);
        let failures = failures(&report);
        assert_eq!(failures[0].actual, Some(Sample::Count(2)));
        for (failure, reason, event, level, lower, upper) in [
            (failures[0], Violation::TooManyCrossings, 4.5, 0.5, 4.0, 5.0),
            (failures[1], Violation::LateSettle, 4.9, 0.9, 4.0, 5.0),
            (failures[2], Violation::NoResponse, 2.5, 0.5, 2.0, 3.0),
            (failures[3], Violation::NoResponse, 4.5, 0.5, 4.0, 5.0),
        ] {
            assert_eq!(failure.reason, reason);
            assert!(close(at(failure), event));
            assert_eq!(
                failure.window,
                Some(Window {
                    start: Time::Real(lower),
                    end: Time::Real(upper)
                })
            );
            assert_eq!(failure.samples.len(), max_events);
            assert!(failure.truncated);
            let sample = failure.samples.last().unwrap();
            assert_eq!(
                (sample.at, sample.signal.as_str()),
                (failure.at.unwrap(), "v(in)")
            );
            assert!(close(real(Some(sample.value.clone())), level));
        }
        let short = failures[4];
        assert_eq!(short.reason, Violation::BelowMin);
        assert_eq!(short.actual, Some(Sample::Real(0.25)));
        assert_eq!(
            short.window,
            Some(Window {
                start: Time::Real(2.5),
                end: Time::Real(2.75)
            })
        );
        assert_eq!(
            slice(short),
            [
                (Time::Real(2.5), "v(in)", Sample::Real(0.5)),
                (Time::Real(2.75), "v(in)", Sample::Real(0.75))
            ][..max_events]
        );
        assert_eq!(short.truncated, max_events == 1);
    }
}

#[test]
fn never_settled_retains_the_value_at_the_window_end() {
    let dir = TempDir::new();
    let raw = dir.write(
        "unsettled.raw",
        text(&[
            (0.0, 1.0, 0.0),
            (1.0, 1.0, 0.0),
            (2.0, 1.0, 0.0),
            (3.0, 1.0, 0.0),
            (4.0, 1.0, 0.0),
            (5.0, 0.0, 0.0),
        ]),
    );
    let report = run(&json!({
        "targets": files(&[&raw]),
        "max_events": 1,
        "assertions": [
            {"id":"sample","kind":"settling","signal":"v(in)","target":1.0,"tolerance":0.1,"max_settle_time":1.0},
            {"id":"interpolated","kind":"settling","signal":"v(in)","target":1.0,"tolerance":0.1,"max_settle_time":1.0,"end":4.5}
        ]
    }));
    assert_eq!(
        (report.failed, report.errored, report.total_records),
        (2, 0, 2)
    );
    let failures = failures(&report);
    for (failure, end, value) in [(failures[0], 5.0, 0.0), (failures[1], 4.5, 0.5)] {
        assert_eq!(failure.reason, Violation::NeverSettled);
        assert_eq!(failure.at, Some(Time::Real(end)));
        assert_eq!(failure.actual, Some(Sample::Real(value)));
        assert_eq!(
            failure.window,
            Some(Window {
                start: Time::Real(4.0),
                end: Time::Real(end),
            })
        );
        assert_eq!(
            slice(failure),
            [(Time::Real(end), "v(in)", Sample::Real(value))]
        );
        assert!(failure.truncated);
    }
}

#[test]
fn a_delay_without_a_response_names_the_trigger() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "max_events": 2,
        "assertions": [
            { "id": "back", "kind": "delay", "from": "v(out)", "from_threshold": 0.5, "from_edge": "falling", "to": "v(in)", "to_threshold": 0.5, "max": 1.0, "start": 2e-6 },
            { "id": "wide", "kind": "mean", "signal": "v(out)", "max": 0.5 }
        ]
    }));
    assert_eq!(
        (report.passed, report.failed, report.total_records),
        (0, 2, 2)
    );
    let failures = failures(&report);
    assert_eq!(
        (
            failures[0].reason,
            failures[0].at,
            failures[0].expected.clone(),
            failures[0].actual.clone()
        ),
        (Violation::NoResponse, Some(Time::Real(4.5e-6)), None, None)
    );
    assert_eq!(
        (
            failures[0].window,
            failures[0].samples.len(),
            failures[0].truncated
        ),
        (
            Some(Window {
                start: Time::Real(4e-6),
                end: Time::Real(5e-6)
            }),
            2,
            true
        )
    );
    assert_eq!(
        (failures[1].samples.len(), failures[1].truncated),
        (2, true)
    );
    assert_eq!(
        slice(failures[1]),
        [
            (Time::Real(0.0), "v(out)", Sample::Real(0.0)),
            (Time::Real(1e-6), "v(out)", Sample::Real(0.0))
        ]
    );
}

#[test]
fn analog_checks_report_what_they_cannot_measure() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "before", "kind": "bounds", "signal": "v(out)", "max": 1.0, "start": -1.0 },
            { "id": "after", "kind": "mean", "signal": "v(out)", "max": 1.0, "end": 6e-6 },
            { "id": "unknown", "kind": "rms", "signal": "v(vdd)", "max": 1.0 },
            { "id": "other", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "to": "v(dd)", "to_threshold": 0.5, "max": 1.0 }
        ]
    }));
    assert_eq!((report.errored, report.total_records), (4, 4));
    let found = faults(&report);
    assert_eq!(
        found
            .iter()
            .map(|f| (f.reason, f.signal.as_deref()))
            .collect::<Vec<_>>(),
        [
            (Problem::InvalidWindow, Some("v(out)")),
            (Problem::InvalidWindow, Some("v(out)")),
            (Problem::UnknownSignal, Some("v(vdd)")),
            (Problem::UnknownSignal, Some("v(dd)"))
        ]
    );
    assert!(found[0].message.contains("-1"));
    assert!(found[0].message.contains("0.000005"));

    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&raw, &vcd]),
        "assertions": [
            { "id": "digital_on_raw", "kind": "no_x_z", "signal": "top.clk" },
            { "id": "analog_on_vcd", "kind": "bounds", "signal": "v(out)", "max": 2.0 }
        ]
    }));
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.errored
        ),
        (2, 4, 2, 2)
    );
    let found = faults(&report);
    assert_eq!(
        found
            .iter()
            .map(|f| (
                f.assertion.as_deref(),
                f.reason,
                file(f.trace_path.as_deref()),
                f.plot_index
            ))
            .collect::<Vec<_>>(),
        [
            (Some("analog_on_vcd"), Problem::Unsupported, "ok.vcd", None),
            (
                Some("digital_on_raw"),
                Problem::Unsupported,
                "step.raw",
                Some(0)
            )
        ]
    );
    assert!(found[0].message.contains("raw"));
    assert!(found[1].message.contains("VCD"));
}

#[test]
fn transient_fixtures_measure_through_the_public_reader() {
    let dir = TempDir::new();
    let ascii = dir.write("tran_ascii.raw", include_str!("fixtures/tran_ascii.raw"));
    let binary = dir.write(
        "tran_binary.raw",
        include_bytes!("fixtures/tran_binary.raw"),
    );
    let report = run(&json!({
        "targets": files(&[&binary, &ascii]),
        "assertions": [
            { "id": "headroom", "kind": "bounds", "signal": "v(out)", "max": 5e-3 },
            { "id": "clean", "kind": "bounds", "signal": "v(out)", "min": -1e-3, "max": 6e-3 },
            { "id": "one_edge", "kind": "crossings", "signal": "v(out)", "threshold": 1e-3, "edge": "rising", "min_count": 1, "max_count": 1 },
            { "id": "sinks", "kind": "bounds", "signal": "i(v1)", "min": -9e-4 }
        ]
    }));
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (2, 8, 4, 4, 0, 4)
    );
    let failures = failures(&report);
    let names: Vec<(&str, &str, Violation)> = failures
        .iter()
        .map(|f| (file(Some(&f.trace_path)), f.assertion.as_str(), f.reason))
        .collect();
    assert_eq!(
        names,
        [
            ("tran_ascii.raw", "headroom", Violation::AboveMax),
            ("tran_ascii.raw", "sinks", Violation::BelowMin),
            ("tran_binary.raw", "headroom", Violation::AboveMax),
            ("tran_binary.raw", "sinks", Violation::BelowMin)
        ]
    );
    assert!(close(
        real(failures[0].actual.clone()),
        5.484860488138514e-03
    ));
    assert_eq!(failures[0].at, Some(Time::Real(5.999999999999999e-06)));
    assert_eq!(
        failures[0].window,
        Some(Window {
            start: Time::Real(5.929999999999998e-06),
            end: Time::Real(5.999999999999999e-06)
        })
    );
    assert_eq!(slice(failures[0]).len(), 2);
    assert!(close(
        real(failures[1].actual.clone()),
        -9.995_001_673_274_46e-4
    ));
    assert_eq!(
        (failures[1].at, failures[1].window),
        (
            Some(Time::Real(1e-6)),
            Some(Window {
                start: Time::Real(8.954837651388156e-07),
                end: Time::Real(1.012e-06)
            })
        )
    );
    assert!(close(
        real(failures[3].actual.clone()),
        -9.995_001_673_274_46e-4
    ));
    assert!(close(
        real(failures[2].actual.clone()),
        5.484860488138514e-03
    ));
}

#[test]
fn dc_and_ac_fixtures_measure_sweeps_and_refuse_complex_samples() {
    let dir = TempDir::new();
    let dc = dir.write("dc_ascii.raw", include_str!("fixtures/dc_ascii.raw"));
    let ac = dir.write("ac_ascii.raw", include_str!("fixtures/ac_ascii.raw"));
    let report = run(&json!({
        "targets": files(&[&dc]),
        "assertions": [
            { "id": "never", "kind": "bounds", "signal": "v(in)", "min": 0.1 },
            { "id": "sweep", "kind": "crossings", "signal": "v(in)", "threshold": 0.5, "max_count": 0 },
            { "id": "rail", "kind": "bounds", "signal": "i(v1)", "max": 0.0 },
            { "id": "centre", "kind": "mean", "signal": "v(in)", "min": 0.49, "max": 0.51 },
            { "id": "power", "kind": "rms", "signal": "v(in)", "min": 0.577, "max": 0.578 }
        ]
    }));
    assert_eq!((report.passed, report.failed, report.errored), (3, 2, 0));
    let failures = failures(&report);
    assert_eq!(
        (failures[0].reason, failures[0].at, failures[0].window),
        (
            Violation::BelowMin,
            Some(Time::Real(0.0)),
            Some(Window {
                start: Time::Real(0.0),
                end: Time::Real(0.25)
            })
        )
    );
    assert_eq!(
        slice(failures[0]),
        [
            (Time::Real(0.0), "v(in)", Sample::Real(0.0)),
            (Time::Real(0.25), "v(in)", Sample::Real(0.25))
        ]
    );
    assert_eq!(
        (
            failures[1].reason,
            failures[1].at,
            failures[1].expected.clone(),
            failures[1].actual.clone()
        ),
        (
            Violation::TooManyCrossings,
            Some(Time::Real(0.5)),
            Some(Sample::Count(0)),
            Some(Sample::Count(1))
        )
    );

    let report = run(&json!({
        "targets": files(&[&ac]),
        "assertions": [
            { "id": "gain", "kind": "bounds", "signal": "v(out)", "max": 2.0 },
            { "id": "edge", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "to": "v(out)", "to_threshold": 0.5, "max": 1.0 }
        ]
    }));
    assert_eq!(
        (report.pass, report.passed, report.failed, report.errored),
        (false, 0, 0, 2)
    );
    let faults = faults(&report);
    assert_eq!(
        (
            faults[0].reason,
            faults[0].trace_path.as_deref(),
            faults[0].plot_index,
            faults[0].signal.as_deref()
        ),
        (
            Problem::ComplexSignal,
            Some(ac.as_str()),
            Some(0),
            Some("v(out)")
        )
    );
    assert!(faults[0].message.contains("complex"));
}

#[test]
fn delay_counts_every_trigger_after_responses_expire() {
    let dir = TempDir::new();
    let raw = dir.write(
        "expired.raw",
        text(&[
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 1.0),
            (2.0, 0.0, 0.0),
            (3.0, 0.0, 1.0),
            (4.0, 0.0, 0.0),
            (5.0, 1.0, 0.0),
            (6.0, 0.0, 0.0),
            (7.0, 1.0, 0.0),
            (8.0, 0.0, 0.0),
            (9.0, 1.0, 0.0),
        ]),
    );
    let report = run(&json!({
        "targets": files(&[&raw]),
        "max_counterexamples": 1,
        "max_records": 1,
        "assertions": [{
            "id":"delay","kind":"delay","from":"v(in)","from_threshold":0.5,
            "from_edge":"rising","to":"v(out)","to_threshold":0.5,
            "to_edge":"rising","max":1.0
        }]
    }));
    assert_eq!(
        (
            report.pass,
            report.failed,
            report.errored,
            report.total_records,
            report.truncated
        ),
        (false, 1, 0, 3, true)
    );
    assert_eq!(report.records.len(), 1);
    let failure = failures(&report)[0];
    assert_eq!(failure.reason, Violation::NoResponse);
    assert_eq!(failure.at, Some(Time::Real(4.5)));
}

#[test]
fn repeated_violations_keep_the_first_record_and_count_every_failure() {
    let dir = TempDir::new();
    let vcd = dir.write("digital.vcd", VCD);
    let raw = dir.write(
        "delay.raw",
        text(&[
            (0.0, 0.0, 0.0),
            (1.0, 1.0, 0.0),
            (2.0, 0.0, 1.0),
            (3.0, 1.0, 0.0),
            (4.0, 0.0, 1.0),
            (5.0, 1.0, 0.0),
        ]),
    );
    for (path, check, count) in [
        (
            &vcd,
            json!({"id":"reset","kind":"equals","signal":"top.rst_n","times":[0,5,10],"expected":"1"}),
            3,
        ),
        (
            &vcd,
            json!({"id":"bus","kind":"no_x_z","signal":"top.bus","end":30}),
            2,
        ),
        (
            &raw,
            json!({"id":"delay","kind":"delay","from":"v(in)","from_threshold":0.5,"from_edge":"rising","to":"v(out)","to_threshold":0.5,"to_edge":"rising","max":0.5}),
            3,
        ),
    ] {
        let mut value = json!({"targets":files(&[path]),"assertions":[check]});
        let full = run(&value);
        assert_eq!(
            (full.failed, full.total_records, full.truncated),
            (1, count, false)
        );
        let mut second = check;
        second["id"] = json!("again");
        value["assertions"].as_array_mut().unwrap().push(second);
        for (counterexamples, records) in [(1, 2), (100, 1)] {
            value["max_counterexamples"] = json!(counterexamples);
            value["max_records"] = json!(records);
            let report = run(&value);
            assert_eq!(
                (report.failed, report.total_records, report.truncated),
                (2, 2 * count, true)
            );
            assert_eq!(report.records.len(), records);
            assert_eq!(report.records[0], full.records[0]);
            if records == 2 {
                let mut expected = failures(&full)[0].clone();
                expected.assertion = "again".into();
                assert_eq!(report.records[1], Record::Failed(expected));
            }
        }
    }
}

#[test]
fn limits_cut_the_slice_the_counterexamples_and_the_report_but_count_them_all() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let vcd = dir.write("ok.vcd", VCD);
    let assertions = json!([
        { "id": "low", "kind": "bounds", "signal": "v(out)", "min": 0.5, "max": 0.5 },
        { "id": "average", "kind": "mean", "signal": "v(out)", "max": 0.5 },
        { "id": "rising", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "max_count": 0 }
    ]);
    for (limits, kept, cut) in [
        (json!({}), 4, false),
        (json!({ "max_counterexamples": 1 }), 3, true),
        (json!({ "max_records": 2 }), 2, true),
        (json!({ "max_events": 1 }), 4, false),
    ] {
        let mut value = json!({ "targets": files(&[&raw]), "assertions": assertions });
        value
            .as_object_mut()
            .unwrap()
            .extend(limits.as_object().unwrap().clone());
        let report = run(&value);
        assert_eq!((report.failed, report.total_records), (3, 4));
        assert_eq!(
            (
                report.records.len(),
                report.truncated,
                report.total_records - report.records.len() > 0
            ),
            (kept, cut, cut)
        );
    }
    // A slice is cut by `max_events` without touching the record count, and
    // a slice that fits says so.
    for (events, expected) in [(3, [(2, false), (2, false)]), (1, [(1, true), (1, true)])] {
        let report = run(
            &json!({ "targets": files(&[&vcd]), "max_events": events, "assertions": [
            { "id": "bus", "kind": "no_x_z", "signal": "top.bus" }
        ] }),
        );
        assert_eq!(
            (report.failed, report.total_records, report.truncated),
            (1, 2, false)
        );
        assert_eq!(
            failures(&report)
                .iter()
                .map(|f| (f.samples.len(), f.truncated))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn a_corner_directory_is_swept_in_path_order_over_ascii_and_binary_plots() {
    let dir = TempDir::new();
    let multi = include_str!("fixtures/multi_ascii.raw");
    assert_eq!(multi.matches("1.498833884642874e-03").count(), 1);
    dir.write("corners/ff.raw", multi);
    dir.write(
        "corners/ss.raw",
        multi.replace("1.498833884642874e-03", "2.498833884642874e-03"),
    );
    dir.write(
        "corners/tt.raw",
        include_bytes!("fixtures/multi_binary.raw"),
    );
    dir.write("corners/notes.txt", "not a trace");
    dir.write("corners/dump.vcd", VCD);
    dir.write("corners/nested/deep.raw", multi);
    let corners = dir.path("corners");
    let report = run(&json!({
        "targets": [
            { "source": "directory", "path": corners, "extensions": ["raw"] },
            { "source": "directory", "path": corners, "extensions": [".RAW"] }
        ],
        "assertions": [
            { "id": "level", "kind": "bounds", "signal": "v(out)", "max": 0.002, "plot": "Transient Analysis" },
            { "id": "rail", "kind": "bounds", "signal": "v(in)", "max": 2.0, "plot": 1 }
        ]
    }));
    assert!(!report.pass);
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (9, 6, 5, 1, 0, 1)
    );
    let failure = failures(&report)[0];
    assert_eq!(
        (
            failure.assertion.as_str(),
            failure.reason,
            failure.plot_index
        ),
        ("level", Violation::AboveMax, Some(2))
    );
    assert_eq!(
        Path::new(&failure.trace_path),
        Path::new(&corners).join("ss.raw")
    );
    assert_eq!(
        (failure.at, failure.actual.clone(), failure.expected.clone()),
        (
            Some(Time::Real(3e-6)),
            Some(Sample::Real(2.498833884642874e-03)),
            Some(Sample::Real(0.002))
        )
    );
    assert_eq!(slice(failure).len(), 2);

    let report = run(&json!({
        "targets": [{ "source": "directory", "path": corners, "extensions": ["raw"] }],
        "assertions": [{ "id": "level", "kind": "bounds", "signal": "v(out)", "max": 0.002 }]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.failed,
            report.errored,
            report.total_records
        ),
        (9, 4, 3, 7)
    );
    let seen: Vec<(&str, Option<usize>, &str)> = report
        .records
        .iter()
        .map(|r| match r {
            Record::Failed(f) => (file(Some(&f.trace_path)), f.plot_index, "failed"),
            Record::Errored(f) => (file(f.trace_path.as_deref()), f.plot_index, "errored"),
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("ff.raw", Some(0), "errored"),
            ("ff.raw", Some(1), "failed"),
            ("ss.raw", Some(0), "errored"),
            ("ss.raw", Some(1), "failed"),
            ("ss.raw", Some(2), "failed"),
            ("tt.raw", Some(0), "errored"),
            ("tt.raw", Some(1), "failed")
        ]
    );
}

#[test]
fn a_vcd_directory_sweeps_with_digital_assertions() {
    let dir = TempDir::under(Path::new("target"));
    let mut late = VCD.to_string();
    late.insert_str(0, "$comment generated $end\n");
    dir.write(
        "digital/b.vcd",
        VCD.replace("#25 1! x\" bzzzz #", "#25 1! 1\" bzzzz #"),
    );
    let explicit = dir.write("digital/a.vcd", &late);
    let swept = Path::new(".").join(dir.path("digital"));
    let mut value = json!({
        "targets": [
            { "source": "files", "paths": [explicit] },
            { "source": "directory", "path": swept },
            { "source": "files", "paths": [dir.path("digital/../digital/a.vcd")] }
        ],
        "assertions": [
            { "id": "rst", "kind": "no_x_z", "signal": "top.rst_n" },
            { "id": "bus", "kind": "no_x_z", "signal": "top.bus", "start": 15 }
        ]
    });
    let report = run(&value);
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.total_records
        ),
        (2, 4, 1, 3, 3)
    );
    value["targets"].as_array_mut().unwrap().reverse();
    assert_eq!(report, run(&value));
    let failures = failures(&report);
    assert_eq!(
        failures[0].trace_path,
        swept.join("a.vcd").to_str().unwrap()
    );
    assert_eq!(
        failures
            .iter()
            .map(|f| (
                file(Some(f.trace_path.as_str())),
                f.assertion.as_str(),
                f.at
            ))
            .collect::<Vec<_>>(),
        [
            ("a.vcd", "rst", Some(Time::Tick(25))),
            ("a.vcd", "bus", Some(Time::Tick(25))),
            ("b.vcd", "bus", Some(Time::Tick(25)))
        ]
    );
}

#[test]
fn a_plot_selector_that_matches_nothing_or_a_vcd_trace_is_an_error() {
    let dir = TempDir::new();
    let raw = dir.write("multi.raw", include_bytes!("fixtures/multi_binary.raw"));
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&raw, &vcd]),
        "assertions": [
            { "id": "name", "kind": "bounds", "signal": "v(out)", "max": 2.0, "plot": "Noise Analysis" },
            { "id": "index", "kind": "bounds", "signal": "v(out)", "max": 2.0, "plot": 3 },
            { "id": "found", "kind": "bounds", "signal": "v(out)", "max": 2.0, "plot": "DC transfer characteristic" },
            { "id": "on_vcd", "kind": "no_x_z", "signal": "top.clk", "plot": 0 }
        ]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.passed,
            report.errored,
            report.total_records
        ),
        (8, 1, 7, 7)
    );
    let faults = faults(&report);
    let where_ = |i: usize| (file(faults[i].trace_path.as_deref()), faults[i].plot_index);
    assert_eq!(
        faults
            .iter()
            .map(|f| (f.assertion.as_deref(), f.reason))
            .collect::<Vec<_>>(),
        [
            (Some("name"), Problem::UnknownPlot),
            (Some("index"), Problem::UnknownPlot),
            (Some("on_vcd"), Problem::Unsupported),
            (Some("name"), Problem::Unsupported),
            (Some("index"), Problem::Unsupported),
            (Some("found"), Problem::Unsupported),
            (Some("on_vcd"), Problem::Unsupported)
        ]
    );
    assert_eq!(
        (where_(0), where_(2), where_(3)),
        (
            ("multi.raw", None),
            ("multi.raw", Some(0)),
            ("ok.vcd", None)
        )
    );
    assert!((faults[0].signal.is_none() && faults[0].plot_index.is_none()));
    assert!(faults[0].message.contains("Noise Analysis"));
}

#[test]
fn a_reference_diff_reports_each_mismatch_with_both_values() {
    let dir = TempDir::new();
    let reference = dir.write("ok.vcd", VCD);
    let candidate = dir.write(
        "changed.vcd",
        VCD.replace("#25 1! x\" bzzzz #", "#25 1! 1\" bzzzz #"),
    );
    let report = run(&json!({
        "targets": files(&[&reference, &candidate]),
        "assertions": [
            { "id": "exact", "kind": "diff", "reference": reference },
            { "id": "skew", "kind": "diff", "reference": reference, "time_tol_fs": 10_000_000 },
            { "id": "other", "kind": "diff", "reference": reference, "signals": ["top.bus"] }
        ]
    }));
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (2, 6, 5, 1, 0, 1)
    );
    let failure = failures(&report)[0];
    assert_eq!(
        (
            failure.assertion.as_str(),
            failure.trace_path.as_str(),
            failure.plot_index,
            failure.signal.as_deref(),
            failure.reason
        ),
        (
            "exact",
            candidate.as_str(),
            None,
            Some("top.rst_n"),
            Violation::ReferenceMismatch
        )
    );
    assert_eq!(
        (failure.at, failure.expected.clone(), failure.actual.clone()),
        (Some(Time::Tick(25)), logic("x"), logic("1"))
    );
    assert_eq!(
        failure.window,
        Some(Window {
            start: Time::Tick(25),
            end: Time::Tick(35)
        })
    );
    assert_eq!(
        slice(failure),
        [
            (Time::Tick(25), "top.rst_n", Sample::Logic("1".into())),
            (Time::Tick(35), "top.rst_n", Sample::Logic("1".into()))
        ]
    );
}

#[test]
fn a_reference_diff_of_a_vcd_declaration_names_both_widths() {
    let dir = TempDir::new();
    let reference = dir.write("ok.vcd", VCD);
    let candidate = dir.write(
        "narrow.vcd",
        VCD.replace("$var wire 4 # bus $end", "$var wire 2 # bus $end")
            .replace("bxxxx #", "bxx #")
            .replace("b0101 #", "b01 #")
            .replace("bzzzz #", "bzz #")
            .replace("b0000 #", "b00 #"),
    );
    let report = run(&json!({
        "targets": files(&[&candidate]),
        "assertions": [{ "id": "golden", "kind": "diff", "reference": reference, "signals": ["top.bus"] }]
    }));
    let failure = failures(&report)[0];
    assert_eq!(
        (failure.signal.as_deref(), failure.at, failure.window),
        (Some("top.bus"), None, None)
    );
    assert_eq!(
        (
            failure.expected.clone(),
            failure.actual.clone(),
            failure.samples.len()
        ),
        (Some(Sample::Count(4)), Some(Sample::Count(2)), 0)
    );
}

#[test]
fn a_reference_diff_compares_raw_plots_by_index_on_the_shared_scale() {
    let dir = TempDir::new();
    let reference = dir.write("step.raw", text(&STEP));
    let mut drifted = STEP;
    drifted[3].2 = 1.1;
    let candidate = dir.write("drifted.raw", text(&drifted));
    let report = run(&json!({
        "targets": files(&[&reference, &candidate]),
        "assertions": [
            { "id": "tolerant", "kind": "diff", "reference": reference, "signals": ["v(out)"], "abs_tol": 0.2 },
            { "id": "strict", "kind": "diff", "reference": reference, "signals": ["v(out)"], "abs_tol": 0.05 },
            { "id": "every", "kind": "diff", "reference": reference, "abs_tol": 0.05 },
            { "id": "skew", "kind": "diff", "reference": reference, "time_tol_fs": 1 }
        ]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (8, 4, 2, 2, 4)
    );
    let failures = failures(&report);
    assert_eq!(
        failures
            .iter()
            .map(|f| (f.assertion.as_str(), f.signal.as_deref().unwrap()))
            .collect::<Vec<_>>(),
        [("strict", "v(out)"), ("every", "v(out)")]
    );
    let failure = failures[0];
    assert_eq!(
        (
            failure.reason,
            failure.trace_path.as_str(),
            failure.plot_index,
            failure.at
        ),
        (
            Violation::ReferenceMismatch,
            candidate.as_str(),
            Some(0),
            Some(Time::Real(3e-6))
        )
    );
    assert_eq!(
        (
            failure.expected.clone(),
            failure.actual.clone(),
            failure.window
        ),
        (
            Some(Sample::Real(1.0)),
            Some(Sample::Real(1.1)),
            Some(Window {
                start: Time::Real(3e-6),
                end: Time::Real(3e-6)
            })
        )
    );
    assert_eq!(
        slice(failure),
        [(Time::Real(3e-6), "v(out)", Sample::Real(1.1))]
    );
    let found = faults(&report);
    assert_eq!(
        found
            .iter()
            .map(|f| (
                f.assertion.as_deref(),
                f.reason,
                file(f.trace_path.as_deref())
            ))
            .collect::<Vec<_>>(),
        [
            (Some("skew"), Problem::Unsupported, "drifted.raw"),
            (Some("skew"), Problem::Unsupported, "step.raw")
        ]
    );
    assert!(found[0].message.contains("time_tol_fs"));

    let multi = dir.write("multi.raw", include_bytes!("fixtures/multi_binary.raw"));
    let report = run(&json!({
        "targets": files(&[&multi]),
        "assertions": [{ "id": "golden", "kind": "diff", "reference": reference, "signals": ["v(out)"] }]
    }));
    let found = faults(&report);
    assert_eq!(
        found
            .iter()
            .map(|f| (f.reason, f.plot_index))
            .collect::<Vec<_>>(),
        [
            (Problem::DiffError, Some(0)),
            (Problem::UnknownPlot, Some(1)),
            (Problem::UnknownPlot, Some(2))
        ]
    );
    assert!(found[0].message.contains("complex"));
}

#[test]
fn a_reference_diff_of_complex_ac_plots_passes_and_catches_drift() {
    let dir = TempDir::new();
    let ascii = include_str!("fixtures/ac_ascii.raw");
    let reference = dir.write("ac_ascii.raw", ascii);
    let binary = dir.write("ac_binary.raw", include_bytes!("fixtures/ac_binary.raw"));
    let drifted = dir.write(
        "drifted.raw",
        ascii.replace("-6.258477827057170e-02", "6.258477827057170e-02"),
    );
    let report = run(&json!({
        "targets": files(&[&binary, &drifted]),
        "assertions": [
            { "id": "golden", "kind": "diff", "reference": reference, "signals": ["v(out)"], "abs_tol": 1e-14 },
            { "id": "phase", "kind": "diff", "reference": reference, "signals": ["v(out)"], "abs_tol": 1e-14, "rel_tol": 0.01 }
        ]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.passed,
            report.failed,
            report.total_records
        ),
        (4, 2, 2, 2)
    );
    let failures = failures(&report);
    assert_eq!(
        failures
            .iter()
            .map(|f| file(Some(&f.trace_path)))
            .collect::<Vec<_>>(),
        ["drifted.raw", "drifted.raw"]
    );
    assert_eq!(
        (
            failures[0].at,
            failures[0].window,
            failures[0].expected.clone(),
            failures[0].actual.clone()
        ),
        (
            Some(Time::Real(10.0)),
            Some(Window {
                start: Time::Real(10.0),
                end: Time::Real(10.0)
            }),
            Some(Sample::Complex(0.9960676824071726, -0.0625847782705717)),
            Some(Sample::Complex(0.9960676824071726, 0.0625847782705717))
        )
    );
    assert_eq!(
        slice(failures[0]),
        [(
            Time::Real(10.0),
            "v(out)",
            Sample::Complex(0.9960676824071726, 0.0625847782705717)
        )]
    );
}

#[test]
fn unreadable_traces_are_reported_once_and_fail_every_assertion() {
    let dir = TempDir::new();
    let missing = dir.path("missing.vcd");
    let plain = dir.write("plain.txt", "hello");
    let truncated = dir.write(
        "truncated.raw",
        include_bytes!("fixtures/tran_interp_binary.raw"),
    );
    let nowhere = dir.path("nowhere");
    let report = run(&json!({
        "targets": [
            { "source": "files", "paths": [missing, plain, truncated] },
            { "source": "directory", "path": nowhere }
        ],
        "assertions": [
            { "id": "a", "kind": "no_x_z", "signal": "top.clk" },
            { "id": "b", "kind": "bounds", "signal": "v(out)", "max": 1.0 }
        ]
    }));
    assert!(!report.pass);
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (3, 6, 0, 0, 6, 4)
    );
    let faults = faults(&report);
    assert_eq!(
        faults.iter().map(|f| f.reason).collect::<Vec<_>>(),
        [
            Problem::CannotRead,
            Problem::CannotRead,
            Problem::UnknownFormat,
            Problem::InvalidTrace
        ]
    );
    assert!(faults[0].message.contains("missing.vcd"));
    assert!(faults[1].message.contains("nowhere"));
    assert!(faults[2].message.contains("plain.txt"));
    assert!(faults[3].message.contains("truncated.raw"));
    assert_eq!(
        (
            faults[1].trace_path.as_deref(),
            faults[1].assertion.as_deref()
        ),
        (Some(nowhere.as_str()), None)
    );
    for fault in &faults {
        assert!(fault.assertion.is_none() && fault.signal.is_none());
    }
}

#[test]
fn a_sweep_without_a_single_trace_cannot_pass() {
    let dir = TempDir::new();
    std::fs::create_dir(dir.0.join("nothing")).unwrap();
    let empty = dir.path("nothing");
    let report = run(&json!({
        "targets": [{ "source": "directory", "path": empty }],
        "assertions": [{ "id": "a", "kind": "bounds", "signal": "v(out)", "max": 1.0 }]
    }));
    assert!(!report.pass);
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.errored,
            report.total_records
        ),
        (0, 0, 0, 1)
    );
    let fault = faults(&report)[0];
    assert_eq!(
        (
            fault.reason,
            fault.trace_path.as_deref(),
            fault.assertion.as_deref()
        ),
        (Problem::NoTraces, None, None)
    );
}

#[test]
fn run_in_resolves_relative_paths_from_a_base_directory() {
    let dir = TempDir::new();
    let raw = dir.write("corners/step.raw", text(&STEP));
    let reference = dir.write("golden/step.raw", text(&STEP));
    let request = |targets: Value, reference: &str, max: f64| {
        json!({
            "targets": targets,
            "assertions": [
                { "id": "golden", "kind": "diff", "reference": reference },
                { "id": "vout_max", "kind": "bounds", "signal": "v(out)", "max": max }
            ]
        })
    };
    let files = |paths: &[&str]| json!([{ "source": "files", "paths": paths }]);
    let relative = json!([
        { "source": "directory", "path": "corners" },
        { "source": "files", "paths": ["corners/step.raw"] }
    ]);
    let absolute = json!([
        { "source": "directory", "path": dir.0.join("corners") },
        { "source": "files", "paths": [raw] }
    ]);

    // The directory is swept and the reference read from the base, so the
    // report is the one the same manifest gives with absolute paths.
    let from_base = manifest(&request(relative, "golden/step.raw", 0.5)).run_in(&dir.0);
    assert_eq!(
        from_base,
        manifest(&request(absolute.clone(), &reference, 0.5)).run()
    );
    assert!(!from_base.pass && !from_base.unchecked());
    assert_eq!(
        (from_base.total_traces, from_base.passed, from_base.failed),
        (1, 1, 1)
    );
    assert_eq!(failures(&from_base)[0].trace_path, raw);

    // An absolute path is taken as it is, whatever the base.
    let passing = manifest(&request(absolute, &reference, 1.5));
    assert!(passing.run_in(&dir.0).pass);
    assert!(passing.run_in("").pass);
    assert!(
        manifest(&request(files(&[&raw]), &reference, 1.5))
            .run_in(dir.0.join("elsewhere"))
            .pass
    );

    // A relative path that resolves to nothing is reported where it resolved.
    let missing = manifest(&request(
        files(&["corners/step.raw"]),
        "golden/nowhere.raw",
        1.5,
    ))
    .run_in(&dir.0);
    assert_eq!(
        (
            missing.passed,
            missing.failed,
            missing.errored,
            missing.total_records,
            missing.unchecked()
        ),
        (1, 0, 1, 1, true)
    );
    let fault = faults(&missing)[0];
    assert_eq!(fault.trace_path.as_deref(), Some(raw.as_str()));
    assert_eq!(fault.reason, Problem::CannotRead);
    assert!(fault.message.contains(&dir.path("golden/nowhere.raw")));
}

#[test]
fn unchecked_sees_every_error_record_even_one_cut_from_the_report() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    std::fs::create_dir(dir.0.join("nothing")).unwrap();
    let failing = json!([
        { "id": "a", "kind": "bounds", "signal": "v(out)", "max": 0.5 },
        { "id": "b", "kind": "rms", "signal": "v(out)", "max": 0.5 },
        { "id": "c", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.01, "max_settle_time": 1e-6 }
    ]);
    let nowhere = dir.0.join("zz_nowhere");
    let request = |max_records| {
        json!({
            "max_records": max_records,
            "targets": [
                { "source": "files", "paths": [raw] },
                { "source": "directory", "path": nowhere }
            ],
            "assertions": failing
        })
    };

    // Failures fill the record limit, so the retained records hold no error.
    let cut = run(&request(1));
    assert_eq!(
        (
            cut.pass,
            cut.failed,
            cut.errored,
            cut.total_records,
            cut.truncated
        ),
        (false, 3, 0, 4, true)
    );
    assert_eq!(failures(&cut).len(), 1);
    assert!(faults(&cut).is_empty());
    assert!(cut.unchecked());
    let full = run(&request(4));
    assert_eq!(faults(&full).len(), 1);
    assert_eq!(full, run(&request(4)));
    assert_eq!(full.unchecked(), cut.unchecked());

    // Failures alone are a verdict. An error that counts no check is not
    // hidden by one, and the JSON report is unchanged by what it reports.
    let mut invalid = manifest(&json!({ "targets": files(&[&raw]), "assertions": failing }));
    invalid.assertions.clear();
    let reports = [
        run(&json!({ "targets": files(&[&raw]), "assertions": failing })),
        invalid.run(),
        run(&json!({
            "targets": [{ "source": "directory", "path": dir.0.join("nothing") }],
            "assertions": failing
        })),
        run(&json!({
            "targets": files(&[&dir.path("missing.vcd")]),
            "assertions": failing
        })),
        run(&json!({
            "targets": files(&[&raw]),
            "assertions": [
                { "id": "a", "kind": "bounds", "signal": "v(out)", "max": 1.5 },
                { "id": "b", "kind": "no_x_z", "signal": "top.clk" }
            ]
        })),
        run(&json!({
            "targets": files(&[&raw]),
            "assertions": [{ "id": "a", "kind": "bounds", "signal": "v(out)", "max": 1.5 }]
        })),
    ];
    let unchecked = [false, true, true, true, true, false];
    for (report, unchecked) in reports.iter().zip(unchecked) {
        assert_eq!(report.unchecked(), unchecked, "{report:?}");
        assert_eq!(!report.pass, unchecked || report.failed > 0, "{report:?}");
        let json: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 9);
    }
    assert_eq!((reports[0].failed, reports[0].total_records), (3, 3));
    assert!(reports[5].pass);
}

#[test]
fn a_reference_that_cannot_be_used_is_reported_for_every_candidate() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let vcd = dir.write("ok.vcd", VCD);
    let missing = dir.path("golden.vcd");
    let report = run(&json!({
        "targets": files(&[&vcd, &raw]),
        "assertions": [
            { "id": "gone", "kind": "diff", "reference": missing },
            { "id": "other_format", "kind": "diff", "reference": raw }
        ]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.errored,
            report.total_records
        ),
        (4, 3, 3)
    );
    let faults = faults(&report);
    assert_eq!(
        faults
            .iter()
            .map(|f| (
                f.assertion.as_deref(),
                f.reason,
                file(f.trace_path.as_deref())
            ))
            .collect::<Vec<_>>(),
        [
            (Some("gone"), Problem::CannotRead, "ok.vcd"),
            (Some("other_format"), Problem::Unsupported, "ok.vcd"),
            (Some("gone"), Problem::CannotRead, "step.raw")
        ]
    );
    assert!(faults[0].message.contains("golden.vcd"));
}

#[cfg(unix)]
#[test]
fn reference_cache_preserves_unreadable_path_spellings_in_both_orders() {
    let dir = TempDir::new();
    let vcd = dir.write("gold.vcd", VCD);
    let raw = dir.write("gold.raw", text(&STEP));
    for reference in [vcd, raw] {
        // A trailing separator on a regular file fails to open on Unix,
        // even though Path equality ignores the separator.
        let unreadable = format!("{reference}/");
        let good = json!({"id":"good","kind":"diff","reference":reference});
        let bad = json!({"id":"bad","kind":"diff","reference":unreadable});
        for assertions in [[good.clone(), bad.clone()], [bad, good]] {
            let report = run(&json!({
                "targets": files(&[&reference]),
                "assertions": assertions
            }));
            assert_eq!(
                (
                    report.pass,
                    report.passed,
                    report.failed,
                    report.errored,
                    report.total_records
                ),
                (false, 1, 0, 1, 1)
            );
            let fault = faults(&report)[0];
            assert_eq!(fault.assertion.as_deref(), Some("bad"));
            assert_eq!(fault.reason, Problem::CannotRead);
            assert!(fault.message.contains(&unreadable));
        }
    }
}

#[test]
fn the_same_trace_listed_twice_is_checked_once() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": [
            { "source": "files", "paths": [raw] },
            { "source": "directory", "path": dir.0.display().to_string(), "extensions": ["raw"] }
        ],
        "assertions": [{ "id": "a", "kind": "bounds", "signal": "v(out)", "max": 0.5 }]
    }));
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.failed,
            report.total_records
        ),
        (1, 1, 1, 1)
    );
}

#[test]
fn manifests_are_parsed_validated_and_loaded_from_a_file() {
    let parsed: Manifest = r#"{
        "targets": [{"source": "files", "paths": ["a.vcd"]}, {"source": "directory", "path": "corners", "extensions": [".RAW"]}],
        "assertions": [
            {"kind": "equals", "id": "at_edges", "signal": "top.a", "expected": "01", "clock": "top.clk", "start": 4},
            {"id": "known", "kind": "no_x_z", "signal": "top.a"},
            {"id": "level", "kind": "bounds", "signal": "v(out)", "min": -0.1, "max": 1.1, "end": 1e-3},
            {"id": "gain", "kind": "diff", "reference": "golden.raw", "time_tol_fs": 3, "abs_tol": 0.1}
        ]
    }"#
    .parse()
    .expect("a valid manifest");
    assert_eq!(
        (
            parsed.max_events,
            parsed.max_counterexamples,
            parsed.max_records
        ),
        (16, 16, 1000)
    );
    assert!(
        matches!(&parsed.targets[1], Target::Directory { path, extensions: Some(list) } if path.to_str() == Some("corners") && list == &[".RAW".to_string()])
    );
    assert!(parsed.assertions.iter().all(|a| a.plot.is_none()));
    assert!(parsed.validate().is_ok());
    let json: Value = serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
    assert_eq!(json["assertions"][0]["kind"], "equals");
    assert_eq!(json["assertions"][0]["id"], "at_edges");
    assert_eq!(json["assertions"][0]["expected"], "01");
    assert_eq!(json["assertions"][2]["end"], 0.001);
    assert_eq!(json["assertions"][3]["reference"], "golden.raw");

    let dir = TempDir::new();
    let value = json!({
        "targets": [{ "source": "directory", "path": dir.0.display().to_string(), "extensions": ["raw"] }],
        "max_events": 1,
        "assertions": [
            { "id": "by_index", "kind": "bounds", "signal": "v(out)", "max": 1.0, "plot": 2 },
            { "id": "by_name", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "edge": "falling", "max_count": 1, "plot": "Transient Analysis" }
        ]
    });
    let path = dir.write("assert.json", value.to_string());
    let loaded = Manifest::open(&path).unwrap();
    assert_eq!(loaded, manifest(&value));
    assert_eq!(loaded.max_events, 1);
    assert_eq!(loaded.assertions[0].plot, Some(PlotSelector::Index(2)));
    assert_eq!(
        loaded.assertions[1].plot,
        Some(PlotSelector::Name("Transient Analysis".into()))
    );
    dir.write("broken.json", "{");
    assert!(Manifest::open(dir.path("broken.json"))
        .unwrap_err()
        .to_string()
        .contains("invalid manifest"));
    let error = Manifest::open(dir.path("absent.json")).unwrap_err();
    assert!(matches!(error, ManifestError::Io(_)));
    assert!(error.to_string().contains("cannot read manifest"));
}

#[test]
fn every_edge_name_deserializes_and_an_unknown_one_is_rejected() {
    for (text, expected) in [
        ("\"rising\"", Edge::Rising),
        ("\"falling\"", Edge::Falling),
        ("\"either\"", Edge::Either),
    ] {
        assert_eq!(serde_json::from_str::<Edge>(text).unwrap(), expected);
    }
    assert!(serde_json::from_str::<Edge>("\"Rising\"").is_err());
}

#[test]
fn both_loop_gain_conventions_deserialize_and_the_default_is_inverted() {
    use wavequery::ac::LoopGain;
    for (text, expected) in [
        ("\"inverted\"", LoopGain::Inverted),
        ("\"direct\"", LoopGain::Direct),
    ] {
        assert_eq!(serde_json::from_str::<LoopGain>(text).unwrap(), expected);
        assert_eq!(serde_json::to_string(&expected).unwrap(), text);
    }
    assert_eq!(LoopGain::default(), LoopGain::Inverted);
    let manifest: Manifest = r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "phase_margin", "signal": "s", "min": 45.0}]}"#
        .parse()
        .unwrap();
    let Check::PhaseMargin { loop_gain, .. } = &manifest.assertions[0].check else {
        panic!("a phase_margin check")
    };
    assert_eq!(*loop_gain, None);
    let manifest: Manifest = r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [
        {"id": "gm", "kind": "gain_margin", "signal": "s", "min": 6.0},
        {"id": "fu", "kind": "unity_frequency", "signal": "s", "loop_gain": "direct", "max": 1e6}
    ]}"#
    .parse()
    .unwrap();
    let [Check::GainMargin {
        loop_gain: first,
        max,
        ..
    }, Check::UnityFrequency {
        loop_gain: second,
        min,
        ..
    }] = [&manifest.assertions[0].check, &manifest.assertions[1].check]
    else {
        panic!("a gain_margin and a unity_frequency check")
    };
    assert_eq!((*first, *max), (None, None));
    assert_eq!((*second, *min), (Some(LoopGain::Direct), None));
}

#[test]
fn malformed_manifests_are_rejected_with_a_diagnostic() {
    let cases: &[(&str, &str)] = &[
        ("{", "EOF while parsing"),
        ("{}", "missing field `targets`"),
        (
            r#"{"targets": [], "assertions": []}"#,
            "at least one target",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": []}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "at least one path",
        ),
        (
            r#"{"targets": [{"source": "directory", "path": "c", "extensions": []}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "at least one extension",
        ),
        (
            r#"{"targets": [{"source": "glob", "pattern": "*.vcd"}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "unknown variant `glob`",
        ),
        (
            r#"{"targets": [{"source": "directory", "path": "c", "files": ["a"]}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "unknown field `files`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": []}"#,
            "at least one assertion",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "traces": [], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "unknown field `traces`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "no_x_z", "singal": "s"}]}"#,
            "unknown field `singal`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "free_of_x", "signal": "s"}]}"#,
            "unknown variant `free_of_x`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"kind": "no_x_z", "signal": "s"}]}"#,
            "missing field `id`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "no_x_z"}]}"#,
            "missing field `signal`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}, {"id": "a", "kind": "no_x_z", "signal": "t"}]}"#,
            "`a` is declared twice",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "", "kind": "no_x_z", "signal": "s"}]}"#,
            "id is not empty",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "max_events": 0, "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "max_events",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "max_records": 0, "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "max_records",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "max_counterexamples": 0, "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s"}]}"#,
            "max_counterexamples",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "no_x_z", "signal": "s", "start": 5, "end": 4}]}"#,
            "is after `end`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "s", "expected": "0"}]}"#,
            "exactly one of `times` and `clock`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "s", "expected": "0", "times": [1], "clock": "c"}]}"#,
            "exactly one of `times` and `clock`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "s", "expected": "0", "times": []}]}"#,
            "at least one tick",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "s", "expected": "0a1", "times": [1]}]}"#,
            "four-state",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "equals", "signal": "s", "expected": "", "times": [1]}]}"#,
            "four-state",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "bounds", "signal": "s"}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "bounds", "signal": "s", "min": 2.0, "max": 1.0}]}"#,
            "is above `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "bounds", "signal": "s", "max": 1.0, "start": 2.0, "end": 1.0}]}"#,
            "is after `end`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "overshoot", "signal": "s", "target": 1.0, "max": -1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "overshoot", "signal": "s", "target": 1.0, "tolerance": -1.0, "max": 1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "settling", "signal": "s", "target": 1.0, "tolerance": -1.0, "max_settle_time": 1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "settling", "signal": "s", "target": 1.0, "tolerance": 0.1, "max_settle_time": -1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "crossings", "signal": "s", "threshold": 0.5}]}"#,
            "at least one of `min_count` and `max_count`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "crossings", "signal": "s", "threshold": 0.5, "min_count": 1, "hysteresis": -1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "crossings", "signal": "s", "threshold": 0.5, "min_count": 3, "max_count": 2}]}"#,
            "is above `max_count`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "delay", "from": "a", "from_threshold": 0.5, "to": "b", "to_threshold": 0.5}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "delay", "from": "a", "from_threshold": 0.5, "to": "b", "to_threshold": 0.5, "min": 3.0, "max": 2.0}]}"#,
            "is above `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "mean", "signal": "s"}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "rms", "signal": "s", "max": 1e999}]}"#,
            "out of range",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "diff", "reference": "r", "rel_tol": -1.0}]}"#,
            "nonnegative",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "diff", "reference": "r", "start": 0}]}"#,
            "unknown field `start`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "gain", "signal": "s"}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "gain", "signal": "s", "at": 0, "max": 1.0}]}"#,
            "`at` must be above zero",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "gain", "signal": "s", "at": -1.0, "max": 1.0}]}"#,
            "`at` must be above zero",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "gain", "signal": "s", "start": 1.0, "max": 1.0}]}"#,
            "unknown field `start`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "bandwidth", "signal": "s", "min": 3.0, "max": 2.0}]}"#,
            "is above `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "bandwidth", "signal": "s"}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "phase_margin", "signal": "s", "loop_gain": "sideways", "min": 45.0}]}"#,
            "unknown variant `sideways`, expected `inverted` or `direct`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "phase_margin", "signal": "s", "min": "45"}]}"#,
            "invalid type",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "gain_margin", "signal": "s", "min": 6.0, "max": 3.0}]}"#,
            "is above `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "unity_frequency", "signal": "s"}]}"#,
            "at least one of `min` and `max`",
        ),
        (
            r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "a", "kind": "unity_frequency", "signal": "s", "loop_gain": "sideways", "min": 1e6}]}"#,
            "unknown variant `sideways`, expected `inverted` or `direct`",
        ),
    ];
    for (text, expected) in cases {
        let error = text.parse::<Manifest>().expect_err(expected);
        assert!(error.to_string().contains(expected), "{text}: {error}");
    }
    let syntax = "{".parse::<Manifest>().unwrap_err();
    assert!(matches!(syntax, ManifestError::Json(_)));
    assert!(syntax.to_string().starts_with("invalid manifest: "));
    let schema = r#"{"targets": [{"source": "files", "paths": ["a"]}], "assertions": [{"id": "", "kind": "no_x_z", "signal": "s"}]}"#
        .parse::<Manifest>()
        .unwrap_err();
    assert!(matches!(schema, ManifestError::Invalid(_)));
    assert_eq!(
        schema.to_string(),
        "invalid manifest: an assertion id is not empty"
    );
}

#[test]
fn a_manifest_built_in_code_is_validated_before_use_by_its_caller() {
    let manifest = Manifest {
        targets: vec![Target::Files {
            paths: vec!["a.raw".into()],
        }],
        assertions: vec![wavequery::assert::Assertion {
            id: "inverted".into(),
            plot: None,
            check: wavequery::assert::Check::Bounds {
                signal: "v(out)".into(),
                with: None,
                combine: None,
                min: Some(1.0),
                max: Some(0.0),
                start: None,
                end: None,
            },
        }],
        max_events: 16,
        max_counterexamples: 16,
        max_records: 1000,
    };
    assert_eq!(
        manifest.validate().unwrap_err().to_string(),
        "invalid manifest: assertion `inverted`: `min` 1 is above `max` 0"
    );
}

#[test]
fn values_and_limits_survive_a_report_round_trip_in_json() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let value = json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "vout", "kind": "bounds", "signal": "v(out)", "max": 0.5, "start": 5e-7 },
            { "id": "gone", "kind": "diff", "reference": raw, "time_tol_fs": 1 }
        ]
    });
    let report = run(&value);
    let json: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
    assert_eq!(
        json["records"][0],
        json!({
            "status": "failed", "trace_path": raw, "plot_index": 0, "assertion": "vout", "signal": "v(out)",
            "reason": "above_max", "at": 2e-6, "expected": 0.5, "actual": 1.0,
            "window": { "start": 1e-6, "end": 3e-6 },
            "samples": [
                { "at": 1e-6, "signal": "v(out)", "value": 0.0 },
                { "at": 2e-6, "signal": "v(out)", "value": 1.0 },
                { "at": 3e-6, "signal": "v(out)", "value": 1.0 }
            ],
            "truncated": false
        })
    );
    assert_eq!(json["records"][1]["status"], "errored");
    assert_eq!(json["records"][1]["reason"], "unsupported");
    assert_eq!(
        (
            json["pass"].as_bool(),
            json["total_traces"].as_u64(),
            json["errored"].as_u64()
        ),
        (Some(false), Some(1), Some(1))
    );
    assert_eq!(report, run(&value));
}

#[test]
fn samples_outside_the_window_are_left_out_of_a_counterexample() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [{ "id": "tail", "kind": "bounds", "signal": "v(out)", "min": 0.6, "start": 2.5e-6, "end": 4.5e-6 }]
    }));
    let failure = failures(&report)[0];
    assert_eq!(
        (
            failure.at,
            failure.expected.clone(),
            failure.actual.clone(),
            failure.window
        ),
        (
            Some(Time::Real(4.5e-6)),
            Some(Sample::Real(0.6)),
            Some(Sample::Real(0.5)),
            Some(Window {
                start: Time::Real(4e-6),
                end: Time::Real(4.5e-6)
            })
        )
    );
    assert_eq!(
        slice(failure),
        [
            (Time::Real(4e-6), "v(out)", Sample::Real(1.0)),
            (Time::Real(4.5e-6), "v(out)", Sample::Real(0.5))
        ]
    );
}

#[test]
fn an_unfiltered_raw_diff_detects_missing_variables_and_plots() {
    let dir = TempDir::new();
    let both = text(&[(0.0, 0.0, 1.0), (1.0, 0.0, 1.0)]);
    let one = "Title: partial\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n0 time time\n1 v(out) voltage\nValues:\n0 0\n1\n1 1\n1\n";
    let reference = dir.write("reference.raw", both.repeat(2));
    let candidate = dir.write("candidate.raw", one);
    let report = run(&json!({
        "targets": files(&[&candidate]),
        "assertions": [
            {"id":"all","kind":"diff","reference":reference},
            {"id":"signal","kind":"diff","reference":reference,"signals":["v(out)"]},
            {"id":"plot","kind":"diff","reference":reference,"plot":0},
            {"id":"subset","kind":"diff","reference":reference,"signals":["v(out)"],"plot":0}
        ]
    }));
    assert!(!report.pass);
    assert_eq!(
        (report.total_traces, report.passed, report.errored),
        (1, 2, 4)
    );
    let errors: Vec<_> = faults(&report)
        .iter()
        .map(|f| {
            (
                f.plot_index,
                f.assertion.as_deref(),
                f.reason,
                f.signal.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        errors,
        [
            (Some(0), Some("all"), Problem::UnknownSignal, Some("v(in)")),
            (Some(0), Some("plot"), Problem::UnknownSignal, Some("v(in)")),
            (Some(1), Some("all"), Problem::UnknownPlot, None),
            (Some(1), Some("signal"), Problem::UnknownPlot, None),
        ]
    );
}

#[test]
fn raw_checks_report_duplicate_names_on_either_side_of_a_comparison() {
    let dir = TempDir::new();
    let duplicate = |second_value| {
        text(&[(0.0, 0.0, 0.0), (1.0, 0.0, second_value)]).replace("v(in)", "v(out)")
    };
    let reference = dir.write("reference.raw", duplicate(0.0));
    let changed = dir.write("changed.raw", duplicate(10.0));
    let single = dir.write(
        "single.raw",
        "Title: partial\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n0 time time\n1 v(out) voltage\nValues:\n0 0\n0\n1 1\n0\n",
    );
    let report = run(&json!({
        "targets": files(&[&changed, &single]),
        "assertions": [
            {"id":"all","kind":"diff","reference":reference},
            {"id":"named","kind":"diff","reference":reference,"signals":["v(out)"]},
            {"id":"other","kind":"diff","reference":single,"signals":["v(out)"]},
            {"id":"bounds","kind":"bounds","signal":"v(out)","max":1},
            {"id":"scale","kind":"diff","reference":reference,"signals":["time"]}
        ]
    }));
    assert!(!report.pass);
    assert_eq!((report.passed, report.failed, report.errored), (4, 0, 6));
    assert_eq!(
        faults(&report)
            .iter()
            .map(|fault| (
                file(fault.trace_path.as_deref()),
                fault.assertion.as_deref(),
                fault.reason,
                fault.signal.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            (
                "changed.raw",
                Some("all"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
            (
                "changed.raw",
                Some("named"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
            (
                "changed.raw",
                Some("other"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
            (
                "changed.raw",
                Some("bounds"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
            (
                "single.raw",
                Some("all"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
            (
                "single.raw",
                Some("named"),
                Problem::AmbiguousSignal,
                Some("v(out)")
            ),
        ]
    );
}

#[test]
fn running_validates_deserialized_and_mutated_manifests() {
    let dir = TempDir::new();
    let candidate = dir.write("candidate.vcd", VCD);
    let valid = json!({
        "targets": files(&[&candidate]),
        "assertions":[{"id":"low","kind":"equals","signal":"top.clk","expected":"0","times":[5]}]
    });
    let mut invalid = valid.clone();
    invalid["max_counterexamples"] = json!(0);
    let decoded: Manifest = serde_json::from_value(invalid).unwrap();
    let mut mutated = manifest(&valid);
    mutated.max_counterexamples = 0;
    for report in [decoded.run(), mutated.run()] {
        assert!(!report.pass);
        assert_eq!(
            (
                report.total_traces,
                report.total_assertions,
                report.total_records
            ),
            (0, 0, 1)
        );
        let fault = faults(&report)[0];
        assert_eq!(fault.reason, Problem::InvalidManifest);
        assert!(fault.message.contains("max_counterexamples"));
    }
}

#[test]
fn delay_validates_programmatic_bounds_and_handles_the_largest_slice_limit() {
    let dir = TempDir::new();
    let raw = dir.write("step.raw", text(&STEP));
    let mut manifest = manifest(&json!({
        "targets": files(&[&raw]),
        "assertions": [{"id":"delay","kind":"delay","from":"v(in)","to":"v(out)",
            "from_threshold":0.5,"to_threshold":0.5,"max":0.0}]
    }));
    manifest.max_events = usize::MAX;
    let report = manifest.run();
    assert_eq!(report.failed, 1);
    assert!(!failures(&report)[0].truncated);

    for (field, bad_value) in [("max", f64::NAN), ("start", f64::INFINITY)] {
        let mut invalid = manifest.clone();
        let wavequery::assert::Check::Delay { max, start, .. } = &mut invalid.assertions[0].check
        else {
            unreachable!()
        };
        *if field == "max" { max } else { start } = Some(bad_value);
        let report = invalid.run();
        assert!(!report.pass);
        let fault = faults(&report)[0];
        assert_eq!(fault.reason, Problem::InvalidManifest);
        assert!(fault.message.contains(field));
    }
}

#[test]
fn an_explicitly_empty_diff_selection_is_invalid() {
    let value = json!({
        "targets": files(&["candidate.vcd"]),
        "assertions":[{"id":"golden","kind":"diff","reference":"ref.vcd","signals":[]}]
    });
    let error = Manifest::from_json(&value.to_string()).unwrap_err();
    assert!(error.to_string().contains("signals"));
}

#[test]
fn diff_limits_retain_one_record_and_count_all_intervals() {
    let dir = TempDir::new();
    let reference = dir.write("ref.vcd", VCD);
    let candidate = dir.write(
        "candidate.vcd",
        VCD.replace("#5 1!", "#5 0!").replace("#15 1!", "#15 0!"),
    );
    let compare = |candidate: &str, reference: &str, signals: Value| {
        run(&json!({
            "targets": files(&[candidate]), "max_counterexamples":1,
            "assertions":[{"id":"golden","kind":"diff","reference":reference,"signals":signals}]
        }))
    };
    let check = |report: Report, total| {
        assert!(!report.pass && report.truncated);
        assert_eq!(
            (report.failed, report.total_records, report.records.len()),
            (1, total, 1)
        );
    };
    check(compare(&candidate, &reference, json!(["top.clk"])), 2);

    let baseline = [
        (0., 0., 0.),
        (1., 0., 0.),
        (2., 0., 0.),
        (3., 0., 0.),
        (4., 0., 0.),
    ];
    let reference = dir.write("ref.raw", text(&baseline));
    let mut pulses = baseline;
    pulses[1] = (1., 1., 1.);
    pulses[3] = (3., 1., 1.);
    let candidate = dir.write("candidate.raw", text(&pulses));
    check(compare(&candidate, &reference, json!(["v(in)"])), 2);
    check(
        compare(&candidate, &reference, json!(["v(in)", "v(out)"])),
        4,
    );
}

#[test]
fn repeated_raw_diff_selectors_preserve_counts_and_signal_order() {
    let dir = TempDir::new();
    let reference = dir.write("ref.raw", text(&[(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)]));
    let candidate = dir.write("candidate.raw", text(&[(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)]));
    let compare = |signals: &[&str]| {
        run(&json!({
            "targets": files(&[&candidate]),
            "max_counterexamples": 2,
            "assertions":[{"id":"golden","kind":"diff","reference":reference,"signals":signals}]
        }))
    };
    let unique = compare(&["v(out)", "v(in)"]);
    let repeated = compare(&["v(out)", "v(out)", "v(in)"]);
    assert_eq!((repeated.failed, repeated.total_records), (1, 2));
    assert!(!repeated.truncated);
    assert_eq!(repeated, unique);
    let failures = failures(&repeated);
    assert_eq!(failures[0].signal.as_deref(), Some("v(out)"));
    assert_eq!(failures[1].signal.as_deref(), Some("v(in)"));
}

#[test]
fn a_mixed_timescale_diff_keeps_the_physical_interval_and_values() {
    let dir = TempDir::new();
    let trace = "$timescale 1ns $end\n$var wire 1 ! q $end\n$enddefinitions $end\n#0 0!\n";
    let reference = dir.write(
        "ref.vcd",
        format!("{trace}#5 1!\n#6 0!\n#15 1!\n#25 0!\n#40\n"),
    );
    let candidate = dir.write(
        "cand.vcd",
        format!("{}#2 0!\n#4\n", trace.replace("1ns", "10ns")),
    );
    let report = run(&json!({
        "targets": files(&[&candidate]),
        "assertions":[{"id":"golden","kind":"diff","reference":reference}]
    }));
    let json: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
    assert_eq!(report.total_records, 2);
    let first = &json["records"][0];
    assert_eq!(first["at"], json!({"fs":5_000_000}));
    assert_eq!(
        first["window"],
        json!({"start":{"fs":5_000_000},"end":{"fs":6_000_000}})
    );
    assert_eq!(
        (&first["expected"], &first["actual"]),
        (&json!("1"), &json!("0"))
    );
    assert_eq!(first["samples"], json!([]));
    assert_eq!(
        json["records"][1]["samples"],
        json!([{"at":{"fs":20_000_000},"signal":"q","value":"0"}])
    );
}

#[test]
fn a_complex_diff_reports_interpolated_values_between_candidate_samples() {
    let dir = TempDir::new();
    let ac = |count, points| {
        format!("Title: ac\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: {count}\nVariables:\n0 frequency frequency\n1 z voltage\nValues:\n{points}")
    };
    let reference = dir.write("ref.raw", ac(3, "0 1,0\n0,2\n1 2,0\n5,6\n2 3,0\n4,0\n"));
    let candidate = dir.write("candidate.raw", ac(2, "0 1,0\n0,2\n1 3,0\n4,0\n"));
    for (trace, oracle, expected, actual) in [
        (
            &candidate,
            &reference,
            Sample::Complex(5., 6.),
            Sample::Complex(2., 1.),
        ),
        (
            &reference,
            &candidate,
            Sample::Complex(2., 1.),
            Sample::Complex(5., 6.),
        ),
    ] {
        let report = run(&json!({
            "targets": files(&[trace]),
            "assertions":[{"id":"golden","kind":"diff","reference":oracle}]
        }));
        assert_eq!(report.total_records, 1);
        let failure = failures(&report)[0];
        assert_eq!(failure.at, Some(Time::Real(2.)));
        assert_eq!(
            (&failure.expected, &failure.actual),
            (&Some(expected), &Some(actual))
        );
    }
}

#[test]
fn bounds_parsed_from_json_text_keep_adjacent_floats_distinct() {
    // 0.9999999999999999 is the f64 just below 1.0; lossy JSON number parsing
    // would round the manifest bound up to 1.0.
    let below_one = 0.999_999_999_999_999_9_f64;
    assert!(below_one < 1.0);
    let dir = TempDir::new();
    let one = dir.write("one.raw", text(&[(0.0, 1.0, 1.0), (1e-6, 1.0, 1.0)]));
    let edge = dir.write(
        "edge.raw",
        text(&[(0.0, below_one, below_one), (1e-6, below_one, below_one)]),
    );
    let manifest = |signal_file: &str, bound: &str| {
        let targets = files(&[signal_file]);
        Manifest::from_json(&format!(
            r#"{{"targets":{targets},"assertions":[{{"id":"b","kind":"bounds","signal":"v(out)",{bound}}}]}}"#
        ))
        .expect("a valid manifest")
    };
    let above = manifest(&one, r#""max": 0.9999999999999999"#).run();
    assert!(!above.pass, "1.0 exceeds a maximum of 0.9999999999999999");
    assert_eq!(failures(&above)[0].reason, Violation::AboveMax);
    let at = manifest(&edge, r#""min": 0.9999999999999999"#).run();
    assert!(at.pass, "a value equal to the minimum must pass");
}

/// The verdicts of one maximum (or minimum) on `v(out)` over `window`, from
/// `bounds` and from `overshoot` against `target` with no tolerance.
fn edge_verdicts(
    points: &[(f64, f64)],
    window: (f64, f64),
    side: &str,
    bound: f64,
    target: f64,
) -> (usize, usize) {
    let dir = TempDir::new();
    let points: Vec<_> = points.iter().map(|&(t, v)| (t, 0.0, v)).collect();
    let raw = dir.write("edge.raw", text(&points));
    let excursion = if side == "max" {
        bound - target
    } else {
        target - bound
    };
    let (start, end) = window;
    let mut bounds =
        json!({"id":"bounds","kind":"bounds","signal":"v(out)","start":start,"end":end});
    bounds[side] = json!(bound);
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            bounds,
            {"id":"overshoot","kind":"overshoot","signal":"v(out)","target":target,"max":excursion,"start":start,"end":end}
        ]
    }));
    assert_eq!(report.errored, 0);
    (report.passed, report.failed)
}

#[test]
fn window_edges_give_one_verdict_with_or_without_a_sample_there() {
    let above_one = 1.0 + f64::EPSILON;
    let below_one = 1.0 - f64::EPSILON / 2.0;
    // out(t) = t, sampled only far away and also at the edge under test.
    let coarse: &[(f64, f64)] = &[(0.0, 0.0), (49.0, 49.0)];
    let fine: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 1.0), (49.0, 49.0)];
    for grid in [coarse, fine] {
        // The end of the window.
        for (bound, verdicts) in [(below_one, (0, 2)), (1.0, (2, 0))] {
            assert_eq!(edge_verdicts(grid, (0.0, 1.0), "max", bound, 0.0), verdicts);
        }
        // The start of the window.
        for (bound, verdicts) in [(above_one, (0, 2)), (1.0, (2, 0))] {
            assert_eq!(edge_verdicts(grid, (1.0, 2.0), "min", bound, 2.0), verdicts);
        }
    }
    // out(t) = t - 1 is exactly zero at the edge, so it is within a limit of 0.
    let coarse: &[(f64, f64)] = &[(0.0, -1.0), (5.0, 4.0)];
    let fine: &[(f64, f64)] = &[(0.0, -1.0), (1.0, 0.0), (5.0, 4.0)];
    for grid in [coarse, fine] {
        assert_eq!(edge_verdicts(grid, (0.0, 1.0), "max", 0.0, -1.0), (2, 0));
        assert_eq!(edge_verdicts(grid, (1.0, 2.0), "min", 0.0, 1.0), (2, 0));
    }
}

#[test]
fn window_edges_are_not_decided_on_a_value_rounded_onto_the_limit() {
    // Thirds have no `f64`: 4.0 / 3.0 lies below 4/3 and 5.0 / 3.0 above 5/3.
    let (low, high) = (4.0 / 3.0, 5.0 / 3.0);
    let rising: &[(f64, f64)] = &[(0.0, 1.0), (3.0, 2.0)];
    let falling: &[(f64, f64)] = &[(0.0, 2.0), (3.0, 1.0)];
    for (grid, window, side, bound, target) in [
        (rising, (0.0, 1.0), "max", low, 0.0),
        (falling, (2.0, 3.0), "max", low, 0.0),
        (falling, (0.0, 1.0), "min", high, 2.0),
        (rising, (2.0, 3.0), "min", high, 2.0),
    ] {
        assert_eq!(
            edge_verdicts(grid, window, side, bound, target),
            (0, 2),
            "{side} over {window:?}"
        );
        // The neighbouring `f64` really does hold: no tolerance is applied.
        let outward = if side == "max" {
            f64::from_bits(bound.to_bits() + 1)
        } else {
            f64::from_bits(bound.to_bits() - 1)
        };
        assert_eq!(
            edge_verdicts(grid, window, side, outward, target),
            (2, 0),
            "{side} over {window:?}"
        );
    }
}

#[test]
fn a_point_window_between_samples_is_decided_exactly() {
    let dir = TempDir::new();
    // out(1) = 4/3 on one trace and -4/3 on its mirror.
    for (name, sign) in [("up.raw", 1.0), ("down.raw", -1.0)] {
        let raw = dir.write(name, text(&[(0.0, 0.0, sign), (3.0, 0.0, 2.0 * sign)]));
        let mean = if sign > 0.0 {
            json!({"max": 4.0 / 3.0})
        } else {
            json!({"min": -4.0 / 3.0})
        };
        let mut mean_check =
            json!({"id":"mean","kind":"mean","signal":"v(out)","start":1.0,"end":1.0});
        for (key, value) in mean.as_object().unwrap() {
            mean_check[key] = value.clone();
        }
        let report = run(&json!({
            "targets": files(&[&raw]),
            "assertions": [
                mean_check,
                {"id":"rms","kind":"rms","signal":"v(out)","max":4.0 / 3.0,"start":1.0,"end":1.0}
            ]
        }));
        assert_eq!(
            (report.passed, report.failed, report.errored),
            (0, 2, 0),
            "{name}"
        );
    }
}

/// One sample of an AC plot: the frequency, `v(out)` and `v(in)`.
type AcPoint = (f64, (f64, f64), (f64, f64));

/// An AC plot of `v(out)` and `v(in)`, one line per point.
fn ac_text(points: &[AcPoint]) -> String {
    let mut text = format!(
        "Title: synthetic ac\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 3\nNo. Points: {}\nVariables:\n0 frequency frequency\n1 v(out) voltage\n2 v(in) voltage\nValues:\n",
        points.len()
    );
    for (index, (at, out, input)) in points.iter().enumerate() {
        text.push_str(&format!(
            "{index} {at},0\n\t{},{}\n\t{},{}\n",
            out.0, out.1, input.0, input.1
        ));
    }
    text
}

/// `per_decade` samples per decade from `low` to `high` Hz of `response`,
/// with `v(in)` unity throughout.
fn unity_input(
    low: f64,
    high: f64,
    per_decade: usize,
    response: impl Fn(f64) -> (f64, f64),
) -> Vec<AcPoint> {
    let count = ((high / low).log10() * per_decade as f64).round() as usize;
    (0..=count)
        .map(|i| {
            let at = low * (high / low).powf(i as f64 / count as f64);
            (at, response(at), (1.0, 0.0))
        })
        .collect()
}

/// A loop gain measured around a break: `-1000 / ((1 + jf/1k)(1 + jf/10M))`.
fn measured_loop(f: f64) -> (f64, f64) {
    let (a, b) = (f / 1e3, f / 1e7);
    let denominator = (1.0 - a * b).powi(2) + (a + b).powi(2);
    (
        -1000.0 * (1.0 - a * b) / denominator,
        1000.0 * (a + b) / denominator,
    )
}

/// A band-pass with unity peak at 10 kHz and Q = 10.
fn resonant(f: f64) -> (f64, f64) {
    let (u, q) = (f / 1e4, 10.0);
    let denominator = (1.0 - u * u).powi(2) + (u / q).powi(2);
    (
        (u / q).powi(2) / denominator,
        (u / q) * (1.0 - u * u) / denominator,
    )
}

/// The poles of [`three_pole_loop`], in Hz.
const POLES: [f64; 3] = [1e3, 1e6, 1e7];

/// A loop gain measured around a break with three poles and a DC gain of
/// 1000: `-1000 / Π(1 + jf/pole)` over [`POLES`].
fn three_pole_loop(f: f64) -> (f64, f64) {
    let (mut re, mut im) = (1.0, 0.0);
    for pole in POLES {
        let (next_re, next_im) = (re - im * f / pole, im + re * f / pole);
        re = next_re;
        im = next_im;
    }
    let norm = re * re + im * im;
    (-1000.0 * re / norm, 1000.0 * im / norm)
}

/// The margins of [`three_pole_loop`] in closed form: the unity-gain
/// frequency in Hz, the phase margin in degrees, the phase crossover in Hz
/// and the gain margin in dB.
fn three_pole_margins() -> (f64, f64, f64, f64) {
    let [a, b, c] = POLES;
    // The denominator's imaginary part, (1/a + 1/b + 1/c)·f − f³/(abc),
    // vanishes at f² = ab + ac + bc; its real part there is 1 − (ab + ac +
    // bc)(a + b + c)/(abc), and the gain margin is that over the DC gain.
    let sum = a * b + a * c + b * c;
    let crossover = sum.sqrt();
    let gain_margin = 20.0 * ((1.0 - sum * (a + b + c) / (a * b * c)).abs() / 1000.0).log10();
    // The denominator's magnitude squared is Π(1 + (f/pole)²).
    let magnitude = |f: f64| {
        POLES
            .iter()
            .map(|pole| 1.0 + (f / pole).powi(2))
            .product::<f64>()
    };
    let (mut low, mut high) = (a, 1e9);
    while high / low > 1.0 + 1e-12 {
        let mid = (low * high).sqrt();
        if magnitude(mid) > 1e6 {
            high = mid;
        } else {
            low = mid;
        }
    }
    let unity = (low * high).sqrt();
    let lag: f64 = POLES.iter().map(|pole| (unity / pole).atan()).sum();
    (unity, 180.0 - lag.to_degrees(), crossover, gain_margin)
}

fn values(failure: &Failure) -> (f64, f64, f64) {
    (
        at(failure),
        real(failure.expected.clone()),
        real(failure.actual.clone()),
    )
}

#[test]
fn frequency_checks_pass_fail_and_report_what_the_sweep_lacks() {
    let dir = TempDir::new();
    let points = unity_input(1e5, 1e8, 100, measured_loop);
    let raw = dir.write("loop.raw", ac_text(&points));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "dc", "kind": "gain", "signal": "v(out)", "min": 19.9, "max": 20.1 },
            { "id": "unity", "kind": "gain", "signal": "v(out)", "at": 1e6, "min": -0.1, "max": 0.0 },
            { "id": "quiet", "kind": "gain", "signal": "v(out)", "at": 1e6, "max": -0.1 },
            { "id": "room", "kind": "phase_margin", "signal": "v(out)", "min": 80.0 },
            { "id": "tight", "kind": "phase_margin", "signal": "v(out)", "min": 89.0 },
            { "id": "textbook", "kind": "phase_margin", "signal": "v(out)", "loop_gain": "direct", "min": 45.0 },
            { "id": "band", "kind": "bandwidth", "signal": "v(out)", "min": 1.0 }
        ]
    }));
    assert_eq!(
        (
            report.total_traces,
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (1, 7, 3, 3, 1, 4)
    );
    assert!(!report.pass && report.unchecked());
    let failures = failures(&report);
    let names: Vec<(&str, Violation)> = failures
        .iter()
        .map(|f| (f.assertion.as_str(), f.reason))
        .collect();
    assert_eq!(
        names,
        [
            ("quiet", Violation::AboveMax),
            ("tight", Violation::BelowMin),
            ("textbook", Violation::BelowMin)
        ]
    );

    // The measures are those of `wavequery::ac` on the same samples.
    let frequency: Vec<f64> = points.iter().map(|p| p.0).collect();
    let signal: Vec<wavequery::spice_raw::Complex> = points
        .iter()
        .map(|p| wavequery::spice_raw::Complex::new(p.1 .0, p.1 .1))
        .collect();
    let response = wavequery::ac::Response::new(&frequency, &signal, None).unwrap();
    let unity = response.gain(Some(1e6)).unwrap();
    assert_eq!(values(failures[0]), (1e6, -0.1, unity.db));
    assert!(failures[0].window.is_some());
    let margin = response
        .phase_margin(wavequery::ac::LoopGain::Inverted)
        .unwrap();
    assert_eq!(
        values(failures[1]),
        (
            response
                .unity_frequency(wavequery::ac::LoopGain::Inverted)
                .unwrap(),
            89.0,
            margin
        )
    );
    // Within `h²/8·183/π` of the closed form at 100 points per decade.
    assert!((margin - 84.374_630_824_961_46).abs() < 1e-3, "{margin}");
    assert_eq!(
        values(failures[2]).2,
        response
            .phase_margin(wavequery::ac::LoopGain::Direct)
            .unwrap()
    );
    // The counterexample shows the samples on both sides of the crossing,
    // as the complex samples they are.
    let (window, samples) = (failures[1].window.unwrap(), slice(failures[1]));
    let (Time::Real(low), Time::Real(high)) = (window.start, window.end) else {
        panic!("a rawfile window")
    };
    let unity_at = values(failures[1]).0;
    assert!(
        low < unity_at && unity_at <= high,
        "{low} {unity_at} {high}"
    );
    assert_eq!(samples.len(), 2);
    assert!(matches!(samples[0].2, Sample::Complex(..)));
    assert_eq!(samples[0].1, "v(out)");
    assert_eq!(failures[1].signal.as_deref(), Some("v(out)"));

    // What the sweep does not hold is an error with a typed reason.
    let faults = faults(&report);
    assert_eq!(
        (
            faults.len(),
            faults[0].assertion.as_deref(),
            faults[0].reason,
            faults[0].signal.as_deref()
        ),
        (1, Some("band"), Problem::Unavailable, Some("v(out)"))
    );
    assert!(
        faults[0].message.contains("half-power edge below the peak"),
        "{}",
        faults[0].message
    );
}

#[test]
fn frequency_checks_divide_by_the_reference() {
    let dir = TempDir::new();
    // `v(out)` is a resonant response behind an RC reference that is half
    // a unit at 30 degrees: alone its peak is not at 10 kHz, divided by
    // `v(in)` it is the resonance.
    let reference = |f: f64| {
        let (re, im) = (
            0.5 * 30f64.to_radians().cos(),
            0.5 * 30f64.to_radians().sin(),
        );
        let (d, i) = (1.0, f / 1e3);
        let denominator = d * d + i * i;
        (
            (re * d + im * i) / denominator,
            (im * d - re * i) / denominator,
        )
    };
    let product = |f: f64| {
        let (h, r) = (resonant(f), reference(f));
        (h.0 * r.0 - h.1 * r.1, h.0 * r.1 + h.1 * r.0)
    };
    let count = 400;
    let points: Vec<_> = (0..=count)
        .map(|i| {
            let at = 1e3 * 100f64.powf(i as f64 / count as f64);
            (at, product(at), reference(at))
        })
        .collect();
    let raw = dir.write("resonant.raw", ac_text(&points));
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "band", "kind": "bandwidth", "signal": "v(out)", "reference": "v(in)", "min": 990.0, "max": 1002.0 },
            { "id": "peak", "kind": "gain", "signal": "v(out)", "reference": "v(in)", "at": 1e4, "min": -0.01, "max": 0.01 },
            // Alone, the reference's fall widens the band past 1002 Hz.
            { "id": "alone", "kind": "bandwidth", "signal": "v(out)", "min": 990.0, "max": 1002.0 }
        ]
    }));
    assert_eq!(
        (report.passed, report.failed, report.errored),
        (2, 1, 0),
        "{:?}",
        report.records
    );
    let failures = failures(&report);
    assert_eq!(
        (
            failures[0].assertion.as_str(),
            failures[0].reason,
            failures[0].signal.as_deref()
        ),
        ("alone", Violation::AboveMax, Some("v(out)"))
    );
    let alone = real(failures[0].actual.clone());
    assert!((alone - 1004.81).abs() < 0.1, "{alone}");
}

#[test]
fn frequency_checks_report_what_they_cannot_measure() {
    let dir = TempDir::new();
    let points = unity_input(1e5, 1e8, 20, measured_loop);
    let mut zeroed = points.clone();
    zeroed[1].2 = (0.0, 0.0);
    let loop_raw = dir.write("loop.raw", ac_text(&points));
    let zero = dir.write("zero.raw", ac_text(&zeroed));
    let empty = dir.write("empty.raw", ac_text(&[]));
    let short = dir.write("ac_ascii.raw", include_str!("fixtures/ac_ascii.raw"));
    let transient = dir.write("step.raw", text(&STEP));
    let vcd = dir.write("ok.vcd", VCD);
    let report = run(&json!({
        "targets": files(&[&loop_raw, &zero, &empty, &short, &transient, &vcd]),
        "assertions": [
            { "id": "far", "kind": "gain", "signal": "v(out)", "at": 2e8, "max": 0.0 },
            { "id": "zero", "kind": "gain", "signal": "v(out)", "reference": "v(in)", "max": 0.0 },
            { "id": "missing", "kind": "gain", "signal": "v(fb)", "max": 0.0 },
            { "id": "edge", "kind": "bandwidth", "signal": "v(out)", "min": 0.0 },
            { "id": "pm", "kind": "phase_margin", "signal": "v(out)", "min": 0.0 }
        ]
    }));
    let found = faults(&report);
    let seen: Vec<(&str, &str, Problem, &str)> = found
        .iter()
        .map(|f| {
            (
                file(f.trace_path.as_deref()),
                f.assertion.as_deref().unwrap_or(""),
                f.reason,
                f.message.as_str(),
            )
        })
        .collect();
    for (trace, id, reason, needle) in [
        (
            "loop.raw",
            "far",
            Problem::Unavailable,
            "at 200000000 Hz is outside",
        ),
        (
            "loop.raw",
            "edge",
            Problem::Unavailable,
            "starts above the level",
        ),
        (
            "zero.raw",
            "zero",
            Problem::InvalidWaveform,
            "the reference at sample 1 is zero",
        ),
        ("empty.raw", "far", Problem::NoSamples, "has no samples"),
        (
            "ac_ascii.raw",
            "edge",
            Problem::Unavailable,
            "starts above the level",
        ),
        (
            "ac_ascii.raw",
            "pm",
            Problem::Unavailable,
            "crossing of 0 dB",
        ),
        ("step.raw", "far", Problem::Unsupported, "scales by `time`"),
        ("ok.vcd", "far", Problem::Unsupported, "is a VCD trace"),
    ] {
        assert!(
            seen.iter()
                .any(|(t, i, r, m)| *t == trace && *i == id && *r == reason && m.contains(needle)),
            "{trace} {id} {reason:?} {needle:?} in {seen:?}"
        );
    }
    let unknown: Vec<_> = found
        .iter()
        .filter(|f| f.reason == Problem::UnknownSignal)
        .collect();
    // On the transient plot and the VCD the check is unsupported before any
    // lookup, so only the four AC plots name the missing variable.
    assert_eq!(
        (
            unknown.len(),
            unknown[0].assertion.as_deref(),
            unknown[0].signal.as_deref()
        ),
        (4, Some("missing"), Some("v(fb)"))
    );
    assert!(report.unchecked());
    // A plot selector applies as to every check.
    let report = run(&json!({
        "targets": files(&[&loop_raw]),
        "assertions": [
            { "id": "here", "kind": "gain", "signal": "v(out)", "plot": 0, "min": 19.0 },
            { "id": "there", "kind": "gain", "signal": "v(out)", "plot": 1, "min": 19.0 }
        ]
    }));
    assert_eq!((report.passed, report.errored), (1, 1));
    assert_eq!(faults(&report)[0].reason, Problem::UnknownPlot);
}

#[test]
fn frequency_checks_hold_at_the_limits_of_a_sweep() {
    let dir = TempDir::new();
    let unit = (1.0, 0.0);
    let single = dir.write("single.raw", ac_text(&[(1.0, unit, unit)]));
    let wide = dir.write(
        "wide.raw",
        ac_text(&[(1e-200, (0.1, 0.0), unit), (1e200, (10.0, 0.0), unit)]),
    );
    let fall = dir.write(
        "fall.raw",
        ac_text(&[
            (1.0, (2.0, 0.0), unit),
            (2.0, (1.0, 0.0), unit),
            (4.0, (0.5, 0.0), unit),
        ]),
    );

    // A failing bound on one sample shows that sample alone.
    let report = run(&json!({
        "targets": files(&[&single]),
        "assertions": [{ "id": "one", "kind": "gain", "signal": "v(out)", "min": 1.0 }]
    }));
    let found = failures(&report);
    assert_eq!((report.failed, report.errored), (1, 0));
    assert_eq!(values(found[0]), (1.0, 1.0, 0.0));
    assert_eq!(
        found[0].window,
        Some(Window {
            start: Time::Real(1.0),
            end: Time::Real(1.0)
        })
    );
    assert_eq!(slice(found[0]).len(), 1);

    // A sweep wider than the float range still measures, and violates.
    let report = run(&json!({
        "targets": files(&[&wide]),
        "assertions": [{ "id": "far", "kind": "gain", "signal": "v(out)", "at": 1e180, "min": 100.0 }]
    }));
    assert_eq!((report.passed, report.failed), (0, 1));
    let (_, _, actual) = values(failures(&report)[0]);
    assert!((actual - 18.0).abs() < 1e-9, "{actual}");

    // A fall exactly on a sample shows the segment it falls through.
    let report = run(&json!({
        "targets": files(&[&fall]),
        "assertions": [{ "id": "pm", "kind": "phase_margin", "signal": "v(out)", "min": 1.0 }]
    }));
    let found = failures(&report);
    assert_eq!(values(found[0]).0, 2.0);
    assert_eq!(
        found[0].window,
        Some(Window {
            start: Time::Real(2.0),
            end: Time::Real(4.0)
        })
    );
}

#[test]
fn gain_margin_and_unity_frequency_checks_bound_the_margins_of_a_three_pole_loop() {
    let dir = TempDir::new();
    let points = unity_input(1e2, 1e9, 100, three_pole_loop);
    let raw = dir.write("loop.raw", ac_text(&points));
    let (unity, _, crossover, gain_margin) = three_pole_margins();
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "room", "kind": "gain_margin", "signal": "v(out)", "min": gain_margin - 1.0 },
            { "id": "tight", "kind": "gain_margin", "signal": "v(out)", "min": gain_margin + 1.0 },
            { "id": "cap", "kind": "gain_margin", "signal": "v(out)", "max": gain_margin - 1.0 },
            { "id": "speed", "kind": "unity_frequency", "signal": "v(out)", "min": unity * 0.99, "max": unity * 1.01 },
            { "id": "slow", "kind": "unity_frequency", "signal": "v(out)", "min": unity * 1.01 },
            { "id": "fast", "kind": "unity_frequency", "signal": "v(out)", "max": unity * 0.99 }
        ]
    }));
    assert_eq!(
        (
            report.total_assertions,
            report.passed,
            report.failed,
            report.errored
        ),
        (6, 2, 4, 0)
    );
    assert!(!report.pass);
    let failures = failures(&report);
    let names: Vec<(&str, Violation)> = failures
        .iter()
        .map(|f| (f.assertion.as_str(), f.reason))
        .collect();
    assert_eq!(
        names,
        [
            ("tight", Violation::BelowMin),
            ("cap", Violation::AboveMax),
            ("slow", Violation::BelowMin),
            ("fast", Violation::AboveMax)
        ]
    );

    // The measures are those of `wavequery::ac` on the same samples, and
    // within the interpolation of 100 points per decade of the closed forms.
    let frequency: Vec<f64> = points.iter().map(|p| p.0).collect();
    let signal: Vec<wavequery::spice_raw::Complex> = points
        .iter()
        .map(|p| wavequery::spice_raw::Complex::new(p.1 .0, p.1 .1))
        .collect();
    let response = wavequery::ac::Response::new(&frequency, &signal, None).unwrap();
    let inverted = wavequery::ac::LoopGain::Inverted;
    let phase = response.phase_crossover(inverted).unwrap();
    let crossing = response.unity_crossings(inverted).next().unwrap();
    assert_eq!(
        values(failures[0]),
        (phase.at, gain_margin + 1.0, phase.gain_margin_db)
    );
    assert_eq!(
        values(failures[1]).2,
        response.gain_margin(inverted).unwrap()
    );
    assert_eq!(
        values(failures[2]),
        (crossing.at, unity * 1.01, crossing.at)
    );
    assert_eq!(
        values(failures[3]).0,
        response.unity_frequency(inverted).unwrap()
    );
    for (measured, expected) in [(phase.at, crossover), (crossing.at, unity)] {
        assert!(
            (measured / expected - 1.0).abs() < 1e-3,
            "{measured} vs {expected}"
        );
    }
    assert!(
        (phase.gain_margin_db - gain_margin).abs() < 0.01,
        "{}",
        phase.gain_margin_db
    );
    // Each record shows the two samples its crossing lies between, as
    // complex samples of the signal.
    for failure in failures {
        let at = at(failure);
        let window = failure.window.unwrap();
        let (Time::Real(low), Time::Real(high)) = (window.start, window.end) else {
            panic!("a rawfile window")
        };
        assert!(low < at && at < high, "{low} {at} {high}");
        let samples = slice(failure);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].0, Time::Real(low));
        assert_eq!(samples[1].0, Time::Real(high));
        assert!(matches!(samples[0].2, Sample::Complex(..)));
        assert_eq!(failure.signal.as_deref(), Some("v(out)"));
    }

    // The textbook convention reads the same margins off the loop gain with
    // the inversion removed, behind a reference that divides out, and the
    // unity-gain frequency does not depend on the convention.
    let stimulus = |f: f64| {
        let (d, i) = (1.0, f / 1e3);
        (d / (d * d + i * i), -i / (d * d + i * i))
    };
    let textbook: Vec<AcPoint> = points
        .iter()
        .map(|p| {
            let (tr, ti) = (-p.1 .0, -p.1 .1);
            let (rr, ri) = stimulus(p.0);
            (p.0, (tr * rr - ti * ri, tr * ri + ti * rr), (rr, ri))
        })
        .collect();
    let textbook = dir.write("textbook.raw", ac_text(&textbook));
    let report = run(&json!({
        "targets": files(&[&textbook]),
        "assertions": [
            { "id": "gm", "kind": "gain_margin", "signal": "v(out)", "reference": "v(in)", "loop_gain": "direct", "min": gain_margin - 0.01, "max": gain_margin + 0.01 },
            { "id": "fu", "kind": "unity_frequency", "signal": "v(out)", "reference": "v(in)", "loop_gain": "direct", "min": unity * 0.999, "max": unity * 1.001 },
            { "id": "inverted", "kind": "unity_frequency", "signal": "v(out)", "reference": "v(in)", "min": unity * 0.999, "max": unity * 1.001 }
        ]
    }));
    assert_eq!(
        (report.passed, report.failed, report.errored),
        (3, 0, 0),
        "{:?}",
        report.records
    );
}

#[test]
fn a_gain_margin_without_a_phase_crossover_errors_and_never_passes() {
    let dir = TempDir::new();
    // The two-pole loop lags towards 180° without reaching it: it has a
    // unity-gain crossing but no phase crossover, and swept from above its
    // unity-gain frequency it crosses 0 dB neither.
    let points = unity_input(1e5, 1e8, 20, measured_loop);
    let loop_raw = dir.write("loop.raw", ac_text(&points));
    let high = dir.write(
        "high.raw",
        ac_text(&unity_input(2e6, 1e8, 20, measured_loop)),
    );
    let report = run(&json!({
        "targets": files(&[&loop_raw, &high]),
        "assertions": [
            { "id": "any", "kind": "gain_margin", "signal": "v(out)", "min": -1e9, "max": 1e9 },
            { "id": "least", "kind": "gain_margin", "signal": "v(out)", "min": 0.0 },
            { "id": "speed", "kind": "unity_frequency", "signal": "v(out)", "min": 1.0 }
        ]
    }));
    assert_eq!(
        (report.passed, report.failed, report.errored),
        (1, 0, 5),
        "{:?}",
        report.records
    );
    assert!(!report.pass && report.unchecked());
    let seen: Vec<(&str, &str, Problem, &str)> = faults(&report)
        .iter()
        .map(|f| {
            (
                file(f.trace_path.as_deref()),
                f.assertion.as_deref().unwrap_or(""),
                f.reason,
                f.message.as_str(),
            )
        })
        .collect();
    for (trace, id, needle) in [
        ("loop.raw", "any", "crossing of the critical phase"),
        ("loop.raw", "least", "crossing of the critical phase"),
        ("high.raw", "any", "crossing of the critical phase"),
        ("high.raw", "least", "crossing of the critical phase"),
        ("high.raw", "speed", "crossing of 0 dB"),
    ] {
        assert!(
            seen.iter().any(|(t, i, r, m)| *t == trace
                && *i == id
                && *r == Problem::Unavailable
                && m.contains(needle)),
            "{trace} {id} {needle:?} in {seen:?}"
        );
    }
    // The reasons are those `wavequery::ac` reports for the same sweeps.
    let inverted = wavequery::ac::LoopGain::Inverted;
    let below = unity_input(2e6, 1e8, 20, measured_loop);
    let samples = |points: &[AcPoint]| {
        let frequency: Vec<f64> = points.iter().map(|p| p.0).collect();
        let signal: Vec<wavequery::spice_raw::Complex> = points
            .iter()
            .map(|p| wavequery::spice_raw::Complex::new(p.1 .0, p.1 .1))
            .collect();
        (frequency, signal)
    };
    let (loop_frequency, loop_signal) = samples(&points);
    let (high_frequency, high_signal) = samples(&below);
    let (looped, swept_high) = (
        wavequery::ac::Response::new(&loop_frequency, &loop_signal, None).unwrap(),
        wavequery::ac::Response::new(&high_frequency, &high_signal, None).unwrap(),
    );
    assert_eq!(
        looped.phase_crossover(inverted).unwrap_err(),
        wavequery::ac::Reason::NoPhaseCrossover
    );
    assert!(looped.unity_frequency(inverted).is_ok());
    assert_eq!(
        swept_high.unity_frequency(inverted).unwrap_err(),
        wavequery::ac::Reason::NoUnityCrossing
    );
}

#[test]
fn gain_margin_and_unity_frequency_checks_report_unreadable_traces_as_the_other_frequency_checks_do(
) {
    let dir = TempDir::new();
    let vcd = dir.write("t.vcd", timing_vcd(NS));
    let fst = dir.write("t.fst", timing_fst());
    let transient = dir.write("step.raw", text(&STEP));
    let corner = dir.write("ac_ascii.raw", include_str!("fixtures/ac_ascii.raw"));
    for path in [&vcd, &fst, &transient, &corner] {
        let fault = |kind: &str| {
            let report = run(&json!({
                "targets": files(&[path.as_str()]),
                "assertions": [{ "id": "c", "kind": kind, "signal": "v(out)", "min": 0.0 }]
            }));
            assert_eq!(
                (report.passed, report.failed, report.errored),
                (0, 0, 1),
                "{} {kind}",
                file(Some(path))
            );
            let fault = faults(&report)[0];
            (fault.reason, fault.message.clone(), fault.signal.clone())
        };
        let (reason, message, signal) = fault("phase_margin");
        assert_eq!(signal.as_deref(), Some("v(out)"));
        for kind in ["unity_frequency", "gain_margin"] {
            let (found, text, _) = fault(kind);
            assert_eq!(found, reason, "{} {kind}", file(Some(path)));
            if file(Some(path)) == "ac_ascii.raw" && kind == "gain_margin" {
                assert!(text.contains("crossing of the critical phase"), "{text}");
            } else {
                assert_eq!(text, message.replace("phase_margin", kind));
            }
        }
    }
}

// ---- Pairs: a check on the difference or the mean of two variables ----

/// A plot holding `v(outp)` and `v(outn)`, with their difference and mean as
/// stored variables: `2, 3, -3, 0, 0, 2, 2` and `2, 3.5, 5.5, 1, 0.5, 1.5, 1.5`
/// from 0 to 6.
fn pair_raw(dir: &TempDir) -> String {
    let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let outp = [3.0, 5.0, 4.0, 1.0, 0.5, 2.5, 2.5];
    let outn = [1.0, 2.0, 7.0, 1.0, 0.5, 0.5, 0.5];
    let mut text = String::from(
        "Title: synthetic pair\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 5\nNo. Points: 7\nVariables:\n0 time time\n1 v(outp) voltage\n2 v(outn) voltage\n3 v(diff) voltage\n4 v(mean) voltage\nValues:\n",
    );
    for index in 0..time.len() {
        text.push_str(&format!(
            "{index}\t{}\n\t{}\n\t{}\n\t{}\n\t{}\n",
            time[index],
            outp[index],
            outn[index],
            outp[index] - outn[index],
            (outp[index] + outn[index]) / 2.0
        ));
    }
    dir.write("pair.raw", text)
}

/// `(expected, actual, at)` of every failure, in record order.
fn measures(report: &Report) -> Vec<(f64, f64, Option<f64>)> {
    failures(report)
        .into_iter()
        .map(|failure| {
            let at = match failure.at {
                Some(Time::Real(at)) => Some(at),
                None => None,
                other => panic!("not a rawfile coordinate: {other:?}"),
            };
            // A crossing count is a number too.
            let number = |sample: &Option<Sample>| match sample {
                Some(Sample::Real(value)) => *value,
                Some(Sample::Count(count)) => *count as f64,
                other => panic!("not a number: {other:?}"),
            };
            (number(&failure.expected), number(&failure.actual), at)
        })
        .collect()
}

#[test]
fn every_analog_check_measures_a_pair_and_names_both_signals_on_failure() {
    let dir = TempDir::new();
    let raw = pair_raw(&dir);
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "diff_inside", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "min": -3.0, "max": 3.0 },
            { "id": "diff_too_high", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "max": 2.5 },
            { "id": "mean_inside", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "combine": "mean", "min": 0.5, "max": 5.5 },
            { "id": "mean_too_low", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "combine": "mean", "min": 0.75 },
            { "id": "ring_held", "kind": "overshoot", "signal": "v(outp)", "with": "v(outn)", "target": 1.5, "tolerance": 0.25, "max": 0.25, "start": 4.5 },
            { "id": "ring_over", "kind": "overshoot", "signal": "v(outp)", "with": "v(outn)", "target": 1.5, "tolerance": 0.25, "max": 0.2, "start": 4.5 },
            { "id": "settles", "kind": "settling", "signal": "v(outp)", "with": "v(outn)", "target": 2.0, "tolerance": 0.25, "max_settle_time": 2.0, "start": 3.0 },
            { "id": "late", "kind": "settling", "signal": "v(outp)", "with": "v(outn)", "target": 2.0, "tolerance": 0.25, "max_settle_time": 1.5, "start": 3.0 },
            { "id": "two_edges", "kind": "crossings", "signal": "v(outp)", "with": "v(outn)", "threshold": 1.0, "min_count": 2, "max_count": 2 },
            { "id": "one_edge", "kind": "crossings", "signal": "v(outp)", "with": "v(outn)", "threshold": 1.0, "max_count": 1 },
            { "id": "mean_ok", "kind": "mean", "signal": "v(outp)", "with": "v(outn)", "min": 0.6, "max": 0.7 },
            { "id": "mean_low", "kind": "mean", "signal": "v(outp)", "with": "v(outn)", "min": 0.7 },
            { "id": "rms_ok", "kind": "rms", "signal": "v(outp)", "with": "v(outn)", "min": 1.7, "max": 1.73 },
            { "id": "rms_high", "kind": "rms", "signal": "v(outp)", "with": "v(outn)", "max": 1.7 },
            { "id": "delay_ok", "kind": "delay", "from": "v(outp)", "from_with": "v(outn)", "from_threshold": 1.0, "to": "v(outp)", "to_with": "v(outn)", "to_combine": "mean", "to_threshold": 1.25, "max": 0.3 },
            { "id": "delay_long", "kind": "delay", "from": "v(outp)", "from_with": "v(outn)", "from_threshold": 1.0, "to": "v(outp)", "to_with": "v(outn)", "to_combine": "mean", "to_threshold": 1.25, "max": 0.2 },
            { "id": "same_as_stored", "kind": "bounds", "signal": "v(diff)", "min": -3.0, "max": 3.0 }
        ]
    }));
    assert_eq!(
        (
            report.pass,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (false, 9, 8, 0, 8)
    );
    let found = failures(&report);
    let ids: Vec<&str> = found.iter().map(|f| f.assertion.as_str()).collect();
    assert_eq!(
        ids,
        [
            "diff_too_high",
            "mean_too_low",
            "ring_over",
            "late",
            "one_edge",
            "mean_low",
            "rms_high",
            "delay_long"
        ]
    );
    for failure in &found {
        assert_eq!(failure.signal.as_deref(), Some("v(outp)"));
        assert_eq!(failure.with.as_deref(), Some("v(outn)"));
        assert_eq!(
            failure.combine,
            Some(if failure.assertion == "mean_too_low" {
                Combine::Mean
            } else {
                Combine::Difference
            }),
            "{}",
            failure.assertion
        );
        assert!(
            failure
                .samples
                .iter()
                .all(|event| { event.signal == "v(outp)" || event.signal == "v(outn)" }),
            "{}",
            failure.assertion
        );
    }
    let reasons: Vec<Violation> = found.iter().map(|f| f.reason).collect();
    assert_eq!(
        reasons,
        [
            Violation::AboveMax,
            Violation::BelowMin,
            Violation::AboveMax,
            Violation::LateSettle,
            Violation::TooManyCrossings,
            Violation::BelowMin,
            Violation::AboveMax,
            Violation::AboveMax
        ]
    );
    // The window statistics are rounded to the last bit; the rest is exact.
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs().max(1.0);
    for ((found, actual, at), (expected, measure, at_expected)) in
        measures(&report).into_iter().zip([
            (2.5, 3.0, Some(1.0)),
            (0.75, 0.5, Some(4.0)),
            (0.2, 0.25, Some(5.0)),
            (1.5, 1.875, Some(4.875)),
            (1.0, 2.0, Some(4.5)),
            (0.7, 2.0 / 3.0, None),
            (1.7, (53.0_f64 / 18.0).sqrt(), None),
            (0.2, 0.25, Some(4.5)),
        ])
    {
        assert!(near(found, expected) && near(actual, measure) && at == at_expected);
    }
    // The sample around a counterexample lists both operands at each time,
    // and the interpolated event at `at`.
    let edge = &found[4];
    assert_eq!(
        slice(edge),
        vec![
            (Time::Real(4.0), "v(outp)", Sample::Real(0.5)),
            (Time::Real(4.0), "v(outn)", Sample::Real(0.5)),
            (Time::Real(4.5), "v(outp)", Sample::Real(1.5)),
            (Time::Real(4.5), "v(outn)", Sample::Real(0.5)),
            (Time::Real(5.0), "v(outp)", Sample::Real(2.5)),
            (Time::Real(5.0), "v(outn)", Sample::Real(0.5))
        ]
    );
    assert_eq!(
        edge.window,
        Some(Window {
            start: Time::Real(4.0),
            end: Time::Real(5.0)
        })
    );
    assert!(!edge.truncated);
    // A record spells the pair the way the manifest did.
    let text = serde_json::to_string(edge).unwrap();
    assert!(
        text.contains(r#""signal":"v(outp)","with":"v(outn)","combine":"difference","reason":"too_many_crossings""#),
        "{text}"
    );
    let without = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "stored", "kind": "bounds", "signal": "v(diff)", "max": 2.5 }
        ]
    }));
    let text = serde_json::to_string(&failures(&without)[0]).unwrap();
    assert!(
        !text.contains("with") && !text.contains("combine"),
        "{text}"
    );
}

#[test]
fn a_pair_reports_what_it_cannot_measure() {
    let dir = TempDir::new();
    let raw = pair_raw(&dir);
    // Beside the generated file, under a name that sorts before it.
    let ac = dir.write("ac.raw", include_str!("fixtures/ac_ascii.raw"));
    let report = run(&json!({
        "targets": files(&[&raw, &ac]),
        "assertions": [
            { "id": "missing", "kind": "bounds", "signal": "v(outp)", "with": "v(nothing)", "max": 1.0 },
            { "id": "complex", "kind": "bounds", "signal": "v(out)", "with": "v(in)", "max": 1.0 },
            { "id": "outside", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "max": 1.0, "end": 7.0 },
            { "id": "fine", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "max": 3.0 }
        ]
    }));
    // Records come in trace path order: the complex plot first. Every check
    // on it is refused, pair or not; on
    // the real plot `v(out)` is simply unknown.
    assert_eq!(
        (
            report.pass,
            report.passed,
            report.failed,
            report.errored,
            report.total_records
        ),
        (false, 1, 0, 7, 7)
    );
    let faults = faults(&report);
    let reasons: Vec<Problem> = faults.iter().map(|f| f.reason).collect();
    assert_eq!(
        reasons,
        [
            Problem::ComplexSignal,
            Problem::ComplexSignal,
            Problem::ComplexSignal,
            Problem::ComplexSignal,
            Problem::UnknownSignal,
            Problem::UnknownSignal,
            Problem::InvalidWindow
        ]
    );
    assert_eq!(faults[4].signal.as_deref(), Some("v(nothing)"));
    assert!(faults[4].message.contains("no variable named `v(nothing)`"));
    assert_eq!(faults[5].signal.as_deref(), Some("v(out)"));
    assert_eq!(faults[6].signal.as_deref(), Some("v(outp)"));
    assert!(faults[6].message.contains("[0, 7]"));
}

#[test]
fn a_combine_needs_a_with_and_its_value_is_known() {
    let dir = TempDir::new();
    let raw = pair_raw(&dir);
    for (assertion, message) in [
        (
            json!({ "id": "a", "kind": "bounds", "signal": "v(outp)", "combine": "mean", "max": 1.0 }),
            "assertion `a`: `combine` says how `with` is combined with the signal, so it needs `with`",
        ),
        (
            json!({ "id": "b", "kind": "delay", "from": "v(outp)", "from_threshold": 1.0, "to": "v(outn)", "to_threshold": 1.0, "to_combine": "mean", "min": 0.0 }),
            "assertion `b`: `to_combine` says how `to_with` is combined with the signal, so it needs `to_with`",
        ),
        (
            json!({ "id": "c", "kind": "rms", "signal": "v(outp)", "with": "", "max": 1.0 }),
            "assertion `c`: `with` names a variable",
        ),
        (
            json!({ "id": "d", "kind": "rms", "signal": "v(outp)", "with": "v(outn)", "combine": "average", "max": 1.0 }),
            "unknown variant `average`, expected `difference` or `mean`",
        ),
    ] {
        let error = Manifest::from_json(
            &json!({
                "targets": files(&[&raw]),
                "assertions": [assertion]
            })
            .to_string(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    let parsed = manifest(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "a", "kind": "mean", "signal": "v(outp)", "with": "v(outn)", "combine": "mean", "min": 2.0 },
            { "id": "b", "kind": "mean", "signal": "v(outp)", "with": "v(outn)", "min": 0.6 }
        ]
    }));
    assert_eq!(parsed.run().passed, 2);
}

#[test]
fn max_events_bounds_the_samples_of_a_pair_at_a_counterexample() {
    let dir = TempDir::new();
    let raw = pair_raw(&dir);
    for max_events in 1..=3 {
        let report = run(&json!({
            "max_events": max_events,
            "targets": files(&[&raw]),
            "assertions": [
                { "id": "too_high", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "max": 2.5 }
            ]
        }));
        let found = failures(&report);
        assert_eq!(found.len(), 1);
        assert!(found[0].at.is_some());
        assert_eq!(found[0].samples.len(), max_events);
        assert!(found[0].truncated, "{max_events}");
    }
}

/// `v(a)` and `v(b)` at the times 0, 1, and so on.
fn columns_raw(dir: &TempDir, a: &[f64], b: &[f64]) -> String {
    let mut text = format!(
        "Title: two signals\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 3\nNo. Points: {}\nVariables:\n0 time time\n1 v(a) voltage\n2 v(b) voltage\nValues:\n",
        a.len()
    );
    for (index, (a, b)) in a.iter().zip(b).enumerate() {
        text.push_str(&format!("{index}\t{index}\n\t{a}\n\t{b}\n"));
    }
    dir.write("columns.raw", text)
}

/// `2^-55`, which `1 ± u` rounds away.
const TINY: f64 = 1.0 / (1u64 << 55) as f64;

#[test]
fn a_pair_delay_is_unrounded_and_names_its_response() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[0.0, 1.0], &[TINY, TINY]);
    for max_events in [1, 10] {
        let report = run(&json!({
            "max_events": max_events,
            "targets": files(&[&raw]),
            "assertions": [
                { "id": "late", "kind": "delay", "from": "v(a)", "from_with": "v(b)", "from_threshold": 0.5, "to": "v(a)", "to_threshold": 0.5, "max": 0.0 },
                { "id": "response", "kind": "delay", "from": "v(a)", "from_threshold": 0.25, "to": "v(a)", "to_with": "v(b)", "to_combine": "mean", "to_threshold": 0.4, "max": 0.0 }
            ]
        }));
        let found = failures(&report);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].reason, Violation::NoResponse);
        let [first, second] = [0, 1].map(|i| found[i].response.as_deref().expect("named"));
        assert_eq!((first.to_signal.as_str(), &first.to_with), ("v(a)", &None));
        assert_eq!(second.to_with.as_deref(), Some("v(b)"));
        assert_eq!(second.to_combine, Some(Combine::Mean));
        let text = serde_json::to_string(found[1]).unwrap();
        assert!(
            text.contains(r#""to_with":"v(b)","to_combine":"mean""#),
            "{text}"
        );
    }
}

#[test]
fn a_pair_crossing_outside_a_point_window_is_not_counted() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[0.0, 3.0], &[0.0, 0.0]);
    // The crossing is at exactly 1/3, just after this `f64`.
    let third = 1.0 / 3.0;
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "none", "kind": "crossings", "signal": "v(a)", "with": "v(b)", "threshold": 1.0, "start": third, "end": third, "max_count": 0 }
        ]
    }));
    assert_eq!(report.passed, 1, "{report:?}");
}

#[test]
fn a_pair_mean_and_rms_are_compared_unrounded() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[1.0, -1.0], &[-TINY, -TINY]);
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "mean", "kind": "mean", "signal": "v(a)", "with": "v(b)", "min": TINY / 2.0 },
            { "id": "rms", "kind": "rms", "signal": "v(a)", "with": "v(b)", "min": 0.5, "max": 0.6 }
        ]
    }));
    assert_eq!(report.passed, 2, "{report:?}");
}

#[test]
fn a_dropped_neighbour_marks_a_counterexample_truncated() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[2.0, 1.0, 0.0], &[0.0, 0.0, 0.0]);
    for (pair, max_events) in [(false, 1), (true, 2)] {
        let mut assertion = json!({ "id": "high", "kind": "bounds", "signal": "v(a)", "max": 1.0 });
        if pair {
            assertion["with"] = json!("v(b)");
        }
        let report = run(&json!({
            "max_events": max_events,
            "targets": files(&[&raw]),
            "assertions": [assertion]
        }));
        let found = failures(&report);
        assert_eq!(found[0].samples.len(), max_events);
        assert!(found[0].truncated, "pair: {pair}");
    }
}

#[test]
fn a_pair_rms_beyond_the_finite_range_fails_and_is_reported() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[1e308, 1e308], &[-1e308, -1e308]);
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "huge", "kind": "rms", "signal": "v(a)", "with": "v(b)", "max": 1e308 }
        ]
    }));
    let found = failures(&report);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].actual, Some(Sample::Real(f64::INFINITY)));
    serde_json::to_string(&report).unwrap();
}

#[test]
fn a_pair_settles_late_by_less_than_one_step_of_an_f64() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[0.0, 1.0], &[TINY, TINY]);
    // The band is entered at exactly 0.5 + 2^-55.
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "late", "kind": "settling", "signal": "v(a)", "with": "v(b)", "target": 1.0, "tolerance": 0.5, "max_settle_time": 0.5 }
        ]
    }));
    let found = failures(&report);
    assert_eq!(found.len(), 1, "{report:?}");
    assert_eq!(found[0].reason, Violation::LateSettle);
}

#[test]
fn a_single_signal_window_counts_crossings_by_their_rounded_time() {
    let dir = TempDir::new();
    let raw = columns_raw(&dir, &[0.0, 3.0], &[0.0, 0.0]);
    let third = 1.0 / 3.0;
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "one", "kind": "crossings", "signal": "v(a)", "threshold": 1.0, "start": third, "end": third, "min_count": 1 }
        ]
    }));
    assert_eq!(report.passed, 1, "{report:?}");
}

#[test]
fn a_pair_arms_its_hysteresis_on_the_exact_band_edge() {
    let dir = TempDir::new();
    // `v(a) - v(b)` never falls to `1 - 2^-55`.
    let raw = columns_raw(&dir, &[1.0, 1.0], &[TINY / 2.0, -TINY / 2.0]);
    let report = run(&json!({
        "targets": files(&[&raw]),
        "assertions": [
            { "id": "none", "kind": "crossings", "signal": "v(a)", "with": "v(b)", "threshold": 1.0, "hysteresis": TINY, "max_count": 0 }
        ]
    }));
    assert_eq!(report.passed, 1, "{report:?}");
}

/// The `timing` traces. `clk` rises at 10, 30, 52 and 70 (periods 20, 22 and
/// 18) and falls at 20, 38 and 61 (high times 10, 8 and 9). `d` changes at
/// 27, 32, 45, 68 (to `x`) and 69. `v` ramps: up over [10, 20], down over
/// [30, 34], up over [40, 60], down over [70, 80]. `gnd` is zero throughout,
/// on a time axis of its own.
const BITS: [(u64, &str, u8); 12] = [
    (10, "!", b'1'),
    (20, "!", b'0'),
    (27, "\"", b'1'),
    (30, "!", b'1'),
    (32, "\"", b'0'),
    (38, "!", b'0'),
    (45, "\"", b'1'),
    (52, "!", b'1'),
    (61, "!", b'0'),
    (68, "\"", b'x'),
    (69, "\"", b'1'),
    (70, "!", b'1'),
];
const RAMPS: [(u64, f64); 9] = [
    (0, 0.0),
    (10, 0.0),
    (20, 1.0),
    (30, 1.0),
    (34, 0.0),
    (40, 0.0),
    (60, 1.0),
    (70, 1.0),
    (80, 0.0),
];

fn timing_vcd(timescale: &str) -> String {
    let mut text = format!(
        "{timescale} $scope module top $end $var wire 1 ! clk $end $var wire 1 \" d $end \
         $var real 64 % v $end $var real 64 & gnd $end $upscope $end $enddefinitions $end\n"
    );
    for tick in 0..=80 {
        let mut changes = String::new();
        if tick == 0 {
            changes.push_str("0! 0\" r0 & ");
        }
        if tick == 80 {
            changes.push_str("r0 & ");
        }
        for (_, id, digit) in BITS.iter().filter(|bit| bit.0 == tick) {
            changes.push_str(&format!("{}{id} ", *digit as char));
        }
        for (_, value) in RAMPS.iter().filter(|ramp| ramp.0 == tick) {
            changes.push_str(&format!("r{value} % "));
        }
        if !changes.is_empty() {
            text.push_str(&format!("#{tick} {changes}\n"));
        }
    }
    text
}

/// [`timing_vcd`] as an FST file.
fn timing_fst() -> Vec<u8> {
    let widths = [1u32, 1, 0, 0];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 16, "clk", 1, 0);
    w::var(&mut hier, 16, "d", 1, 0);
    w::var(&mut hier, 3, "v", 8, 0);
    w::var(&mut hier, 3, "gnd", 8, 0);
    w::upscope(&mut hier);
    let mut times: Vec<u64> = BITS.iter().map(|bit| bit.0).collect();
    times.extend(RAMPS.iter().map(|ramp| ramp.0).filter(|&tick| tick > 0));
    times.sort_unstable();
    times.dedup();
    // Each record counts in entries of the time table from the one before.
    let records = |changes: &[(u64, Vec<u8>)], encode: &dyn Fn(u32, &[u8]) -> Vec<u8>| {
        let mut previous = 0;
        let mut out = Vec::new();
        for (tick, value) in changes {
            let index = times.binary_search(tick).unwrap() as u32;
            out.extend(encode(index - previous, value));
            previous = index;
        }
        out
    };
    let bit = |id: &str| -> Vec<(u64, Vec<u8>)> {
        BITS.iter()
            .filter(|bit| bit.1 == id)
            .map(|bit| (bit.0, vec![bit.2]))
            .collect()
    };
    // An `x` record holds the delta above four bits, the last of them set.
    let one_bit = |delta: u32, digit: &[u8]| match digit[0] {
        b'x' => w::uvar((u64::from(delta) << 4) | 1),
        digit => w::one_bit(delta, digit),
    };
    let real = |delta, value: &[u8]| w::real(delta, f64::from_le_bytes(value.try_into().unwrap()));
    let reals = |changes: &[(u64, f64)]| -> Vec<(u64, Vec<u8>)> {
        changes
            .iter()
            .map(|&(tick, value)| (tick, value.to_le_bytes().to_vec()))
            .collect()
    };
    let chains = vec![
        (0, records(&bit("!"), &one_bit)),
        (1, records(&bit("\""), &one_bit)),
        (2, records(&reals(&RAMPS[1..]), &real)),
        (3, records(&reals(&[(80, 0.0)]), &real)),
    ];
    // The values at tick zero; a real is the bytes after its record's delta.
    let mut frame = b"00".to_vec();
    for _ in 0..2 {
        frame.extend(&w::real(0, 0.0)[1..]);
    }
    let data = w::section(0, 80, &widths, &times, Some(&frame), &chains);
    let mut file = w::header(80, -9, "writer", "");
    file.extend(data);
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    w::finish(file)
}

/// The ramps as a transient plot in seconds, one tick a nanosecond.
fn timing_raw(scale: f64) -> String {
    let mut text = format!(
        "Title: ramps\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 3\nNo. Points: {}\nVariables:\n0 time time\n1 v(out) voltage\n2 v(gnd) voltage\nValues:\n",
        RAMPS.len()
    );
    for (index, (tick, value)) in RAMPS.iter().enumerate() {
        text.push_str(&format!(
            "{index} {}\n\t{}\n\t0\n",
            *tick as f64 * 1e-9,
            value * scale
        ));
    }
    text
}

const NS: &str = "$timescale 1ns $end";

/// The report of the assertions on the timing VCD, which the FST of the same
/// trace must repeat.
fn timed(assertions: Value) -> Report {
    let dir = TempDir::new();
    let report =
        |path: String| run(&json!({ "targets": files(&[&path]), "assertions": assertions }));
    let vcd = report(dir.write("t.vcd", timing_vcd(NS)));
    let fst = report(dir.write("t.fst", timing_fst()));
    let strip = |report: &Report| report.to_json().unwrap().replace(&dir.path(""), "");
    assert_eq!(
        strip(&vcd).replace("t.vcd", "t"),
        strip(&fst).replace("t.fst", "t")
    );
    vcd
}

/// `(assertion, reason, at, actual)` of every failure.
fn found(report: &Report) -> Vec<(&str, Violation, Option<f64>, Option<f64>)> {
    failures(report)
        .into_iter()
        .map(|failure| {
            let number = |time: Time| match time {
                Time::Tick(tick) => tick as f64,
                Time::Real(at) => at,
                Time::Femtoseconds(fs) => fs as f64,
            };
            let actual = match failure.actual {
                Some(Sample::Real(value)) => Some(value),
                Some(Sample::Count(count)) => Some(count as f64),
                _ => None,
            };
            (
                failure.assertion.as_str(),
                failure.reason,
                failure.at.map(number),
                actual,
            )
        })
        .collect()
}

fn check(id: &str, kind: &str, fields: Value) -> Value {
    let mut check = json!({ "id": id, "kind": kind });
    check
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    check
}

#[test]
fn period_bounds_equal_to_the_measures_pass_and_tighter_ones_name_the_period() {
    let clk = |id: &str, mut fields: Value| {
        fields["signal"] = json!("top.clk");
        check(id, "period", fields)
    };
    let stddev = (8.0f64 / 3.0).sqrt();
    let report = timed(json!([clk(
        "exact",
        json!({
            "min_period": 18.0, "max_period": 22.0, "min_freq_hz": 5e7, "max_freq_hz": 5e7,
            "min_duty_cycle": 0.45, "max_duty_cycle": 0.45, "max_jitter_stddev": stddev,
            "max_cycle_to_cycle_jitter": 4.0, "min_periods": 3
        })
    )]));
    assert_eq!((report.pass, report.passed), (true, 1), "{report:?}");

    let report = timed(json!([
        clk("short", json!({ "min_period": 19.0 })),
        clk("long", json!({ "max_period": 21.0 })),
        clk("slow", json!({ "min_freq_hz": 6e7 })),
        clk("fast", json!({ "max_freq_hz": 4e7 })),
        clk("duty", json!({ "max_duty_cycle": 0.4 })),
        clk("low_duty", json!({ "min_duty_cycle": 0.5 })),
        clk("jitter", json!({ "max_jitter_stddev": 1.0 })),
        clk("c2c", json!({ "max_cycle_to_cycle_jitter": 1.0 })),
        clk("count", json!({ "min_periods": 4 })),
        clk(
            "window",
            json!({ "max_period": 100.0, "start": 31.0, "end": 60.0 })
        ),
        clk("falling", json!({ "edge": "falling", "max_period": 20.0 })),
    ]));
    use Violation::*;
    assert_eq!(
        found(&report),
        [
            ("short", PeriodTooShort, Some(52.0), Some(18.0)),
            ("long", PeriodTooLong, Some(30.0), Some(22.0)),
            ("slow", FrequencyTooLow, Some(30.0), Some(5e7)),
            ("fast", FrequencyTooHigh, Some(52.0), Some(5e7)),
            ("duty", DutyCycleTooHigh, Some(10.0), Some(0.45)),
            ("low_duty", DutyCycleTooLow, Some(30.0), Some(0.45)),
            ("jitter", JitterTooHigh, Some(30.0), Some(stddev)),
            ("c2c", CycleToCycleJitterTooHigh, Some(10.0), Some(2.0)),
            ("c2c", CycleToCycleJitterTooHigh, Some(30.0), Some(4.0)),
            ("count", TooFewPeriods, None, Some(3.0)),
            // No period lies inside the window.
            ("window", TooFewPeriods, None, Some(0.0)),
            ("falling", PeriodTooLong, Some(38.0), Some(23.0)),
        ]
    );
}

#[test]
fn period_never_passes_on_a_quantity_the_trace_does_not_define() {
    // Two rising edges: one period, and no adjacent pair.
    let report = timed(json!([
        check(
            "c2c",
            "period",
            json!({ "signal": "top.clk", "end": 40.0, "max_cycle_to_cycle_jitter": 9.0 })
        ),
        check(
            "unthreshold",
            "period",
            json!({ "signal": "top.v", "max_period": 9.0 })
        ),
        check(
            "bit_threshold",
            "period",
            json!({ "signal": "top.clk", "threshold": 0.5, "max_period": 9.0 })
        ),
        check(
            "fraction",
            "period",
            json!({ "signal": "top.clk", "start": 0.5, "max_period": 9.0 })
        ),
        check(
            "missing",
            "period",
            json!({ "signal": "top.nope", "max_period": 9.0 })
        ),
    ]));
    assert_eq!(
        faults(&report)
            .iter()
            .map(|fault| fault.reason)
            .collect::<Vec<_>>(),
        [
            Problem::Unavailable,
            Problem::InvalidMeasurement,
            Problem::Unsupported,
            Problem::InvalidWindow,
            Problem::UnknownSignal,
        ]
    );

    let dir = TempDir::new();
    let untimed = dir.write("t.vcd", timing_vcd(""));
    let report = run(&json!({
        "targets": files(&[&untimed]),
        "assertions": [
            check("hz", "period", json!({ "signal": "top.clk", "min_freq_hz": 1.0 })),
            check("ticks", "period", json!({ "signal": "top.clk", "max_period": 22.0 })),
        ]
    }));
    assert_eq!((report.passed, report.errored), (1, 1));
    assert_eq!(faults(&report)[0].reason, Problem::Unsupported);

    let report = run(&json!({
        "targets": files(&["tests/fixtures/dc_ascii.raw"]),
        "assertions": [check("dc", "period", json!({ "signal": "v(in)", "threshold": 0.5, "max_period": 1.0 }))]
    }));
    assert_eq!(
        faults(&report)[0].reason,
        Problem::Unsupported,
        "{report:?}"
    );
}

#[test]
fn slew_checks_every_complete_transition_of_reals_and_pairs() {
    let levels = |id: &str, mut fields: Value| {
        fields["signal"] = json!("top.v");
        fields["low"] = json!(0.0);
        fields["high"] = json!(1.0);
        check(id, "slew", fields)
    };
    let report = timed(json!([
        levels("max", json!({ "max": 7.0 })),
        levels("min", json!({ "min": 4.0, "edge": "falling" })),
        levels("count", json!({ "min_count": 3, "edge": "rising" })),
        levels("enough", json!({ "min_count": 4 })),
        levels(
            "outside",
            json!({ "min_count": 1, "start": 12.0, "end": 18.0 })
        ),
        // The signal ends where it began, so the window ends make no step.
        check("no_step", "slew", json!({ "signal": "top.v", "max": 7.0 })),
        check(
            "step",
            "slew",
            json!({ "signal": "top.v", "end": 25.0, "min": 8.5, "max": 8.5 })
        ),
        levels(
            "pair",
            json!({ "with": "top.gnd", "max": 7.0, "edge": "rising" })
        ),
        check(
            "digital",
            "slew",
            json!({ "signal": "top.clk", "max": 7.0 })
        ),
    ]));
    use Violation::*;
    let records = found(&report);
    let expected = [
        ("max", AboveMax, 11.0, 8.0),
        ("max", AboveMax, 42.0, 16.0),
        ("max", AboveMax, 71.0, 8.0),
        ("min", BelowMin, 30.4, 3.2),
        ("count", TooFewTransitions, f64::NAN, 2.0),
        ("outside", TooFewTransitions, f64::NAN, 0.0),
        ("step", BelowMin, 11.0, 8.0),
        ("pair", AboveMax, 11.0, 8.0),
        ("pair", AboveMax, 42.0, 16.0),
    ];
    assert_eq!(records.len(), expected.len(), "{records:?}");
    for (record, (id, reason, at, actual)) in records.iter().zip(expected) {
        assert_eq!((record.0, record.1), (id, reason));
        assert!(
            record.2.map_or(at.is_nan(), |found| close(found, at)),
            "{record:?}"
        );
        assert!(close(record.3.unwrap(), actual), "{record:?}");
    }
    assert_eq!(
        faults(&report)
            .iter()
            .map(|fault| fault.reason)
            .collect::<Vec<_>>(),
        [Problem::Unavailable, Problem::Unsupported]
    );
    let pair = failures(&report)
        .into_iter()
        .find(|failure| failure.assertion == "pair")
        .unwrap();
    assert_eq!(
        (pair.with.as_deref(), pair.combine),
        (Some("top.gnd"), Some(Combine::Difference))
    );
}

#[test]
fn margin_checks_setup_and_hold_at_every_clean_edge() {
    let margin = |id: &str, mut fields: Value| {
        fields["signal"] = json!("top.d");
        fields["clock"] = json!("top.clk");
        check(id, "margin", fields)
    };
    let report = timed(json!([
        // The least setup is 1 at the edge at 70, the least hold 2 at 30.
        margin("exact", json!({ "min_setup": 1, "min_hold": 2 })),
        margin("setup", json!({ "min_setup": 4 })),
        margin("hold", json!({ "min_hold": 3 })),
        // No change follows the edge at 70, and the trace runs 10 past it.
        margin("observed", json!({ "min_hold": 10, "start": 70 })),
        margin("unobserved", json!({ "min_hold": 11, "start": 70 })),
        // `d` is `x` from 68 to 69, inside both required intervals.
        margin("x_setup", json!({ "min_setup": 2, "start": 70 })),
        margin("x_hold", json!({ "min_hold": 17, "start": 52, "end": 52 })),
        margin("no_edge", json!({ "min_setup": 1, "start": 11, "end": 29 })),
    ]));
    use Violation::*;
    assert_eq!(
        found(&report),
        [
            ("setup", SetupViolation, Some(30.0), Some(3.0)),
            ("setup", SetupViolation, Some(70.0), Some(1.0)),
            ("hold", HoldViolation, Some(30.0), Some(2.0)),
            ("unobserved", HoldUnobserved, Some(70.0), Some(10.0)),
            ("x_setup", SetupViolation, Some(70.0), Some(1.0)),
            ("x_hold", HoldViolation, Some(52.0), Some(16.0)),
        ]
    );
    assert_eq!(faults(&report)[0].reason, Problem::NoSamples);
}

#[test]
fn margin_fails_on_unknown_data_at_an_edge() {
    // Without its write at 35, `rst_n` of `VCD` is `x` at the edges at 25
    // and 35 and known at the others; `idle` is never written.
    let dir = TempDir::new();
    let vcd = dir.write("x.vcd", VCD.replace("#35 1! 1\" b0000 #", "#35 1!"));
    let report = run(&json!({
        "targets": files(&[&vcd]),
        "assertions": [
            check("x", "margin", json!({ "signal": "top.rst_n", "clock": "top.clk", "min_hold": 0 })),
            check("never", "margin", json!({ "signal": "top.idle", "clock": "top.clk", "min_setup": 0, "end": 10 })),
        ]
    }));
    assert_eq!(
        found(&report),
        [
            ("x", Violation::UnknownAtEdge, Some(25.0), None),
            ("x", Violation::UnknownAtEdge, Some(35.0), None),
            ("never", Violation::UnknownAtEdge, Some(5.0), None),
        ]
    );
}

#[test]
fn timing_checks_sweep_a_directory_of_corners_within_their_limits() {
    let dir = TempDir::new();
    dir.write("corners/tt.raw", timing_raw(1.0));
    // Half the swing never reaches the upper threshold.
    dir.write("corners/ss.raw", timing_raw(0.5));
    let assertions = json!([
        check(
            "slew",
            "slew",
            json!({ "signal": "v(out)", "with": "v(gnd)", "low": 0.0, "high": 1.0, "max": 2e-8 })
        ),
        check(
            "period",
            "period",
            json!({ "signal": "v(out)", "threshold": 0.6, "max_period": 4e-8, "min_freq_hz": 2e7 })
        ),
        check(
            "margin",
            "margin",
            json!({ "signal": "v(out)", "clock": "v(gnd)", "min_setup": 1 })
        ),
    ]);
    let manifest_of = |extra: Value| {
        let mut value = json!({
            "targets": [{ "source": "directory", "path": dir.path("corners") }],
            "assertions": assertions
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    };
    let report = run(&manifest_of(json!({})));
    assert_eq!((report.passed, report.failed, report.errored), (2, 2, 2));
    assert_eq!(
        found(&report),
        [
            ("slew", Violation::TooFewTransitions, None, Some(0.0)),
            ("period", Violation::TooFewPeriods, None, Some(0.0)),
        ]
    );
    for fault in faults(&report) {
        assert_eq!(fault.reason, Problem::Unsupported);
    }

    let mut tight = manifest_of(json!({ "max_events": 2, "max_counterexamples": 2 }));
    tight["assertions"] = json!([check(
        "all",
        "slew",
        json!({ "signal": "v(out)", "low": 0.0, "high": 0.5, "max": 1e-9 })
    )]);
    let report = run(&tight);
    // Four transitions on each corner, two kept.
    assert_eq!(
        (report.total_records, report.records.len(), report.truncated),
        (8, 4, true)
    );
    assert!(failures(&report).iter().all(|f| f.samples.len() == 2));
    tight["max_records"] = json!(1);
    let report = run(&tight);
    assert_eq!(
        (report.total_records, report.records.len(), report.truncated),
        (8, 1, true)
    );
    assert_eq!(report, run(&tight));
}

#[test]
fn timing_manifests_without_a_usable_bound_are_refused() {
    let refused = |assertion: Value| {
        let value = json!({ "targets": files(&["a.vcd"]), "assertions": [assertion] });
        assert!(
            Manifest::from_json(&value.to_string()).is_err(),
            "{value} was accepted"
        );
    };
    let period = |fields: Value| {
        let mut check = check("p", "period", fields);
        check["signal"] = json!("s");
        check
    };
    refused(period(json!({})));
    refused(period(json!({ "max_perod": 1.0 })));
    refused(period(json!({ "min_period": 2.0, "max_period": 1.0 })));
    refused(period(json!({ "min_freq_hz": 2.0, "max_freq_hz": 1.0 })));
    refused(period(
        json!({ "min_duty_cycle": 0.6, "max_duty_cycle": 0.4 }),
    ));
    refused(period(json!({ "max_period": 1.0, "edge": "either" })));
    refused(period(json!({ "max_period": 1.0, "hysteresis": -1.0 })));
    refused(period(json!({ "min_periods": 0 })));
    let slew = |fields: Value| {
        let mut check = check("s", "slew", fields);
        check["signal"] = json!("s");
        check
    };
    refused(slew(json!({})));
    refused(slew(json!({ "min": 2.0, "max": 1.0 })));
    refused(slew(json!({ "max": 1.0, "low": 0.0 })));
    refused(slew(json!({ "max": 1.0, "low": 1.0, "high": 0.0 })));
    refused(slew(
        json!({ "max": 1.0, "low_fraction": 0.9, "high_fraction": 0.1 }),
    ));
    refused(slew(json!({ "min_count": 0 })));
    refused(slew(json!({ "max": 1.0, "combine": "mean" })));
    refused(check("m", "margin", json!({ "signal": "d", "clock": "c" })));
    refused(check(
        "m",
        "margin",
        json!({ "signal": "d", "clock": "c", "min_setup": -1 }),
    ));
    refused(check(
        "m",
        "margin",
        json!({ "signal": "d", "clock": "c", "min_setup": 1, "max_setup": 2 }),
    ));

    let mut value = manifest(&json!({
        "targets": files(&["a.vcd"]),
        "assertions": [period(json!({ "max_period": 1.0 }))]
    }));
    let Check::Period { max_period, .. } = &mut value.assertions[0].check else {
        panic!("a period check");
    };
    *max_period = Some(f64::NAN);
    assert!(matches!(value.validate(), Err(ManifestError::Invalid(_))));
}

/// `clk` changes at 5 and 12, `en` at 10. `data` is `00`, takes `01`, `00`
/// and `10` at 5, is `xz` from 7 and `11` from 10. `never` is not written.
const ACTIVITY_VCD: &str = "$timescale 1ns $end $scope module top $end \
     $var wire 1 ! clk $end $var reg 2 \" data [1:0] $end $var wire 1 # en $end \
     $upscope $end $enddefinitions $end $dumpvars 0! b00 \" 1# $end \
     #5 1! b01 \" b00 \" b10 \" #7 bxz \" #10 b11 \" 0# #12 0! #20";

/// [`ACTIVITY_VCD`] as an FST file.
fn activity_fst() -> Vec<u8> {
    let widths = [1u32, 2, 1];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 16, "clk", 1, 0);
    w::var(&mut hier, 5, "data [1:0]", 2, 0);
    w::var(&mut hier, 16, "en", 1, 0);
    w::upscope(&mut hier);
    let records: Vec<(usize, Vec<u8>)> = vec![
        (0, [w::one_bit(0, b'1'), w::one_bit(3, b'0')].concat()),
        (
            1,
            [
                w::vector(0, b"01"),
                w::vector(0, b"00"),
                w::vector(0, b"10"),
                w::vector(1, b"xz"),
                w::vector(1, b"11"),
            ]
            .concat(),
        ),
        (2, w::one_bit(2, b'0')),
    ];
    let data = w::section(0, 12, &widths, &[5, 7, 10, 12], Some(b"0001"), &records);
    let mut file = w::header(20, -9, "writer", "");
    file.extend(data);
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    w::finish(file)
}

fn activity_check(id: &str, signal: &str, fields: Value) -> Value {
    let mut check = json!({ "id": id, "kind": "activity", "signal": signal });
    check
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    check
}

/// The report of `assertions` on [`ACTIVITY_VCD`], which its FST repeats.
fn switching(limits: (usize, usize), assertions: &[Value]) -> Report {
    let dir = TempDir::new();
    let report = |path: String| {
        run(&json!({
            "targets": files(&[&path]), "assertions": assertions,
            "max_counterexamples": limits.0, "max_events": limits.1
        }))
    };
    let vcd_path = dir.write("t.vcd", ACTIVITY_VCD);
    let fst_path = dir.write("t.fst", activity_fst());
    let vcd = report(vcd_path.clone());
    let fst = report(fst_path.clone());
    assert_eq!(
        fst.to_json().unwrap().replace(&fst_path, &vcd_path),
        vcd.to_json().unwrap()
    );
    vcd
}

#[test]
fn activity_bounds_hold_at_the_numbers_of_summarize_and_fail_one_past_them() {
    let trace = wavequery::parse_vcd(ACTIVITY_VCD.as_bytes()).unwrap();
    for (name, window) in [
        ("top.clk", (0, 20)),
        ("top.data[1:0]", (0, 20)),
        ("top.data[1:0]", (6, 9)),
        ("top.en", (10, 10)),
    ] {
        let declaration = trace
            .declarations()
            .iter()
            .find(|d| trace.diff_path(d) == name)
            .unwrap();
        let summary = wavequery::activity::summarize(
            trace.transitions(declaration.signal).unwrap(),
            declaration.width,
            window.0,
            window.1,
            1024,
        )
        .unwrap();
        let least = |field: fn(&wavequery::activity::BitActivity) -> u64| {
            summary.bits.iter().map(field).min().unwrap()
        };
        let most = |state: usize| summary.bits.iter().map(|b| b.dwell[state]).max().unwrap();
        // Each bound at its own limit, and whether it is a minimum.
        let bounds = [
            ("min_changes", summary.changes, true),
            ("max_changes", summary.changes, false),
            ("max_zero_width", summary.zero_width, false),
            ("min_known_toggles", summary.known_toggles, true),
            ("max_known_toggles", summary.known_toggles, false),
            ("min_distinct_values", summary.distinct_values as u64, true),
            ("min_bit_rising", least(|b| b.rising), true),
            ("min_bit_falling", least(|b| b.falling), true),
            ("max_x_dwell", most(2), false),
            ("max_z_dwell", most(3), false),
        ];
        for (field, limit, minimum) in bounds {
            let check = |bound: u64| {
                let mut check =
                    activity_check("a", name, json!({ "start": window.0, "end": window.1 }));
                check[field] = json!(bound);
                switching((16, 16), &[check])
            };
            let report = check(limit);
            assert!(report.pass, "{name} {field} {limit}: {report:?}");
            let past = match (minimum, limit) {
                (true, _) => limit + 1,
                (false, 0) => continue,
                (false, _) => limit - 1,
            };
            let report = check(past);
            assert_eq!(report.failed, 1, "{name} {field} {past}: {report:?}");
            let failure = failures(&report)[0];
            assert_eq!(failure.expected, Some(Sample::Count(past)));
            assert_eq!(failure.actual, Some(Sample::Count(limit)));
        }
    }
}

#[test]
fn activity_failures_name_the_bound_the_bit_and_the_stretch() {
    let report = switching(
        (16, 16),
        &[activity_check(
            "bus",
            "top.data[1:0]",
            json!({
                "max_changes": 4, "max_zero_width": 0, "min_bit_rising": 2,
                "max_x_dwell": 0, "max_z_dwell": 2
            }),
        )],
    );
    assert_eq!((report.failed, report.total_records), (1, 6));
    let found = failures(&report);
    let named: Vec<_> = found
        .iter()
        .map(|f| (f.reason, f.bit, f.at, f.window.unwrap()))
        .collect();
    let span = |start, end| Window {
        start: Time::Tick(start),
        end: Time::Tick(end),
    };
    let tick = |at| Some(Time::Tick(at));
    assert_eq!(
        named,
        [
            (Violation::TooManyChanges, None, tick(5), span(5, 10)),
            (Violation::TooManyZeroWidth, None, tick(5), span(5, 5)),
            (Violation::TooFewBitRises, Some(0), None, span(0, 20)),
            (Violation::ZDwellTooLong, Some(0), tick(7), span(7, 10)),
            (Violation::TooFewBitRises, Some(1), None, span(0, 20)),
            (Violation::XDwellTooLong, Some(1), tick(7), span(7, 10)),
        ]
    );
    let values = |failure: &Failure| -> Vec<(Time, Sample)> {
        slice(failure)
            .into_iter()
            .map(|(at, signal, value)| {
                assert_eq!(signal, "top.data[1:0]");
                (at, value)
            })
            .collect()
    };
    let write = |at, value: &str| (Time::Tick(at), Sample::Logic(value.to_owned()));
    // The value held before the glitch, then every write of its tick.
    assert_eq!(
        values(found[1]),
        [
            write(5, "00"),
            write(5, "01"),
            write(5, "00"),
            write(5, "10")
        ]
    );
    assert_eq!(
        values(found[5]),
        [write(7, "10"), write(7, "xz"), write(10, "11")]
    );
    let json = report.to_json().unwrap();
    assert!(json.contains(r#""reason":"x_dwell_too_long""#), "{json}");
    assert!(json.contains(r#""bit":1,"#), "{json}");
}

#[test]
fn activity_dwell_evidence_shows_the_stretch_that_exceeds_the_bound() {
    let dir = TempDir::new();
    // Both bits start unwritten. The high bit is x on [3,4) and [10,18);
    // the low bit is z on [5,6) and [10,20) within the requested window.
    let path = dir.write(
        "dwell.vcd",
        "$var wire 2 ! bus $end $enddefinitions $end #4 b00 ! #5 b0z ! #6 b00 ! \
         #10 bxz ! #14 b00 ! bxz ! #18 b1z ! #25 b00 !",
    );
    let report = run(&json!({
        "targets": files(&[&path]),
        "assertions": [activity_check("dwell", "bus", json!({
            "start": 3, "end": 20, "max_x_dwell": 1, "max_z_dwell": 5
        }))]
    }));
    let found = failures(&report);
    assert_eq!(found.len(), 2);
    for (failure, bit, reason, total, end) in [
        (found[0], 0, Violation::ZDwellTooLong, 11, 20),
        (found[1], 1, Violation::XDwellTooLong, 9, 18),
    ] {
        assert_eq!((failure.bit, failure.reason), (Some(bit), reason));
        assert_eq!(failure.actual, Some(Sample::Count(total)));
        assert_eq!(failure.at, Some(Time::Tick(10)));
        assert_eq!(
            failure.window,
            Some(Window {
                start: Time::Tick(10),
                end: Time::Tick(end)
            })
        );
        assert!(failure.samples.iter().any(
            |event| event.at == Time::Tick(10) && event.value == Sample::Logic("xz".to_owned())
        ));
        assert!(!failure.truncated);
    }
}

#[test]
fn activity_output_is_bounded_and_counts_stay_exact() {
    let checks = [activity_check(
        "bits",
        "top.data[1:0]",
        json!({ "max_changes": 0, "min_bit_rising": 9, "min_bit_falling": 9 }),
    )];
    let report = switching((2, 1), &checks);
    assert_eq!((report.total_records, report.records.len()), (5, 2));
    assert!(report.truncated);
    let found = failures(&report);
    assert_eq!(found[0].reason, Violation::TooManyChanges);
    assert_eq!(
        (found[1].reason, found[1].bit),
        (Violation::TooFewBitRises, Some(0))
    );
    assert!(found.iter().all(|f| f.samples.len() == 1 && f.truncated));
}

#[test]
fn activity_counts_distinct_values_beyond_the_default_cap() {
    let dir = TempDir::new();
    let mut vcd = String::from("$var reg 11 ! v [10:0] $end $enddefinitions $end");
    for value in 0..1500u32 {
        vcd.push_str(&format!("\n#{value} b{value:011b} !"));
    }
    let path = dir.write("wide.vcd", vcd);
    let check = |bound: u64| {
        run(&json!({ "targets": files(&[&path]), "assertions": [
            activity_check("v", "v[10:0]", json!({ "min_distinct_values": bound }))
        ] }))
    };
    assert!(check(1500).pass);
    let report = check(1501);
    assert_eq!(failures(&report)[0].actual, Some(Sample::Count(1500)));
    assert_eq!(report.failed, 1);
}

#[test]
fn activity_checks_nothing_vacuously() {
    let dir = TempDir::new();
    let vcd = dir.write(
        "kinds.vcd",
        "$scope module top $end $var real 64 % v $end $var event 1 & e $end \
         $var wire 1 ! a $end $var wire 1 \" a $end $var wire 1 # s $end \
         $upscope $end $enddefinitions $end #0 r1.5 % 1& 0! 1\" 0# #10",
    );
    let string_fst = {
        let widths = [1u32, u32::MAX];
        let mut hier = Vec::new();
        w::scope(&mut hier, 0, "top");
        w::var(&mut hier, 16, "s", 1, 0);
        w::var(&mut hier, 21, "text", 0, 0);
        w::upscope(&mut hier);
        let data = w::section(0, 10, &widths, &[5], Some(b"0"), &[]);
        let mut file = w::header(10, -9, "writer", "");
        file.extend(data);
        file.extend(w::geometry(&widths));
        file.extend(w::hierarchy(&hier));
        dir.write("string.fst", w::finish(file))
    };
    let port = format!(
        "{}/tests/fixtures/fst/port/port.fst",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw = dir.write("step.raw", text(&STEP));
    let refused = |path: &str, mut assertion: Value, problem: Problem| {
        assertion["max_changes"] = json!(100);
        let report = run(&json!({ "targets": files(&[path]), "assertions": [assertion] }));
        assert!(!report.pass);
        assert_eq!((report.errored, report.failed), (1, 0), "{report:?}");
        assert_eq!(faults(&report)[0].reason, problem, "{report:?}");
    };
    let on = |signal: &str| activity_check("a", signal, json!({}));
    refused(&vcd, on("top.v"), Problem::Unsupported);
    refused(&vcd, on("top.e"), Problem::Unsupported);
    refused(&vcd, on("top.a"), Problem::AmbiguousSignal);
    refused(&vcd, on("top.missing"), Problem::UnknownSignal);
    refused(&string_fst, on("top.text"), Problem::Unsupported);
    refused(&port, on("top.clk"), Problem::Unsupported);
    refused(&raw, on("v(out)"), Problem::Unsupported);
    for window in [
        json!({ "start": 6, "end": 5 }),
        json!({ "start": 11 }),
        json!({ "end": 11 }),
    ] {
        refused(
            &vcd,
            activity_check("a", "top.s", window),
            Problem::InvalidWindow,
        );
    }
    let mut plotted = on("top.s");
    plotted["plot"] = json!(0);
    refused(&vcd, plotted, Problem::Unsupported);
}

#[test]
fn activity_manifests_name_consistent_known_bounds() {
    let parse = |fields: Value| {
        Manifest::from_json(
            &json!({ "targets": files(&["t.vcd"]),
                     "assertions": [activity_check("a", "s", fields)] })
            .to_string(),
        )
    };
    for fields in [
        json!({}),
        json!({ "start": 1, "end": 2 }),
        json!({ "min_changes": 2, "max_changes": 1 }),
        json!({ "min_known_toggles": 2, "max_known_toggles": 1 }),
        json!({ "max_changes": 1, "max_glitches": 0 }),
        json!({ "max_changes": -1 }),
    ] {
        assert!(parse(fields.clone()).is_err(), "{fields}");
    }
    let manifest = parse(json!({ "min_changes": 1, "max_changes": 1 })).unwrap();
    assert!(matches!(
        manifest.assertions[0].check,
        Check::Activity {
            min_changes: Some(1),
            max_changes: Some(1),
            ..
        }
    ));
}
