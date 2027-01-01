//! The FST reader on what simulators write for SystemVerilog and VHDL: the
//! fixtures under `tests/fixtures/fst/sv/` and `tests/fixtures/fst/vhdl/`
//! come from Verilator, Icarus Verilog and GHDL, each run as an external
//! program by the `generate.sh` beside it. The SystemVerilog fixtures pair
//! an FST file with the VCD the same simulator wrote for the same design
//! and stimulus; the VHDL one is checked against the values its design
//! fixes, because its VCD holds nine-value digits the VCD reader refuses.

mod common;

use common::fst_writer as w;
use common::{wq, Scratch};
use serde_json::{json, Value as Json};
use std::path::{Path, PathBuf};
use wavequery::fst::{parse_fst, ErrorKind};
use wavequery::model::{Declaration, ScopeKind, StringValue, Trace, Value, VarKind};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fst")
}

fn fixture(name: &str) -> String {
    fixtures().join(name).display().to_string()
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap()
}

fn without_file_and_format(value: &mut Json) {
    match value {
        Json::Object(map) => {
            map.remove("file");
            map.remove("format");
            for child in map.values_mut() {
                without_file_and_format(child);
            }
        }
        Json::Array(items) => items.iter_mut().for_each(without_file_and_format),
        _ => {}
    }
}

/// `wq` run on `file`, with the file and its format gone from the document.
fn ask(args: &[&str]) -> (i32, Json) {
    let (status, mut page) = wq(args);
    without_file_and_format(&mut page);
    (status, page)
}

/// The `wq signals` page of `file`.
fn signals(file: &str) -> Json {
    let (status, page) = ask(&["signals", file, "--limit", "100000"]);
    assert_eq!(status, 0, "{file}: {page}");
    page
}

/// The names `wq signals` lists, in file order.
fn names(file: &str) -> Vec<String> {
    signals(file)["signals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|signal| signal["name"].as_str().unwrap().to_owned())
        .collect()
}

/// `wq transitions` of every change of `signal` in `file`.
fn transitions(file: &str, signal: &str) -> Json {
    let (status, page) = ask(&[
        "transitions",
        file,
        "--signal",
        signal,
        "--max-events",
        "100000",
    ]);
    assert_eq!(status, 0, "{file} {signal}: {page}");
    page
}

/// The scope at `path`, by the kind the trace gives it.
fn scope_kind(trace: &Trace, path: &str) -> ScopeKind {
    (0..trace.scopes().len())
        .find_map(|index| {
            (trace.scope_path(Some(index)) == path).then(|| trace.scopes()[index].kind)
        })
        .unwrap_or_else(|| panic!("no scope named `{path}`"))
}

/// The declaration called `name` in a `wq signals` page.
fn declared(page: &Json, name: &str) -> Json {
    let declaration = page["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| signal["name"] == name)
        .unwrap_or_else(|| panic!("no signal named `{name}` in {page}"));
    declaration.clone()
}

/// The enumeration table of the declaration called `name` in a page.
fn table_of(page: &Json, name: &str) -> Json {
    let at = declared(page, name)["enum"]
        .as_u64()
        .unwrap_or_else(|| panic!("`{name}` names no table in {page}"));
    page["enums"][at as usize].clone()
}

/// The declaration `wq signals` names `name`, in a trace.
fn declaration<'a>(trace: &'a Trace, name: &str) -> &'a Declaration {
    trace
        .declarations()
        .iter()
        .find(|declaration| trace.display_path(declaration) == name)
        .unwrap_or_else(|| panic!("no declaration named `{name}`"))
}

#[test]
fn scope_and_variable_kinds_keep_their_own_names() {
    // Verilator: the struct, the unpacked array and the interface are
    // scopes of their own kinds (its package is a module), and the
    // two-state integer types keep theirs.
    let verilator = parse_fst(&read("sv/verilator_sv.fst")).unwrap();
    for (path, kind) in [
        ("TOP", ScopeKind::Module),
        ("TOP.sv_pkg", ScopeKind::Module),
        ("TOP.top", ScopeKind::Module),
        ("TOP.top.head", ScopeKind::Struct),
        ("TOP.top.stage", ScopeKind::SvArray),
        ("TOP.top.taps[0]", ScopeKind::Module),
        ("TOP.top.the_bus", ScopeKind::Interface),
        ("TOP.top.u_leaf", ScopeKind::Module),
    ] {
        assert_eq!(scope_kind(&verilator, path), kind, "{path}");
    }
    for (name, kind, width) in [
        ("TOP.clk", VarKind::Wire, 1),
        ("TOP.sv_pkg.LIMIT[31:0]", VarKind::Parameter, 32),
        ("TOP.top.state[2:0]", VarKind::Logic, 3),
        ("TOP.top.head.tag[3:0]", VarKind::Logic, 4),
        ("TOP.top.count[31:0]", VarKind::Int, 32),
        ("TOP.top.narrow[31:0]", VarKind::Int, 32),
        ("TOP.top.wide[63:0]", VarKind::LongInt, 64),
        ("TOP.top.octet[7:0]", VarKind::Byte, 8),
        ("TOP.top.flag", VarKind::Bit, 1),
        ("TOP.top.bus[15:0]", VarKind::Logic, 16),
        ("TOP.top.the_bus.data[7:0]", VarKind::Logic, 8),
    ] {
        let declaration = declaration(&verilator, name);
        assert_eq!(
            (declaration.kind, declaration.width),
            (kind, width),
            "{name}"
        );
    }
    // The port of the submodule is the clock of the top, under another name.
    assert_eq!(
        declaration(&verilator, "TOP.top.u_leaf.clk").signal,
        declaration(&verilator, "TOP.clk").signal
    );
    assert_eq!(
        declaration(&verilator, "TOP.top.u_leaf.d_out[7:0]").signal,
        declaration(&verilator, "TOP.top.the_bus.held[7:0]").signal
    );

    // Icarus: a generate block is a scope of its own kind too.
    let icarus = parse_fst(&read("sv/icarus_sv.fst")).unwrap();
    for (path, kind) in [
        ("tb", ScopeKind::Module),
        ("tb.dut", ScopeKind::Module),
        ("tb.dut.taps[0]", ScopeKind::Generate),
        ("tb.dut.taps[1]", ScopeKind::Generate),
        ("tb.dut.the_bus", ScopeKind::Module),
    ] {
        assert_eq!(scope_kind(&icarus, path), kind, "{path}");
    }
    for (name, kind) in [
        ("tb.clk", VarKind::Reg),
        ("tb.dut.count[31:0]", VarKind::Reg),
        ("tb.dut.narrow[31:0]", VarKind::Integer),
        ("tb.dut.taps[0].g", VarKind::Parameter),
        ("tb.dut.u_leaf.clk", VarKind::Wire),
    ] {
        assert_eq!(declaration(&icarus, name).kind, kind, "{name}");
    }

    // GHDL: the architecture, and an enumeration with its table.
    let ghdl = parse_fst(&read("vhdl/nine.fst")).unwrap();
    assert_eq!(scope_kind(&ghdl, "nine"), ScopeKind::VhdlArchitecture);
    for (name, kind, width) in [
        ("nine.s", VarKind::Logic, 1),
        ("nine.v[8:0]", VarKind::Logic, 9),
        ("nine.c", VarKind::Enum, 8),
        ("nine.n", VarKind::Integer, 32),
    ] {
        let declaration = declaration(&ghdl, name);
        assert_eq!(
            (declaration.kind, declaration.width),
            (kind, width),
            "{name}"
        );
    }
}

#[test]
fn the_enum_table_is_shown_with_its_signals() {
    let page = signals(&fixture("sv/verilator_sv.fst"));
    assert_eq!(
        table_of(&page, "TOP.top.state[2:0]"),
        json!({
            "name": "sv_pkg::state_t",
            "labels": [
                {"value": "000", "label": "IDLE"},
                {"value": "001", "label": "RUN"},
                {"value": "010", "label": "WAIT"},
                {"value": "011", "label": "DONE"},
                {"value": "111", "label": "OOPS"}
            ]
        })
    );
    // A signal with no table carries no `enum`.
    for name in ["TOP.top.count[31:0]", "TOP.clk", "TOP.top.head.tag[3:0]"] {
        assert!(declared(&page, name).get("enum").is_none(), "{name}");
    }

    let page = signals(&fixture("vhdl/nine.fst"));
    assert_eq!(
        table_of(&page, "nine.c"),
        json!({
            "name": "color",
            "labels": [
                {"value": "00000000", "label": "red"},
                {"value": "00000001", "label": "green"},
                {"value": "00000010", "label": "blue"}
            ]
        })
    );
    assert!(declared(&page, "nine.n").get("enum").is_none());

    // The VCD of the same design has no table to show.
    let page = signals(&fixture("sv/verilator_sv.vcd"));
    assert!(declared(&page, "TOP.top.state[2:0]").get("enum").is_none());
}

/// The Verilator files spell the unpacked array differently: its VCD has
/// no array scope and its FST does. These are the signals each file
/// carries alone, and the pairs that hold the same signal.
const VERILATOR_ARRAY: [(&str, &str); 2] = [
    ("TOP.top.stage[0][7:0]", "TOP.top.stage.stage[0][7:0]"),
    ("TOP.top.stage[1][7:0]", "TOP.top.stage.stage[1][7:0]"),
];

/// Icarus writes the genvar's only value inside a `$dumpall` block, which
/// the VCD reader skips; the FST keeps it in its frame. Every other signal
/// is compared.
const ICARUS_DUMPALL: [(&str, &str); 2] = [("tb.dut.taps[0].g", "00"), ("tb.dut.taps[1].g", "01")];

#[test]
fn the_vcd_and_the_fst_of_each_simulator_agree() {
    for (sim, clock) in [("verilator", "TOP.top.clk"), ("icarus", "tb.dut.clk")] {
        let (vcd, fst) = (
            fixture(&format!("sv/{sim}_sv.vcd")),
            fixture(&format!("sv/{sim}_sv.fst")),
        );
        let (vcd_names, fst_names) = (names(&vcd), names(&fst));
        let only_vcd: Vec<&String> = vcd_names
            .iter()
            .filter(|name| !fst_names.contains(name))
            .collect();
        let only_fst: Vec<&String> = fst_names
            .iter()
            .filter(|name| !vcd_names.contains(name))
            .collect();
        let (expected_vcd, expected_fst): (Vec<&str>, Vec<&str>) = if sim == "verilator" {
            (
                VERILATOR_ARRAY.iter().map(|&(a, _)| a).collect(),
                VERILATOR_ARRAY.iter().map(|&(_, b)| b).collect(),
            )
        } else {
            (vec![], vec![])
        };
        assert_eq!(only_vcd, expected_vcd, "{sim}: the VCD alone carries");
        assert_eq!(only_fst, expected_fst, "{sim}: the FST alone carries");

        let compared: Vec<&String> = vcd_names
            .iter()
            .filter(|name| {
                fst_names.contains(name) && !ICARUS_DUMPALL.iter().any(|(skip, _)| skip == name)
            })
            .collect();
        assert!(
            compared.len() >= 20,
            "{sim}: {} signals compared",
            compared.len()
        );
        for name in &compared {
            assert_eq!(
                transitions(&vcd, name),
                transitions(&fst, name),
                "{sim}: {name}"
            );
        }
        // The array elements agree too, once each file's spelling is used.
        if sim == "verilator" {
            for (vcd_name, fst_name) in VERILATOR_ARRAY {
                let (mut a, mut b) = (transitions(&vcd, vcd_name), transitions(&fst, fst_name));
                a["signal"] = json!("stage");
                b["signal"] = json!("stage");
                assert_eq!(a, b, "{vcd_name} and {fst_name}");
            }
        }

        // `slice` over the whole trace and `sample` at every clock edge.
        let end = ask(&["info", &vcd]).1["end_time"].as_u64().unwrap();
        assert_eq!(ask(&["info", &fst]).1["end_time"].as_u64(), Some(end));
        let list = compared
            .iter()
            .map(|name| name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let slice = |file: &str| {
            ask(&[
                "slice",
                file,
                "--signals",
                &list,
                "--start",
                "0",
                "--end",
                &end.to_string(),
                "--max-events",
                "100000",
            ])
        };
        let (vcd_status, vcd_slice) = slice(&vcd);
        let (fst_status, fst_slice) = slice(&fst);
        assert_eq!((vcd_status, fst_status), (0, 0), "{sim}");
        assert_eq!(vcd_slice, fst_slice, "{sim}: slice");
        assert!(vcd_slice["events"].as_array().unwrap().len() > 100);
        let sample = |file: &str| {
            ask(&[
                "sample",
                file,
                "--clock",
                clock,
                "--signals",
                &list,
                "--max-events",
                "100000",
            ])
        };
        let (vcd_status, vcd_sample) = sample(&vcd);
        let (fst_status, fst_sample) = sample(&fst);
        assert_eq!((vcd_status, fst_status), (0, 0), "{sim}");
        assert_eq!(vcd_sample, fst_sample, "{sim}: sample");
        // Verilator's clock is first written high, which is no edge.
        let rows = if sim == "verilator" { 19 } else { 20 };
        assert_eq!(vcd_sample["rows"].as_array().unwrap().len(), rows);

        if sim == "icarus" {
            for (name, value) in ICARUS_DUMPALL {
                assert_eq!(transitions(&vcd, name)["events"], json!([]), "{name}");
                assert_eq!(
                    transitions(&fst, name)["events"],
                    json!([{"at": 0, "value": value}]),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn vhdl_nine_values_read_by_the_documented_rule() {
    let fst = fixture("vhdl/nine.fst");
    // The design drives `s` through U, X, 0, 1, Z, W, L, H and -, one per
    // nanosecond: `u`, `w` and `-` read as `x`, `l` as `0` and `h` as `1`.
    let page = transitions(&fst, "nine.s");
    assert_eq!(page["nine_value"], json!(true));
    assert_eq!(
        page["events"],
        json!([
            {"at": 0, "value": "x"},
            {"at": 1000000, "value": "x"},
            {"at": 2000000, "value": "0"},
            {"at": 3000000, "value": "1"},
            {"at": 4000000, "value": "z"},
            {"at": 5000000, "value": "x"},
            {"at": 6000000, "value": "0"},
            {"at": 7000000, "value": "1"},
            {"at": 8000000, "value": "x"}
        ])
    );
    // The vector holds all nine at once, MSB first, then the same reversed.
    let page = transitions(&fst, "nine.v[8:0]");
    assert_eq!(page["nine_value"], json!(true));
    assert_eq!(
        page["events"],
        json!([
            {"at": 0, "value": "xxxxxxxxx"},
            {"at": 8000000, "value": "xx01zx01x"},
            {"at": 9000000, "value": "10xz10xxx"}
        ])
    );
    // The enumeration is its bits, and the natural its count; neither is
    // marked, and `wq signals` marks only the two that were mapped.
    assert_eq!(
        transitions(&fst, "nine.c")["events"],
        json!([
            {"at": 0, "value": "00000000"},
            {"at": 8000000, "value": "00000001"},
            {"at": 9000000, "value": "00000010"}
        ])
    );
    let page = signals(&fst);
    assert_eq!(page["nine_value"], json!(true));
    for name in ["nine.s", "nine.v[8:0]"] {
        assert_eq!(declared(&page, name)["nine_value"], json!(true), "{name}");
    }
    for name in ["nine.c", "nine.n"] {
        assert!(declared(&page, name).get("nine_value").is_none(), "{name}");
    }
    // The SystemVerilog files hold no nine-value digit, so they say nothing.
    for name in ["sv/verilator_sv.fst", "sv/icarus_sv.fst"] {
        let file = fixture(name);
        assert!(signals(&file).get("nine_value").is_none(), "{name}");
        assert!(transitions(&file, clock_of(name))
            .get("nine_value")
            .is_none());
    }

    // The VCD GHDL writes for the same design spells the nine values in
    // full, which the VCD reader refuses: hence the values fixed above.
    let (status, page) = wq(&["info", &fixture("vhdl/nine.vcd")]);
    assert_eq!(status, 2, "{page}");
    assert_eq!(page["error"]["code"], json!("invalid_vcd"), "{page}");
}

fn clock_of(file: &str) -> &'static str {
    if file.contains("verilator") {
        "TOP.clk"
    } else {
        "tb.clk"
    }
}

#[test]
fn assertion_reports_mark_nine_value_targets_and_references() {
    let fst = fixture("vhdl/nine.fst");
    let vcd = Scratch::write(
        "mapped.vcd",
        b"$timescale 1ns $end $scope module nine $end $var wire 1 ! s $end \
          $upscope $end $enddefinitions $end\n#0\nx!\n#2\n0!\n#3\n1!\n#4\nz!\n\
          #5\nx!\n#6\n0!\n#7\n1!\n#8\nx!\n#9\n",
    );
    let run = |target: &str, check: Json| {
        let manifest = Scratch::write(
            "assert.json",
            json!({
                "targets": [{"source": "files", "paths": [target]}],
                "assertions": [check]
            })
            .to_string(),
        );
        let (status, report) = wq(&["assert", &manifest.arg()]);
        assert_eq!(status, 0, "{report}");
        assert_eq!(report["passed"], 1);
        assert_eq!(report["records"], json!([]));
        report
    };
    // At 7 ns the fixture drives weak high, which the reader maps to one.
    let report = run(
        &fst,
        json!({"id": "weak_high", "kind": "equals", "signal": "nine.s",
               "expected": "1", "times": [7_000_000]}),
    );
    assert_eq!(report["nine_value"], true);

    let vcd = vcd.arg();
    let compare = |reference: &str| {
        run(
            &vcd,
            json!({"id": "compare", "kind": "diff", "reference": reference, "signals": ["nine.s"]}),
        )
    };
    assert_eq!(compare(&fst)["nine_value"], true);
    assert!(compare(&vcd).get("nine_value").is_none());
}

#[test]
fn an_enum_table_is_emitted_once_and_bounded_by_the_limit() {
    // Two tables of three labels, referred to by five variables.
    const WIRE: u8 = 16;
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    for (table, handle) in [("first", 1), ("second", 2)] {
        w::enum_table(&mut hier, &format!("{table} 3 a b c 00 01 10"), handle);
    }
    for (name, handle) in [("p", 2), ("q", 2), ("r", 1), ("s", 2), ("t", 1)] {
        w::enum_reference(&mut hier, handle);
        w::var(&mut hier, WIRE, name, 2, 0);
    }
    w::upscope(&mut hier);
    let widths = [2u32; 5];
    let mut file = w::header(0, -9, "writer", "");
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    let fst = Scratch::write("enums.fst", w::finish(file));

    let page = signals(&fst.arg());
    let labels = json!([
        {"value": "00", "label": "a"},
        {"value": "01", "label": "b"},
        {"value": "10", "label": "c"}
    ]);
    assert_eq!(
        page["enums"],
        json!([{"name": "second", "labels": labels}, {"name": "first", "labels": labels}])
    );
    for (name, at) in [("p", 0), ("q", 0), ("r", 1), ("s", 0), ("t", 1)] {
        assert_eq!(declared(&page, &format!("top.{name}"))["enum"], json!(at));
    }
    assert_eq!(page["truncated"], json!(false));

    // Five labels are left for two tables once every signal fits.
    let (status, page) = ask(&["signals", &fst.arg(), "--limit", "5"]);
    assert_eq!(status, 0, "{page}");
    assert_eq!(page["signals"].as_array().unwrap().len(), 5);
    assert_eq!(
        page["enums"][0],
        json!({"name": "second", "labels": labels})
    );
    assert_eq!(page["enums"][1]["labels"].as_array().unwrap().len(), 2);
    assert_eq!(page["enums"][1]["truncated"], json!(true));
    assert_eq!(page["truncated"], json!(true));

    // A table only cut signals refer to is left out.
    let (status, page) = ask(&["signals", &fst.arg(), "--limit", "2"]);
    assert_eq!(status, 0, "{page}");
    assert_eq!(page["enums"].as_array().unwrap().len(), 1);
    assert_eq!(page["enums"][0]["name"], json!("second"));
    assert_eq!(page["truncated"], json!(true));
}

#[test]
fn enum_table_counts_are_bounded_and_require_exactly_that_many_pairs() {
    use wavequery::fst::ErrorKind;

    let parse = |table: &str| {
        let mut hier = Vec::new();
        w::enum_table(&mut hier, table, 1);
        let mut file = w::header(0, -9, "writer", "");
        file.extend(w::geometry(&[]));
        file.extend(w::hierarchy(&hier));
        parse_fst(&w::finish(file))
    };

    let over_limit = format!("big 65537{}", " label".repeat(131_074));
    assert!(matches!(
        parse(&over_limit).unwrap_err().kind,
        ErrorKind::Limit(_)
    ));
    for table in ["missing 2 a b 00", "extra 1 a 0 trailing", "zero 0 extra"] {
        assert!(
            matches!(parse(table).unwrap_err().kind, ErrorKind::Corrupt(_)),
            "{table}"
        );
    }
    assert!(parse("empty 0").unwrap().enums[0].labels.is_empty());
}

#[test]
fn a_vcd_real_of_width_zero_is_not_listed_as_skipped() {
    let vcd = Scratch::write(
        "real0.vcd",
        b"$timescale 1ns $end $scope module top $end $var real 0 ! r $end $upscope $end \
          $enddefinitions $end\n#0\nr1.5 !\n",
    );
    let declaration = declared(&signals(&vcd.arg()), "top.r");
    assert_eq!(declaration["width"], json!(0));
    assert!(declaration.get("skipped").is_none(), "{declaration}");
}

#[test]
fn string_changes_preserve_ticks_and_bounded_bytes() {
    let trace = parse_fst(&read("strings.fst")).unwrap();
    let text = declaration(&trace, "top.text");
    assert_eq!(
        (text.kind, text.width, text.skipped),
        (VarKind::String, 0, None)
    );
    assert_eq!(text.signal, declaration(&trace, "top.text_alias").signal);
    assert_eq!(trace.value_at(text.signal, 4), None);
    let actual: Vec<_> = trace
        .transitions(text.signal)
        .unwrap()
        .iter()
        .map(|change| {
            let Value::String(value) = &change.value else {
                panic!("expected string")
            };
            (change.time, value.bytes.as_ref(), value.truncated)
        })
        .collect();
    assert_eq!(
        actual,
        [
            (5, b"hello".as_slice(), false),
            (10, b"", false),
            (15, &[b'a'; 256], false),
            (20, &[b'b'; 256], true),
            (25, &[255, 0, 128], false),
            (30, b"done", false),
        ]
    );
}

#[test]
fn string_queries_distinguish_empty_undefined_and_truncated() {
    let file = fixture("strings.fst");
    let text = "top.text";
    assert_eq!(
        declared(&signals(&file), text),
        json!({"index": 1, "name": text, "kind": "string", "width": 0, "range": null})
    );
    let empty = json!({"text": "", "truncated": false});
    let expected = json!([
        {"at": 5, "value": {"text": "hello","truncated": false}},
        {"at": 10,"value": empty},
        {"at": 15,"value": {"text": "a".repeat(256),"truncated": false}},
        {"at": 20,"value": {"text": "b".repeat(256),"truncated": true}},
        {"at": 25,"value": {"bytes": [255,0,128],"truncated": false}},
        {"at": 30,"value": {"text": "done","truncated": false}}
    ]);
    for name in [text, "top.text_alias"] {
        let page = transitions(&file, name);
        assert_eq!(page["events"], expected);
        assert_eq!(page["truncated"], false);
    }
    let (status, limited) = wq(&["transitions", &file, "--signal", text, "--max-events", "4"]);
    assert_eq!(status, 0, "{limited}");
    assert_eq!(limited["truncated"], true);
    assert_eq!(
        limited["events"].as_array().unwrap(),
        &expected.as_array().unwrap()[..4]
    );

    let slice = |start: &str, end: &str| {
        let (status, page) = wq(&[
            "slice",
            &file,
            "--signals",
            text,
            "--start",
            start,
            "--end",
            end,
        ]);
        assert_eq!(status, 0, "{page}");
        page
    };
    let before = slice("0", "4");
    assert_eq!(before["initial"][0]["value"], Json::Null);
    assert_eq!(before["events"], json!([]));
    let during = slice("11", "20");
    assert_eq!(during["initial"][0]["value"], empty);
    assert_eq!(
        during["events"],
        json!([
            {"at": 15, "index": 1, "signal": text, "value": expected[2]["value"]},
            {"at": 20, "index": 1, "signal": text, "value": expected[3]["value"]}
        ])
    );
    assert_eq!(during["truncated"], false);

    for (name, values) in [
        ("top.clk", ["0", "1", "0"]),
        ("top.data[7:0]", ["00000000", "00000001", "00000010"]),
    ] {
        assert_eq!(
            transitions(&file, name)["events"],
            json!([
                {"at": 0,"value": values[0]}, {"at": 5,"value": values[1]}, {"at": 10,"value": values[2]}
            ])
        );
    }
    let (status, page) = wq(&[
        "sample",
        &file,
        "--clock",
        "top.clk",
        "--signals",
        text,
        "--reading",
        "after",
    ]);
    assert_eq!(status, 0, "{page}");
    assert_eq!(page["rows"][0]["values"][0], expected[0]["value"]);
}

// A raw string record beside a valid one, so a short payload must fail at
// its own record boundary even when later file bytes could satisfy the length.
fn string_record(hierarchy_length: u32, record: &[u8]) -> Vec<u8> {
    let widths = [u32::MAX, 1];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 21, "text", hierarchy_length, 0);
    w::var(&mut hier, 16, "clk", 1, 0);
    w::upscope(&mut hier);
    let clock = [w::one_bit(0, b'1'), w::one_bit(1, b'0')].concat();
    let records = [(0, record.to_vec()), (1, clock)];
    let mut file = w::header(30, -9, "writer", "");
    file.extend(w::section(0, 30, &widths, &[5, 10], Some(b"0"), &records));
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    w::finish(file)
}

#[test]
fn malformed_string_lengths_return_typed_errors() {
    for (record, overflow) in [
        (vec![0, 3, b'a', b'b'], false),
        (vec![0, 0x80], false),
        ([vec![0], w::uvar(u32::MAX.into())].concat(), false),
        ([vec![0], w::uvar(u64::from(u32::MAX) + 1)].concat(), true),
    ] {
        let error = parse_fst(&string_record(0, &record)).unwrap_err();
        if overflow {
            assert!(matches!(error.kind, ErrorKind::Corrupt(_)), "{error}");
        } else {
            assert!(matches!(error.kind, ErrorKind::UnexpectedEof(_)), "{error}");
        }
    }
    let error = parse_fst(&string_record(3, &w::string(0, b"hello"))).unwrap_err();
    assert!(
        matches!(error.kind, ErrorKind::Corrupt(ref text) if text.contains("`text` is declared one way")),
        "{error}"
    );
}

#[test]
fn a_byte_cap_inside_a_utf8_character_preserves_the_prefix() {
    let mut payload = vec![b'a'; StringValue::MAX_BYTES - 1];
    payload.extend_from_slice("é".as_bytes());
    let value = StringValue::new(&payload);
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        json!({"bytes": &payload[..StringValue::MAX_BYTES], "truncated": true})
    );
}

#[test]
fn activity_of_a_string_timeline_is_unsupported() {
    use wavequery::activity::{summarize, Error};
    let trace = parse_fst(&read("strings.fst")).unwrap();
    let text = declaration(&trace, "top.text");
    let changes = trace.transitions(text.signal).unwrap();
    assert_eq!(
        summarize(changes, text.width, 0, trace.end_time, 10),
        Err(Error::UnsupportedSignal)
    );
}

#[test]
fn activity_counts_skipped_strings_once_per_timeline() {
    let fst = fixture("strings.fst");
    for (flag, selection, truncated) in [
        (
            "--signals",
            "top.text,top.clk,top.text_alias,top.caption",
            false,
        ),
        // The eight-bit bus also falls in this scope, beyond the one-bit budget.
        ("--scope", "top", true),
    ] {
        let (status, page) = wq(&["activity", &fst, flag, selection, "--limit", "1"]);
        assert_eq!(status, 0, "{page}");
        assert_eq!(page["skipped"], 2, "{page}");
        assert_eq!(page["truncated"], truncated);
        let rows = page["signals"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "top.clk");
        assert_eq!(rows[0]["last_change"], 10);
    }
}

#[test]
fn strings_cannot_supply_clocks_or_numeric_measurements() {
    let file = fixture("strings.fst");
    for args in [
        &[
            "sample",
            &file,
            "--clock",
            "top.text_alias",
            "--signals",
            "top.clk",
        ][..],
        &["measure", &file, "--signal", "top.text_alias"],
        &["period", &file, "--signal", "top.text_alias"],
        &["spectrum", &file, "--signal", "top.text_alias"],
        &[
            "spectrum",
            &file,
            "--clock",
            "top.text_alias",
            "--signal",
            "top.clk",
        ],
        &[
            "spectrum",
            &file,
            "--clock",
            "top.clk",
            "--signal",
            "top.text_alias",
        ],
        &[
            "delay",
            &file,
            "--trigger",
            "top.text_alias",
            "--response",
            "top.clk",
        ],
    ] {
        let (status, page) = wq(args);
        assert_eq!(status, 1, "{args:?}: {page}");
        assert_eq!(page["error"]["code"], "unsupported");
        assert!(page["error"]["message"]
            .as_str()
            .unwrap()
            .contains("top.text_alias"));
    }
}

#[test]
fn integral_rejects_a_string_in_either_operand() {
    let widths = [0, u32::MAX];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 3, "v", 8, 0);
    w::var(&mut hier, 21, "text", 0, 0);
    w::upscope(&mut hier);
    let records = [(0, w::real(0, 2.0)), (1, w::string(0, b"ready"))];
    let mut file = w::header(10, -9, "writer", "");
    file.extend(w::section(0, 10, &widths, &[10], Some(&[0; 8]), &records));
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    let fst = Scratch::write("integral.fst", w::finish(file));

    for (signal, times) in [("top.text", "top.v"), ("top.v", "top.text")] {
        let (status, page) = wq(&[
            "integrate",
            &fst.arg(),
            "--signal",
            signal,
            "--times",
            times,
        ]);
        assert_eq!(status, 1, "{page}");
        assert_eq!(page["error"]["code"], "unsupported");

        let manifest = Scratch::write(
            "assert.json",
            json!({
                "targets": [{"source": "files", "paths": [fst.arg()]}],
                "assertions": [
                    {"id": "ramp", "kind": "integral", "signal": "top.v", "min": 10, "max": 10},
                    {"id": "product", "kind": "integral", "signal": signal, "times": times, "min": 0}
                ]
            })
            .to_string(),
        );
        let (status, report) = wq(&["assert", &manifest.arg()]);
        assert_eq!(status, 1, "{report}");
        assert_eq!(report["passed"], 1);
        let record = &report["records"][0];
        assert_eq!(record["assertion"], "product");
        assert_eq!(record["reason"], "unsupported");
        assert_eq!(record["signal"], "top.text");
        let message = record["message"].as_str().unwrap();
        assert!(message.contains("variable-length string"), "{message}");
    }
}

#[test]
fn margin_rejects_string_data_and_clocks() {
    let fst = fixture("strings.fst");
    for (clock, data) in [("top.clk", "top.text"), ("top.text", "top.clk")] {
        let (status, page) = wq(&[
            "margin", &fst, "--clock", clock, "--data", data, "--edge", "falling",
        ]);
        assert_eq!(status, 1, "{page}");
        assert_eq!(page["error"]["code"], "unsupported");
        let message = page["error"]["message"].as_str().unwrap();
        assert!(message.contains("top.text"), "{message}");
        assert!(message.contains("variable-length string"), "{message}");
    }
}

#[test]
fn digital_assertions_reject_strings() {
    let fst = fixture("strings.fst");
    for check in [
        json!({"id": "text_known", "kind": "no_x_z", "signal": "top.text"}),
        json!({"id": "text_value", "kind": "equals", "signal": "top.text", "expected": "1", "times": [5]}),
        json!({"id": "text_activity", "kind": "activity", "signal": "top.text","min_changes": 1}),
        json!({"id": "text_clock", "kind": "equals", "signal": "top.clk", "expected": "1", "clock": "top.text"}),
    ] {
        let manifest = Scratch::write(
            "assert.json",
            json!({
                "targets": [{"source": "files", "paths": [fst]}],
                "assertions": [check, {"id": "clk_known", "kind": "no_x_z", "signal": "top.clk", "start": 5}]
            })
            .to_string(),
        );
        let (status, report) = wq(&["assert", &manifest.arg()]);
        assert_eq!(status, 1, "{report}");
        assert_eq!(report["passed"], 1);
        assert_eq!(report["failed"], 0);
        assert_eq!(report["errored"], 1);
        let records = report["records"].as_array().unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record["assertion"], check["id"]);
        assert_eq!(record["status"], "errored");
        assert_eq!(record["reason"], "unsupported");
        assert_eq!(record["signal"], "top.text");
        let message = record["message"].as_str().unwrap();
        assert!(message.contains("top.text"), "{message}");
        assert!(message.contains("variable-length string"), "{message}");
    }
}

#[test]
fn a_selected_string_cannot_pass_a_diff() {
    let reference_path = fixture("strings.fst");
    let candidate = Scratch::write("candidate.fst", string_record(0, &w::string(0, b"other")));
    let candidate_path = candidate.arg();
    let command = ["diff", &reference_path, &candidate_path];
    let selections: &[&[&str]] = &[
        &[],
        &["--signals", "top.text"],
        &["--map", "top.text,top.clk"],
        &["--map", "top.clk,top.text"],
        &[
            "--align-ref",
            "top.text,rising,1",
            "--align-cand",
            "top.clk,falling,1",
            "--signals",
            "top.clk",
        ],
    ];
    for &flags in selections {
        let (status, report) = wq(&[&command[..], flags].concat());
        assert_eq!(status, 1, "{report}");
        assert_eq!(report["error"]["code"], "unsupported");
        let message = report["error"]["message"].as_str().unwrap();
        assert!(message.contains("top.text"), "{message}");
        assert!(message.contains("variable-length string"), "{message}");
    }
    let (status, report) = wq(&[&command[..], &["--signals", "top.clk"]].concat());
    assert_eq!(status, 0, "{report}");
    assert_eq!(report["signal_count"], 1);
    assert_eq!(report["pass"], true);

    let manifest = Scratch::write(
        "assert.json",
        json!({
            "targets": [{"source": "files", "paths": [candidate_path]}],
            "assertions": [
                {"id": "all", "kind": "diff", "reference": reference_path},
                {"id": "text", "kind": "diff", "reference": reference_path, "signals": ["top.text"]},
                {"id": "clock", "kind": "diff", "reference": reference_path, "signals": ["top.clk"]}
            ]
        })
        .to_string(),
    );
    let (status, report) = wq(&["assert", &manifest.arg()]);
    assert_eq!(status, 1, "{report}");
    assert_eq!(report["passed"], 1);
    assert_eq!(report["failed"], 0);
    assert_eq!(report["errored"], 2);
    let records = report["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    for (record, id) in records.iter().zip(["all", "text"]) {
        assert_eq!(record["assertion"], id);
        assert_eq!(record["status"], "errored");
        assert_eq!(record["reason"], "unsupported");
        assert_eq!(record["signal"], "top.text");
    }
}

#[test]
fn every_scope_and_variable_kind_is_read_under_its_own_name() {
    // An FST laid out by hand with one scope of every scope type and one
    // variable of every variable type the hierarchy defines, so a kind no
    // simulator among the fixtures writes is read like the rest.
    const REAL: [u8; 4] = [3, 4, 20, 29];
    const PORT: u8 = 18;
    let mut hier = Vec::new();
    let mut widths = Vec::new();
    for kind in 0..=22u8 {
        w::scope(&mut hier, kind, &format!("s{kind}"));
        w::var(&mut hier, 16, "w", 1, 0);
        widths.push(1);
        w::upscope(&mut hier);
    }
    w::scope(&mut hier, 0, "vars");
    for kind in 0..=29u8 {
        // A port's length delimits its bits: three characters per bit and two.
        let length = if kind == PORT { 3 * 8 + 2 } else { 8 };
        widths.push(if REAL.contains(&kind) { 0 } else { 8 });
        w::var(&mut hier, kind, &format!("v{kind}"), length, 0);
    }
    w::upscope(&mut hier);
    let build = |hier: &[u8], widths: &[u32]| {
        let frame = w::frame_of(widths);
        let data = w::section(0, 0, widths, &[0], Some(&frame), &[]);
        let mut file = w::header(0, -9, "writer", "");
        file.extend(data);
        file.extend(w::geometry(widths));
        file.extend(w::hierarchy(hier));
        w::finish(file)
    };
    let trace = parse_fst(&build(&hier, &widths)).unwrap();
    let scopes = [
        ScopeKind::Module,
        ScopeKind::Task,
        ScopeKind::Function,
        ScopeKind::Begin,
        ScopeKind::Fork,
        ScopeKind::Generate,
        ScopeKind::Struct,
        ScopeKind::Union,
        ScopeKind::Class,
        ScopeKind::Interface,
        ScopeKind::Package,
        ScopeKind::Program,
        ScopeKind::VhdlArchitecture,
        ScopeKind::VhdlProcedure,
        ScopeKind::VhdlFunction,
        ScopeKind::VhdlRecord,
        ScopeKind::VhdlProcess,
        ScopeKind::VhdlBlock,
        ScopeKind::VhdlForGenerate,
        ScopeKind::VhdlIfGenerate,
        ScopeKind::VhdlGenerate,
        ScopeKind::VhdlPackage,
        ScopeKind::SvArray,
    ];
    for (kind, expected) in scopes.iter().enumerate() {
        assert_eq!(
            scope_kind(&trace, &format!("s{kind}")),
            *expected,
            "scope type {kind}"
        );
    }
    let vars = [
        (VarKind::Event, "event"),
        (VarKind::Integer, "integer"),
        (VarKind::Parameter, "parameter"),
        (VarKind::Real, "real"),
        (VarKind::RealParameter, "real_parameter"),
        (VarKind::Reg, "reg"),
        (VarKind::Supply0, "supply0"),
        (VarKind::Supply1, "supply1"),
        (VarKind::Time, "time"),
        (VarKind::Tri, "tri"),
        (VarKind::Triand, "triand"),
        (VarKind::Trior, "trior"),
        (VarKind::Trireg, "trireg"),
        (VarKind::Tri0, "tri0"),
        (VarKind::Tri1, "tri1"),
        (VarKind::Wand, "wand"),
        (VarKind::Wire, "wire"),
        (VarKind::Wor, "wor"),
        (VarKind::Port, "port"),
        (VarKind::SparseArray, "sparse_array"),
        (VarKind::Realtime, "realtime"),
        (VarKind::String, "string"),
        (VarKind::Bit, "bit"),
        (VarKind::Logic, "logic"),
        (VarKind::Int, "int"),
        (VarKind::ShortInt, "shortint"),
        (VarKind::LongInt, "longint"),
        (VarKind::Byte, "byte"),
        (VarKind::Enum, "enum"),
        (VarKind::ShortReal, "shortreal"),
    ];
    for (kind, (expected, name)) in vars.iter().enumerate() {
        let declaration = declaration(&trace, &format!("vars.v{kind}"));
        assert_eq!(declaration.kind, *expected, "variable type {kind}");
        assert_eq!(declaration.kind.name(), *name, "variable type {kind}");
        assert_eq!(declaration.width, if expected.is_real() { 64 } else { 8 });
    }

    // A port whose length does not delimit the bits the geometry gives it
    // is declared one way in the hierarchy and another in the geometry.
    let mut other = hier.clone();
    let entry = other
        .windows(6)
        .position(|bytes| bytes == [PORT, 0, b'v', b'1', b'8', 0])
        .unwrap();
    other[entry + 6] = 3 * 7 + 2;
    let error = parse_fst(&build(&other, &widths)).expect_err("a corrupt file");
    assert!(
        matches!(error.kind, wavequery::fst::ErrorKind::Corrupt(ref text) if text.contains("`v18` is declared one way")),
        "{error}"
    );
    for excess in [1, 2] {
        other[entry + 6] = 3 * 8 + 2 + excess;
        let error = parse_fst(&build(&other, &widths)).expect_err("invalid port length");
        assert!(matches!(error.kind, wavequery::fst::ErrorKind::Corrupt(_)));
    }
}

#[test]
fn every_cut_is_rejected_and_corruption_of_fst_fixtures_does_not_panic() {
    for name in [
        "sv/verilator_sv.fst",
        "sv/icarus_sv.fst",
        "vhdl/nine.fst",
        "vhdl/ext.fst",
        "vhdl/latin.fst",
        "port/port.fst",
        "strings.fst",
    ] {
        let bytes = read(name);
        assert!(parse_fst(&bytes).is_ok(), "{name}");
        for cut in 0..bytes.len() {
            assert!(
                parse_fst(&bytes[..cut]).is_err(),
                "{name}: the first {cut} of {} bytes parse as a trace",
                bytes.len()
            );
        }
        let stride = (bytes.len() / 50).max(1);
        let mut tried = 0;
        for at in (0..bytes.len()).step_by(stride) {
            for mask in [0x01u8, 0x80, 0xff] {
                let mut corrupt = bytes.clone();
                corrupt[at] ^= mask;
                tried += 1;
                let outcome = std::panic::catch_unwind(|| {
                    let _ = parse_fst(&corrupt);
                });
                assert!(outcome.is_ok(), "{name} byte {at} ^ {mask:#x} panics");
            }
        }
        let file = Scratch::write("corrupt.fst", &bytes);
        for at in (0..bytes.len()).step_by(stride * 4) {
            let mut corrupt = bytes.clone();
            corrupt[at] ^= 0xff;
            std::fs::write(file.path(), &corrupt).unwrap();
            let status = std::process::Command::new(env!("CARGO_BIN_EXE_wq"))
                .args(["info", &file.arg()])
                .output()
                .expect("wq runs")
                .status
                .code();
            assert!(
                matches!(status, Some(0..=2)),
                "{name} byte {at}: wq exits with {status:?}"
            );
        }
        println!("{name}: {tried} corrupted files parsed");
    }
}

#[test]
fn a_port_vcd2fst_wrote_is_listed_and_its_changes_skipped() {
    let file = fixture("port/port.fst");
    let trace = parse_fst(&read("port/port.fst")).unwrap();
    for (name, width) in [("top.clk", 1), ("top.bus[1:0]", 2)] {
        let port = declaration(&trace, name);
        assert_eq!(port.kind, VarKind::Port, "{name}");
        assert_eq!(port.width, width, "{name}");
        assert_eq!(port.skipped.map(|r| r.name()), Some("port_strength"));
    }
    let page = signals(&file);
    assert_eq!(declared(&page, "top.bus[1:0]")["skipped"], "port_strength");
    assert!(declared(&page, "top.w").get("skipped").is_none());
    assert_eq!(
        transitions(&file, "top.w")["events"],
        json!([{"at": 0, "value": "0"}, {"at": 1, "value": "1"}, {"at": 2, "value": "0"}])
    );
}

#[test]
fn edge_measurements_reject_a_port_with_skipped_values() {
    let file = fixture("port/port.fst");
    for args in [
        &["sample", &file, "--clock", "top.clk", "--signals", "top.w"][..],
        &["period", &file, "--signal", "top.clk"],
        &["period", &file, "--signal", "top.clk", "--minus", "top.w"],
        &[
            "delay",
            &file,
            "--trigger",
            "top.clk",
            "--response",
            "top.w",
        ],
        &[
            "delay",
            &file,
            "--trigger",
            "top.w",
            "--response",
            "top.clk",
        ],
    ] {
        let (status, page) = wq(args);
        assert_eq!(status, 1, "{args:?}: {page}");
        assert_eq!(page["error"]["code"], "unsupported");
        let message = page["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("top.clk") && message.contains("port_strength"),
            "{message}"
        );
    }

    // The adjacent wire still supplies a rising edge at tick 1.
    let (status, page) = wq(&["sample", &file, "--clock", "top.w", "--signals", "top.w"]);
    assert_eq!(status, 0, "{page}");
    assert_eq!(
        page["rows"],
        json!([{"at": 1, "edge": "rising", "clean": true, "values": ["0"]}])
    );
}

#[test]
fn extended_vhdl_identifiers_name_and_label_their_enum_tables() {
    let page = signals(&fixture("vhdl/ext.fst"));
    let spaced = table_of(&page, "ext.a");
    assert_eq!(spaced["name"], r"\state name\");
    assert_eq!(
        spaced["labels"][1],
        json!({"value": "00000001", "label": r"\no ack\"})
    );
    let plain = table_of(&page, "ext.b");
    assert_eq!(plain["name"], "state_t");
    let labels: Vec<_> = plain["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["label"].as_str().unwrap())
        .collect();
    // The labels as ext.vhd spells them.
    assert_eq!(labels, ["idle", r"\no ack\", r"\a\\b\", r#"\q"uote\"#]);
}

#[test]
fn a_latin1_enum_name_preserves_discovery_and_wire_transitions() {
    let file = fixture("vhdl/latin.fst");
    assert_eq!(
        table_of(&signals(&file), "latin.state"),
        json!({
            "name": "état",
            "labels": [
                {"value": "00000000", "label": "idle"},
                {"value": "00000001", "label": "ready"}
            ]
        })
    );
    // GHDL uses femtosecond ticks. The wire changes at 1 and 2 ns.
    assert_eq!(
        transitions(&file, "latin.wire")["events"],
        json!([
            {"at": 0, "value": "0"},
            {"at": 1_000_000, "value": "1"},
            {"at": 2_000_000, "value": "0"}
        ])
    );
}
