//! End-to-end tests of `wq diff`: the verdict, its exit status and the bounds
//! on what it prints.

mod common;

use common::{raw_file, Sample, Scratch};
use serde_json::{json, Value};
use std::process::{Command, Output};

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn diff(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wq"))
        .arg("diff")
        .args(args)
        .output()
        .expect("wq runs")
}

/// Runs a comparison that must complete with `status`, twice.
fn verdict(args: &[&str], status: i32) -> Value {
    let output = diff(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(status), "{args:?}: {stderr}");
    assert!(output.stderr.is_empty(), "{args:?}: {stderr}");
    assert_eq!(diff(args).stdout, output.stdout, "{args:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert_eq!(stdout.find('\n'), Some(stdout.len() - 1), "{stdout}");
    let document: Value = serde_json::from_str(&stdout).expect("stdout is JSON");
    assert_eq!(document["pass"], status == 0, "{stdout}");
    document
}

/// Runs a comparison that must not complete.
fn err(args: &[&str], status: i32, code: &str) {
    let output = diff(args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(status), "{args:?}: {stderr}");
    assert!(output.stdout.is_empty(), "{args:?}");
    assert_eq!(stderr.lines().count(), 1, "{args:?}: {stderr}");
    let diagnostic: Value = serde_json::from_str(&stderr).expect("a diagnostic");
    assert_eq!(diagnostic["error"]["code"], code, "{args:?}: {stderr}");
}

/// A clock and a bus, with the given timescale and value changes.
fn vcd(timescale: &str, changes: &str) -> Scratch {
    Scratch::write(
        "diff.vcd",
        format!(
            "$timescale {timescale} $end $scope module top $end $var wire 1 ! clk $end \
             $var wire 4 # bus [3:0] $end $upscope $end $enddefinitions $end {changes}"
        ),
    )
}

const REFERENCE: &str = "#0 0! b0 # #10 1! #20 0! b101 # #30 1! #40";

#[test]
fn one_waveform_at_two_timescales_passes() {
    let a = vcd("1ns", REFERENCE);
    let b = vcd(
        "1ps",
        "#0 0! b0 # #10000 1! #20000 0! b101 # #30000 1! #40000",
    );
    let report = verdict(&[&a.arg(), &b.arg()], 0);
    assert_eq!(
        report["range"],
        json!({"start_fs": 0, "end_fs": 40_000_000})
    );
    assert_eq!(report["total_mismatches"], 0);
    assert_eq!(
        report["signals"],
        json!([
            {"name": "top.bus[3:0]", "mismatches": 0},
            {"name": "top.clk", "mismatches": 0}
        ])
    );
}

#[test]
fn a_changed_value_is_reported_with_its_interval() {
    let a = vcd("1ns", REFERENCE);
    let b = vcd("1ns", &REFERENCE.replace("b101", "b100"));
    let report = verdict(&[&a.arg(), &b.arg()], 3);
    assert_eq!(
        report["mismatches"],
        json!([{"signal": "top.bus[3:0]", "kind": "value",
                "start_fs": 20_000_000, "end_fs": 40_000_000}])
    );
    assert_eq!(report["total_mismatches"], 1);
}

#[test]
fn an_edge_may_move_by_the_time_tolerance_and_no_further() {
    let a = vcd("1ns", REFERENCE);
    let b = vcd("1ns", &REFERENCE.replace("#10", "#12"));
    let (a, b) = (a.arg(), b.arg());
    verdict(&[&a, &b, "--time-tol", "2000000"], 0);
    verdict(&[&a, &b, "--time-tol", "1999999"], 3);
}

#[test]
fn a_candidate_that_ends_early_shows_in_the_range() {
    let a = vcd("1ns", REFERENCE);
    let b = vcd("1ns", "#0 0! b0 # #10 1! #15");
    let report = verdict(&[&a.arg(), &b.arg()], 0);
    assert_eq!(report["reference"]["end_fs"], 40_000_000);
    assert_eq!(report["candidate"]["end_fs"], 15_000_000);
    assert_eq!(report["range"]["end_fs"], 15_000_000);
}

#[test]
fn limits_cut_both_lists_and_keep_the_counts() {
    let a = vcd("1ns", REFERENCE);
    let b = vcd("1ns", "#0 1! b1 # #10 1! #20 0! b101 # #30 1! #40");
    let (a, b) = (a.arg(), b.arg());
    // Two signals and two mismatches.
    for (limit, shown, truncated) in [(0, 0, true), (1, 1, true), (2, 2, false), (3, 2, false)] {
        let report = verdict(&[&a, &b, "--limit", &limit.to_string()], 3);
        assert_eq!(report["signals"].as_array().unwrap().len(), shown);
        assert_eq!(report["mismatches"].as_array().unwrap().len(), shown);
        assert_eq!(report["signal_count"], 2);
        assert_eq!(report["total_mismatches"], 2);
        assert_eq!(report["truncated"], truncated, "limit {limit}");
    }
    // The signal list alone can be cut.
    let report = verdict(&[&a, &a, "--limit", "1"], 0);
    assert_eq!(report["truncated"], true);
}

#[test]
fn a_one_sided_signal_fails_and_is_named() {
    let a = vcd("1ns", REFERENCE);
    let b = Scratch::write(
        "one.vcd",
        "$timescale 1ns $end $scope module top $end $var wire 1 ! clk $end $upscope $end \
         $enddefinitions $end #0 0! #10 1! #20 0! #30 1! #40",
    );
    for (args, kind) in [
        ([a.arg(), b.arg()], "missing"),
        ([b.arg(), a.arg()], "extra"),
    ] {
        let report = verdict(&[&args[0], &args[1]], 3);
        assert_eq!(
            report["mismatches"],
            json!([{"signal": "top.bus[3:0]", "kind": kind, "start_fs": null, "end_fs": null}])
        );
    }
    verdict(&[&a.arg(), &b.arg(), "--signals", "top.clk"], 0);
}

#[test]
fn printed_vcd_names_are_accepted_by_signals() {
    let file = Scratch::write(
        "names.vcd",
        "$timescale 1ns $end $var wire 1 ! a.b $end $var wire 1 # c,d $end \
         $var wire 1 $ e\\ $end $enddefinitions $end #0 0! 0# 0$ #1",
    );
    let file = file.arg();
    let report = verdict(&[&file, &file], 0);
    let names: Vec<&str> = report["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|signal| signal["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [r"a\.b", "c\\,d", r"e\\"]);
    for name in &names {
        let one = verdict(&[&file, &file, "--signals", name], 0);
        assert_eq!(one["signals"][0]["name"], *name);
        let pair = format!("{name},{name}");
        assert_eq!(verdict(&[&file, &file, "--map", &pair], 0), one);
    }
    let all = verdict(&[&file, &file, "--signals", &names.join(",")], 0);
    assert_eq!(all["signal_count"], 3);
}

#[test]
fn ascii_and_binary_fixtures_match_within_a_tolerance() {
    let (a, b) = (fixture("ac_ascii.raw"), fixture("ac_binary.raw"));
    let report = verdict(&[&a, &b, "--rel-tol", "1e-9"], 0);
    assert_eq!(report["range"], json!({"start": 1.0, "end": 100.0}));
    assert_eq!(report["signal_count"], 3);

    let original = std::fs::read_to_string(&a).unwrap();
    let edited = original.replace("9.960676824071726e-01", "9.860676824071726e-01");
    assert_ne!(edited, original);
    let edited = Scratch::write("edited.raw", edited);
    let report = verdict(&[&a, &edited.arg(), "--rel-tol", "1e-9"], 3);
    assert_eq!(
        report["mismatches"],
        json!([{"signal": "v(out)", "kind": "value", "start": 10.0, "end": 10.0}])
    );
}

/// A transient plot of the named variables, one row of `values` per point.
fn tran(names: &[&str], values: &[&[f64]]) -> Scratch {
    let variables: Vec<(&str, &str)> = std::iter::once(("time", "time"))
        .chain(names.iter().map(|&name| (name, "voltage")))
        .collect();
    let points: Vec<Vec<Sample>> = values
        .iter()
        .map(|row| row.iter().map(|&value| Sample::Real(value)).collect())
        .collect();
    Scratch::write(
        "tran.raw",
        raw_file("Transient Analysis", &variables, &points, false),
    )
}

#[test]
fn rawfile_names_limits_and_window() {
    let a = tran(
        &["v(a,b)", "v(x)", "old"],
        &[&[0., 0., 0., 0.], &[1., 1., 1., 0.], &[2., 2., 2., 0.]],
    );
    let b = tran(
        &["v(a,b)", "v(x)", "new"],
        &[&[0., 9., 0., 0.], &[1., 1., 1., 0.], &[2., 9., 2., 0.]],
    );
    let (a, b) = (a.arg(), b.arg());
    let report = verdict(&[&a, &b], 3);
    assert_eq!(
        report["signals"],
        json!([
            {"name": "new", "mismatches": 1},
            {"name": "old", "mismatches": 1},
            {"name": "v(a\\,b)", "mismatches": 2},
            {"name": "v(x)", "mismatches": 0}
        ])
    );
    assert_eq!(report["mismatches"][0]["kind"], "extra");
    assert_eq!(report["mismatches"][1]["kind"], "missing");
    for (limit, truncated) in [(0, true), (3, true), (4, false), (5, false)] {
        let report = verdict(&[&a, &b, "--limit", &limit.to_string()], 3);
        assert_eq!(report["mismatches"].as_array().unwrap().len(), limit.min(4));
        assert_eq!(report["total_mismatches"], 4);
        assert_eq!(report["truncated"], truncated, "limit {limit}");
    }
    verdict(&[&a, &b, "--signals", "v(a\\,b)"], 3);
    verdict(&[&a, &b, "--signals", "v(x)"], 0);
    verdict(&[&a, &b, "--start", "0.5", "--end", "1"], 3);
    let report = verdict(
        &[
            &a,
            &b,
            "--signals",
            "v(a\\,b)",
            "--start",
            "1",
            "--end",
            "1",
        ],
        0,
    );
    assert_eq!(report["range"], json!({"start": 1.0, "end": 1.0}));

    err(&[&a, &b, "--signals", "nope"], 1, "unknown_signal");
    err(&[&a, &b, "--signals", "time"], 1, "unsupported");
    err(&[&a, &b, "--start", "2", "--end", "1"], 1, "invalid_window");
    err(&[&a, &b, "--start", "3"], 1, "invalid_window");
}

#[test]
fn a_repeated_variable_name_is_not_resolved_to_a_column() {
    let twice = tran(&["v", "v"], &[&[0., 0., 1.], &[1., 0., 1.]]);
    let once = tran(&["v"], &[&[0., 0.], &[1., 0.]]);
    let (twice, once) = (twice.arg(), once.arg());
    err(&[&twice, &once], 1, "ambiguous_signal");
    err(&[&once, &twice, "--signals", "v"], 1, "ambiguous_signal");
}

#[test]
fn a_comparison_that_cannot_run_prints_no_document() {
    let a = vcd("1ns", REFERENCE);
    let a = a.arg();
    let raw = fixture("tran_ascii.raw");
    err(&[&a, "/nonexistent.vcd"], 2, "cannot_read_file");
    err(&["/nonexistent.vcd", &a], 2, "cannot_read_file");
    err(&[&a, &raw], 1, "unsupported");
    err(&[&a], 2, "invalid_arguments");
    err(&[&a, &a, &a], 2, "invalid_arguments");
    for flag in ["--abs-tol", "--rel-tol", "--time-tol"] {
        for value in ["-1", "NaN", "inf", "x"] {
            err(&[&a, &a, flag, value], 2, "invalid_arguments");
        }
    }
    err(&[&a, &a, "--start", "0"], 1, "unsupported");
    err(&[&raw, &raw, "--time-tol", "1"], 1, "unsupported");
    err(&[&raw, &fixture("ac_ascii.raw")], 1, "unsupported");
    err(&[&a, &a, "--signals", "top.nope"], 1, "unknown_signal");
}

const ALIGN: [&str; 4] = [
    "--align-ref",
    "top.clk,rising,1",
    "--align-cand",
    "cap.D0,rising,1",
];
const MAP: [&str; 2] = ["--map", "top.bus[3:0],cap.D1[3:0]"];
const EDGE: [&str; 2] = ["--edge-tol", "10000000"];

fn capture(changes: &str) -> Scratch {
    Scratch::write(
        "capture.vcd",
        format!(
            "$timescale 10ns $end $scope module cap $end $var wire 1 ! D0 $end \
             $var wire 4 # D1 [3:0] $end $upscope $end $enddefinitions $end {changes}"
        ),
    )
}

// Marker at 20 ns in the simulation and 60 ns on the analyzer. Data changes
// at 33, 56 and 82 ns are captured on the next 10 ns sampling tick.
const SIM: &str = "#0 x! b0 # #20 1! #33 b1 # #56 b0 # #82 b10 # #140";
const CAP: &str = "#0 z! b0 # #6 1! #8 b1 # #10 b0 # #13 b10 # #18";

#[test]
fn aligns_a_rounded_capture_and_compares_only_mapped_channels() {
    let sim = vcd("1ns", SIM);
    let cap = capture(CAP);
    let (a, b) = (sim.arg(), cap.arg());
    let files = [a.as_str(), b.as_str()];
    let args = [&files[..], &ALIGN, &MAP, &EDGE].concat();
    let report = verdict(&args, 0);
    assert_eq!(report["shift_fs"], -40_000_000);
    assert_eq!(report["candidate"]["end_fs"], 140_000_000);
    assert_eq!(
        report["range"],
        json!({"start_fs": 0, "end_fs": 140_000_000})
    );
    assert_eq!(
        report["signals"],
        json!([
            {"name": "top.bus[3:0]", "mismatches": 0, "max_edge_offset_fs": 8_000_000}
        ])
    );
    for flags in [[&MAP[..], &EDGE[..]], [&ALIGN, &EDGE], [&ALIGN, &MAP]] {
        verdict(&[&files[..], flags[0], flags[1]].concat(), 3);
    }

    let map = Scratch::write("map.json", r#"[["top.bus[3:0]","cap.D1[3:0]"]]"#);
    let path = map.arg();
    let from_file = [&files[..], &ALIGN, &["--map-file", &path], &EDGE].concat();
    assert_eq!(diff(&args).stdout, diff(&from_file).stdout);

    let reversed = verdict(
        &[
            &b,
            &a,
            "--align-ref",
            ALIGN[3],
            "--align-cand",
            ALIGN[1],
            "--map",
            "cap.D1[3:0],top.bus[3:0]",
            "--edge-tol",
            EDGE[1],
        ],
        0,
    );
    assert_eq!(reversed["shift_fs"], 40_000_000);
    assert_eq!(reversed["candidate"]["end_fs"], 180_000_000);
    assert_eq!(
        reversed["range"],
        json!({"start_fs": 40_000_000, "end_fs": 180_000_000})
    );
    assert_eq!(reversed["signals"][0]["max_edge_offset_fs"], -8_000_000);
}

#[test]
fn missing_extra_and_wrong_capture_values_have_reference_windows() {
    let sim = vcd("1ns", SIM);
    for (changes, start, end) in [
        (CAP.replace("#8 b1 # #10 b0 #", ""), 33, 56),
        (
            CAP.replace("#13 b10 #", "#11 b11 # #12 b0 # #13 b10 #"),
            70,
            80,
        ),
        (CAP.replace("#13 b10 #", "#13 b11 #"), 82, 140),
    ] {
        let cap = capture(&changes);
        let (a, b) = (sim.arg(), cap.arg());
        let report = verdict(
            &[&[a.as_str(), b.as_str()][..], &ALIGN, &MAP, &EDGE].concat(),
            3,
        );
        assert_eq!(
            report["mismatches"],
            json!([{
                "signal": "top.bus[3:0]", "kind":"value",
                "start_fs": start * 1_000_000, "end_fs": end * 1_000_000
            }])
        );
    }
}

#[test]
fn edge_tolerance_preserves_a_subsample_pulse_and_measures_drift() {
    let a = vcd("1fs", "0! #10 1! #12 0! #50");
    let b = vcd("1fs", "0! #50");
    for (a, b) in [(&a, &b), (&b, &a)] {
        let report = verdict(&[&a.arg(), &b.arg(), "--edge-tol", "10"], 3);
        assert_eq!(report["mismatches"][0]["start_fs"], 10);
        assert_eq!(report["mismatches"][0]["end_fs"], 12);
    }
    let a = vcd("1fs", REFERENCE);
    let b = vcd("1fs", "#0 0! b0 # #11 1! #22 0! b101 # #33 1! #40");
    let (a, b) = (a.arg(), b.arg());
    let report = verdict(&[&a, &b, "--edge-tol", "3"], 0);
    assert_eq!(report["signals"][1]["max_edge_offset_fs"], 3);
    verdict(&[&a, &b, "--edge-tol", "2"], 3);
    let limited = verdict(&[&a, &b, "--edge-tol", "3", "--limit", "1"], 0);
    assert_eq!(limited["signals"].as_array().unwrap().len(), 1);
    assert_eq!(limited["truncated"], true);
}

#[test]
fn an_edge_cannot_match_twice_even_inside_one_sample_period() {
    let a = vcd("1fs", "0! #10 1! #12 0! #14 1! #26 0! #40");
    let b = vcd("1fs", "0! #11 1! #13 1! #27 0! #40");
    let report = verdict(&[&a.arg(), &b.arg(), "--edge-tol", "4"], 3);
    assert_eq!(
        report["mismatches"],
        json!([{
            "signal": "top.clk", "kind": "value", "start_fs": 12, "end_fs": 14
        }])
    );
    assert_eq!(report["signals"][1]["max_edge_offset_fs"], 1);
    // The unwritten bus has no paired changes.
    assert_eq!(
        report["signals"][0].get("max_edge_offset_fs"),
        Some(&Value::Null)
    );
}

#[test]
fn ordinary_diff_keeps_its_wire_format() {
    let output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .current_dir(fixture("fst"))
        .args([
            "diff",
            "counter_one_cycle.vcd",
            "counter_one_cycle.fst",
            "--signals",
            "top.clk",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout, concat!(
        r#"{"format":"vcd","reference":{"format":"vcd","file":"counter_one_cycle.vcd","#,
        r#""timescale":{"magnitude":10,"unit":"ps"},"end_fs":50000},"candidate":{"format":"fst","#,
        r#""file":"counter_one_cycle.fst","timescale":{"magnitude":10,"unit":"ps"},"end_fs":50000},"#,
        r#""pass":true,"time_tol_fs":0,"abs_tol":0.0,"rel_tol":0.0,"range":{"start_fs":0,"end_fs":50000},"#,
        r#""limit":1000,"signal_count":1,"total_mismatches":0,"signals":[{"name":"top.clk","mismatches":0}],"#,
        r#""mismatches":[],"truncated":false}"#, "\n"
    ).as_bytes());
}

#[test]
fn a_change_at_the_start_of_the_overlap_can_match_a_sampled_edge() {
    let a = vcd("1fs", "0! b0 # #10 b1 # #12 1! #25");
    let b = vcd("1fs", "0! b0 # #2 1! b1 # #20");
    let report = verdict(
        &[
            &a.arg(),
            &b.arg(),
            "--align-ref",
            "top.clk,rising,1",
            "--align-cand",
            "top.clk,rising,1",
            "--edge-tol",
            "2",
        ],
        0,
    );
    assert_eq!(report["range"], json!({"start_fs": 10, "end_fs": 25}));
    assert_eq!(report["signals"][0]["max_edge_offset_fs"], 2);
}

#[test]
fn marker_edges_and_held_values_at_the_overlap_start() {
    // Last write wins at tick 2. x->1 and z->1 are rising edges.
    let a = vcd("1fs", "x! b0 # #2 1! 0! #3 1! #4 z! #7 b1 # #13 1! #20");
    let b = vcd("1fs", "z! b1 # #3 1! #16 b10 # #20");
    let (a, b) = (a.arg(), b.arg());
    for extra in [&[][..], &["--edge-tol", "1"]] {
        let args = [
            &[
                &a,
                &b,
                "--align-ref",
                "top.clk,rising,2",
                "--align-cand",
                "top.clk,rising,1",
                "--signals",
                "top.bus[3:0]",
            ][..],
            extra,
        ]
        .concat();
        let report = verdict(&args, 0);
        assert_eq!(report["shift_fs"], 10);
        assert_eq!(report["range"], json!({"start_fs":10,"end_fs":20}));
    }
}

#[test]
fn map_and_marker_errors_are_diagnostics() {
    let a = vcd("1fs", REFERENCE);
    let a = a.arg();
    for pair in ["nope,top.clk", "top.clk,nope"] {
        err(&[&a, &a, "--map", pair], 1, "unknown_signal");
    }
    for second in ["top.clk,top.bus[3:0]", "top.bus[3:0],top.clk"] {
        err(
            &[&a, &a, "--map", "top.clk,top.clk", "--map", second],
            2,
            "invalid_arguments",
        );
    }
    let path = Scratch::write(
        "map.json",
        r#"[["top.clk","top.clk"],["top.clk","top.clk"]]"#,
    );
    err(&[&a, &a, "--map-file", &path.arg()], 2, "invalid_arguments");
    for contents in ["[]", "{}", "[[1]]", "["] {
        let map = Scratch::write("map.json", contents);
        err(&[&a, &a, "--map-file", &map.arg()], 2, "invalid_arguments");
    }
    for marker in ["top.clk,rising,3", "top.bus[3:0],falling,1"] {
        err(
            &[
                &a,
                &a,
                "--align-ref",
                marker,
                "--align-cand",
                "top.clk,rising,1",
            ],
            1,
            "invalid_measurement",
        );
    }
    let flat = vcd("1fs", "1! #5");
    err(
        &[
            &a,
            &flat.arg(),
            "--align-ref",
            "top.clk,rising,1",
            "--align-cand",
            "top.clk,rising,1",
        ],
        1,
        "invalid_measurement",
    );
    err(
        &[
            &a,
            &a,
            "--align-ref",
            "top.clk,rising,0",
            "--align-cand",
            "top.clk,rising,1",
        ],
        2,
        "invalid_arguments",
    );
    err(
        &[&a, &a, "--align-ref", "top.clk,rising,1"],
        2,
        "invalid_arguments",
    );
    err(
        &[&a, &a, "--signals", "top.clk", "--map", "top.clk,top.clk"],
        2,
        "invalid_arguments",
    );
    err(
        &[&a, &a, "--time-tol", "0", "--edge-tol", "0"],
        2,
        "invalid_arguments",
    );
    let raw = fixture("tran_ascii.raw");
    for flags in [
        &ALIGN[..],
        &MAP,
        &EDGE,
        &["--map-file", "does-not-exist.json"],
    ] {
        err(
            &[&[raw.as_str(), raw.as_str()][..], flags].concat(),
            1,
            "unsupported",
        );
    }
}

#[test]
fn marker_and_map_work_across_vcd_and_fst() {
    let a = fixture("fst/counter_one_cycle.vcd");
    let b = fixture("fst/counter_one_cycle.fst");
    for (a, b) in [(&a, &b), (&b, &a), (&b, &b)] {
        let report = verdict(
            &[
                a,
                b,
                "--map",
                "top.clk,top.sink.clk_in",
                "--align-ref",
                "top.rst_n,falling,1",
                "--align-cand",
                "top.rst_n,falling,1",
                "--edge-tol",
                "0",
            ],
            0,
        );
        assert_eq!(report["shift_fs"], 0);
        assert_eq!(report["signals"][0]["max_edge_offset_fs"], 0);
    }
}
