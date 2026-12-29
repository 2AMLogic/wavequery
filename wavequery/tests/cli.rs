//! End-to-end tests of the `wq` command: one bounded JSON document per
//! query, deterministic field order, and a JSON diagnostic on every failure.

mod common;

use common::{assert_json_text_close, close, counter_trace, raw_file, Sample, Scratch};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output};

const DC_TITLE: &str = "wavequery dc fixture: source swept from 0 v to 1 v";
const MULTI_TITLE: &str = "wavequery multi-plot fixture: ac, dc and tran from one run";
const RAW_FILES: [&str; 8] = [
    "dc_ascii.raw",
    "dc_binary.raw",
    "tran_ascii.raw",
    "tran_binary.raw",
    "ac_ascii.raw",
    "ac_binary.raw",
    "multi_ascii.raw",
    "multi_binary.raw",
];

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// `args` followed by `extra`.
fn with<'a>(args: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    args.iter().chain(extra).copied().collect()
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

fn names(document: &Value) -> Vec<&str> {
    document["signals"]
        .as_array()
        .expect("a signal list")
        .iter()
        .map(|signal| signal["name"].as_str().expect("a name"))
        .collect()
}

fn times(document: &Value) -> Vec<Value> {
    document["events"]
        .as_array()
        .expect("an event list")
        .iter()
        .map(|event| event["at"].clone())
        .collect()
}

fn prefix(document: &Value, key: &str, count: usize) -> Value {
    Value::Array(document[key].as_array().expect("a list")[..count].to_vec())
}

#[test]
fn info_prints_each_format_in_a_fixed_field_order() {
    let file = Scratch::write("counter.vcd", counter_trace(4));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":10,"unit":"ps"}},"#,
            r#""date":"Tuesday noon","version":"synthetic bench","end_time":20,"scopes":2,"signals":9}}"#
        ),
        file.arg()
    ) + "\n";
    let first = wq(&["info", &file.arg()]).stdout;
    assert_eq!(first, expected.as_bytes());
    assert_eq!(wq(&["info", &file.arg()]).stdout, first);

    let file = Scratch::write(
        "counter.vcd",
        "$var wire 1 ! a $end $enddefinitions $end 0! #6 1!",
    );
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":null,"date":null,"version":null,"#,
            r#""end_time":6,"scopes":0,"signals":1}}"#
        ),
        file.arg()
    ) + "\n";
    assert_eq!(wq(&["info", &file.arg()]).stdout, expected.as_bytes());

    let file = fixture("dc_ascii.raw");
    let expected = format!(
        concat!(
            r#"{{"format":"raw","file":"{}","plot":{{"index":0,"plotname":"DC transfer characteristic"}},"#,
            r#""scale":{{"name":"v(v-sweep)","kind":"voltage"}},"limit":1000,"plots":[{{"index":0,"#,
            r#""plotname":"DC transfer characteristic","title":"{}","#,
            r#""date":"Tue Dec 15 23:39:00  2026","flags":["real"],"points":5,"variables":3,"#,
            r#""scale":{{"name":"v(v-sweep)","kind":"voltage","start":0.0,"end":1.0}}}}],"truncated":false}}"#
        ),
        file, DC_TITLE
    ) + "\n";
    assert_eq!(wq(&["info", &file]).stdout, expected.as_bytes());
}

#[test]
fn info_bounds_the_plot_list() {
    for name in ["multi_ascii.raw", "multi_binary.raw"] {
        let file = fixture(name);
        let (_, full) = ok(&["info", &file]);
        let plots = full["plots"].as_array().expect("plots").clone();
        assert_eq!(plots.len(), 3);
        assert_eq!(full["truncated"], false);
        assert_eq!(full["limit"], 1000);
        assert_eq!(
            plots[1],
            json!({
                "index": 1,
                "plotname": "DC transfer characteristic",
                "title": MULTI_TITLE,
                "date": "Tue Dec 15 23:39:00  2026",
                "flags": ["real"],
                "points": 3,
                "variables": 4,
                "scale": {"name": "v(v-sweep)", "kind": "voltage", "start": 0.0, "end": 1.0}
            })
        );
        assert_eq!(plots[0]["plotname"], "AC Analysis");
        assert_eq!(plots[0]["flags"], json!(["complex"]));
        assert_eq!(plots[0]["scale"]["name"], "frequency");
        close(&plots[0]["scale"]["start"]["re"], 1.0);
        close(&plots[0]["scale"]["end"]["re"], 10.0);
        assert_eq!(plots[2]["points"], 69);

        for (limit, count, truncated) in [(0, 0, true), (3, 3, false), (2, 2, true)] {
            let (_, page) = ok(&["info", &file, "--limit", &limit.to_string()]);
            assert_eq!(page["plots"], Value::Array(plots[..count].to_vec()));
            assert_eq!(page["truncated"], truncated, "limit {limit}");
        }
    }
}

#[test]
fn signals_list_vcd_declarations_with_filters_and_limits() {
    let file = Scratch::write("counter.vcd", counter_trace(4));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":10,"unit":"ps"}},"limit":1000,"signals":["#,
            r#"{{"index":0,"name":"top.clk","kind":"wire","width":1,"range":null}},"#,
            r#"{{"index":1,"name":"top.ready","kind":"reg","width":1,"range":null}},"#,
            r#"{{"index":2,"name":"top.count[7:0]","kind":"logic","width":8,"range":{{"left":7,"right":0}}}},"#,
            r#"{{"index":3,"name":"top.monitor","kind":"real","width":64,"range":null}},"#,
            r#"{{"index":4,"name":"top.valid","kind":"reg","width":1,"range":null}},"#,
            r#"{{"index":5,"name":"top.rst_n","kind":"wire","width":1,"range":null}},"#,
            r#"{{"index":6,"name":"top.sink.clk_in","kind":"wire","width":1,"range":null}},"#,
            r#"{{"index":7,"name":"top.sink.data[0:7]","kind":"wire","width":8,"range":{{"left":0,"right":7}}}},"#,
            r#"{{"index":8,"name":"top.sink.sensed","kind":"real","width":64,"range":null}}],"truncated":false}}"#
        ),
        file.arg()
    ) + "\n";
    let (_, full) = ok(&["signals", &file.arg()]);
    assert_eq!(wq(&["signals", &file.arg()]).stdout, expected.as_bytes());
    assert_eq!(names(&full).len(), 9);
    assert_eq!(
        full["signals"][2],
        json!({"index":2,"name":"top.count[7:0]","kind":"logic","width":8,"range":{"left":7,"right":0}})
    );

    for (limit, count, truncated) in [(9, 9, false), (8, 8, true), (0, 0, true)] {
        let (_, page) = ok(&["signals", &file.arg(), "--limit", &limit.to_string()]);
        assert_eq!(page["signals"], prefix(&full, "signals", count));
        assert_eq!(page["truncated"], truncated, "limit {limit}");
    }

    for (options, expected, truncated) in [
        (
            vec!["--scope", "top.sink"],
            vec!["top.sink.clk_in", "top.sink.data[0:7]", "top.sink.sensed"],
            false,
        ),
        (
            vec!["--scope", "top.sink", "--limit", "3"],
            vec!["top.sink.clk_in", "top.sink.data[0:7]", "top.sink.sensed"],
            false,
        ),
        (
            vec!["--scope", "top.sink", "--limit", "2"],
            vec!["top.sink.clk_in", "top.sink.data[0:7]"],
            true,
        ),
        (
            vec!["--scope", "top", "--filter", "clk"],
            vec!["top.clk", "top.sink.clk_in"],
            false,
        ),
        (vec!["--filter", "[0:7]"], vec!["top.sink.data[0:7]"], false),
        (
            vec!["--filter", "clk", "--limit", "1"],
            vec!["top.clk"],
            true,
        ),
        (vec!["--scope", "sink"], vec![], false),
        (vec!["--filter", "nomatch"], vec![], false),
    ] {
        let (_, page) = ok(&with(&["signals", &file.arg()], &options));
        assert_eq!(names(&page), expected, "{options:?}");
        assert_eq!(page["truncated"], truncated, "{options:?}");
        for signal in page["signals"].as_array().unwrap() {
            let index = signal["index"].as_u64().unwrap() as usize;
            assert_eq!(full["signals"][index], *signal);
        }
    }
}

#[test]
fn signals_list_raw_variables_within_a_limit() {
    for name in ["dc_ascii.raw", "dc_binary.raw"] {
        let file = fixture(name);
        let expected = format!(
            concat!(
                r#"{{"format":"raw","file":"{}","plot":{{"index":0,"plotname":"DC transfer characteristic"}},"#,
                r#""scale":{{"name":"v(v-sweep)","kind":"voltage"}},"limit":1000,"signals":["#,
                r#"{{"index":0,"name":"v(v-sweep)","kind":"voltage"}},"#,
                r#"{{"index":1,"name":"v(in)","kind":"voltage"}},"#,
                r#"{{"index":2,"name":"i(v1)","kind":"current"}}],"truncated":false}}"#
            ),
            file
        ) + "\n";
        assert_eq!(wq(&["signals", &file]).stdout, expected.as_bytes());
        for (limit, count, truncated) in [(0, 0, true), (3, 3, false), (2, 2, true)] {
            let (_, page) = ok(&["signals", &file, "--limit", &limit.to_string()]);
            assert_eq!(names(&page), ["v(v-sweep)", "v(in)", "i(v1)"][..count]);
            assert_eq!(page["truncated"], truncated, "limit {limit}");
            for (index, signal) in page["signals"].as_array().unwrap().iter().enumerate() {
                assert_eq!(signal["index"], index);
            }
        }
        let (_, page) = ok(&["signals", &file, "--filter", "i("]);
        assert_eq!(names(&page), ["i(v1)"]);
        assert_eq!(page["signals"][0]["kind"], "current");
        let (_, page) = ok(&["signals", &file, "--filter", "(v1)", "--limit", "0"]);
        assert_eq!(page["truncated"], true);
    }

    let file = fixture("multi_ascii.raw");
    let (_, page) = ok(&["signals", &file, "--plot", "AC Analysis", "--limit", "2"]);
    assert_eq!(names(&page), ["frequency", "v(in)"]);
    assert_eq!(page["plot"], json!({"index": 0, "plotname": "AC Analysis"}));
    assert_eq!(
        page["scale"],
        json!({"name": "frequency", "kind": "frequency"})
    );
    assert_eq!(page["truncated"], true);

    let file = fixture("dc_ascii.raw");
    assert_eq!(
        err(&["signals", &file, "--scope", "top"], 1, "unsupported"),
        format!("`--scope` names a VCD scope; `{file}` holds a SPICE rawfile")
    );
}

#[test]
fn slice_merges_selected_vcd_signals_from_their_initial_values() {
    let file = Scratch::write("counter.vcd", counter_trace(4));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":10,"unit":"ps"}},"signals":[{{"index":0,"name":"top.clk"}},{{"index":4,"name":"top.valid"}},{{"index":5,"name":"top.rst_n"}}],"#,
            r#""start":4,"end":10,"max_events":1000,"#,
            r#""initial":[{{"index":0,"signal":"top.clk","value":"0"}},"#,
            r#"{{"index":4,"signal":"top.valid","value":"1"}},"#,
            r#"{{"index":5,"signal":"top.rst_n","value":"1"}}],"#,
            r#""events":[{{"at":4,"index":4,"signal":"top.valid","value":"1"}},"#,
            r#"{{"at":4,"index":5,"signal":"top.rst_n","value":"1"}},"#,
            r#"{{"at":5,"index":0,"signal":"top.clk","value":"1"}},"#,
            r#"{{"at":10,"index":0,"signal":"top.clk","value":"0"}}],"truncated":false}}"#
        ),
        file.arg()
    ) + "\n";
    let args = [
        "slice",
        &file.arg(),
        "--signals",
        "top.clk,top.valid,top.rst_n",
        "--start",
        "4",
        "--end",
        "10",
    ];
    assert_eq!(wq(&args).stdout, expected.as_bytes());

    let (_, full) = ok(&args);
    for (max_events, count, truncated) in [(0, 0, true), (4, 4, false), (3, 3, true)] {
        let (_, page) = ok(&with(&args, &["--max-events", &max_events.to_string()]));
        assert_eq!(page["events"], prefix(&full, "events", count));
        assert_eq!(page["truncated"], truncated, "max_events {max_events}");
        assert_eq!(page["initial"], full["initial"]);
    }

    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "top.sink.clk_in,top.clk,top.sink.data[0:7]",
        "--start",
        "4",
        "--end",
        "10",
    ]);
    assert_eq!(
        page["signals"],
        json!([
            {"index": 6, "name": "top.sink.clk_in"},
            {"index": 7, "name": "top.sink.data[0:7]"}
        ])
    );
    assert_eq!(
        page["initial"],
        json!([
            {"index": 6, "signal": "top.sink.clk_in", "value": "0"},
            {"index": 7, "signal": "top.sink.data[0:7]", "value": "00000000"}
        ])
    );
    assert_eq!(
        page["events"],
        json!([
            {"at": 5, "index": 6, "signal": "top.sink.clk_in", "value": "1"},
            {"at": 5, "index": 7, "signal": "top.sink.data[0:7]", "value": "00000001"},
            {"at": 10, "index": 6, "signal": "top.sink.clk_in", "value": "0"}
        ])
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "#6,#2",
        "--start",
        "4",
        "--end",
        "10",
    ]);
    assert_eq!(
        page["signals"],
        json!([
            {"index": 6, "name": "top.sink.clk_in"},
            {"index": 2, "name": "top.count[7:0]"}
        ])
    );

    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "top.monitor",
        "--start",
        "5",
        "--end",
        "5",
    ]);
    assert_eq!(
        page["initial"],
        json!([{"index": 3, "signal": "top.monitor", "value": 0.25}])
    );
    assert_eq!(
        page["events"],
        json!([{"at": 5, "index": 3, "signal": "top.monitor", "value": 0.25}])
    );

    let file = Scratch::write(
        "late.vcd",
        "$scope module m $end $var wire 1 ! a $end $var wire 1 ? b $end $upscope $end $enddefinitions $end 0! #5 1? #6 1!",
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m.a,m.b",
        "--start",
        "0",
        "--end",
        "10",
    ]);
    assert_eq!(
        page["initial"],
        json!([{"index": 0, "signal": "m.a", "value": "0"}, {"index": 1, "signal": "m.b", "value": null}])
    );
    assert_eq!(times(&page), [json!(0), json!(5), json!(6)]);
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m.b",
        "--start",
        "20",
        "--end",
        "30",
    ]);
    assert_eq!(
        page["initial"],
        json!([{"index": 1, "signal": "m.b", "value": "1"}])
    );
    assert_eq!(page["events"], json!([]));

    assert_eq!(
        err(
            &[
                "slice",
                &file.arg(),
                "--signals",
                "m.a",
                "--start",
                "10",
                "--end",
                "0"
            ],
            1,
            "invalid_window"
        ),
        "`--start` 10 is after `--end` 0"
    );
    assert_eq!(
        err(
            &[
                "slice",
                &file.arg(),
                "--signals",
                "m.a",
                "--start",
                "1.5",
                "--end",
                "10"
            ],
            2,
            "invalid_arguments"
        ),
        "`--start` expects whole ticks for a VCD file, got `1.5`"
    );
    assert_eq!(
        err(
            &[
                "slice",
                &file.arg(),
                "--signals",
                "m.a",
                "--start",
                "-1",
                "--end",
                "10"
            ],
            2,
            "invalid_arguments"
        ),
        "`--start` expects whole ticks for a VCD file, got `-1`"
    );
    assert_eq!(
        err(
            &[
                "slice",
                &file.arg(),
                "--signals",
                "m.a,m.nope",
                "--start",
                "0",
                "--end",
                "10"
            ],
            1,
            "unknown_signal"
        ),
        format!("no VCD signal named `m.nope` in `{}`", file.arg())
    );
}

#[test]
fn slice_filters_before_it_counts_against_the_cap() {
    let mut input = String::from(
        "$scope module m $end $var wire 1 ! busy $end $var wire 1 ? late $end $upscope $end $enddefinitions $end 0! 0?\n",
    );
    let mut level = 1;
    for tick in 1..=50 {
        input.push_str(&format!("#{tick} {level}!\n"));
        level = 1 - level;
    }
    input.push_str("#100 1?\n");
    let file = Scratch::write("busy.vcd", input);

    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m.late",
        "--start",
        "1",
        "--end",
        "200",
        "--max-events",
        "1",
    ]);
    assert_eq!(
        page["events"],
        json!([{"at": 100, "index": 1, "signal": "m.late", "value": "1"}])
    );
    assert_eq!(page["truncated"], false);
    assert_eq!(
        page["initial"],
        json!([{"index": 1, "signal": "m.late", "value": "0"}])
    );

    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m.busy",
        "--start",
        "1",
        "--end",
        "200",
        "--max-events",
        "1",
    ]);
    assert_eq!(
        page["events"],
        json!([{"at": 1, "index": 0, "signal": "m.busy", "value": "1"}])
    );
    assert_eq!(page["truncated"], true);

    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m.late,m.busy",
        "--start",
        "49",
        "--end",
        "100",
        "--max-events",
        "3",
    ]);
    assert_eq!(
        page["events"],
        json!([
            {"at": 49, "index": 0, "signal": "m.busy", "value": "1"},
            {"at": 50, "index": 0, "signal": "m.busy", "value": "0"},
            {"at": 100, "index": 1, "signal": "m.late", "value": "1"}
        ])
    );
    assert_eq!(page["truncated"], false);
}

#[test]
fn slice_returns_native_raw_samples() {
    for name in ["dc_ascii.raw", "dc_binary.raw"] {
        let file = fixture(name);
        let expected = format!(
            concat!(
                r#"{{"format":"raw","file":"{}","plot":{{"index":0,"plotname":"DC transfer characteristic"}},"#,
                r#""scale":{{"name":"v(v-sweep)","kind":"voltage"}},"signals":[{{"index":1,"name":"v(in)"}},{{"index":2,"name":"i(v1)"}}],"#,
                r#""start":0.25,"end":0.75,"max_events":1000,"#,
                r#""initial":[{{"index":1,"signal":"v(in)","value":0.25}},"#,
                r#"{{"index":2,"signal":"i(v1)","value":-0.00025}}],"#,
                r#""events":[{{"at":0.25,"index":1,"signal":"v(in)","value":0.25}},{{"at":0.25,"index":2,"signal":"i(v1)","value":-0.00025}},"#,
                r#"{{"at":0.5,"index":1,"signal":"v(in)","value":0.5}},{{"at":0.5,"index":2,"signal":"i(v1)","value":-0.0005}},"#,
                r#"{{"at":0.75,"index":1,"signal":"v(in)","value":0.75}},{{"at":0.75,"index":2,"signal":"i(v1)","value":-0.00075}}],"truncated":false}}"#
            ),
            file
        ) + "\n";
        let args = [
            "slice",
            &file,
            "--signals",
            "v(in), i(v1)",
            "--start",
            "0.25",
            "--end",
            "0.75",
        ];
        assert_eq!(wq(&args).stdout, expected.as_bytes());

        let (_, page) = ok(&[
            "slice",
            &file,
            "--signals",
            "v(in)",
            "--start",
            "-1",
            "--end",
            "0",
        ]);
        assert_eq!(
            page["initial"],
            json!([{"index": 1, "signal": "v(in)", "value": null}])
        );
        assert_eq!(
            page["events"],
            json!([{"at": 0.0, "index": 1, "signal": "v(in)", "value": 0.0}])
        );
    }

    let file = fixture("tran_interp_ascii.raw");
    let args = [
        "slice",
        &file,
        "--signals",
        "v(in),v(out)",
        "--start",
        "5e-7",
        "--end",
        "2e-6",
    ];
    let (_, full) = ok(&args);
    assert_eq!(
        full["initial"],
        json!([{"index": 1, "signal": "v(in)", "value": 0.0}, {"index": 2, "signal": "v(out)", "value": 0.0}])
    );
    assert_eq!(
        full["events"],
        json!([
            {"at": 1e-6, "index": 1, "signal": "v(in)", "value": 1.0},
            {"at": 1e-6, "index": 2, "signal": "v(out)", "value": 0.0004998332893615752},
            {"at": 2e-6, "index": 1, "signal": "v(in)", "value": 1.0},
            {"at": 2e-6, "index": 2, "signal": "v(out)", "value": 0.001498833864667352}
        ])
    );
    for (max_events, count, truncated) in [(0, 0, true), (4, 4, false), (3, 3, true)] {
        let (_, page) = ok(&with(&args, &["--max-events", &max_events.to_string()]));
        assert_eq!(page["events"], prefix(&full, "events", count));
        assert_eq!(page["truncated"], truncated, "max_events {max_events}");
    }
    let (_, page) = ok(&[
        "slice",
        &file,
        "--signals",
        "v(out)",
        "--start",
        "1e-6",
        "--end",
        "1e-6",
    ]);
    assert_eq!(
        page["initial"],
        json!([{"index": 2, "signal": "v(out)", "value": 0.0004998332893615752}])
    );
    assert_eq!(
        page["events"],
        json!([{"at": 1e-6, "index": 2, "signal": "v(out)", "value": 0.0004998332893615752}])
    );

    let file = fixture("ac_ascii.raw");
    let (_, page) = ok(&[
        "slice",
        &file,
        "--signals",
        "frequency,v(out)",
        "--start",
        "10",
        "--end",
        "100",
    ]);
    assert_eq!(page["events"].as_array().unwrap().len(), 4);
    close(&page["initial"][0]["value"]["re"], 10.0);
    close(&page["events"][0]["value"]["re"], 10.0);
    close(&page["events"][1]["value"]["re"], 0.9960676824071726);
    close(&page["events"][1]["value"]["im"], -0.0625847782705717);
    close(&page["events"][3]["value"]["re"], 0.7169568003248976);
    assert_eq!(page["events"][0]["signal"], "frequency");
    assert_eq!(page["events"][1]["signal"], "v(out)");
    close(&page["events"][1]["at"]["re"], 10.0);
    close(&page["events"][3]["at"]["re"], 100.0);

    let file = fixture("multi_binary.raw");
    let (_, page) = ok(&[
        "slice",
        &file,
        "--plot",
        "2",
        "--signals",
        "v(out)",
        "--start",
        "0",
        "--end",
        "0",
    ]);
    assert_eq!(
        page["plot"],
        json!({"index": 2, "plotname": "Transient Analysis"})
    );
    assert_eq!(page["scale"], json!({"name": "time", "kind": "time"}));
    assert_eq!(
        page["events"],
        json!([{"at": 0.0, "index": 2, "signal": "v(out)", "value": 0.0}])
    );

    let file = fixture("dc_ascii.raw");
    assert_eq!(
        err(
            &[
                "slice",
                &file,
                "--signals",
                "v(in),v(nope)",
                "--start",
                "0",
                "--end",
                "1"
            ],
            1,
            "unknown_signal"
        ),
        format!("no variable named `v(nope)` in `{file}` plot 0")
    );
    assert_eq!(
        err(
            &[
                "slice",
                &file,
                "--signals",
                "v(in)",
                "--start",
                "0.75",
                "--end",
                "0.25"
            ],
            1,
            "invalid_window"
        ),
        "`--start` 0.75 is after `--end` 0.25"
    );
}

#[test]
fn transitions_page_through_one_vcd_signal() {
    let file = Scratch::write("counter.vcd", counter_trace(4));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":10,"unit":"ps"}},"signal":"top.sink.clk_in","#,
            r#""start":0,"end":20,"max_events":1000,"#,
            r#""events":[{{"at":0,"value":"x"}},{{"at":2,"value":"0"}},{{"at":5,"value":"1"}},"#,
            r#"{{"at":10,"value":"0"}},{{"at":15,"value":"1"}},{{"at":20,"value":"0"}}],"truncated":false}}"#
        ),
        file.arg()
    ) + "\n";
    let args = ["transitions", &file.arg(), "--signal", "top.sink.clk_in"];
    assert_eq!(wq(&args).stdout, expected.as_bytes());

    let (_, full) = ok(&args);
    for (max_events, count, truncated) in [(0, 0, true), (6, 6, false), (5, 5, true)] {
        let (_, page) = ok(&with(&args, &["--max-events", &max_events.to_string()]));
        assert_eq!(times(&page), times(&full)[..count]);
        assert_eq!(page["truncated"], truncated, "max_events {max_events}");
    }
    let (_, page) = ok(&with(&args, &["--start", "5", "--end", "15"]));
    assert_eq!(
        page["events"],
        json!([{"at": 5, "value": "1"}, {"at": 10, "value": "0"}, {"at": 15, "value": "1"}])
    );
    assert_eq!(page["start"], 5);
    assert_eq!(page["end"], 15);
    let (_, page) = ok(&["transitions", &file.arg(), "--signal", "#7", "--end", "5"]);
    assert_eq!(page["signal"], "top.sink.data[0:7]");
    assert_eq!(
        page["events"],
        json!([
            {"at": 0, "value": "xxxxxxxx"},
            {"at": 2, "value": "00000000"},
            {"at": 5, "value": "00000001"}
        ])
    );

    for name in RAW_FILES {
        let file = fixture(name);
        assert_eq!(
            err(
                &["transitions", &file, "--signal", "v(in)"],
                1,
                "unsupported"
            ),
            format!("`transitions` reads VCD files; `{file}` holds a SPICE rawfile")
        );
    }
}

#[test]
fn crossings_interpolate_real_signals() {
    let file = fixture("tran_interp_ascii.raw");
    let expected = format!(
        concat!(
            r#"{{"format":"raw","file":"{}","plot":{{"index":0,"plotname":"Transient Analysis"}},"#,
            r#""scale":{{"name":"time","kind":"time"}},"signal":"v(in)","threshold":0.5,"#,
            r#""edge":"either","hysteresis":0.0,"start":0.0,"end":2e-6,"limit":1000,"crossings":[5e-7],"truncated":false}}"#
        ),
        file
    ) + "\n";
    let args = [
        "crossings",
        &file,
        "--signal",
        "v(in)",
        "--threshold",
        "0.5",
    ];
    assert_eq!(wq(&args).stdout, expected.as_bytes());

    for (options, expected, truncated) in [
        (vec!["--edge", "rising"], json!([5e-7]), false),
        (vec!["--edge", "falling"], json!([]), false),
        (vec!["--limit", "0"], json!([]), true),
        (vec!["--limit", "1"], json!([5e-7]), false),
        (
            vec!["--start", "5e-7", "--end", "5e-7"],
            json!([5e-7]),
            false,
        ),
        (vec!["--start", "6e-7"], json!([]), false),
        (vec!["--end", "4e-7"], json!([]), false),
    ] {
        let (_, page) = ok(&with(&args, &options));
        assert_eq!(page["crossings"], expected, "{options:?}");
        assert_eq!(page["truncated"], truncated, "{options:?}");
    }
    let (_, page) = ok(&with(&args, &["--start", "5e-7", "--end", "2e-6"]));
    assert_eq!(page["start"], 5e-7);
    assert_eq!(page["end"], 2e-6);

    let args = ["crossings", &file, "--signal", "#2", "--threshold", "0.001"];
    let (_, page) = ok(&args);
    let v0 = 0.0004998332893615752_f64;
    let v1 = 0.001498833864667352_f64;
    close(
        &page["crossings"][0],
        1e-6 + (0.001 - v0) / (v1 - v0) * 1e-6,
    );
    assert_eq!(page["signal"], "v(out)");
    assert_eq!(page["start"], 0.0);
    assert_eq!(page["end"], 2e-6);

    let file = Scratch::write("counter.vcd", counter_trace(4));
    let args = [
        "crossings",
        &file.arg(),
        "--signal",
        "top.monitor",
        "--threshold",
        "0",
        "--edge",
        "rising",
    ];
    let (_, page) = ok(&args);
    close(&page["crossings"][0], 12.5 / 12.75 * 5.0);
    assert_eq!(page["start"], 0.0);
    assert_eq!(page["end"], 5.0);
    assert_eq!(page["edge"], "rising");
    let (_, page) = ok(&[
        "crossings",
        &file.arg(),
        "--signal",
        "top.sink.sensed",
        "--threshold",
        "0",
        "--edge",
        "rising",
    ]);
    assert_eq!(page["signal"], "top.sink.sensed");
    close(&page["crossings"][0], 12.5 / 12.75 * 5.0);

    assert_eq!(
        err(
            &[
                "crossings",
                &file.arg(),
                "--signal",
                "top.clk",
                "--threshold",
                "1"
            ],
            1,
            "not_a_real_signal"
        ),
        format!(
            "`top.clk` of `{}` is a wire; `crossings` needs a real signal",
            file.arg()
        )
    );
    let ac = fixture("ac_ascii.raw");
    assert_eq!(
        err(
            &["crossings", &ac, "--signal", "v(out)", "--threshold", "0.5"],
            1,
            "complex_signal"
        ),
        format!("`v(out)` of `{ac}` plot 0 is complex; `crossings` needs a real signal")
    );
    assert_eq!(
        err(
            &[
                "crossings",
                &file.arg(),
                "--signal",
                "top.nope",
                "--threshold",
                "1"
            ],
            1,
            "unknown_signal"
        ),
        format!("no VCD signal named `top.nope` in `{}`", file.arg())
    );
    assert_eq!(
        err(
            &[
                "crossings",
                &file.arg(),
                "--signal",
                "top.monitor",
                "--threshold",
                "1",
                "--start",
                "4",
                "--end",
                "3"
            ],
            1,
            "invalid_window"
        ),
        "`--start` 4 is after `--end` 3"
    );
}

#[test]
fn crossings_keep_the_hysteresis_state_of_earlier_samples() {
    let file = Scratch::write(
        "hysteresis.vcd",
        "$var real 64 $ v $end $enddefinitions $end r0 $ #1 r0.9 $ #2 r1.2 $ #3 r1.2 $",
    );
    let args = [
        "crossings",
        &file.arg(),
        "--signal",
        "v",
        "--threshold",
        "1",
        "--hysteresis",
        "0.5",
    ];
    let (_, page) = ok(&args);
    assert_eq!(page["crossings"].as_array().unwrap().len(), 1);
    close(&page["crossings"][0], 4.0 / 3.0);
    assert_eq!(page["hysteresis"], 0.5);
    let (_, page) = ok(&with(&args, &["--start", "1.2"]));
    assert_eq!(page["crossings"].as_array().unwrap().len(), 1);
    let (_, page) = ok(&with(&args, &["--start", "1.4"]));
    assert_eq!(page["crossings"], json!([]));
}

#[test]
fn crossings_return_every_hit_up_to_the_end_bound() {
    let vcd = Scratch::write(
        "toggle.vcd",
        "$timescale 1 ps $end\n$scope module top $end\n$var real 64 ! q $end\n$upscope $end\n\
         $enddefinitions $end\n#0 r0 !\n#1 r1 !\n#2 r0 !\n#3 r1 !\n#4 r0 !\n#5 r1 !\n#6 r0 !\n",
    );
    let raw = Scratch::write(
        "toggle.raw",
        raw_file(
            "Transient Analysis",
            &[("t", "time"), ("q", "voltage")],
            &(0..=6)
                .map(|t| vec![Sample::Real(t as f64), Sample::Real(f64::from(t % 2))])
                .collect::<Vec<_>>(),
            false,
        ),
    );
    // The level equals every peak, so each one gives a rising and a falling
    // crossing at the same timestamp.
    for (file, signal) in [(&vcd, "top.q"), (&raw, "q")] {
        let args = [
            "crossings",
            &file.arg(),
            "--signal",
            signal,
            "--threshold",
            "1",
        ];
        for (options, expected, truncated) in [
            // The window ends before the first crossing.
            (vec!["--end", "0"], json!([]), false),
            (vec!["--end", "0.5"], json!([]), false),
            (vec!["--end", "0.5", "--limit", "0"], json!([]), false),
            // It ends exactly on the first crossing, where two hits share a
            // timestamp.
            (vec!["--end", "1"], json!([1.0, 1.0]), false),
            (vec!["--end", "1", "--limit", "1"], json!([1.0]), true),
            (vec!["--end", "1", "--limit", "2"], json!([1.0, 1.0]), false),
            // It ends before the last crossing.
            (vec!["--end", "4"], json!([1.0, 1.0, 3.0, 3.0]), false),
            (
                vec!["--end", "4", "--limit", "3"],
                json!([1.0, 1.0, 3.0]),
                true,
            ),
            (
                vec!["--end", "4", "--limit", "4"],
                json!([1.0, 1.0, 3.0, 3.0]),
                false,
            ),
            (vec!["--end", "4", "--limit", "0"], json!([]), true),
            // It ends exactly on the last crossing.
            (
                vec!["--end", "5"],
                json!([1.0, 1.0, 3.0, 3.0, 5.0, 5.0]),
                false,
            ),
            (vec!["--start", "2", "--end", "4"], json!([3.0, 3.0]), false),
            (vec!["--start", "3", "--end", "4"], json!([3.0, 3.0]), false),
        ] {
            let (_, page) = ok(&with(&args, &options));
            assert_eq!(page["crossings"], expected, "{options:?}");
            assert_eq!(page["truncated"], truncated, "{options:?}");
        }
    }
}

#[test]
fn measure_summarises_a_real_signal_over_a_window() {
    let file = fixture("dc_ascii.raw");
    let args = [
        "measure", &file, "--signal", "v(in)", "--start", "0.25", "--end", "0.75",
    ];
    let (text, page) = ok(&args);
    for (key, expected) in [
        ("min", 0.25),
        ("max", 0.75),
        ("peak_to_peak", 0.5),
        ("mean", 0.5),
        ("rms", (13.0 / 48.0_f64).sqrt()),
    ] {
        close(&page[key], expected);
    }
    assert!(page.get("settling_time").is_none());
    assert!(text.contains(concat!(
        r#""signal":"v(in)","start":0.25,"end":0.75,"min":0.25,"max":0.75,"#,
        r#""peak_to_peak":0.5,"mean":0.5,"rms":"#
    )));
    assert!(text.ends_with("}\n"));

    let (_, page) = ok(&["measure", &file, "--signal", "i(v1)"]);
    assert_eq!(page["start"], 0.0);
    assert_eq!(page["end"], 1.0);
    close(&page["min"], -0.001);
    close(&page["max"], 0.0);
    close(&page["peak_to_peak"], 0.001);
    close(&page["mean"], -0.0005);
    close(&page["rms"], (1.3125e-6 / 4.0 + 6.25e-8 / 12.0_f64).sqrt());

    let (_, page) = ok(&[
        "measure", &file, "--signal", "v(in)", "--start", "0.5", "--end", "0.5",
    ]);
    for key in ["min", "max", "mean", "rms"] {
        assert_eq!(page[key], 0.5);
    }
    assert_eq!(page["peak_to_peak"], 0.0);

    let file = Scratch::write("counter.vcd", counter_trace(4));
    let (_, page) = ok(&["measure", &file.arg(), "--signal", "top.monitor"]);
    assert_eq!(page["start"], 0.0);
    assert_eq!(page["end"], 5.0);
    assert_eq!(page["min"], -12.5);
    assert_eq!(page["max"], 0.25);
    close(&page["mean"], -6.125);
    close(&page["rms"], 51.0625_f64.sqrt());
    let (_, page) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "top.monitor",
        "--start",
        "0",
        "--end",
        "4",
    ]);
    assert_eq!(page["min"], -12.5);
    close(&page["max"], -12.5 + 12.75 * 0.8);

    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "top.clk"],
            1,
            "not_a_real_signal"
        ),
        format!(
            "`top.clk` of `{}` is a wire; `measure` needs a real signal",
            file.arg()
        )
    );
    let file = fixture("ac_ascii.raw");
    assert_eq!(
        err(
            &["measure", &file, "--signal", "v(in)"],
            1,
            "complex_signal"
        ),
        format!("`v(in)` of `{file}` plot 0 is complex; `measure` needs a real signal")
    );
    let file = Scratch::write("counter.vcd", counter_trace(4));
    assert_eq!(
        err(
            &[
                "measure",
                &file.arg(),
                "--signal",
                "top.monitor",
                "--start",
                "4",
                "--end",
                "3"
            ],
            1,
            "invalid_window"
        ),
        "`--start` 4 is after `--end` 3"
    );
    assert!(err(
        &[
            "measure",
            &file.arg(),
            "--signal",
            "top.monitor",
            "--start",
            "-1"
        ],
        1,
        "invalid_window"
    )
    .contains("sampled"));
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "#5", "--start", "-1"],
            1,
            "not_a_real_signal"
        ),
        format!(
            "`top.rst_n` of `{}` is a wire; `measure` needs a real signal",
            file.arg()
        )
    );
}

#[test]
fn measure_reports_settling_time() {
    let step = |values: &[f64]| {
        raw_file(
            "Transient Analysis",
            &[("time", "time"), ("v(out)", "voltage")],
            &values
                .iter()
                .enumerate()
                .map(|(i, &v)| vec![Sample::Real(i as f64), Sample::Real(v)])
                .collect::<Vec<_>>(),
            false,
        )
    };
    let settling = |file: &Scratch, tolerance: &str| {
        ok(&[
            "measure",
            &file.arg(),
            "--signal",
            "v(out)",
            "--settling-target",
            "1",
            "--settling-tol",
            tolerance,
        ])
    };
    let wiggle = Scratch::write("wiggle.raw", step(&[0.0, 1.0, 0.9, 1.1, 1.0]));
    let (text, page) = settling(&wiggle, "0.05");
    close(&page["settling_time"], 3.5);
    assert!(text.contains("\"rms\":"));
    assert!(text.ends_with(&format!(
        "\"settling_time\":{}}}\n",
        page["settling_time"].as_f64().unwrap()
    )));
    let (_, page) = settling(&wiggle, "0.2");
    close(&page["settling_time"], 0.8);
    let (_, page) = settling(&wiggle, "0");
    assert_eq!(page["settling_time"], 4.0);

    let hold = Scratch::write("hold.raw", step(&[0.0, 1.0, 1.0, 1.0]));
    let (_, page) = settling(&hold, "0");
    assert_eq!(page["settling_time"], 1.0);

    let drift = Scratch::write("drift.raw", step(&[0.0, 1.0, 0.9, 1.1, 1.1]));
    let (_, page) = settling(&drift, "0.05");
    assert_eq!(page["settling_time"], Value::Null);
}

#[test]
fn measure_reports_overshoot_and_undershoot() {
    let step = |name: &str, values: &[f64]| {
        Scratch::write(
            name,
            raw_file(
                "Transient Analysis",
                &[("time", "time"), ("v(out)", "voltage")],
                &values
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| vec![Sample::Real(i as f64), Sample::Real(v)])
                    .collect::<Vec<_>>(),
                false,
            ),
        )
    };
    // Rises from 0 to 1, dipping below 0 on the way and ringing past 1.
    let ring = step("ring.raw", &[0.0, 0.0, -0.5, 1.25, 0.875, 1.0]);
    let args = ["measure", &ring.arg(), "--signal", "v(out)"];
    let (text, page) = ok(&with(&args, &["--overshoot"]));
    let tail = concat!(
        r#""overshoot":{"initial_level":0.0,"final_level":1.0,"#,
        r#""overshoot":{"amount":0.25,"fraction":0.25,"at":3.0},"#,
        r#""undershoot":{"amount":0.5,"fraction":0.5,"at":2.0},"reason":null}}"#
    );
    let expected = format!(r#""rms":{},{}"#, page["rms"], tail);
    assert!(text.ends_with(&format!("{expected}\n")), "{text}");
    assert_eq!(page["overshoot"]["reason"], Value::Null);
    // The key appears only on request.
    let (text, _) = ok(&args);
    assert!(!text.contains("overshoot"), "{text}");
    let (text, _) = ok(&with(
        &args,
        &["--settling-target", "1", "--settling-tol", "0.1"],
    ));
    assert!(!text.contains("overshoot"), "{text}");
    let (text, page) = ok(&with(
        &args,
        &[
            "--settling-target",
            "1",
            "--settling-tol",
            "0.1",
            "--overshoot",
        ],
    ));
    assert!(
        text.contains(r#""settling_time":4.2,"overshoot":{"#),
        "{text}"
    );
    assert_eq!(page["settling_time"], 4.2);

    // Explicit levels; a falling step from 1 to 0 is the mirror image.
    let (_, page) = ok(&with(
        &args,
        &["--overshoot", "--initial", "1", "--final", "0"],
    ));
    assert_eq!(
        page["overshoot"],
        json!({
            "initial_level": 1.0,
            "final_level": 0.0,
            "overshoot": {"amount": 0.5, "fraction": 0.5, "at": 2.0},
            "undershoot": {"amount": 0.25, "fraction": 0.25, "at": 3.0},
            "reason": null,
        })
    );
    // Levels from the window ends, which here are 0 and 0.875.
    let (_, page) = ok(&with(&args, &["--overshoot", "--start", "1", "--end", "4"]));
    assert_eq!(page["overshoot"]["initial_level"], 0.0);
    assert_eq!(page["overshoot"]["final_level"], 0.875);
    close(&page["overshoot"]["overshoot"]["amount"], 0.375);
    close(&page["overshoot"]["overshoot"]["fraction"], 0.375 / 0.875);
    assert_eq!(page["overshoot"]["overshoot"]["at"], 3.0);
    close(&page["overshoot"]["undershoot"]["fraction"], 0.5 / 0.875);
    assert_eq!(page["overshoot"]["undershoot"]["at"], 2.0);

    for (values, reason) in [
        (&[0.0, 1.0, 0.0][..], "no_step"),
        (&[0.0, 1.0, 0.0, 0.05], "step_too_small"),
    ] {
        let file = step("pulse.raw", values);
        let args = ["measure", &file.arg(), "--signal", "v(out)"];
        let (_, page) = ok(&with(&args, &["--overshoot"]));
        assert_eq!(
            page["overshoot"],
            json!({
                "initial_level": 0.0,
                "final_level": values[values.len() - 1],
                "overshoot": null,
                "undershoot": null,
                "reason": reason,
            })
        );
        // Explicit levels step where the window ends do not.
        let (_, page) = ok(&with(
            &args,
            &["--overshoot", "--initial", "0", "--final", "0.5"],
        ));
        assert_eq!(page["overshoot"]["reason"], Value::Null);
        assert_eq!(page["overshoot"]["overshoot"]["amount"], 0.5);
        assert_eq!(page["overshoot"]["overshoot"]["fraction"], 1.0);
        assert_eq!(page["overshoot"]["overshoot"]["at"], 1.0);
        let (_, page) = ok(&with(
            &args,
            &["--overshoot", "--initial", "0.5", "--final", "0.5"],
        ));
        assert_eq!(page["overshoot"]["reason"], "no_step");
    }

    // A VCD real variable, with a peak on each interpolated window edge.
    let file = real_ramps();
    let ramps = ["measure", &file.arg(), "--signal", "q", "--overshoot"];
    let (_, page) = ok(&with(
        &ramps,
        &[
            "--initial",
            "9",
            "--final",
            "0",
            "--start",
            "20.5",
            "--end",
            "29",
        ],
    ));
    assert_eq!(page["overshoot"]["undershoot"]["at"], 20.5);
    assert_eq!(page["overshoot"]["undershoot"]["amount"], 0.5);
    close(&page["overshoot"]["undershoot"]["fraction"], 0.5 / 9.0);
    assert_eq!(
        page["overshoot"]["overshoot"],
        json!({"amount": 0.0, "fraction": 0.0, "at": null})
    );
    let (_, page) = ok(&with(
        &ramps,
        &[
            "--initial",
            "10",
            "--final",
            "5",
            "--start",
            "20",
            "--end",
            "25.5",
        ],
    ));
    assert_eq!(page["overshoot"]["overshoot"]["at"], 25.5);
    assert_eq!(page["overshoot"]["overshoot"]["amount"], 0.5);
    assert_eq!(page["overshoot"]["undershoot"]["at"], Value::Null);
    // The levels at the window ends of a monotonic ramp give no excursions.
    let (_, page) = ok(&with(&ramps, &["--start", "2.5", "--end", "12"]));
    assert_eq!(page["start"], 2.5);
    assert_eq!(page["overshoot"]["initial_level"], 0.5);
    assert_eq!(page["overshoot"]["final_level"], 10.0);
    assert_eq!(
        page["overshoot"]["overshoot"],
        json!({"amount": 0.0, "fraction": 0.0, "at": null})
    );

    let help = String::from_utf8(wq(&["--help"]).stdout).expect("UTF-8");
    assert!(help.contains("[--overshoot [--initial <v> --final <v>]]"));

    for (extra, status, code, message) in [
        (
            vec!["--initial", "0"],
            2,
            "invalid_arguments",
            "`--initial` and `--final` go together",
        ),
        (
            vec!["--final", "1"],
            2,
            "invalid_arguments",
            "`--initial` and `--final` go together",
        ),
        (
            vec!["--initial", "0", "--final", "1"],
            2,
            "invalid_arguments",
            "`--initial` and `--final` go with `--overshoot`",
        ),
        (
            vec!["--overshoot=1"],
            2,
            "invalid_arguments",
            "`--overshoot` takes no value",
        ),
        (
            vec!["--overshoot", "--initial", "x", "--final", "1"],
            2,
            "invalid_arguments",
            "`--initial` expects a number, got `x`",
        ),
        (
            vec!["--overshoot", "--initial", "nan", "--final", "1"],
            1,
            "invalid_measurement",
            "`v(out)` of `<file>`: level NaN must be finite",
        ),
        (
            vec!["--overshoot", "--initial", "0", "--final", "inf"],
            1,
            "invalid_measurement",
            "`v(out)` of `<file>`: level inf must be finite",
        ),
    ] {
        assert_eq!(
            err(&with(&args, &extra), status, code),
            message.replace("<file>", &ring.arg()),
            "{extra:?}"
        );
    }
    let slew = ["slew", &file.arg(), "--signal", "q"];
    assert_eq!(
        err(&with(&slew, &["--overshoot"]), 2, "invalid_arguments"),
        "`slew` takes no `--overshoot`"
    );
    assert_eq!(
        err(
            &with(&slew, &["--initial", "0", "--final", "1"]),
            2,
            "invalid_arguments"
        ),
        "`slew` takes no `--initial`"
    );
}

#[test]
fn measure_overshoot_uses_exact_window_edges_and_levels() {
    let ramp = Scratch::write(
        "ramp.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r1 ! #3 r1.0000000000000009 !",
    );
    let (_, page) = ok(&[
        "measure",
        &ramp.arg(),
        "--signal",
        "q",
        "--overshoot",
        "--end",
        "1",
    ]);
    let zero = json!({"amount": 0.0, "fraction": 0.0, "at": null});
    assert_eq!(page["overshoot"]["overshoot"], zero);
}

#[test]
fn measure_overshoot_and_slew_agree_on_whether_a_window_holds_a_step() {
    let pulse = Scratch::write(
        "pulse.vcd",
        "$var real 64 ! q $end $enddefinitions $end \
         #0 r1 ! #1 r1.0000000000000002 ! #2 r1 !",
    );
    // Both ends round to 1.0, although their exact values differ.
    for end in ["1.75", "1.875"] {
        let file = pulse.arg();
        let window = [file.as_str(), "--signal", "q", "--end", end];
        let (_, measured) = ok(&[&["measure"], &window[..], &["--overshoot"]].concat());
        let (_, slewed) = ok(&[&["slew"], &window[..]].concat());
        assert_eq!(measured["overshoot"]["reason"], "no_step", "end {end}");
        assert_eq!(slewed["reason"], "no_step", "end {end}");
    }
}

#[test]
fn measure_overshoot_respects_a_decimal_vcd_end() {
    let decimal = Scratch::write(
        "decimal.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #1 r10 !",
    );
    let (_, page) = ok(&[
        "measure",
        &decimal.arg(),
        "--signal",
        "q",
        "--overshoot",
        "--end",
        "0.1",
        "--initial",
        "0.9999999999999999",
        "--final",
        "1",
    ]);
    assert_eq!(
        page["overshoot"]["overshoot"],
        json!({"amount": 0.0, "fraction": 0.0, "at": null})
    );
}

#[test]
fn measure_overshoot_accepts_a_step_with_an_overflowing_range() {
    let file = Scratch::write(
        "wide.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #1 r-1e308 ! #2 r1e308 !",
    );
    let (_, page) = ok(&["measure", &file.arg(), "--signal", "q", "--overshoot"]);
    assert_eq!(
        page["overshoot"]["undershoot"],
        json!({"amount": 1e308, "fraction": 1.0, "at": 1.0})
    );
}

#[test]
fn names_resolve_exactly_and_are_never_guessed() {
    let file = Scratch::write(
        "dotted.vcd",
        concat!(
            "$scope module a $end $var wire 1 ! b.c $end\n",
            "$scope module b $end $var wire 1 ? c $end $upscope $end $upscope $end\n",
            "$scope module f $end $scope function b $end $scope begin p $end\n",
            "$var event 1 !! \\pulse[7].a $end\n",
            "$upscope $end $upscope $end $upscope $end $enddefinitions $end 0! 1? x!!\n"
        ),
    );
    let (_, page) = ok(&["signals", &file.arg()]);
    assert_eq!(names(&page), ["a.b.c", "a.b.c", "f.b.p.\\pulse[7].a"]);

    assert_eq!(
        err(
            &["transitions", &file.arg(), "--signal", "a.b.c"],
            1,
            "ambiguous_signal"
        ),
        format!(
            "`a.b.c` names 2 different signals of `{}`: #0, #1; select one as `#0`",
            file.arg()
        )
    );
    for (selector, index) in [("#0", 0), ("#1", 1)] {
        let (_, page) = ok(&["transitions", &file.arg(), "--signal", selector]);
        assert_eq!(page["signal"], "a.b.c");
        assert_eq!(
            page["events"],
            json!([{"at": 0, "value": if index == 0 { "0" } else { "1" }}])
        );
    }
    let (_, page) = ok(&["transitions", &file.arg(), "--signal", "f.b.p.\\pulse[7].a"]);
    assert_eq!(page["signal"], "f.b.p.\\pulse[7].a");
    assert_eq!(page["events"], json!([{"at": 0, "value": "x"}]));

    let file = Scratch::write("counter.vcd", counter_trace(4));
    for (name, message) in [
        ("TOP.clk", "no VCD signal named `TOP.clk` in `<file>`"),
        ("top.count", "no VCD signal named `top.count` in `<file>`"),
        ("clk", "no VCD signal named `clk` in `<file>`"),
        ("#9", "no VCD signal number 9 in `<file>` (9 signals)"),
        ("#x", "no VCD signal named `#x` in `<file>`"),
    ] {
        assert_eq!(
            err(
                &["transitions", &file.arg(), "--signal", name],
                1,
                "unknown_signal"
            ),
            message.replace("<file>", &file.arg())
        );
    }

    let file = fixture("dc_ascii.raw");
    for (name, message) in [
        ("V(IN)", "no variable named `V(IN)` in `<file>` plot 0"),
        (
            "#3",
            "no variable number 3 in `<file>` plot 0 (3 variables)",
        ),
    ] {
        assert_eq!(
            err(
                &["crossings", &file, "--signal", name, "--threshold", "1"],
                1,
                "unknown_signal"
            ),
            message.replace("<file>", &file)
        );
    }
    let (_, page) = ok(&["crossings", &file, "--signal", "#1", "--threshold", "0.5"]);
    assert_eq!(page["signal"], "v(in)");
    assert_eq!(page["crossings"], json!([0.5]));
}

#[test]
fn plots_are_selected_by_index_or_by_an_unambiguous_name() {
    let plot = |name: &str| {
        raw_file(
            name,
            &[("v(v-sweep)", "voltage"), ("v(out)", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(0.0)],
                vec![Sample::Real(1.0), Sample::Real(1.0)],
            ],
            false,
        )
    };
    let mut bytes = plot("Operating Point");
    bytes.extend(plot("DC transfer characteristic"));
    bytes.extend(plot("Operating Point"));
    let file = Scratch::write("three.raw", bytes);

    let (_, page) = ok(&["info", &file.arg()]);
    assert_eq!(page["plots"].as_array().unwrap().len(), 3);
    for (selector, index, plotname) in [
        ("2", 2, "Operating Point"),
        (
            "DC transfer characteristic",
            1,
            "DC transfer characteristic",
        ),
        ("0", 0, "Operating Point"),
    ] {
        let (_, page) = ok(&["signals", &file.arg(), "--plot", selector]);
        assert_eq!(
            page["plot"],
            json!({"index": index, "plotname": plotname}),
            "{selector}"
        );
        let (_, page) = ok(&["--plot", selector, "signals", &file.arg()]);
        assert_eq!(page["plot"]["index"], index, "{selector} before the verb");
    }
    let (_, page) = ok(&["signals", &file.arg()]);
    assert_eq!(
        page["plot"],
        json!({"index": 0, "plotname": "Operating Point"})
    );

    assert_eq!(
        err(&["signals", &file.arg(), "--plot", "3"], 1, "unknown_plot"),
        format!("`{}` holds 3 plots; there is no plot 3", file.arg())
    );
    assert_eq!(
        err(
            &["signals", &file.arg(), "--plot", "Operating Point"],
            1,
            "ambiguous_plot"
        ),
        format!(
            "2 plots of `{}` are named `Operating Point`; select one by index: 0, 2",
            file.arg()
        )
    );
    assert_eq!(
        err(
            &["signals", &file.arg(), "--plot", "Transient Analysis"],
            1,
            "unknown_plot"
        ),
        format!(
            "no plot of `{}` is named `Transient Analysis`; run `wq info` to list them",
            file.arg()
        )
    );
}

#[test]
fn formats_are_detected_from_content_and_overridden_by_flag() {
    let file = Scratch::write("trace.raw", counter_trace(4));
    let (_, page) = ok(&["info", &file.arg()]);
    assert_eq!(page["format"], "vcd");
    let file = Scratch::write(
        "trace.vcd",
        std::fs::read(fixture("dc_binary.raw")).unwrap(),
    );
    let (_, page) = ok(&["info", &file.arg()]);
    assert_eq!(page["format"], "raw");

    let file = Scratch::write("counter.vcd", counter_trace(4));
    assert!(err(&["--format", "raw", "info", &file.arg()], 2, "invalid_raw").contains("Title:"));
    ok(&["info", &file.arg(), "--format", "vcd"]);

    let file = fixture("dc_ascii.raw");
    assert_eq!(
        err(&["--format", "vcd", "info", &file], 2, "invalid_vcd"),
        format!("`{file}`: VCD line 1: expected a VCD header directive")
    );
    ok(&["info", &file, "--format", "raw"]);

    for contents in ["", "   \n\n", "hello world\n", "#100\n"] {
        let file = Scratch::write("mystery.dat", contents);
        assert_eq!(
            err(&["info", &file.arg()], 2, "undetectable_format"),
            "cannot tell the format of `<file>` from its first bytes; pass `--format vcd`, \
             `--format fst` or `--format raw`"
                .replace("<file>", &file.arg())
        );
    }
    let file = Scratch::write("mystery.dat", "hello world\n");
    assert!(err(&["--format", "raw", "info", &file.arg()], 2, "invalid_raw").contains("Title:"));
    assert!(
        err(&["--format", "vcd", "info", &file.arg()], 2, "invalid_vcd").contains("VCD line 1")
    );
}

fn without_file_and_format(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("file");
            map.remove("format");
            for child in map.values_mut() {
                without_file_and_format(child);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(without_file_and_format),
        _ => {}
    }
}

#[test]
fn fst_files_are_detected_and_read_like_vcd() {
    let fst = fixture("fst/counter.fst");
    let (_, page) = ok(&["info", &fst]);
    assert_eq!(page["format"], "fst");
    assert_eq!(page["file"], fst);
    assert_eq!(page["timescale"], json!({"magnitude": 10, "unit": "ps"}));
    assert_eq!(page["end_time"], 20);
    assert_eq!(page["scopes"], 2);
    assert_eq!(page["signals"], 9);

    // The answers the VCD it was converted from gives, bar file and format.
    let vcd = Scratch::write("counter.vcd", counter_trace(4));
    let answers = |verb: &str, options: &[&str], file: &str| {
        let mut args: Vec<&str> = vec![verb, file];
        args.extend_from_slice(options);
        let output = wq(&args);
        let text = String::from_utf8_lossy(if output.stdout.is_empty() {
            &output.stderr
        } else {
            &output.stdout
        })
        .into_owned();
        let mut page: Value = serde_json::from_str(text.trim_end()).expect("JSON");
        without_file_and_format(&mut page);
        (output.status.code(), page)
    };
    for (verb, options) in [
        ("info", vec![]),
        ("signals", vec![]),
        ("transitions", vec!["--signal", "top.count[7:0]"]),
        ("transitions", vec!["--signal", "top.monitor"]),
        ("transitions", vec!["--signal", "top.clk"]),
        (
            "sample",
            vec!["--clock", "top.clk", "--signals", "top.valid"],
        ),
        (
            "delay",
            vec![
                "--trigger",
                "top.clk",
                "--response",
                "top.ready",
                "--trigger-edge",
                "either",
                "--response-edge",
                "either",
            ],
        ),
        (
            "margin",
            vec![
                "--clock",
                "top.clk",
                "--data",
                "top.count[7:0]",
                "--edge",
                "either",
            ],
        ),
        ("diff", vec!["--signals", "top.clk"]),
    ] {
        assert_eq!(
            answers(verb, &options, &vcd.arg()),
            answers(verb, &options, &fst),
            "{verb} {options:?}"
        );
    }

    let file = Scratch::write("counter.vcd", counter_trace(4));
    assert_eq!(
        err(&["--format", "fst", "info", &file.arg()], 2, "invalid_fst"),
        format!("`{}`: FST offset 0x0: not an FST file", file.arg())
    );
    ok(&["--format", "vcd", "info", &file.arg()]);
    assert!(err(&["--format", "vcd", "info", &fst], 2, "invalid_vcd").contains("VCD line 1"));
    ok(&["--format", "fst", "info", &fst]);
    assert_eq!(
        err(&["--plot", "0", "info", &fst], 1, "unsupported"),
        format!("`--plot` selects a plot of a SPICE rawfile; `{fst}` is an FST file")
    );
    assert!(err(
        &["--format", "fstd", "info", &file.arg()],
        2,
        "invalid_arguments"
    )
    .contains("expects auto, vcd, fst or raw"));
    let fastlz = fixture("fst/counter_fastlz.fst");
    assert_eq!(ok(&["info", &fastlz]).1["format"], "fst");
    let bytes = std::fs::read(&fst).unwrap();
    err(
        &["info", &Scratch::write("cut.fst", &bytes[..0]).arg()],
        2,
        "undetectable_format",
    );
    for cut in [33, 100, 330, 400, bytes.len() - 1] {
        let truncated = Scratch::write("cut.fst", &bytes[..cut]);
        let message = err(&["info", &truncated.arg()], 2, "invalid_fst");
        assert!(
            message.starts_with(&format!("`{}`: FST offset ", truncated.arg())),
            "{cut}: {message}"
        );
    }
    let gzip = fixture("fst/counter_gzip.fst");
    let (_, page) = ok(&["signals", &gzip]);
    assert_eq!(page["format"], "fst");
    assert_eq!(names(&page).len(), 9);
}

#[test]
fn options_take_inline_values_and_sit_anywhere() {
    let multi = fixture("multi_ascii.raw");
    let (_, page) = ok(&["--plot=1", "signals", &multi, "--filter=v("]);
    assert_eq!(page["plot"]["index"], 1);
    assert_eq!(names(&page), ["v(v-sweep)", "v(in)", "v(out)"]);
    assert_eq!(page["truncated"], false);
    let (_, page) = ok(&["signals", "--plot", "1", &multi, "--limit=2"]);
    assert_eq!(names(&page), ["v(v-sweep)", "v(in)"]);
    assert_eq!(page["truncated"], true);

    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let file = scratch.arg();
    ok(&["--format=auto", "info", &file]);
    ok(&[
        "--format",
        "vcd",
        "--max-events=1",
        "transitions",
        "--signal=top.clk",
        &file,
    ]);
    let (_, page) = ok(&["info", &file, "--limit", "0"]);
    assert_eq!(page["signals"], 9);
}

#[test]
fn every_verb_runs_on_every_supported_combination() {
    for name in RAW_FILES {
        let file = fixture(name);
        let complex = name.starts_with("ac_");
        for verb in [
            "info",
            "signals",
            "slice",
            "transitions",
            "activity",
            "crossings",
            "measure",
            "integrate",
            "slew",
            "spectrum",
            "ac",
        ] {
            let mut args = vec![verb, file.as_str()];
            let analog = matches!(
                verb,
                "crossings" | "measure" | "integrate" | "slew" | "spectrum"
            );
            if name.starts_with("multi_") && analog {
                args.extend(["--plot", "2"].iter().copied());
            }
            match verb {
                "slice" => args.extend(
                    ["--signals", "v(in)", "--start", "0", "--end", "1"]
                        .iter()
                        .copied(),
                ),
                "transitions" => args.extend(["--signal", "v(in)"].iter().copied()),
                "activity" => args.extend(["--signals", "v(in)"].iter().copied()),
                "crossings" => {
                    args.extend(["--signal", "v(in)", "--threshold", "0.5"].iter().copied())
                }
                "measure" | "integrate" | "slew" | "ac" | "spectrum" => {
                    args.extend(["--signal", "v(in)"].iter().copied())
                }
                _ => {}
            }
            let output = wq(&args);
            // A sweep has no time axis for a spectrum of.
            let sweep = verb == "spectrum" && (name.starts_with("dc_") || complex);
            let unread = verb == "transitions" || verb == "activity" || sweep;
            // The first plot of a multi-plot file is the AC one.
            let no_frequency_scale = verb == "ac" && !(complex || name.starts_with("multi_"));
            let refused = unread || (complex && analog) || no_frequency_scale;
            assert_eq!(
                output.status.code(),
                Some(i32::from(refused)),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if refused {
                let diagnostic: Value =
                    serde_json::from_slice(&output.stderr).expect("JSON diagnostic");
                assert_eq!(
                    diagnostic["error"]["code"],
                    if unread || no_frequency_scale {
                        "unsupported"
                    } else {
                        "complex_signal"
                    },
                    "{args:?}"
                );
            }
        }
    }
    let vcd = Scratch::write("counter.vcd", counter_trace(4));
    let file = vcd.arg();
    for args in [
        vec!["info", &file],
        vec!["signals", &file],
        vec![
            "slice",
            &file,
            "--signals",
            "top.clk,top.monitor",
            "--start",
            "0",
            "--end",
            "20",
        ],
        vec!["transitions", &file, "--signal", "top.clk"],
        vec!["activity", &file, "--scope", "top"],
        vec![
            "crossings",
            &file,
            "--signal",
            "top.monitor",
            "--threshold",
            "0",
        ],
        vec!["measure", &file, "--signal", "top.monitor"],
        vec!["integrate", &file, "--signal", "top.monitor"],
        vec!["slew", &file, "--signal", "top.monitor"],
        vec![
            "delay",
            &file,
            "--trigger",
            "top.monitor",
            "--trigger-threshold",
            "0",
            "--response",
            "top.clk",
            "--response-edge",
            "either",
        ],
        vec![
            "margin",
            &file,
            "--clock",
            "top.clk",
            "--data",
            "top.count[7:0]",
            "--edge",
            "either",
        ],
    ] {
        ok(&args);
    }
    assert_eq!(
        err(&["--plot", "0", "info", &file], 1, "unsupported"),
        format!("`--plot` selects a plot of a SPICE rawfile; `{file}` is a VCD file")
    );
    err(
        &[
            "margin",
            &fixture("tran_ascii.raw"),
            "--clock",
            "time",
            "--data",
            "v(out)",
        ],
        1,
        "unsupported",
    );
}

#[test]
fn invalid_options_are_usage_errors() {
    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let file = scratch.arg();
    let file = file.as_str();
    for (args, message) in [
        (vec![], "expected a verb and a file"),
        (vec!["info"], "`info` needs a file"),
        (vec!["bogus", file], "unknown verb `bogus`"),
        (vec![file], "unknown verb `{file}`"),
        (vec!["info", file, "extra"], "unexpected argument `extra`"),
        (vec!["info", file, "--nope"], "unrecognized option `--nope`"),
        (vec!["info", file, "-n"], "unrecognized option `-n`"),
        (vec!["info", file, "--limit"], "`--limit` needs a value"),
        (
            vec!["info", file, "--limit", "-1"],
            "`--limit` expects a non-negative whole number, got `-1`",
        ),
        (
            vec!["info", file, "--format", "xml"],
            "`--format` expects auto, vcd, fst or raw, got `xml`",
        ),
        (
            vec!["info", file, "--threshold", "1"],
            "`info` takes no `--threshold`",
        ),
        (
            vec!["slice", file, "--start", "0", "--end", "5"],
            "`slice` needs `--signals`",
        ),
        (
            vec!["slice", file, "--signals", "top.clk", "--end", "5"],
            "`slice` needs `--start`",
        ),
        (
            vec!["slice", file, "--signals", "top.clk", "--start", "0"],
            "`slice` needs `--end`",
        ),
        (
            vec![
                "slice",
                file,
                "--signals",
                " , ",
                "--start",
                "0",
                "--end",
                "5",
            ],
            "`--signals` needs at least one name",
        ),
        (
            vec![
                "slice",
                file,
                "--signals",
                "top.clk",
                "--start",
                "nan",
                "--end",
                "5",
            ],
            "`--start` expects a finite number, got `nan`",
        ),
        (
            vec![
                "slice",
                file,
                "--signals",
                "top.clk",
                "--start",
                "0",
                "--end",
                "inf",
            ],
            "`--end` expects a finite number, got `inf`",
        ),
        (vec!["transitions", file], "`transitions` needs `--signal`"),
        (
            vec!["transitions", file, "--signal", ""],
            "`--signal` needs a name",
        ),
        (
            vec!["transitions", file, "--signal", "a", "--start", "x"],
            "`--start` expects a non-negative whole tick, got `x`",
        ),
        (
            vec!["transitions", file, "--signal", "a", "--end", "-3"],
            "`--end` expects a non-negative whole tick, got `-3`",
        ),
        (
            vec!["crossings", file, "--signal", "top.monitor"],
            "`crossings` needs `--threshold`",
        ),
        (
            vec![
                "crossings",
                file,
                "--signal",
                "top.monitor",
                "--threshold",
                "1",
                "--edge",
                "up",
            ],
            "`--edge` expects rising, falling or either, got `up`",
        ),
        (
            vec![
                "crossings",
                file,
                "--signal",
                "top.monitor",
                "--threshold",
                "1",
                "--hysteresis",
                "-0.5",
            ],
            "`--hysteresis` expects a finite non-negative number, got `-0.5`",
        ),
        (
            vec![
                "crossings",
                file,
                "--signal",
                "top.monitor",
                "--threshold",
                "1",
                "--hysteresis",
                "nan",
            ],
            "`--hysteresis` expects a finite non-negative number, got `nan`",
        ),
        (
            vec![
                "measure",
                file,
                "--signal",
                "top.monitor",
                "--settling-target",
                "1",
            ],
            "`--settling-target` and `--settling-tol` go together",
        ),
        (
            vec![
                "measure",
                file,
                "--signal",
                "top.monitor",
                "--settling-tol",
                "1",
            ],
            "`--settling-target` and `--settling-tol` go together",
        ),
        (
            vec![
                "measure",
                file,
                "--signal",
                "top.monitor",
                "--settling-target",
                "1",
                "--settling-tol",
                "-1",
            ],
            "`--settling-tol` expects a finite non-negative number, got `-1`",
        ),
        (
            vec!["--plot", "", "info", file],
            "`--plot` needs a plot index or name",
        ),
        (vec!["delay", file], "`delay` needs `--trigger`"),
        (
            vec!["delay", file, "--trigger", "top.clk"],
            "`delay` needs `--response`",
        ),
        (
            vec![
                "delay",
                file,
                "--trigger",
                "top.clk",
                "--response",
                "top.clk",
                "--limit",
                "x",
            ],
            "`--limit` expects a non-negative whole number, got `x`",
        ),
        (
            vec![
                "delay",
                file,
                "--trigger",
                "top.clk",
                "--trigger-edge",
                "sideways",
                "--response",
                "top.clk",
            ],
            "`--trigger-edge` expects rising, falling or either, got `sideways`",
        ),
        (
            vec![
                "delay",
                file,
                "--trigger",
                "top.monitor",
                "--trigger-threshold",
                "inf",
                "--response",
                "top.clk",
            ],
            "`--trigger-threshold` expects a finite number, got `inf`",
        ),
        (vec!["margin", file], "`margin` needs `--clock`"),
        (
            vec!["margin", file, "--clock", "top.clk"],
            "`margin` needs `--data`",
        ),
        (
            vec![
                "margin", file, "--clock", "top.clk", "--data", "top.clk", "--start", "1.5",
            ],
            "`--start` expects a non-negative whole tick, got `1.5`",
        ),
        (
            vec![
                "margin",
                file,
                "--clock",
                "top.clk",
                "--data",
                "top.clk",
                "--threshold",
                "1",
            ],
            "`margin` takes no `--threshold`",
        ),
        (
            vec!["activity", file],
            "`activity` needs `--signals` or `--scope`",
        ),
        (
            vec!["activity", file, "--signals", "top.clk", "--scope", "top"],
            "`activity` takes `--signals` or `--scope`, not both",
        ),
        (
            vec!["activity", file, "--signals", " , "],
            "`--signals` needs at least one name",
        ),
        (
            vec!["activity", file, "--scope", "top", "--start", "1.5"],
            "`--start` expects a non-negative whole tick, got `1.5`",
        ),
        (
            vec!["activity", file, "--scope", "top", "--max-distinct", "-1"],
            "`--max-distinct` expects a non-negative whole number, got `-1`",
        ),
        (
            vec!["activity", file, "--scope", "top", "--threshold", "1"],
            "`activity` takes no `--threshold`",
        ),
        (vec!["spectrum", file], "`spectrum` needs `--signal`"),
        (
            vec!["spectrum", file, "--signal", "top.monitor", "--clock", ""],
            "`--clock` needs a name",
        ),
        (
            vec![
                "spectrum",
                file,
                "--clock",
                "top.clk",
                "--signal",
                "top.count[7:0]",
                "--start",
                "1.5",
            ],
            "`--start` expects whole ticks for a VCD file, got `1.5`",
        ),
        (
            vec![
                "spectrum",
                file,
                "--signal",
                "top.monitor",
                "--fundamental",
                "inf",
            ],
            "`--fundamental` expects a finite positive number, got `inf`",
        ),
        (
            vec![
                "spectrum",
                file,
                "--signal",
                "top.monitor",
                "--taper",
                "Hann",
            ],
            "`--taper` expects rectangular or hann, got `Hann`",
        ),
        (
            vec!["spectrum", file, "--signal", "top.monitor", "--overshoot"],
            "`spectrum` takes no `--overshoot`",
        ),
    ] {
        assert_eq!(
            err(&args, 2, "invalid_arguments"),
            message.replace("{file}", file),
            "{args:?}"
        );
    }

    let output = wq(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8(output.stdout).expect("UTF-8");
    assert!(help.starts_with("wq:"));
    assert!(help.contains("usage: wq"));
    for verb in [
        "info",
        "signals",
        "slice",
        "transitions",
        "activity",
        "crossings",
        "measure",
        "delay",
        "margin",
        "spectrum",
        "ac",
    ] {
        assert!(help.contains(verb), "{verb}");
    }
    let output = wq(&["info", file, "--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), help);
}

#[test]
fn failures_are_json_diagnostics_with_a_nonzero_exit() {
    assert!(err(
        &["info", "/nonexistent/wq-dir/x.vcd"],
        2,
        "cannot_read_file"
    )
    .contains("x.vcd"));
    assert!(err(&["info", "/"], 2, "cannot_read_file").contains("`: cannot read file: "));
    assert!(err(
        &["info", &fixture("tran_interp_binary.raw")],
        2,
        "invalid_raw"
    )
    .contains("plot header lacks `Title:`"));
    let file = Scratch::write("broken.vcd", "$enddefinitions $end\n#20\n#12\n");
    assert_eq!(
        err(&["info", &file.arg()], 2, "invalid_vcd"),
        format!("`{}`: VCD line 3: timestamp 12 precedes 20", file.arg())
    );
    let file = Scratch::write("broken.vcd", "$var wire 1 ! a $end");
    assert_eq!(
        err(
            &["transitions", &file.arg(), "--signal", "a"],
            2,
            "invalid_vcd"
        ),
        format!(
            "`{}`: VCD line 1: unexpected end of file reading $enddefinitions",
            file.arg()
        )
    );
}

#[test]
fn non_finite_numbers_are_reported_not_hidden() {
    let file = Scratch::write(
        "nan.raw",
        raw_file(
            "Transient Analysis",
            &[("time", "time"), ("v(x)", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(1.0)],
                vec![Sample::Real(1.0), Sample::Real(f64::NAN)],
                vec![Sample::Real(2.0), Sample::Real(f64::INFINITY)],
            ],
            true,
        ),
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "v(x)",
        "--start",
        "0",
        "--end",
        "2",
    ]);
    assert_eq!(
        page["events"],
        json!([
            {"at": 0.0, "index": 1, "signal": "v(x)", "value": 1.0},
            {"at": 1.0, "index": 1, "signal": "v(x)", "value": "NaN"},
            {"at": 2.0, "index": 1, "signal": "v(x)", "value": "Infinity"}
        ])
    );
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "v(x)"],
            1,
            "invalid_waveform"
        ),
        format!(
            "`v(x)` of `{}`: sample 1 is not a finite number",
            file.arg()
        )
    );
    assert_eq!(
        err(
            &[
                "crossings",
                &file.arg(),
                "--signal",
                "v(x)",
                "--threshold",
                "1"
            ],
            1,
            "invalid_waveform"
        ),
        format!(
            "`v(x)` of `{}`: sample 1 is not a finite number",
            file.arg()
        )
    );

    let file = Scratch::write(
        "nan.vcd",
        "$var real 64 $ m $end $enddefinitions $end r0 $ #1 rNaN $ #2 rinf $",
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "m",
        "--start",
        "0",
        "--end",
        "2",
    ]);
    assert_eq!(
        page["events"],
        json!([
            {"at": 0, "index": 0, "signal": "m", "value": 0.0},
            {"at": 1, "index": 0, "signal": "m", "value": "NaN"},
            {"at": 2, "index": 0, "signal": "m", "value": "Infinity"}
        ])
    );
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "m"],
            1,
            "invalid_waveform"
        ),
        format!("`m` of `{}`: sample 1 is not a finite number", file.arg())
    );

    let file = Scratch::write(
        "twice.vcd",
        "$var real 64 $ m $end $enddefinitions $end r1 $ #5 r2 $ r3 $",
    );
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "m"],
            1,
            "invalid_waveform"
        ),
        format!(
            "`m` of `{}`: time at sample 2 does not exceed the previous one",
            file.arg()
        )
    );

    // The second signal of a pair is validated after the first and a bad
    // sample on it is reported against its own name.
    let file = Scratch::write(
        "twice_pair.vcd",
        "$var real 64 ! a $end $var real 64 \" b $end $enddefinitions $end \
         r1 ! r1 \" #5 r2 ! r2 \" r3 \"",
    );
    for args in [
        vec!["measure", &file.arg(), "--signal", "a", "--minus", "b"],
        vec![
            "crossings",
            &file.arg(),
            "--signal",
            "a",
            "--minus",
            "b",
            "--threshold",
            "1",
        ],
    ] {
        assert_eq!(
            err(&args, 1, "invalid_waveform"),
            format!(
                "`b` of `{}`: time at sample 2 does not exceed the previous one",
                file.arg()
            ),
            "{args:?}"
        );
    }

    let file = Scratch::write(
        "fold.raw",
        raw_file(
            "DC transfer characteristic",
            &[("v(v-sweep)", "voltage"), ("v(out)", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(0.0)],
                vec![Sample::Real(1.0), Sample::Real(1.0)],
                vec![Sample::Real(0.5), Sample::Real(0.5)],
            ],
            false,
        ),
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "v(out)",
        "--start",
        "0",
        "--end",
        "1",
    ]);
    assert_eq!(times(&page), [json!(0.0), json!(0.5), json!(1.0)]);
    assert_eq!(
        page["initial"],
        json!([{"index": 1, "signal": "v(out)", "value": 0.0}])
    );
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "v(out)"],
            1,
            "invalid_waveform"
        ),
        format!(
            "`v(out)` of `{}`: time at sample 2 does not exceed the previous one",
            file.arg()
        )
    );

    let file = Scratch::write(
        "empty.raw",
        raw_file("Operating Point", &[("v(out)", "voltage")], &[], false),
    );
    let (_, page) = ok(&[
        "slice",
        &file.arg(),
        "--signals",
        "v(out)",
        "--start",
        "0",
        "--end",
        "1",
    ]);
    assert_eq!(
        page["initial"],
        json!([{"index": 0, "signal": "v(out)", "value": null}])
    );
    assert_eq!(page["events"], json!([]));
    assert_eq!(page["truncated"], false);
    let (_, page) = ok(&[
        "crossings",
        &file.arg(),
        "--signal",
        "v(out)",
        "--threshold",
        "0.5",
    ]);
    assert_eq!(page["start"], Value::Null);
    assert_eq!(page["end"], Value::Null);
    assert_eq!(page["crossings"], json!([]));
    assert_eq!(
        err(
            &["measure", &file.arg(), "--signal", "v(out)"],
            1,
            "invalid_window"
        ),
        format!("`v(out)` of `{}` holds no samples to measure", file.arg())
    );
}

#[test]
fn raw_slice_orders_and_pages_a_descending_sweep() {
    let file = Scratch::write(
        "descending.raw",
        raw_file(
            "DC transfer characteristic",
            &[("x", "voltage"), ("y", "voltage")],
            &[
                vec![Sample::Real(2.0), Sample::Real(20.0)],
                vec![Sample::Real(1.0), Sample::Real(10.0)],
                vec![Sample::Real(0.0), Sample::Real(0.0)],
            ],
            false,
        ),
    );
    let path = file.arg();
    let args = [
        "slice",
        &path,
        "--signals",
        "y",
        "--start",
        "1",
        "--end",
        "1",
    ];
    let (_, exact) = ok(&with(&args, &["--max-events", "1"]));
    assert_eq!(exact["initial"][0]["value"], 10.0);
    assert_eq!(times(&exact), [json!(1.0)]);
    assert_eq!(exact["events"][0]["value"], 10.0);
    assert_eq!(exact["truncated"], false);
    let (_, zero) = ok(&with(&args, &["--max-events", "0"]));
    assert_eq!(zero["events"], json!([]));
    assert_eq!(zero["truncated"], true);

    let (_, full) = ok(&with(&args, &["--start", "0.5", "--end", "2"]));
    assert_eq!(full["initial"][0]["value"], 0.0);
    assert_eq!(times(&full), [json!(1.0), json!(2.0)]);
    let (_, short) = ok(&with(&args, &["--end", "2", "--max-events", "1"]));
    assert_eq!(short["events"], prefix(&full, "events", 1));
    assert_eq!(short["truncated"], true);
}

#[test]
fn vcd_slice_keeps_exact_large_tick_bounds() {
    let file = Scratch::write(
        "large-ticks.vcd",
        "$var wire 1 ! q $end $enddefinitions $end #9007199254740992 0! #9007199254740993 1! #18446744073709551615 0!",
    );
    let path = file.arg();
    for (tick, value) in [(9_007_199_254_740_993u64, "1"), (u64::MAX, "0")] {
        let bound = tick.to_string();
        let (_, page) = ok(&[
            "slice",
            &path,
            "--signals",
            "q",
            "--start",
            &bound,
            "--end",
            &bound,
            "--max-events",
            "1",
        ]);
        assert_eq!(page["start"], tick);
        assert_eq!(page["end"], tick);
        assert_eq!(page["initial"][0]["value"], value);
        assert_eq!(times(&page), [json!(tick)]);
        assert_eq!(page["events"][0]["value"], value);
        assert_eq!(page["truncated"], false);
    }
}

#[test]
fn vcd_analog_queries_diagnose_unrepresentable_sample_ticks() {
    let file = Scratch::write(
        "large-real-ticks.vcd",
        "$var real 64 ! q $end $enddefinitions $end #9007199254740992 r0 ! #9007199254740993 r1 !",
    );
    let path = file.arg();
    for args in [
        vec!["measure", &path, "--signal", "q"],
        vec!["crossings", &path, "--signal", "q", "--threshold", "0.5"],
    ] {
        let message = err(&args, 1, "coordinate_precision");
        assert!(message.contains("9007199254740993"), "{message}");
    }
}

fn large_real_ramp() -> Scratch {
    Scratch::write(
        "large-real-ramp.vcd",
        "$var real 64 ! q $end $enddefinitions $end #9007199254740992 r0 ! #9007199254740994 r2 !",
    )
}

#[test]
fn vcd_analog_windows_diagnose_rounded_bounds() {
    let file = large_real_ramp();
    let path = file.arg();
    for args in [
        vec!["measure", &path, "--signal", "q"],
        vec!["crossings", &path, "--signal", "q", "--threshold", "1"],
    ] {
        for bound in [
            "9007199254740993",
            "9.007199254740993e15",
            "9007199254740992.5",
        ] {
            err(
                &with(&args, &["--start", bound, "--end", bound]),
                1,
                "coordinate_precision",
            );
        }
        err(
            &with(
                &args,
                &["--start", "9007199254740993", "--end", "9007199254740992"],
            ),
            1,
            "invalid_window",
        );
    }
}

#[test]
fn vcd_crossings_filter_before_rounding_the_timestamp() {
    let file = large_real_ramp();
    let path = file.arg();
    let args = ["crossings", &path, "--signal", "q", "--threshold", "1"];
    for boundary in ["9007199254740992", "9007199254740994"] {
        let (_, page) = ok(&with(
            &args,
            &["--start", boundary, "--end", boundary, "--limit", "0"],
        ));
        assert_eq!(page["truncated"], false);
        assert_eq!(page["crossings"], json!([]));
    }
    err(&args, 1, "coordinate_precision");
    let (_, page) = ok(&with(
        &args,
        &["--threshold", "2", "--start", "9007199254740994"],
    ));
    assert_eq!(page["crossings"], json!([9007199254740994u64]));

    // On a falling segment the crossing at tick 2^53 + 3 rounds up to
    // 2^53 + 4. The window starts there, strictly inside the segment.
    let falling = Scratch::write(
        "large-falling.vcd",
        "$var real 64 ! q $end $enddefinitions $end #9007199254740992 r8 ! #9007199254741000 r0 !",
    );
    let (_, page) = ok(&[
        "crossings",
        &falling.arg(),
        "--signal",
        "q",
        "--threshold",
        "5",
        "--start",
        "9007199254740996",
    ]);
    assert_eq!(page["crossings"], json!([]));
}

#[test]
fn decimal_vcd_crossing_boundaries_are_inclusive_before_pagination() {
    let file = Scratch::write(
        "decimal-ramp.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #1 r10 !",
    );
    let path = file.arg();
    for (threshold, bound, expected) in [("1", "1e-1", 0.1), ("3", "0.30", 0.3)] {
        let args = [
            "crossings",
            &path,
            "--signal",
            "q",
            "--threshold",
            threshold,
            "--start",
            bound,
            "--end",
            bound,
        ];
        let (_, page) = ok(&with(&args, &["--limit", "1"]));
        assert_eq!(page["crossings"], json!([expected]));
        assert_eq!(page["truncated"], false);
        let (_, page) = ok(&with(&args, &["--limit", "0"]));
        assert_eq!(page["crossings"], json!([]));
        assert_eq!(page["truncated"], true);
    }
}

#[test]
fn crossing_timestamps_match_exact_point_windows() {
    let vcd = Scratch::write(
        "integer-point.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #49 r49 !",
    );
    let raw = Scratch::write(
        "integer-point.raw",
        raw_file(
            "Transient Analysis",
            &[("t", "time"), ("q", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(0.0)],
                vec![Sample::Real(49.0), Sample::Real(49.0)],
            ],
            false,
        ),
    );
    let fractional = Scratch::write(
        "fractional-point.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #3 r30 !",
    );
    let large_fractional = Scratch::write(
        "large-fractional-point.vcd",
        "$var real 64 ! q $end $enddefinitions $end #562949953421312 r0 ! #562949953421313 r25 !",
    );
    for (file, threshold, bound) in [
        (&vcd, "1", "1.0"),
        (&raw, "1", "1.0"),
        (&fractional, "3", "0.3"),
        (&large_fractional, "3", "562949953421312.12"),
    ] {
        let (text, page) = ok(&[
            "crossings",
            &file.arg(),
            "--signal",
            "q",
            "--threshold",
            threshold,
            "--start",
            bound,
            "--end",
            bound,
            "--limit",
            "1",
        ]);
        assert_eq!(page["crossings"], json!([page["start"]]));
        // Some JSON parsers round two different decimal spellings to the
        // same float. Check the reported coordinate itself as well.
        assert!(
            text.contains(&format!(r#""crossings":[{bound}]"#)),
            "{text}"
        );
        assert_eq!(page["start"], page["end"]);
        assert_eq!(page["truncated"], false);
    }
}

#[test]
fn large_exact_event_times_survive_interpolation() {
    // The level 1 occurs at 2^53 ticks exactly.
    let file = Scratch::write(
        "large-exact-event.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #441352763482308608 r49 !",
    );
    let (_, page) = ok(&[
        "crossings",
        &file.arg(),
        "--signal",
        "q",
        "--threshold",
        "1",
    ]);
    assert_eq!(page["crossings"], json!([9_007_199_254_740_992u64]));
    let (_, page) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "q",
        "--settling-target",
        "49",
        "--settling-tol",
        "48",
    ]);
    assert_eq!(page["settling_time"], json!(9_007_199_254_740_992u64));
}

#[test]
fn fractional_vcd_measurement_detects_a_changed_offset_from_the_sample() {
    let file = Scratch::write(
        "fractional-tick.vcd",
        "$var real 64 ! q $end $enddefinitions $end #1125899906842624 r0 ! #1125899906842625 r100 !",
    );
    let path = file.arg();
    let args = ["measure", &path, "--signal", "q"];
    let bound = "1125899906842624.2";
    err(
        &with(&args, &["--start", bound, "--end", bound]),
        1,
        "coordinate_precision",
    );

    // The crossing is exactly one quarter of a tick into the segment.
    // The shorter decimal rounds to that time but is strictly earlier.
    let crossings = ["crossings", &path, "--signal", "q", "--threshold", "25"];
    let (_, page) = ok(&with(&crossings, &["--end", bound, "--limit", "0"]));
    assert_eq!(page["crossings"], json!([]));
    assert_eq!(page["truncated"], false);

    let exact = "1125899906842624.25";
    let (text, page) = ok(&with(&args, &["--start", exact, "--end", exact]));
    assert_eq!(page["mean"], 25.0);
    assert!(text.contains(&format!(r#""start":{exact},"end":{exact}"#)));
    let (text, _) = ok(&with(&crossings, &["--start", exact, "--end", exact]));
    assert!(text.contains(&format!(r#""crossings":[{exact}]"#)));
}

#[test]
fn fractional_settling_includes_the_exact_end_of_a_vcd_window() {
    let file = Scratch::write(
        "settling-ramp.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #1 r10 !",
    );
    let path = file.arg();
    let args = [
        "measure",
        &path,
        "--signal",
        "q",
        "--settling-target",
        "4",
        "--settling-tol",
        "1",
    ];
    for (end, expected) in [
        ("0.29", Value::Null),
        ("0.3", json!(0.3)),
        ("0.31", json!(0.3)),
    ] {
        let (_, page) = ok(&with(&args, &["--end", end]));
        assert_eq!(page["settling_time"], expected);
    }
}

#[test]
fn fractional_settling_echoes_the_exact_start_of_a_vcd_window() {
    let file = Scratch::write(
        "settled.vcd",
        "$var real 64 ! q $end $enddefinitions $end #1125899906842624 r1 ! #1125899906842625 r1 !",
    );
    let start = "1125899906842624.2";
    for end in [start, "1125899906842625"] {
        let (text, _) = ok(&[
            "measure",
            &file.arg(),
            "--signal",
            "q",
            "--start",
            start,
            "--end",
            end,
            "--settling-target",
            "1",
            "--settling-tol",
            "0",
        ]);
        // JSON parsers using f64 cannot distinguish .2 and .25 at this tick.
        assert!(
            text.trim_end()
                .ends_with(&format!(r#""settling_time":{start}}}"#)),
            "{text}"
        );
    }
}

#[test]
fn fractional_measurement_weights_a_flat_vcd_segment_by_its_requested_duration() {
    // The same one-tick ramp with 0.8 ticks of plateau before or after it.
    for (samples, flag, bound) in [
        (
            "#1125899906842624 r0 ! #1125899906842625 r0 ! #1125899906842626 r100 !",
            "--start",
            "1125899906842624.2",
        ),
        (
            "#1125899906842624 r100 ! #1125899906842625 r0 ! #1125899906842626 r0 !",
            "--end",
            "1125899906842625.8",
        ),
    ] {
        let file = Scratch::write(
            "plateau.vcd",
            format!("$var real 64 ! q $end $enddefinitions $end {samples}"),
        );
        let (_, page) = ok(&["measure", &file.arg(), "--signal", "q", flag, bound]);
        close(&page["mean"], 50.0 / 1.8);
        close(&page["rms"], (10000.0_f64 / (3.0 * 1.8)).sqrt());
    }
}

#[test]
fn raw_crossings_use_the_original_segment_at_adjacent_scale_values() {
    let file = Scratch::write(
        "adjacent-scale.raw",
        raw_file(
            "Transient Analysis",
            &[("t", "time"), ("q", "voltage")],
            &[
                vec![Sample::Real(1.0), Sample::Real(0.0)],
                vec![Sample::Real(1.0_f64.next_up()), Sample::Real(2.0)],
            ],
            false,
        ),
    );
    let path = file.arg();
    let args = ["crossings", &path, "--signal", "q", "--threshold", "1"];
    for bound in ["1", "1.0000000000000002"] {
        for limit in ["0", "1"] {
            let (_, page) = ok(&with(
                &args,
                &["--start", bound, "--end", bound, "--limit", limit],
            ));
            assert_eq!(page["crossings"], json!([]));
            assert_eq!(page["truncated"], false);
        }
    }
    let (_, page) = ok(&with(
        &args,
        &["--start", "1", "--end", "1.0000000000000002"],
    ));
    assert_eq!(page["crossings"], json!([1.0]));
    assert_eq!(page["truncated"], false);
}

#[test]
fn vcd_measure_checks_interpolated_settling_times_and_writes_exact_ticks() {
    let file = large_real_ramp();
    let path = file.arg();
    let args = ["measure", &path, "--signal", "q", "--settling-target", "2"];
    err(
        &with(&args, &["--settling-tol", "1"]),
        1,
        "coordinate_precision",
    );
    let (_, page) = ok(&with(&args, &["--settling-tol", "0"]));
    assert_eq!(page["settling_time"], 9_007_199_254_740_994u64);

    let tick = 999_999_999_999_999_872u64;
    let file = Scratch::write(
        "large-exact.vcd",
        format!("$var real 64 ! q $end $enddefinitions $end #{tick} r2 !"),
    );
    let (_, page) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "q",
        "--start",
        &tick.to_string(),
    ]);
    assert_eq!(page["start"], tick);
    assert_eq!(page["end"], tick);
}

#[test]
fn nonnumeric_hash_names_round_trip_from_the_listing() {
    let raw = include_str!("fixtures/dc_ascii.raw").replace("v(in)", "#sense");
    let raw = Scratch::write("hash-name.raw", raw);
    let vcd = Scratch::write(
        "hash-name.vcd",
        "$var real 64 ! #+1 $end $enddefinitions $end r1 !",
    );
    for (file, index, expected_name) in [(raw, 1, "#sense"), (vcd, 0, "#+1")] {
        let path = file.arg();
        let (_, listing) = ok(&["signals", &path]);
        let name = names(&listing)[index];
        assert_eq!(name, expected_name);
        let (_, by_name) = ok(&["measure", &path, "--signal", name]);
        let (_, by_index) = ok(&["measure", &path, "--signal", &format!("#{index}")]);
        assert_eq!(by_name, by_index);
    }
}

#[test]
fn slices_preserve_listing_indices_for_duplicate_names() {
    let vcd = Scratch::write(
        "duplicate-names.vcd",
        concat!(
            "$scope module a $end $var wire 1 ! b.c $end ",
            "$scope module b $end $var wire 1 ? c $end $upscope $end $upscope $end ",
            "$enddefinitions $end 0! 1? #1 1!"
        ),
    );
    let raw = Scratch::write(
        "duplicate-names.raw",
        raw_file(
            "DC transfer characteristic",
            &[("x", "voltage"), ("y", "voltage"), ("y", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(1.0), Sample::Real(2.0)],
                vec![Sample::Real(1.0), Sample::Real(3.0), Sample::Real(4.0)],
            ],
            true,
        ),
    );
    for (path, selectors, name, indices, events) in [
        (vcd.arg(), "#1,#0", "a.b.c", [1, 0], vec![1, 0, 0]),
        (raw.arg(), "#2,#1", "y", [2, 1], vec![2, 1, 2, 1]),
    ] {
        let (_, page) = ok(&[
            "slice",
            &path,
            "--signals",
            selectors,
            "--start",
            "0",
            "--end",
            "1",
        ]);
        assert_eq!(
            page["signals"],
            json!([
                {"index": indices[0], "name": name},
                {"index": indices[1], "name": name}
            ])
        );
        for (row, index) in page["initial"].as_array().unwrap().iter().zip(indices) {
            assert_eq!(row["index"], index);
            assert_eq!(row["signal"], name);
        }
        let rows = page["events"].as_array().unwrap();
        assert_eq!(rows.len(), events.len());
        for (row, index) in rows.iter().zip(events) {
            assert_eq!(row["index"], index);
            assert_eq!(row["signal"], name);
        }
    }
}

#[test]
fn crossings_validate_one_sided_windows_after_defaulting() {
    let path = fixture("dc_ascii.raw");
    let args = [
        "crossings",
        &path,
        "--signal",
        "v(in)",
        "--threshold",
        "0.5",
    ];
    for (bounds, message) in [
        (["--start", "2"], "`--start` 2 is after `--end` 1"),
        (["--end", "-1"], "`--start` 0 is after `--end` -1"),
    ] {
        assert_eq!(err(&with(&args, &bounds), 1, "invalid_window"), message);
    }
}

#[test]
fn option_values_that_spell_help_are_consumed_as_values() {
    let path = fixture("dc_ascii.raw");
    for value in ["-h", "--help"] {
        let (_, page) = ok(&["signals", &path, "--filter", value]);
        assert_eq!(page["signals"], json!([]));
    }
}

#[cfg(unix)]
#[test]
fn info_opens_a_non_utf8_path() {
    use std::os::unix::ffi::OsStrExt;

    let fixture = fixture("dc_ascii.raw");
    let file = Scratch::write("non-utf8.raw", std::fs::read(fixture).unwrap());
    let mut path = file.path().as_os_str().to_os_string();
    path.push(std::ffi::OsStr::from_bytes(b"-\xff"));
    std::fs::rename(file.path(), &path).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_wq"))
        .arg("info")
        .arg(&path)
        .output();
    std::fs::remove_file(path).unwrap();
    let output = result.unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let page: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page["format"], "raw");
    assert_eq!(page["plots"][0]["title"], DC_TITLE);
}

#[test]
fn auto_detection_reads_a_split_raw_signature() {
    let payload = std::fs::read(fixture("dc_ascii.raw")).unwrap();
    for padding in [4091, 4093, 4095, 4096, 65535] {
        let mut bytes = vec![b'\n'; padding];
        bytes.extend_from_slice(&payload);
        let file = Scratch::write("padded.raw", bytes);
        let (_, page) = ok(&["info", &file.arg()]);
        assert_eq!(page["format"], "raw");
        assert_eq!(page["plots"][0]["title"], DC_TITLE);
    }
}

#[test]
fn vcd_point_measurement_ignores_redundant_collinear_samples() {
    let sparse = Scratch::write(
        "ramp-sparse.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #3 r3 !",
    );
    let dense = Scratch::write(
        "ramp-dense.vcd",
        "$var real 64 ! q $end $enddefinitions $end #0 r0 ! #1 r1 ! #3 r3 !",
    );
    for (start, end) in [("0.21", "0.21"), ("0.21", "2")] {
        let mut pages = Vec::new();
        for file in [&sparse, &dense] {
            let path = file.arg();
            let (_, page) = ok(&[
                "measure", &path, "--signal", "q", "--start", start, "--end", end,
            ]);
            pages.push(page);
        }
        for key in ["min", "max", "mean", "rms", "start", "end"] {
            assert_eq!(pages[0][key], pages[1][key], "{start}..{end} {key}");
        }
        assert_eq!(pages[0]["min"], 0.21);
    }
}

#[test]
fn point_measurement_agrees_with_the_crossing_at_the_same_coordinate() {
    // The signal is exactly 2^52 * (t - 1), so it is zero at t = 1.
    let (v0, v1) = (-4503599627370496.0_f64, 216172782113783808.0_f64);
    let vcd = Scratch::write(
        "exact-zero.vcd",
        format!("$var real 64 ! q $end $enddefinitions $end #0 r{v0:.0} ! #49 r{v1:.0} !"),
    );
    let raw = Scratch::write(
        "exact-zero.raw",
        raw_file(
            "Transient Analysis",
            &[("t", "time"), ("q", "voltage")],
            &[
                vec![Sample::Real(0.0), Sample::Real(v0)],
                vec![Sample::Real(49.0), Sample::Real(v1)],
            ],
            false,
        ),
    );
    for file in [&vcd, &raw] {
        let path = file.arg();
        let (_, page) = ok(&[
            "measure",
            &path,
            "--signal",
            "q",
            "--start",
            "1",
            "--end",
            "1",
            "--settling-target",
            "0",
            "--settling-tol",
            "0",
        ]);
        for key in ["min", "max", "mean", "rms"] {
            assert_eq!(page[key], 0.0, "{key}");
        }
        assert_eq!(page["settling_time"].as_f64(), Some(1.0));
        let (_, page) = ok(&["crossings", &path, "--signal", "q", "--threshold", "0"]);
        assert_eq!(page["crossings"], json!([1.0]));
    }
}

/// A two-bit counter. Each rising edge of `clk` shares its tick with the
/// count it produces; `strobe` glitches between two edges.
const SAMPLED: &str = "$timescale 1 ns $end $scope module top $end \
    $var wire 1 ! clk $end $var reg 2 \" count [1:0] $end \
    $var wire 1 # strobe $end $var wire 1 $ late $end \
    $var wire 8 % bus $end $var real 64 & level $end \
    $upscope $end $enddefinitions $end \
    #0 0! b00 \" 0# \
    #5 1! b01 \" \
    #10 0! \
    #12 1# #13 0# \
    #15 1! b10 \" \
    #20 0! 1$ \
    #25 1! b11 \" \
    #30 0!";

fn sample_args<'a>(file: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    with(
        &[
            "sample",
            file,
            "--clock",
            "top.clk",
            "--signals",
            "top.count[1:0],top.strobe",
        ],
        extra,
    )
}

/// `[at, edge, clean, values]` of every row.
fn rows(document: &Value) -> Value {
    document["rows"]
        .as_array()
        .expect("a row list")
        .iter()
        .map(|row| json!([row["at"], row["edge"], row["clean"], row["values"]]))
        .collect()
}

#[test]
fn sample_rows_match_the_counter_table_for_each_edge_and_reading() {
    let file = Scratch::write("sampled.vcd", SAMPLED);
    let file = file.arg();
    let (stdout, _) = ok(&sample_args(&file, &["--end", "5"]));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":1,"unit":"ns"}},"#,
            r#""clock":{{"index":0,"name":"top.clk"}},"#,
            r#""signals":[{{"index":1,"name":"top.count[1:0]"}},{{"index":2,"name":"top.strobe"}}],"#,
            r#""edge":"rising","reading":"before","start":0,"end":5,"max_events":1000,"#,
            r#""rows":[{{"at":5,"edge":"rising","clean":true,"values":["00","0"]}}],"#,
            r#""truncated":false}}"#
        ),
        file
    ) + "\n";
    assert_eq!(stdout, expected);

    let table = |extra: &[&str]| rows(&ok(&sample_args(&file, extra)).1);
    assert_eq!(
        table(&[]),
        json!([
            [5, "rising", true, ["00", "0"]],
            [15, "rising", true, ["01", "0"]],
            [25, "rising", true, ["10", "0"]],
        ])
    );
    assert_eq!(
        table(&["--reading", "after"]),
        json!([
            [5, "rising", true, ["01", "0"]],
            [15, "rising", true, ["10", "0"]],
            [25, "rising", true, ["11", "0"]],
        ])
    );
    assert_eq!(
        table(&["--edge", "falling"]),
        json!([
            [10, "falling", true, ["01", "0"]],
            [20, "falling", true, ["10", "0"]],
            [30, "falling", true, ["11", "0"]],
        ])
    );
    assert_eq!(
        table(&["--edge", "either"]),
        json!([
            [5, "rising", true, ["00", "0"]],
            [10, "falling", true, ["01", "0"]],
            [15, "rising", true, ["01", "0"]],
            [20, "falling", true, ["10", "0"]],
            [25, "rising", true, ["10", "0"]],
            [30, "falling", true, ["11", "0"]],
        ])
    );
}

#[test]
fn sample_omits_a_glitch_that_slice_shows() {
    let file = Scratch::write("sampled.vcd", SAMPLED);
    let file = file.arg();
    for reading in ["before", "after"] {
        let (_, document) = ok(&sample_args(
            &file,
            &["--edge", "either", "--reading", reading],
        ));
        for row in document["rows"].as_array().unwrap() {
            assert_eq!(row["values"][1], "0", "{row}");
        }
    }
    let (_, slice) = ok(&[
        "slice",
        &file,
        "--signals",
        "top.strobe",
        "--start",
        "0",
        "--end",
        "30",
    ]);
    assert_eq!(times(&slice), [json!(0), json!(12), json!(13)]);
}

#[test]
fn sample_window_ends_nulls_and_row_limits() {
    let file = Scratch::write("sampled.vcd", SAMPLED);
    let file = file.arg();
    // Edges exactly at both ends, the first judged by the value before it.
    let (_, document) = ok(&sample_args(&file, &["--start", "15", "--end", "25"]));
    assert_eq!(
        rows(&document),
        json!([
            [15, "rising", true, ["01", "0"]],
            [25, "rising", true, ["10", "0"]],
        ])
    );

    let (_, document) = ok(&[
        "sample",
        &file,
        "--clock",
        "top.clk",
        "--signals",
        "top.late,top.late",
    ]);
    assert_eq!(
        rows(&document),
        json!([
            [5, "rising", true, [null]],
            [15, "rising", true, [null]],
            [25, "rising", true, ["1"]],
        ])
    );

    for (limit, count, truncated) in [("0", 0, true), ("3", 3, false), ("2", 2, true)] {
        let (_, document) = ok(&sample_args(&file, &["--max-events", limit]));
        assert_eq!(document["rows"].as_array().unwrap().len(), count, "{limit}");
        assert_eq!(document["truncated"], truncated, "{limit}");
    }
    let (_, document) = ok(&sample_args(&file, &["--end", "4", "--max-events", "0"]));
    assert_eq!(document["truncated"], false);
}

#[test]
fn sample_counts_a_tick_once_and_marks_edges_from_x() {
    let file = Scratch::write(
        "clock.vcd",
        "$var wire 1 ! clk $end $enddefinitions $end \
         #0 x! #1 1! #2 0! #3 1! 0! #4 0! 1! 0! 1!",
    );
    let (_, document) = ok(&[
        "sample",
        &file.arg(),
        "--clock",
        "clk",
        "--signals",
        "clk",
        "--edge",
        "either",
    ]);
    assert_eq!(
        rows(&document),
        json!([
            [1, "rising", false, ["x"]],
            [2, "falling", true, ["1"]],
            [4, "rising", true, ["0"]],
        ])
    );
}

#[test]
fn sample_refuses_what_is_not_a_one_bit_vcd_clock() {
    let file = Scratch::write("sampled.vcd", SAMPLED);
    let file = file.arg();
    let refuse = |clock: &str| {
        err(
            &["sample", &file, "--clock", clock, "--signals", "top.clk"],
            1,
            "unsupported",
        )
    };
    assert!(refuse("top.bus").contains("8 bits wide"));
    assert!(refuse("top.level").contains("real"));
    err(
        &[
            "sample",
            &fixture("tran_ascii.raw"),
            "--clock",
            "time",
            "--signals",
            "v(out)",
        ],
        1,
        "unsupported",
    );
    err(
        &sample_args(&file, &["--start", "9", "--end", "8"]),
        1,
        "invalid_window",
    );
    err(
        &sample_args(&file, &["--reading", "during"]),
        2,
        "invalid_arguments",
    );
    err(
        &["sample", &file, "--clock", "top.clk"],
        2,
        "invalid_arguments",
    );
}

/// A one-bit clock `top.clk` that starts low and takes each `(tick, value)`.
fn clock_vcd(timescale: &str, changes: &[(u64, &str)], end: u64) -> Scratch {
    let mut text = format!(
        "{timescale} $scope module top $end $var wire 1 ! clk $end $upscope $end \
         $enddefinitions $end #0 0!\n"
    );
    for (tick, value) in changes {
        text.push_str(&format!("#{tick} {value}!\n"));
    }
    text.push_str(&format!("#{end}\n"));
    Scratch::write("clock.vcd", text)
}

/// The changes of a clock whose rising edges are `periods` apart, the first
/// at tick 5, each high for `high` ticks.
fn pulses(periods: &[u64], high: u64) -> Vec<(u64, &'static str)> {
    let mut changes = Vec::new();
    let mut rise = 5;
    for period in periods.iter().copied().chain([high + 1]) {
        changes.push((rise, "1"));
        changes.push((rise + high, "0"));
        rise += period;
    }
    changes
}

fn period_of(file: &Scratch, extra: &[&str]) -> Value {
    ok(&with(
        &["period", &file.arg(), "--signal", "top.clk"],
        extra,
    ))
    .1
}

fn spread(value: f64) -> Value {
    json!({"min": value, "max": value, "mean": value})
}

#[test]
fn period_reports_an_ideal_clock_exactly_in_a_fixed_field_order() {
    let file = clock_vcd("$timescale 1 ns $end", &pulses(&[10; 4], 3), 60);
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":1,"unit":"ns"}},"#,
            r#""signal":"top.clk","threshold":null,"hysteresis":null,"edge":"rising","#,
            r#""start":0,"end":60,"periods":4,"unpaired_periods":0,"unknown_intervals":0,"#,
            r#""period":{{"min":10.0,"max":10.0,"mean":10.0}},"#,
            r#""high_time":{{"min":3.0,"max":3.0,"mean":3.0}},"#,
            r#""low_time":{{"min":7.0,"max":7.0,"mean":7.0}},"#,
            r#""frequency_hz":100000000.0,"duty_cycle":0.3,"#,
            r#""period_population_stddev":0.0,"max_adjacent_period_change":0.0,"#,
            r#""shortest_period_start":5,"longest_period_start":5}}"#
        ),
        file.arg()
    ) + "\n";
    let args = ["period", &file.arg(), "--signal", "top.clk"];
    assert_eq!(ok(&args).0, expected);

    let falling = period_of(&file, &["--edge", "falling"]);
    assert_eq!(falling["periods"], 4);
    assert_eq!(falling["high_time"], spread(3.0));
    assert_eq!(falling["low_time"], spread(7.0));
    assert_eq!(falling["duty_cycle"], 0.3);
    assert_eq!(falling["shortest_period_start"], 8);
}

#[test]
fn period_finds_the_one_longer_period() {
    let file = clock_vcd(
        "$timescale 1 ns $end",
        &pulses(&[10, 10, 15, 10, 10], 3),
        70,
    );
    let found = period_of(&file, &[]);
    assert_eq!(found["periods"], 5);
    assert_eq!(
        found["period"],
        json!({"min": 10.0, "max": 15.0, "mean": 11.0})
    );
    assert_eq!(found["longest_period_start"], 25);
    assert_eq!(found["shortest_period_start"], 5);
    // Deviations of -1, -1, 4, -1 and -1 from the mean.
    assert_eq!(found["period_population_stddev"], 2.0);
    assert_eq!(found["max_adjacent_period_change"], 5.0);
    close(&found["duty_cycle"], 15.0 / 55.0);
    close(&found["frequency_hz"], 1e9 / 11.0);
}

#[test]
fn period_counts_only_complete_periods_of_the_window() {
    let file = clock_vcd("$timescale 1 ns $end", &pulses(&[10; 4], 3), 60);
    // Cuts the periods that start at ticks 5 and 35.
    let found = period_of(&file, &["--start", "6", "--end", "44"]);
    assert_eq!((&found["start"], &found["end"]), (&json!(6), &json!(44)));
    assert_eq!(found["periods"], 2);
    assert_eq!(found["shortest_period_start"], 15);
    assert_eq!(found["period"], spread(10.0));
    // Both ends are included.
    assert_eq!(
        period_of(&file, &["--start", "5", "--end", "45"])["periods"],
        4
    );
}

#[test]
fn period_reports_nothing_without_two_delimiting_edges() {
    // One rising and two falling edges.
    let file = clock_vcd(
        "$timescale 1 ns $end",
        &[(1, "x"), (2, "1"), (3, "0"), (4, "1"), (5, "0")],
        9,
    );
    let found = period_of(&file, &["--start", "3"]);
    assert_eq!(found["periods"], 0);
    for field in [
        "period",
        "high_time",
        "low_time",
        "frequency_hz",
        "duty_cycle",
        "period_population_stddev",
        "max_adjacent_period_change",
        "shortest_period_start",
        "longest_period_start",
    ] {
        assert_eq!(found[field], Value::Null, "{field}");
    }
    // One complete period has no adjacent one.
    let file = clock_vcd("$timescale 1 ns $end", &pulses(&[10], 3), 30);
    let found = period_of(&file, &[]);
    assert_eq!(found["periods"], 1);
    assert_eq!(found["period_population_stddev"], 0.0);
    assert_eq!(found["max_adjacent_period_change"], Value::Null);
}

#[test]
fn period_breaks_at_unknown_values() {
    let mut changes = pulses(&[10; 5], 3);
    // In the low phases of the periods starting at ticks 25 and 45.
    changes.extend([(30, "x"), (31, "z"), (32, "0"), (50, "z"), (51, "0")]);
    changes.sort_by_key(|change| change.0);
    let file = clock_vcd("$timescale 1 ns $end", &changes, 70);
    let found = period_of(&file, &[]);
    assert_eq!(found["periods"], 3);
    assert_eq!(found["unknown_intervals"], 2);
    assert_eq!(found["period"], spread(10.0));
    // The periods at 5 and 15 are adjacent; the one at 35 stands alone.
    assert_eq!(found["max_adjacent_period_change"], 0.0);
    assert_eq!(
        period_of(&file, &["--start", "33", "--end", "49"])["unknown_intervals"],
        0
    );
    assert_eq!(period_of(&file, &["--start", "31"])["unknown_intervals"], 2);

    // `0` to `x` to `1` is no edge, and nothing spans it.
    let file = clock_vcd(
        "$timescale 1 ns $end",
        &[(5, "1"), (8, "0"), (10, "x"), (15, "1"), (18, "0")],
        20,
    );
    let found = period_of(&file, &[]);
    assert_eq!(found["periods"], 0);
    assert_eq!(found["unknown_intervals"], 1);
}

#[test]
fn period_takes_the_final_value_of_each_tick() {
    let file = clock_vcd(
        "$timescale 1 ns $end",
        &[
            (5, "1"),
            (8, "0"),
            (10, "1"),
            (10, "0"),
            (15, "x"),
            (15, "1"),
            (18, "0"),
        ],
        20,
    );
    let found = period_of(&file, &[]);
    assert_eq!(found["periods"], 1);
    assert_eq!(found["period"], spread(10.0));
    assert_eq!(found["unknown_intervals"], 0);
}

#[test]
fn period_has_no_frequency_without_a_timescale() {
    let file = clock_vcd("", &pulses(&[10; 2], 3), 40);
    let found = period_of(&file, &[]);
    assert_eq!(found["timescale"], Value::Null);
    assert_eq!(found["period"], spread(10.0));
    assert_eq!(found["frequency_hz"], Value::Null);
}

/// A rawfile with one real variable `v(out)` against a scale of `kind`.
fn real_raw(kind: &str, points: impl IntoIterator<Item = (f64, f64)>) -> Scratch {
    let points: Vec<Vec<Sample>> = points
        .into_iter()
        .map(|(t, v)| vec![Sample::Real(t), Sample::Real(v)])
        .collect();
    let variables = [(kind, kind), ("v(out)", "voltage")];
    Scratch::write(
        "period.raw",
        raw_file("Transient Analysis", &variables, &points, true),
    )
}

#[test]
fn period_of_a_sampled_sine_is_within_the_sample_spacing() {
    let (frequency, spacing) = (1.0e6, 4.7e-8);
    let file = real_raw(
        "time",
        (0..220).map(|n| {
            let t = f64::from(n) * spacing;
            (t, (std::f64::consts::TAU * frequency * t + 0.3).sin())
        }),
    );
    let args = [
        "period",
        &file.arg(),
        "--signal",
        "v(out)",
        "--threshold",
        "0.2",
    ];
    let found = ok(&args).1;
    let periods = found["periods"].as_u64().expect("a count");
    assert_eq!(periods, 9);
    // Each crossing lies on the segment that holds the true one, so it is off
    // by less than one spacing, and a span of periods by less than two.
    let measured = found["frequency_hz"].as_f64().expect("a frequency");
    let bound = 2.0 * spacing * frequency / periods as f64;
    assert!(
        (measured / frequency - 1.0).abs() < bound,
        "{measured} Hz, bound {bound}"
    );
    for side in ["min", "max"] {
        let period = found["period"][side].as_f64().expect("a period");
        assert!((period - 1.0 / frequency).abs() < 2.0 * spacing, "{period}");
    }
    // The period starts are crossings that `crossings` reports.
    let crossings = ok(&with(
        &[
            "crossings",
            &file.arg(),
            "--signal",
            "v(out)",
            "--threshold",
            "0.2",
        ],
        &["--edge", "rising"],
    ))
    .1;
    let crossings = crossings["crossings"].as_array().expect("a list");
    for field in ["shortest_period_start", "longest_period_start"] {
        assert!(crossings.contains(&found[field]), "{field}");
    }
}

#[test]
fn period_uses_hysteresis_and_the_last_opposite_edge() {
    // Noise on the second rising edge, and a dip in the first high phase that
    // does not reach the lower limit of the band.
    let values = [0.0, 1.0, 0.4, 1.0, 0.0, 0.6, 0.4, 1.0, 1.0, 0.0, 0.0, 1.0];
    let file = real_raw(
        "time",
        values.iter().enumerate().map(|(t, &v)| (t as f64, v)),
    );
    let args = [
        "period",
        &file.arg(),
        "--signal",
        "v(out)",
        "--threshold",
        "0.5",
    ];
    let noisy = ok(&args).1;
    assert_eq!(noisy["periods"], 4);
    let found = ok(&with(&args, &["--hysteresis", "0.3"])).1;
    assert_eq!(found["hysteresis"], 0.3);
    // Rising at 0.5, 4 + 5/6 and 10.5.
    assert_eq!(found["periods"], 2);
    assert_eq!(found["unpaired_periods"], 0);
    close(&found["period"]["min"], 13.0 / 3.0);
    close(&found["period"]["max"], 17.0 / 3.0);
    // Each high time ends at the last falling edge: 3.5 and 8.5.
    close(&found["high_time"]["min"], 3.0);
    close(&found["high_time"]["max"], 11.0 / 3.0);
    close(&found["duty_cycle"], (3.0 + 11.0 / 3.0) / 10.0);
}

#[test]
fn period_reads_a_real_vcd_signal_in_ticks() {
    let mut text =
        String::from("$timescale 10 ps $end $var real 64 ! v $end $enddefinitions $end #0 r0 !\n");
    for n in 1..=8 {
        text.push_str(&format!("#{} r{} !\n", n * 10, n % 2));
    }
    let file = Scratch::write("real.vcd", text);
    let args = ["period", &file.arg(), "--signal", "v", "--threshold", "0.5"];
    let found = ok(&args).1;
    assert_eq!(found["periods"], 3);
    assert_eq!(found["period"], spread(20.0));
    assert_eq!(found["duty_cycle"], 0.5);
    assert_eq!(found["frequency_hz"], 5e9);
    assert_eq!(found["shortest_period_start"], 5.0);
    let cut = ok(&with(&args, &["--start", "6", "--end", "64.5"])).1;
    assert_eq!(cut["periods"], 1);
    assert_eq!(cut["shortest_period_start"], 25.0);
    let message = err(
        &["period", &file.arg(), "--signal", "v"],
        2,
        "invalid_arguments",
    );
    assert!(message.contains("--threshold"), "{message}");
}

#[test]
fn period_refuses_what_it_cannot_measure() {
    let dc = fixture("dc_ascii.raw");
    let ac = fixture("ac_ascii.raw");
    let counter = Scratch::write("counter.vcd", counter_trace(4));
    let counter = counter.arg();
    let threshold = ["--threshold", "0.5"];
    let message = err(
        &with(&["period", &dc, "--signal", "v(in)"], &threshold),
        1,
        "unsupported",
    );
    assert!(message.contains("time scale"), "{message}");
    err(
        &with(&["period", &ac, "--signal", "v(out)"], &threshold),
        1,
        "complex_signal",
    );
    let vector = ["period", &counter, "--signal", "top.sink.data[0:7]"];
    let message = err(&vector, 1, "unsupported");
    assert!(message.contains("8-bit"), "{message}");
    let bit = ["period", &counter, "--signal", "top.clk"];
    err(&with(&bit, &threshold), 1, "unsupported");
    err(&with(&bit, &["--hysteresis", "0"]), 1, "unsupported");
    err(&with(&bit, &["--edge", "either"]), 2, "invalid_arguments");
    err(&with(&bit, &["--limit", "1"]), 2, "invalid_arguments");
    err(&with(&bit, &["--start", "1.5"]), 2, "invalid_arguments");
    err(
        &with(&bit, &["--start", "9", "--end", "1"]),
        1,
        "invalid_window",
    );
}

/// A real VCD ramp from 0 to 10 over ticks 2 to 12, and back over 20 to 30.
fn real_ramps() -> Scratch {
    Scratch::write(
        "ramps.vcd",
        "$var real 64 ! q $end $var wire 1 \" clk $end $enddefinitions $end \
         #0 r0 ! 0\" #2 r0 ! #12 r10 ! #20 r10 ! #30 r0 ! #32 r0 !",
    )
}

#[test]
fn slew_times_one_edge_of_a_real_signal() {
    let file = real_ramps();
    let path = file.arg();
    let args = ["slew", &path, "--signal", "q"];

    let (text, _) = ok(&with(&args, &["--end", "20"]));
    assert!(
        text.contains(concat!(
            r#""signal":"q","start":0.0,"end":20.0,"low_level":0.0,"high_level":10.0,"#,
            r#""low_fraction":0.1,"high_fraction":0.9,"direction":"rising","#,
            r#""from_level":1.0,"to_level":9.0,"from_time":3.0,"to_time":11.0,"#,
            r#""transition_time":8.0,"average_slope":1.0,"reason":null}"#
        )),
        "{text}"
    );

    let (_, page) = ok(&with(&args, &["--start", "12"]));
    assert_eq!(page["direction"], "falling");
    assert_eq!(page["from_time"], 21.0);
    assert_eq!(page["to_time"], 29.0);
    assert_eq!(page["average_slope"], -1.0);

    // Explicit levels and fractions; the rise completes first.
    let (_, page) = ok(&with(
        &args,
        &[
            "--low",
            "0",
            "--high",
            "8",
            "--low-fraction",
            "0.25",
            "--high-fraction",
            "0.75",
        ],
    ));
    assert_eq!(page["direction"], "rising");
    assert_eq!(page["from_level"], 2.0);
    assert_eq!(page["to_level"], 6.0);
    assert_eq!(page["transition_time"], 4.0);

    // A fractional window bound stays exact; its value is the low level.
    let (text, page) = ok(&with(&args, &["--start", "2.5", "--end", "12"]));
    assert_eq!(page["low_level"], 0.5);
    close(&page["transition_time"], 7.6);
    assert!(text.contains(r#""start":2.5,"#), "{text}");
}

#[test]
fn slew_says_why_there_is_no_transition() {
    let file = real_ramps();
    let path = file.arg();
    let args = ["slew", &path, "--signal", "q"];
    let levels = ["--low", "0", "--high", "10"];
    for (extra, reason) in [
        // The whole trace returns to where it began.
        (vec![], "no_step"),
        (vec!["--end", "29"], "step_too_small"),
        (
            with(&levels, &["--end", "10"]),
            "high_threshold_not_crossed",
        ),
        (
            with(&levels, &["--start", "4", "--end", "12"]),
            "low_threshold_not_crossed",
        ),
        (with(&levels, &["--end", "2"]), "neither_threshold_crossed"),
    ] {
        let (_, page) = ok(&with(&args, &extra));
        assert_eq!(page["reason"], reason, "{extra:?}");
        for key in [
            "direction",
            "from_level",
            "to_level",
            "from_time",
            "to_time",
            "transition_time",
            "average_slope",
        ] {
            assert_eq!(page[key], Value::Null, "{extra:?} {key}");
        }
    }
}

#[test]
fn slew_refuses_unusable_levels_and_fractions() {
    let file = real_ramps();
    let path = file.arg();
    let args = ["slew", &path, "--signal", "q"];
    for extra in [
        &["--low", "1", "--high", "0"][..],
        &["--low", "1", "--high", "1"],
        &["--low", "nan", "--high", "1"],
        &["--low", "0", "--high", "inf"],
        &["--low-fraction", "-0.1"],
        &["--high-fraction", "1.5"],
        &["--low-fraction", "0"],
        &["--high-fraction", "1"],
        &["--low-fraction", "0.9", "--high-fraction", "0.1"],
    ] {
        err(&with(&args, extra), 1, "invalid_measurement");
    }
    for extra in [
        &["--low", "0"][..],
        &["--high", "1"],
        &["--low-fraction", "x"],
        &["--threshold", "1"],
    ] {
        err(&with(&args, extra), 2, "invalid_arguments");
    }
    err(&["slew", &path, "--signal", "clk"], 1, "not_a_real_signal");
}

/// The browser harness pins the same number for the same file and window, in
/// `wavequery-wasm/src/main.rs`.
#[test]
fn slew_agrees_with_the_browser_harness() {
    let file = fixture("tran_ascii.raw");
    let (_, page) = ok(&["slew", &file, "--signal", "v(out)"]);
    assert_eq!(page["transition_time"], 4.399963592075687e-6);
}

/// `trig` rises at ticks 10, 20, 40 and 80; `resp` rises at 13, 26 and 40,
/// written before `trig` at their shared tick.
const DELAYED: &str = "$scope module top $end $var wire 1 ! trig $end $var wire 1 \" resp $end \
     $upscope $end $enddefinitions $end \
     #0 0! 0\" #10 1! #13 1\" #14 0! 0\" #20 1! #26 1\" #27 0! 0\" #40 1\" 1! #41 0! 0\" \
     #80 1! #90";

fn delay_args<'a>(file: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    with(
        &[
            "delay",
            file,
            "--trigger",
            "top.trig",
            "--response",
            "top.resp",
        ],
        extra,
    )
}

/// `[trigger, response, delay]` of every row.
fn delays(document: &Value) -> Value {
    document["delays"]
        .as_array()
        .expect("a delay list")
        .iter()
        .map(|row| json!([row["trigger"], row["response"], row["delay"]]))
        .collect()
}

#[test]
fn delay_pairs_each_trigger_with_the_next_response() {
    let file = Scratch::write("delayed.vcd", DELAYED);
    let file = file.arg();
    let (stdout, mut document) = ok(&delay_args(&file, &[]));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":null,"#,
            r#""trigger":{{"index":0,"name":"top.trig","edge":"rising","threshold":null}},"#,
            r#""response":{{"index":1,"name":"top.resp","edge":"rising","threshold":null}},"#,
            r#""start":0,"end":90,"limit":1000,"unmatched":1,"#,
            r#""delay":{{"count":3,"min":0,"max":6,"mean":3,"min_at":40,"max_at":20}},"#,
            r#""delays":[{{"trigger":10,"response":13,"delay":3}},{{"trigger":20,"response":26,"delay":6}},"#,
            r#"{{"trigger":40,"response":40,"delay":0}}],"unmatched_triggers":[80],"truncated":false}}"#
        ),
        file
    ) + "\n";
    assert_eq!(stdout, expected);

    // The order of the two signals' writes at tick 40 does not matter.
    let other = Scratch::write("delayed.vcd", DELAYED.replace("#40 1\" 1!", "#40 1! 1\""));
    let (_, mut page) = ok(&delay_args(&other.arg(), &[]));
    without_file_and_format(&mut page);
    without_file_and_format(&mut document);
    assert_eq!(page, document);

    // Each side takes its own direction.
    let (_, page) = ok(&delay_args(
        &file,
        &["--trigger-edge", "either", "--response-edge", "falling"],
    ));
    assert_eq!(
        delays(&page),
        json!([
            [10, 14, 4],
            [14, 14, 0],
            [20, 27, 7],
            [27, 27, 0],
            [40, 41, 1],
            [41, 41, 0]
        ])
    );
    assert_eq!(page["unmatched_triggers"], json!([80]));
    assert_eq!(
        page["delay"],
        json!({"count": 6, "min": 0, "max": 7, "mean": 2, "min_at": 14, "max_at": 20})
    );

    // The window selects trigger edges, both ends included; a response is
    // looked for from its trigger on.
    let (_, page) = ok(&delay_args(&file, &["--start", "14", "--end", "79"]));
    assert_eq!((&page["start"], &page["end"]), (&json!(14), &json!(79)));
    assert_eq!(delays(&page), json!([[20, 26, 6], [40, 40, 0]]));
    assert_eq!(page["unmatched"], 0);

    // The lists stop at the limit; the summary and the counts do not.
    let (_, page) = ok(&delay_args(&file, &["--limit", "2"]));
    assert_eq!(delays(&page), json!([[10, 13, 3], [20, 26, 6]]));
    assert_eq!(page["unmatched_triggers"], json!([80]));
    assert_eq!(page["truncated"], true);
    assert_eq!(page["delay"], document["delay"]);
    // The worst delay lies outside the page, and the summary still says where.
    let (_, page) = ok(&delay_args(&file, &["--limit", "1"]));
    assert_eq!(delays(&page), json!([[10, 13, 3]]));
    assert_eq!(
        page["delay"],
        json!({"count": 3, "min": 0, "max": 6, "mean": 3, "min_at": 40, "max_at": 20})
    );
    for (limit, rows, truncated) in [
        ("3", json!([[10, 13, 3], [20, 26, 6], [40, 40, 0]]), false),
        ("0", json!([]), true),
    ] {
        let (_, page) = ok(&delay_args(&file, &["--limit", limit]));
        assert_eq!(delays(&page), rows, "limit {limit}");
        assert_eq!(page["truncated"], truncated, "limit {limit}");
        assert_eq!(page["unmatched"], 1, "limit {limit}");
    }

    // No trigger edge in the window: nothing measured and nothing unmatched.
    let (_, page) = ok(&delay_args(&file, &["--start", "50", "--end", "70"]));
    assert_eq!(page["delay"], Value::Null);
    assert_eq!(page["unmatched"], 0);
    assert_eq!(delays(&page), json!([]));
    assert_eq!(page["truncated"], false);

    // Several triggers before one response each pair with that response.
    let file = Scratch::write(
        "shared.vcd",
        "$var wire 1 ! t $end $var wire 1 \" r $end $enddefinitions $end \
         #0 0! 0\" #10 1! #12 0! #14 1! #15 1\" #20",
    );
    let (_, page) = ok(&delay_args(
        &file.arg(),
        &[
            "--trigger",
            "t",
            "--response",
            "r",
            "--trigger-edge",
            "either",
            "--response-edge",
            "either",
        ],
    ));
    assert_eq!(
        delays(&page),
        json!([[10, 15, 5], [12, 15, 3], [14, 15, 1]])
    );
    assert_eq!(
        page["delay"],
        json!({"count": 3, "min": 1, "max": 5, "mean": 3, "min_at": 14, "max_at": 10})
    );

    // The unmatched triggers are a list of their own, cut at the same limit.
    let file = Scratch::write(
        "lonely.vcd",
        "$var wire 1 ! t $end $var wire 1 \" r $end $enddefinitions $end \
         #0 0! 0\" #10 1! #11 0! #20 1! #21 0! #30 1! #40",
    );
    let (_, page) = ok(&[
        "delay",
        &file.arg(),
        "--trigger",
        "t",
        "--response",
        "r",
        "--limit",
        "1",
    ]);
    assert_eq!(delays(&page), json!([]));
    assert_eq!(page["unmatched_triggers"], json!([10]));
    assert_eq!(page["unmatched"], 3);
    assert_eq!(page["truncated"], true);
    assert_eq!(page["delay"], Value::Null);
}

#[test]
fn delay_looks_for_responses_past_the_end_of_the_window() {
    // `areal` is `resp` as a real variable, so both pairing paths are asked
    // the same question.
    let file = Scratch::write(
        "past_end.vcd",
        "$var wire 1 ! trig $end $var wire 1 \" resp $end $var real 64 # areal $end \
         $enddefinitions $end \
         #0 0! 0\" r0 # #10 1! #12 r0 # #13 1\" r2 # #14 0! 0\" r0 # #20 1! #25 r0 # #26 1\" r2 # #30",
    );
    let file = file.arg();
    let args = ["delay", &file, "--trigger", "trig", "--end", "20"];
    for response in [
        &["--response", "resp"][..],
        &["--response", "areal", "--response-threshold", "1"],
    ] {
        let (_, page) = ok(&with(&args, response));
        let rows = page["delays"].as_array().expect("a delay list");
        let triggers: Vec<_> = rows.iter().map(|row| row["trigger"].as_u64()).collect();
        assert_eq!(triggers, [Some(10), Some(20)], "{response:?}");
        // The response to the trigger at 20 lies after `--end`.
        assert!(rows[1]["response"].as_f64() > Some(20.0), "{response:?}");
        assert_eq!(page["unmatched"], 0, "{response:?}");
        assert_eq!(page["delay"]["count"], 2, "{response:?}");
    }
}

#[test]
fn delay_takes_only_clean_edges_of_the_final_tick_values() {
    // `t`: x to 1 is no edge; the final values of ticks 3 and 4 are 0 and 1.
    // `r`: every change into or out of x and z is no edge, so 0 to 1 at 14
    // is its only one.
    let file = Scratch::write(
        "unknown.vcd",
        "$var wire 1 ! t $end $var wire 1 \" r $end $enddefinitions $end \
         #0 x! z\" #1 1! #2 0! #3 1! 0! #4 0! 1! 0! 1! #5 0\" #7 x\" #9 1\" #10 z\" #12 0\" #14 1\"",
    );
    let file = file.arg();
    let args = [
        "delay",
        &file,
        "--trigger",
        "t",
        "--response",
        "r",
        "--trigger-edge",
        "either",
        "--response-edge",
        "either",
    ];
    let (_, page) = ok(&args);
    assert_eq!(delays(&page), json!([[2, 14, 12], [4, 14, 10]]));
    assert_eq!(page["unmatched"], 0);
    assert_eq!(page["delay"]["max_at"], 2);
    // Rising edges only: neither x to 1 nor z to 0 counts.
    let (_, page) = ok(&with(
        &args,
        &["--trigger-edge", "rising", "--response-edge", "rising"],
    ));
    assert_eq!(delays(&page), json!([[4, 14, 10]]));
    let (_, page) = ok(&with(&args, &["--response-edge", "falling"]));
    assert_eq!(delays(&page), json!([]));
    assert_eq!(page["unmatched"], 2);
}

#[test]
fn delay_keeps_large_ticks_and_durations_exact() {
    let file = Scratch::write(
        "large.vcd",
        "$var wire 1 ! t $end $var wire 1 \" r $end $enddefinitions $end \
         #0 0! 0\" #9007199254740993 1! #9007199254740995 1\" #9007199254740996 0! 0\" \
         #9007199254741000 1! #9007199254741003 1\" #9007199254741004 0! 0\" \
         #9007199254741010 1! #9007199254741012 1\" #9007199254741013 0! 0\" \
         #18446744073709551615",
    );
    let args = ["delay", &file.arg(), "--trigger", "t", "--response", "r"];
    let (_, page) = ok(&args);
    assert_eq!(page["end"], 18446744073709551615u64);
    assert_eq!(
        delays(&page),
        json!([
            [9007199254740993u64, 9007199254740995u64, 2],
            [9007199254741000u64, 9007199254741003u64, 3],
            [9007199254741010u64, 9007199254741012u64, 2]
        ])
    );
    for (field, expected) in [
        ("min", json!(2)),
        ("max", json!(3)),
        ("min_at", json!(9007199254740993u64)),
        ("max_at", json!(9007199254741000u64)),
    ] {
        assert_eq!(page["delay"][field], expected, "{field}");
    }
    close(&page["delay"]["mean"], 7.0 / 3.0);
    // A mean keeps its fraction of a tick when it has one, and is whole
    // ticks otherwise.
    let (_, page) = ok(&with(&args, &["--end", "9007199254741004"]));
    assert_eq!(page["delay"]["mean"], json!(2.5));
    let (_, page) = ok(&with(&args, &["--end", "9007199254740996"]));
    assert_eq!(page["delay"]["mean"], json!(2));
    assert!(page["delay"]["mean"].is_u64());
}

/// A transient rawfile of `v(in)` and `v(out)` at times 0, 4 and 8.
fn delayed_raw(binary: bool) -> Scratch {
    let points: Vec<Vec<Sample>> = [[0.0, 0.0, 0.0], [4.0, 2.0, 0.0], [8.0, 2.0, 2.0]]
        .iter()
        .map(|point| point.iter().map(|&value| Sample::Real(value)).collect())
        .collect();
    Scratch::write(
        "delayed.raw",
        raw_file(
            "Transient Analysis",
            &[
                ("time", "time"),
                ("v(in)", "voltage"),
                ("v(out)", "voltage"),
            ],
            &points,
            binary,
        ),
    )
}

#[test]
fn delay_interpolates_the_crossings_of_real_signals() {
    let thresholds = ["--trigger-threshold", "1", "--response-threshold", "1.5"];
    for binary in [true, false] {
        let file = delayed_raw(binary);
        let args = [
            "delay",
            &file.arg(),
            "--trigger",
            "v(in)",
            "--response",
            "v(out)",
        ];
        let (stdout, page) = ok(&with(&args, &thresholds));
        assert_eq!(
            page["trigger"],
            json!({"index": 1, "name": "v(in)", "edge": "rising", "threshold": 1.0})
        );
        assert_eq!(
            page["response"],
            json!({"index": 2, "name": "v(out)", "edge": "rising", "threshold": 1.5})
        );
        assert_eq!((&page["start"], &page["end"]), (&json!(0.0), &json!(8.0)));
        assert_eq!(delays(&page), json!([[2.0, 7.0, 5.0]]));
        assert_eq!(
            page["delay"],
            json!({"count": 1, "min": 5.0, "max": 5.0, "mean": 5.0, "min_at": 2.0, "max_at": 2.0})
        );
        assert!(
            stdout.contains(r#""delays":[{"trigger":2.0,"response":7.0,"delay":5.0}]"#),
            "{stdout}"
        );
        // The window selects the trigger crossings; the response is read
        // wherever it falls.
        let (_, page) = ok(&with(&with(&args, &thresholds), &["--end", "1.5"]));
        assert_eq!((&page["start"], &page["end"]), (&json!(0.0), &json!(1.5)));
        assert_eq!(delays(&page), json!([]));
        assert_eq!(page["delay"], Value::Null);
        let (_, page) = ok(&with(&with(&args, &thresholds), &["--start", "2"]));
        assert_eq!(delays(&page), json!([[2.0, 7.0, 5.0]]));
        err(
            &with(&with(&args, &thresholds), &["--start", "3", "--end", "2"]),
            1,
            "invalid_window",
        );
        // Both sides of one signal, at two levels: the 10 % and 90 % points
        // of the ramp of `v(in)`.
        let args = [
            "delay",
            &file.arg(),
            "--trigger",
            "v(in)",
            "--response",
            "v(in)",
        ];
        let (_, page) = ok(&with(
            &args,
            &["--trigger-threshold", "0.2", "--response-threshold", "1.8"],
        ));
        close(&page["delays"][0]["trigger"], 0.4);
        close(&page["delays"][0]["response"], 3.6);
        close(&page["delays"][0]["delay"], 3.2);
    }
}

#[test]
fn delay_pairs_a_one_bit_signal_with_a_real_one() {
    // `in` is sampled at ticks 0, 4 and 8, `out` at 0 and 8.
    let file = Scratch::write(
        "mixed.vcd",
        "$var real 64 ! in $end $var real 64 \" out $end $var wire 1 # clk $end \
         $enddefinitions $end #0 r0 ! r0 \" 0# #4 r2 ! #5 1# #6 0# #8 r2 ! r2 \" #10 1# #12 0# \
         #20 1# #22 0# #30",
    );
    let file = file.arg();
    let thresholds = ["--trigger-threshold", "1", "--response-threshold", "1.5"];
    let (_, page) = ok(&with(
        &["delay", &file, "--trigger", "in", "--response", "out"],
        &thresholds,
    ));
    assert_eq!(delays(&page), json!([[2.0, 6.0, 4.0]]));
    assert_eq!((&page["start"], &page["end"]), (&json!(0.0), &json!(8.0)));
    // The window of a real trigger is read as `crossings` reads it.
    let (_, page) = ok(&with(
        &["delay", &file, "--trigger", "in", "--response", "out"],
        &with(&thresholds, &["--start", "2.5"]),
    ));
    assert_eq!(delays(&page), json!([]));

    // A one-bit trigger keeps its tick window; the real response is a
    // floating-point time.
    let bit_to_real = [
        "delay",
        &file,
        "--trigger",
        "clk",
        "--response",
        "out",
        "--response-threshold",
        "1.5",
    ];
    // `out` crosses once, after the first clock edge and before the others.
    let (_, page) = ok(&bit_to_real);
    assert_eq!(page["trigger"]["threshold"], Value::Null);
    assert_eq!((&page["start"], &page["end"]), (&json!(0), &json!(30)));
    assert_eq!(delays(&page), json!([[5, 6.0, 1.0]]));
    assert_eq!(page["unmatched"], 2);
    assert_eq!(page["unmatched_triggers"], json!([10, 20]));
    let (_, page) = ok(&with(&bit_to_real, &["--start", "10"]));
    assert_eq!(delays(&page), json!([]));
    err(
        &with(&bit_to_real, &["--start", "1.5"]),
        2,
        "invalid_arguments",
    );
    // A real trigger with a one-bit response.
    let (_, page) = ok(&with(
        &[
            "delay",
            &file,
            "--trigger",
            "in",
            "--response",
            "clk",
            "--response-edge",
            "either",
        ],
        &["--trigger-threshold", "1"],
    ));
    assert_eq!(delays(&page), json!([[2.0, 5, 3.0]]));
    // A one-bit signal against itself: rising edges to the next falling one.
    let (_, page) = ok(&with(
        &[
            "delay",
            &file,
            "--trigger",
            "clk",
            "--response",
            "clk",
            "--start",
            "10",
        ],
        &["--response-edge", "falling"],
    ));
    assert_eq!(delays(&page), json!([[10, 12, 2], [20, 22, 2]]));
    assert_eq!(page["unmatched"], 0);
}

#[test]
fn delay_refuses_what_it_cannot_measure() {
    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let counter = scratch.arg();
    let both = [
        "delay",
        &counter,
        "--trigger",
        "top.monitor",
        "--response",
        "top.monitor",
    ];
    assert_eq!(
        err(&both, 2, "invalid_arguments"),
        "`delay` needs `--trigger-threshold` for the real signal `top.monitor`"
    );
    assert_eq!(
        err(
            &with(&both, &["--trigger-threshold", "0"]),
            2,
            "invalid_arguments"
        ),
        "`delay` needs `--response-threshold` for the real signal `top.monitor`"
    );
    let message = err(
        &with(
            &[
                "delay",
                &counter,
                "--trigger",
                "top.clk",
                "--response",
                "top.clk",
            ],
            &["--response-threshold", "0"],
        ),
        1,
        "unsupported",
    );
    assert!(
        message.contains("`--response-threshold` applies to a real signal"),
        "{message}"
    );
    let message = err(
        &[
            "delay",
            &counter,
            "--trigger",
            "top.sink.data[0:7]",
            "--response",
            "top.clk",
        ],
        1,
        "unsupported",
    );
    assert!(message.contains("is a 8-bit wire"), "{message}");
    let levels = ["--trigger-threshold", "0", "--response-threshold", "0"];
    err(
        &with(&both, &with(&levels, &["--start", "9", "--end", "1"])),
        1,
        "invalid_window",
    );
    err(&with(&both, &["--start", "1.5"]), 2, "invalid_arguments");

    let dc = fixture("dc_ascii.raw");
    let ac = fixture("ac_ascii.raw");
    let levels = ["--trigger-threshold", "0.5", "--response-threshold", "0.5"];
    let dc = ["delay", &dc, "--trigger", "v(in)", "--response", "i(v1)"];
    let message = err(&with(&dc, &levels), 1, "unsupported");
    assert!(message.contains("needs a time scale"), "{message}");
    let ac = ["delay", &ac, "--trigger", "v(out)", "--response", "v(out)"];
    err(&with(&ac, &levels), 1, "complex_signal");

    // A one-bit edge beyond 2^53 ticks has no exact floating-point time.
    let file = Scratch::write(
        "large.vcd",
        "$var wire 1 ! t $end $var real 64 \" r $end $enddefinitions $end \
         #0 0! r0 \" #9007199254740993 1! #9007199254740995 r1 \" #18446744073709551615",
    );
    let message = err(
        &[
            "delay",
            &file.arg(),
            "--trigger",
            "t",
            "--response",
            "r",
            "--response-threshold",
            "0.5",
        ],
        1,
        "coordinate_precision",
    );
    assert!(message.contains("9007199254740995"), "{message}");
}

/// `clk` rises at ticks 10 and 20; `data` changes at 7, 14, 18 and 23.
const MARGINED: &str = "$timescale 1 ns $end $scope module top $end $var wire 1 ! clk $end \
     $var wire 2 \" data [1:0] $end $upscope $end $enddefinitions $end \
     $dumpvars 0! b00 \" $end \
     #7 b01 \" #10 1! #11 0! #14 b10 \" #18 b11 \" #20 1! #23 b00 \" #25 0! #30";

fn margin_args<'a>(file: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    with(
        &[
            "margin",
            file,
            "--clock",
            "top.clk",
            "--data",
            "top.data[1:0]",
        ],
        extra,
    )
}

/// `[at, setup, hold]` of every row.
fn margins(document: &Value) -> Value {
    document["rows"]
        .as_array()
        .expect("a row list")
        .iter()
        .map(|row| json!([row["at"], row["setup"], row["hold"]]))
        .collect()
}

#[test]
fn margin_measures_setup_and_hold_at_each_clock_edge() {
    let file = Scratch::write("margin.vcd", MARGINED);
    let file = file.arg();
    let (stdout, document) = ok(&margin_args(&file, &[]));
    let expected = format!(
        concat!(
            r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":1,"unit":"ns"}},"#,
            r#""clock":{{"index":0,"name":"top.clk"}},"data":{{"index":1,"name":"top.data[1:0]"}},"#,
            r#""edge":"rising","start":0,"end":30,"limit":1000,"edges":2,"#,
            r#""setup":{{"count":2,"min":2,"max":3,"mean":2.5,"min_at":20,"max_at":10}},"#,
            r#""hold":{{"count":2,"min":3,"max":4,"mean":3.5,"min_at":20,"max_at":10}},"#,
            r#""rows":[{{"at":10,"setup":3,"hold":4}},{{"at":20,"setup":2,"hold":3}}],"truncated":false}}"#
        ),
        file
    ) + "\n";
    assert_eq!(stdout, expected);

    // Both window ends are included.
    let (_, page) = ok(&margin_args(&file, &["--start", "10", "--end", "20"]));
    assert_eq!((&page["start"], &page["end"]), (&json!(10), &json!(20)));
    assert_eq!(margins(&page), json!([[10, 3, 4], [20, 2, 3]]));
    // No clock edge in the window: an empty answer.
    let (_, page) = ok(&margin_args(&file, &["--start", "21", "--end", "24"]));
    assert_eq!(page["edges"], 0);
    assert_eq!(page["setup"], Value::Null);
    assert_eq!(page["hold"], Value::Null);
    assert_eq!(page["rows"], json!([]));
    assert_eq!(page["truncated"], false);

    // The falling edges at 11 and 25. The data changed 4 and 2 ticks before
    // them and 3 ticks after the first; the second has no later change.
    let (_, page) = ok(&margin_args(&file, &["--edge", "falling"]));
    assert_eq!(page["edge"], "falling");
    assert_eq!(margins(&page), json!([[11, 4, 3], [25, 2, null]]));
    assert_eq!(
        page["setup"],
        json!({"count": 2, "min": 2, "max": 4, "mean": 3, "min_at": 25, "max_at": 11})
    );
    assert_eq!(
        page["hold"],
        json!({"count": 1, "min": 3, "max": 3, "mean": 3, "min_at": 11, "max_at": 11})
    );
    let (_, page) = ok(&margin_args(&file, &["--edge", "either"]));
    assert_eq!(page["edges"], 4);

    // The rows stop at the limit; the summaries cover every edge.
    let (_, page) = ok(&margin_args(&file, &["--limit", "1"]));
    assert_eq!(page["rows"], json!([{"at": 10, "setup": 3, "hold": 4}]));
    assert_eq!(page["truncated"], true);
    assert_eq!(page["edges"], 2);
    assert_eq!(page["setup"], document["setup"]);
    assert_eq!(page["hold"], document["hold"]);
    for (limit, truncated) in [("2", false), ("0", true)] {
        let (_, page) = ok(&margin_args(&file, &["--limit", limit]));
        assert_eq!(page["truncated"], truncated, "limit {limit}");
        assert_eq!(page["edges"], 2, "limit {limit}");
    }
}

#[test]
fn margin_reads_unknown_data_and_final_tick_values() {
    // `d` is unknown until 8, known from 8 until it turns unknown at 14,
    // known from 16 until 30, and unknown again from 30 on.
    let file = Scratch::write(
        "unknown.vcd",
        "$var wire 1 ! c $end $var wire 2 \" d [1:0] $end $enddefinitions $end \
         #0 0! bx1 \" #8 b01 \" #10 1! #11 0! #14 b1x \" #16 b00 \" #20 1! #21 0! \
         #25 1! #26 0! b01 \" #30 bx1 \" #32 1! #33 0! #40",
    );
    let args = ["margin", &file.arg(), "--clock", "c", "--data", "d[1:0]"];
    let (_, page) = ok(&args);
    // The data is unknown at 32, so no time there is known stable time.
    assert_eq!(
        margins(&page),
        json!([[10, 2, 4], [20, 4, 6], [25, 9, 1], [32, null, null]])
    );
    assert_eq!(
        page["setup"],
        json!({"count": 3, "min": 2, "max": 9, "mean": 5, "min_at": 10, "max_at": 25})
    );
    let hold = &page["hold"];
    assert_eq!(
        json!({"count": hold["count"], "min": hold["min"], "max": hold["max"], "min_at": hold["min_at"], "max_at": hold["max_at"]}),
        json!({"count": 3, "min": 1, "max": 6, "min_at": 25, "max_at": 20})
    );
    close(&hold["mean"], 11.0 / 3.0);
    assert_eq!(page["edges"], 4);

    // A change at the tick of an edge is its last and its next change, so it
    // gives a setup of 0 and a hold of 0. Writes at one tick count once, by
    // their final value.
    let file = Scratch::write(
        "at.vcd",
        "$var wire 1 ! c $end $var wire 1 \" d $end $enddefinitions $end \
         #0 0! 1\" #10 1! 1\" 0\" 1\" #11 0! #14 0\" 1\" 0\" #15 1! #16 0! #20 1! 1\" #21 0! \
         #22 1\" 0\" 1\" #26 0\" #30",
    );
    let (_, page) = ok(&["margin", &file.arg(), "--clock", "c", "--data", "d"]);
    assert_eq!(margins(&page), json!([[10, 10, 4], [15, 1, 5], [20, 0, 0]]));
    assert_eq!(page["setup"]["min_at"], 20);
    assert_eq!(page["hold"]["min_at"], 20);
    assert_eq!(page["hold"]["max_at"], 15);

    // An edge before the data is first written measures nothing; an edge
    // after its last change has a setup and no hold. The first write counts
    // as the start of the data's first stable time.
    let file = Scratch::write(
        "late.vcd",
        "$var wire 1 ! c $end $var wire 1 \" d $end $enddefinitions $end \
         #0 0! #5 1! #6 0! #7 1\" #10 1! #11 0! #20 1! #30",
    );
    let (_, page) = ok(&["margin", &file.arg(), "--clock", "c", "--data", "d"]);
    assert_eq!(
        margins(&page),
        json!([[5, null, null], [10, 3, null], [20, 13, null]])
    );
    assert_eq!(
        page["setup"],
        json!({"count": 2, "min": 3, "max": 13, "mean": 8, "min_at": 10, "max_at": 20})
    );
    assert_eq!(page["hold"], Value::Null);
}

#[test]
fn margin_refuses_what_it_cannot_measure() {
    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let counter = scratch.arg();
    let refuse = |clock: &str, data: &str| {
        err(
            &["margin", &counter, "--clock", clock, "--data", data],
            1,
            "unsupported",
        )
    };
    assert_eq!(
        refuse("top.count[7:0]", "top.clk"),
        "`top.count[7:0]` is 8 bits wide; a clock is a one-bit signal"
    );
    assert_eq!(
        refuse("top.monitor", "top.clk"),
        "`top.monitor` is a real signal; a clock is a one-bit signal"
    );
    assert_eq!(
        refuse("top.clk", "top.monitor"),
        format!(
            "`top.monitor` of `{}` is a real signal; the data of `margin` is a logic signal",
            counter
        )
    );
    assert!(refuse("top.clk", "top.sink.sensed").contains("is a real signal"));
    let message = err(
        &[
            "margin",
            &fixture("tran_ascii.raw"),
            "--clock",
            "time",
            "--data",
            "v(out)",
        ],
        1,
        "unsupported",
    );
    assert!(message.contains("reads VCD files"), "{message}");
    err(
        &[
            "margin",
            &counter,
            "--clock",
            "top.clk",
            "--data",
            "top.count[15:8]",
        ],
        1,
        "unknown_signal",
    );
    err(
        &[
            "margin",
            &counter,
            "--clock",
            "top.clk",
            "--data",
            "top.count[7:0]",
            "--start",
            "9",
            "--end",
            "1",
        ],
        1,
        "invalid_window",
    );
}

/// The trace the crate README shows for `delay` and `margin`.
fn readme_hand_vcd() -> String {
    let readme = include_str!("../README.md");
    let after = readme
        .split("save it as `hand.vcd`:")
        .nth(1)
        .expect("the README shows the trace");
    let mut text = after
        .lines()
        .skip_while(|line| !line.starts_with("    "))
        .take_while(|line| line.starts_with("    "))
        .map(|line| &line[4..])
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

#[test]
fn readme_examples_of_delay_and_margin_match() {
    let file = Scratch::write("hand.vcd", readme_hand_vcd());
    let file = file.arg();
    let (stdout, _) = ok(&[
        "delay",
        &file,
        "--trigger",
        "top.req",
        "--response",
        "top.ack",
    ]);
    assert_eq!(
        stdout,
        concat!(
            r#"{"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"trigger":{"index":1,"name":"top.req","edge":"rising","threshold":null},"response":{"index":2,"name":"top.ack","edge":"rising","threshold":null},"start":0,"end":40,"limit":1000,"unmatched":0,"#,
            r#""delay":{"count":2,"min":7,"max":8,"mean":7.5,"min_at":26,"max_at":5},"delays":[{"trigger":5,"response":13,"delay":8},{"trigger":26,"response":33,"delay":7}],"unmatched_triggers":[],"truncated":false}"#
        )
        .replace("hand.vcd", &file)
        + "\n"
    );
    let (stdout, _) = ok(&[
        "margin",
        &file,
        "--clock",
        "top.clk",
        "--data",
        "top.data[1:0]",
    ]);
    assert_eq!(
        stdout,
        concat!(
            r#"{"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"clock":{"index":0,"name":"top.clk"},"data":{"index":3,"name":"top.data[1:0]"},"edge":"rising","start":0,"end":40,"limit":1000,"edges":2,"#,
            r#""setup":{"count":2,"min":0,"max":5,"mean":2.5,"min_at":20,"max_at":10},"hold":{"count":2,"min":0,"max":10,"mean":5,"min_at":20,"max_at":10},"rows":[{"at":10,"setup":5,"hold":10},{"at":20,"setup":0,"hold":0}],"truncated":false}"#
        )
        .replace("hand.vcd", &file)
        + "\n"
    );
}

/// `s` is written at 3, then at 5 (twice), 8, 10, 12 (repeated) and 15;
/// `bus[1:0]` is held at `00`, then written `01`, `00`, `10` at 5, `xz` at 7
/// and `11` at 10; `late` is first written at 12.
const ACTIVITY: &str = "$timescale 10 ns $end $scope module top $end \
     $var wire 1 ! s $end $var reg 2 \" bus [1:0] $end $var wire 1 ? late $end \
     $upscope $end $enddefinitions $end \
     $dumpvars b00 \" $end \
     #3 0! #5 1! 1! b01 \" b00 \" b10 \" #7 bxz \" #8 0! #10 1! b11 \" #12 1! 1? #15 0! #20";

fn activity_args<'a>(file: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    with(
        &["activity", file, "--signals", "top.s,top.bus[1:0],top.late"],
        extra,
    )
}

/// `[changes, zero_width, first_change, last_change]` of a signal.
fn counts(signal: &Value) -> Value {
    json!([
        signal["changes"],
        signal["zero_width"],
        signal["first_change"],
        signal["last_change"]
    ])
}

#[test]
fn activity_reports_hand_checked_counts_dwell_and_rates() {
    let file = Scratch::write("activity.vcd", ACTIVITY);
    let file = file.arg();
    let (stdout, _) = ok(&activity_args(&file, &["--start", "5", "--end", "15"]));
    assert_eq!(
        stdout,
        format!(
            concat!(
                r#"{{"format":"vcd","file":"{}","timescale":{{"magnitude":10,"unit":"ns"}},"start":5,"end":15,"seconds":1e-7,"#,
                r#""limit":1000,"max_distinct":1024,"skipped":0,"signals":[{{"index":0,"name":"top.s","width":1,"#,
                r#""changes":4,"zero_width":0,"first_change":5,"last_change":15,"changes_per_second":40000000.0,"zero_width_per_second":0.0,"#,
                r#""known_toggles":4,"toggles_per_second":40000000.0,"distinct_values":2,"distinct_values_lower_bound":false,"#,
                r#""bits":[{{"bit":0,"rising":2,"falling":2,"rising_per_second":20000000.0,"falling_per_second":20000000.0,"#,
                r#""dwell_ticks":{{"0":2,"1":8,"x":0,"z":0}}}}]}},"#,
                r#"{{"index":1,"name":"top.bus[1:0]","width":2,"changes":5,"zero_width":2,"first_change":5,"last_change":10,"#,
                r#""changes_per_second":50000000.0,"zero_width_per_second":20000000.0,"known_toggles":3,"toggles_per_second":30000000.0,"distinct_values":5,"#,
                r#""distinct_values_lower_bound":false,"bits":[{{"bit":0,"rising":1,"falling":1,"rising_per_second":10000000.0,"#,
                r#""falling_per_second":10000000.0,"dwell_ticks":{{"0":2,"1":5,"x":0,"z":3}}}},"#,
                r#"{{"bit":1,"rising":1,"falling":0,"rising_per_second":10000000.0,"falling_per_second":0.0,"#,
                r#""dwell_ticks":{{"0":0,"1":7,"x":3,"z":0}}}}]}},"#,
                r#"{{"index":2,"name":"top.late","width":1,"changes":0,"zero_width":0,"first_change":null,"last_change":null,"#,
                r#""changes_per_second":0.0,"zero_width_per_second":0.0,"known_toggles":0,"toggles_per_second":0.0,"distinct_values":1,"#,
                r#""distinct_values_lower_bound":false,"bits":[{{"bit":0,"rising":0,"falling":0,"rising_per_second":0.0,"#,
                r#""falling_per_second":0.0,"dwell_ticks":{{"0":0,"1":3,"x":7,"z":0}}}}]}}],"truncated":false}}"#
            ),
            file
        ) + "\n"
    );

    // A start between writes reads the value in force; both ends are closed.
    let (_, page) = ok(&activity_args(&file, &["--start", "6", "--end", "15"]));
    assert_eq!(counts(&page["signals"][0]), json!([3, 0, 8, 15]));
    assert_eq!(
        page["signals"][0]["bits"][0]["dwell_ticks"],
        json!({"0": 2, "1": 7, "x": 0, "z": 0})
    );
    // A window before a signal is written: unknown throughout, no change.
    let (_, page) = ok(&activity_args(&file, &["--start", "0", "--end", "2"]));
    assert_eq!(counts(&page["signals"][2]), json!([0, 0, null, null]));
    assert_eq!(
        page["signals"][2]["bits"][0]["dwell_ticks"],
        json!({"0": 0, "1": 0, "x": 2, "z": 0})
    );
    assert_eq!(page["signals"][2]["distinct_values"], 0);
    assert_eq!(page["signals"][2]["changes_per_second"], 0.0);
    assert_eq!(
        page["signals"][0]["bits"][0]["dwell_ticks"],
        json!({"0": 0, "1": 0, "x": 2, "z": 0})
    );

    // The bus over [2, 10]: five changes of which two have zero width, five
    // distinct values and three known toggles.
    let (_, bus) = ok(&[
        "activity",
        &file,
        "--signals",
        "top.bus[1:0]",
        "--start",
        "2",
        "--end",
        "10",
    ]);
    let data = &bus["signals"][0];
    assert_eq!(counts(data), json!([5, 2, 5, 10]));
    assert_eq!(
        (&data["known_toggles"], &data["distinct_values"]),
        (&json!(3), &json!(5))
    );
    assert_eq!(
        data["bits"][1]["dwell_ticks"],
        json!({"0": 3, "1": 2, "x": 3, "z": 0})
    );
    assert_eq!(
        data["bits"][0]["dwell_ticks"],
        json!({"0": 5, "1": 0, "x": 0, "z": 3})
    );
    assert_eq!(
        (&data["bits"][1]["rising"], &data["bits"][1]["falling"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(
        (&data["bits"][0]["rising"], &data["bits"][0]["falling"]),
        (&json!(1), &json!(1))
    );
    // Eight ticks of 10 ns: the rates per second follow.
    close(&bus["seconds"], 8e-8);
    close(&data["changes_per_second"], 6.25e7);
    close(&data["toggles_per_second"], 3.75e7);
    close(&data["bits"][0]["rising_per_second"], 1.25e7);

    // A window without duration has no dwell and no rates, but counts a
    // change at its tick; a repeated value there is still no change.
    let (_, page) = ok(&activity_args(&file, &["--start", "8", "--end", "8"]));
    assert_eq!(page["seconds"], Value::Null);
    assert_eq!(
        page["signals"][0],
        json!({
            "index": 0, "name": "top.s", "width": 1, "changes": 1, "zero_width": 0,
            "first_change": 8, "last_change": 8, "changes_per_second": null, "zero_width_per_second": null,
            "known_toggles": 1, "toggles_per_second": null, "distinct_values": 1,
            "distinct_values_lower_bound": false,
            "bits": [{"bit": 0, "rising": 0, "falling": 1, "rising_per_second": null,
                      "falling_per_second": null, "dwell_ticks": {"0": 0, "1": 0, "x": 0, "z": 0}}]
        })
    );
    let (_, page) = ok(&activity_args(&file, &["--start", "12", "--end", "12"]));
    assert_eq!(counts(&page["signals"][0]), json!([0, 0, null, null]));
    assert_eq!(page["signals"][0]["changes_per_second"], Value::Null);
    assert_eq!(
        page["signals"][2]["bits"][0]["dwell_ticks"],
        json!({"0": 0, "1": 0, "x": 0, "z": 0})
    );

    // Without a timescale there are no rates, and the counts are the same.
    let plain = Scratch::write(
        "plain.vcd",
        "$var wire 1 ! a $end $enddefinitions $end 0! #3 1! #5",
    );
    let (_, page) = ok(&["activity", &plain.arg(), "--signals", "a"]);
    assert_eq!(page["timescale"], Value::Null);
    assert_eq!(page["seconds"], Value::Null);
    assert_eq!(page["signals"][0]["changes"], 1);
    assert_eq!(page["signals"][0]["changes_per_second"], Value::Null);
    assert_eq!(
        page["signals"][0]["bits"][0]["rising_per_second"],
        Value::Null
    );
    assert_eq!(
        page["signals"][0]["bits"][0]["dwell_ticks"],
        json!({"0": 3, "1": 2, "x": 0, "z": 0})
    );
}

#[test]
fn activity_selects_by_name_or_scope_within_the_bit_budget() {
    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let file = scratch.arg();
    // Aliases share a timeline, so each signal is summarised once, and the
    // two reals are one signal: the report passes over it.
    let (stdout, document) = ok(&["activity", &file, "--scope", "top"]);
    assert_eq!(
        names(&document),
        [
            "top.clk",
            "top.ready",
            "top.count[7:0]",
            "top.valid",
            "top.rst_n"
        ]
    );
    assert_eq!(document["signals"][2]["index"], 2);
    assert_eq!(
        (&document["skipped"], &document["truncated"]),
        (&json!(1), &json!(false))
    );
    assert_eq!(
        wq(&["activity", &file, "--scope", "top"]).stdout,
        stdout.as_bytes()
    );

    let (_, page) = ok(&["activity", &file, "--scope", "top.sink"]);
    assert_eq!(names(&page), ["top.sink.clk_in", "top.sink.data[0:7]"]);
    assert_eq!(page["signals"][0]["index"], 6);
    assert_eq!(page["skipped"], 1);
    // A signal costs its width: the 8-bit bus does not fit beside the bit.
    for (limit, kept, truncated) in [(9, 2, false), (8, 1, true), (0, 0, true)] {
        let (_, page) = ok(&[
            "activity",
            &file,
            "--scope",
            "top.sink",
            "--limit",
            &limit.to_string(),
        ]);
        assert_eq!(names(&page).len(), kept, "limit {limit}");
        assert_eq!(page["limit"], limit);
        assert_eq!(page["truncated"], truncated, "limit {limit}");
    }
    let (_, page) = ok(&["activity", &file, "--scope", "nomatch"]);
    assert_eq!(
        (names(&page).len(), &page["skipped"], &page["truncated"]),
        (0, &json!(0), &json!(false))
    );

    // Explicit names keep their order, each signal once, whatever names
    // selected it; `#n` selects like every other verb.
    let (_, page) = ok(&[
        "activity",
        &file,
        "--signals",
        "top.sink.clk_in,top.clk,top.count[7:0],#1",
    ]);
    assert_eq!(
        names(&page),
        ["top.sink.clk_in", "top.count[7:0]", "top.ready"]
    );
    assert_eq!(page["signals"][2]["index"], 1);
    // An alias reports the activity of the signal, whoever names it.
    assert_eq!(
        page["signals"][0]["changes"],
        document["signals"][0]["changes"]
    );
    // A real an explicit name selects is passed over like one in a scope.
    let (_, page) = ok(&["activity", &file, "--signals", "top.monitor,top.clk"]);
    assert_eq!(
        (names(&page), &page["skipped"]),
        (vec!["top.clk"], &json!(1))
    );
    // So are an event and the real kinds of every variable type.
    let (_, page) = ok(&["activity", &fixture("fst/all_var_types.vcd"), "--scope", ""]);
    assert_eq!(page["skipped"], 3);
    assert_eq!(
        names(&page),
        [
            "i[31:0]", "p", "reg", "s0", "s1", "t", "tri", "ta", "to", "tr", "t0", "t1", "wand",
            "w", "wor", "logic"
        ]
    );

    // The distinct values are exact up to --max-distinct, a lower bound past it.
    let bus = Scratch::write(
        "bus.vcd",
        "$var reg 4 ! v [3:0] $end $enddefinitions $end #0 b0000 ! #1 b0001 ! #2 b0010 ! \
         #3 b0011 ! #4 b0100 !",
    );
    for (capacity, count, lower_bound) in [(5, 5, false), (3, 3, true), (1024, 5, false)] {
        let extra = ["--max-distinct", &capacity.to_string()];
        let (_, page) = ok(&with(
            &["activity", &bus.arg(), "--signals", "v[3:0]"],
            &extra,
        ));
        let signal = &page["signals"][0];
        assert_eq!(
            (
                &page["max_distinct"],
                &signal["distinct_values"],
                &signal["distinct_values_lower_bound"]
            ),
            (&json!(capacity), &json!(count), &json!(lower_bound)),
            "capacity {capacity}"
        );
        // The other measurements stay exact.
        assert_eq!(
            (&signal["changes"], &signal["known_toggles"]),
            (&json!(4), &json!(7))
        );
        assert_eq!(signal["bits"][2]["rising"], 1);
    }
}

#[test]
fn activity_keeps_a_digital_alias_that_follows_an_event() {
    let scratch = Scratch::write(
        "alias.vcd",
        "$scope module top $end $var event 1 ! e $end $var wire 1 ! w $end \
         $var event 1 \" only $end $upscope $end $enddefinitions $end #0 0! #1 1!",
    );
    let file = scratch.arg();
    for selection in [["--scope", "top"], ["--signals", "top.e,top.w,top.only"]] {
        let (_, page) = ok(&["activity", &file, selection[0], selection[1]]);
        assert_eq!(names(&page), ["top.w"], "{selection:?}");
        assert_eq!(page["signals"][0]["changes"], 1, "{selection:?}");
        assert_eq!(page["skipped"], 1, "{selection:?}");
    }
    let (_, page) = ok(&["activity", &file, "--signals", "top.e"]);
    assert_eq!((names(&page).len(), &page["skipped"]), (0, &json!(1)));
}

#[test]
fn activity_refuses_what_it_cannot_summarise() {
    let scratch = Scratch::write("counter.vcd", counter_trace(4));
    let file = scratch.arg();
    assert_eq!(
        err(
            &["activity", &fixture("tran_ascii.raw"), "--signals", "v(in)"],
            1,
            "unsupported"
        ),
        format!(
            "`activity` reads VCD files; `{}` holds a SPICE rawfile",
            fixture("tran_ascii.raw")
        )
    );
    assert_eq!(
        err(
            &["activity", &file, "--signals", "nope"],
            1,
            "unknown_signal"
        ),
        format!("no VCD signal named `nope` in `{file}`")
    );
    assert_eq!(
        err(
            &["activity", &file, "--scope", "top", "--start", "5", "--end", "2"],
            1,
            "invalid_window"
        ),
        "`--start` 5 is after `--end` 2"
    );
    // A window past the end of the trace measures the held values, not an error.
    let (_, page) = ok(&activity_args(
        &Scratch::write("activity.vcd", ACTIVITY).arg(),
        &["--end", "100"],
    ));
    assert_eq!(page["end"], 100);
    assert_eq!(
        page["signals"][0]["bits"][0]["dwell_ticks"],
        json!({"0": 89, "1": 8, "x": 3, "z": 0})
    );
}

#[test]
fn readme_example_of_activity_matches() {
    let file = Scratch::write("hand.vcd", readme_hand_vcd());
    let file = file.arg();
    let (stdout, _) = ok(&[
        "activity",
        &file,
        "--signals",
        "top.clk,top.data[1:0]",
        "--start",
        "5",
        "--end",
        "30",
    ]);
    assert_eq!(
        stdout,
        concat!(
            r#"{"format":"vcd","file":"hand.vcd","timescale":{"magnitude":1,"unit":"ns"},"start":5,"end":30,"seconds":2.5e-8,"limit":1000,"max_distinct":1024,"skipped":0,"signals":[{"index":0,"name":"top.clk","width":1,"changes":4,"zero_width":0,"first_change":10,"last_change":21,"#,
            r#""changes_per_second":160000000.0,"zero_width_per_second":0.0,"known_toggles":4,"toggles_per_second":160000000.0,"distinct_values":2,"distinct_values_lower_bound":false,"#,
            r#""bits":[{"bit":0,"rising":2,"falling":2,"rising_per_second":80000000.0,"falling_per_second":80000000.0,"dwell_ticks":{"0":23,"1":2,"x":0,"z":0}}]},"#,
            r#"{"index":3,"name":"top.data[1:0]","width":2,"changes":3,"zero_width":0,"first_change":5,"last_change":30,"changes_per_second":120000000.0,"zero_width_per_second":0.0,"#,
            r#""known_toggles":4,"toggles_per_second":160000000.0,"distinct_values":3,"distinct_values_lower_bound":false,"#,
            r#""bits":[{"bit":0,"rising":2,"falling":1,"rising_per_second":80000000.0,"falling_per_second":40000000.0,"dwell_ticks":{"0":10,"1":15,"x":0,"z":0}},"#,
            r#"{"bit":1,"rising":1,"falling":0,"rising_per_second":40000000.0,"falling_per_second":0.0,"dwell_ticks":{"0":15,"1":10,"x":0,"z":0}}]}],"truncated":false}"#
        )
        .replace("hand.vcd", &file)
        + "\n"
    );
}

/// A sample of `db` dB at `deg` degrees.
fn polar(db: f64, deg: f64) -> Sample {
    let radians = deg * std::f64::consts::PI / 180.0;
    let magnitude = 10f64.powf(db / 20.0);
    Sample::Complex(magnitude * radians.cos(), magnitude * radians.sin())
}

/// An AC plot of `v(out)` and `v(in)` at each `(frequency, v(out), v(in))`.
fn ac_file(name: &str, points: &[(f64, Sample, Sample)]) -> Scratch {
    let points: Vec<Vec<Sample>> = points
        .iter()
        .map(|&(at, out, input)| vec![Sample::Complex(at, 0.0), out, input])
        .collect();
    Scratch::write(
        name,
        raw_file(
            "AC Analysis",
            &[
                ("frequency", "frequency"),
                ("v(out)", "voltage"),
                ("v(in)", "voltage"),
            ],
            &points,
            false,
        ),
    )
}

const ONE: Sample = Sample::Complex(1.0, 0.0);
const CORNER: f64 = 1.0 / (2.0 * std::f64::consts::PI * 1e3 * 1e-6);

#[test]
fn ac_measures_the_corner_fixture_in_a_fixed_field_order() {
    let file = fixture("ac_corner_ascii.raw");
    let (text, page) = ok(&["ac", &file, "--signal", "v(out)"]);
    assert_json_text_close(
        &text,
        &concat!(
            r#"{"format":"raw","file":"FILE","plot":{"index":0,"plotname":"AC Analysis"},"scale":{"name":"frequency","kind":"frequency"},"#,
            r#""signal":"v(out)","reference":null,"loop_gain":"inverted","limit":1000,"points":151,"start":1.0,"end":1000.000000000011,"#,
            r#""gain":{"at":1.0,"db":-0.00017144920495022439,"phase_deg":-0.3599952627020995,"reason":null},"#,
            r#""peak":{"at":1.0,"db":-0.00017144920495022439,"phase_deg":-0.3599952627020995,"reason":null},"#,
            r#""bandwidth":{"level_db":-3.010471405844762,"lower":{"at":null,"edge":null,"reason":"below_sweep"},"upper":{"at":159.1474109161303,"edge":"falling","reason":null},"hz":null,"reason":"below_sweep"},"#,
            r#""phase_margin":{"unity_hz":null,"deg":null,"reason":"no_unity_crossing"},"#,
            r#""gain_margin":{"phase_crossover_hz":null,"db":null,"reason":"no_phase_crossover"},"#,
            r#""unwrap":{"max_step_deg":1.3189336439649537,"half_turns":0},"edges":[{"at":159.1474109161303,"edge":"falling"}],"unity_crossings":[],"truncated":false}"#,
            "\n"
        )
        .replace("FILE", &file),
    );
    // The upper edge is the corner of the RC: 1 / (2πRC). The sweep is 50
    // points per decade, so the edge is interpolated within h²/8 = 8.3e-5
    // in ln f of it.
    let h = std::f64::consts::LN_10 / 50.0;
    let at = page["bandwidth"]["upper"]["at"].as_f64().unwrap();
    assert!(((at - CORNER) / CORNER).abs() < h * h / 8.0, "{at}");
    // The binary payload of the same run agrees.
    let (_, binary) = ok(&["ac", &fixture("ac_corner_binary.raw"), "--signal", "v(out)"]);
    assert!(((binary["bandwidth"]["upper"]["at"].as_f64().unwrap() - at) / at).abs() < 1e-9);

    // At the corner the gain is half power at -45 degrees.
    let (_, page) = ok(&[
        "ac",
        &file,
        "--signal",
        "v(out)",
        "--at",
        "159.15494309189535",
    ]);
    let db = page["gain"]["db"].as_f64().unwrap();
    assert!((db + 3.010_299_956_639_812).abs() < 1e-3, "{db}");
    let phase = page["gain"]["phase_deg"].as_f64().unwrap();
    assert!((phase + 45.0).abs() < 0.01, "{phase}");
    assert_eq!(page["gain"]["reason"], Value::Null);
    // A frequency outside the sweep is not extrapolated; the rest stays.
    let (_, page) = ok(&["ac", &file, "--signal", "v(out)", "--at", "2e3"]);
    assert_eq!(
        page["gain"],
        json!({"at": 2000.0, "db": null, "phase_deg": null, "reason": "outside_sweep"})
    );
    assert!(page["bandwidth"]["upper"]["at"].is_number());
}

#[test]
fn ac_divides_by_a_reference_and_interpolates_in_log_frequency() {
    // v(in) is 2 at 10 degrees at both samples: the ratio is 6 dB lower
    // and 10 degrees behind v(out) everywhere.
    let reference = polar(6.020599913279624, 10.0);
    let file = ac_file(
        "ac.raw",
        &[
            (10.0, polar(-1.0, 0.0), reference),
            (100.0, polar(-21.0, -90.0), reference),
        ],
    );
    let path = file.arg();
    let args = ["ac", &path, "--signal", "v(out)", "--reference", "v(in)"];
    let (text, page) = ok(&with(&args, &["--at", "31.622776601683793"]));
    assert!(
        text.contains(r#""reference":"v(in)","loop_gain":"#),
        "{text}"
    );
    // Half a decade in ln f is halfway in dB and in phase: -11 dB and -45
    // degrees before the reference, where an interpolation in frequency
    // would give -5.8 dB. The upper edge is where 3.01 dB of the 20 dB
    // fall from the peak has gone: a sixth of the way in ln f.
    close(&page["gain"]["db"], -17.020599913279624);
    close(&page["gain"]["phase_deg"], -55.0);
    close(&page["peak"]["db"], -7.020599913279624);
    close(&page["peak"]["phase_deg"], -10.0);
    close(&page["bandwidth"]["upper"]["at"], 14.142135623730951);
    let (_, page) = ok(&with(&args, &["--at", "10"]));
    close(&page["gain"]["db"], -7.020599913279624);
    close(&page["gain"]["phase_deg"], -10.0);
    // Without the reference, the signal itself is the response.
    let (_, page) = ok(&with(&args[..4], &["--at", "10"]));
    assert_eq!(page["reference"], Value::Null);
    close(&page["gain"]["db"], -1.0);
    close(&page["gain"]["phase_deg"], 0.0);
}

#[test]
fn ac_lists_every_unity_crossing_and_the_first_controls_the_margin() {
    let gains = [-2.0, -5.0, 10.0, -2.0, 8.0, -10.0];
    let phases = [170.0, 140.0, 110.0, 80.0, 50.0, 20.0];
    let points: Vec<(f64, Sample, Sample)> = gains
        .iter()
        .zip(phases)
        .enumerate()
        .map(|(index, (&db, deg))| ((1 << index) as f64, polar(db, deg), ONE))
        .collect();
    let file = ac_file("ac.raw", &points);
    let path = file.arg();
    let args = ["ac", &path, "--signal", "v(out)"];
    let (text, page) = ok(&args);
    assert!(text.contains(r#""loop_gain":"inverted""#), "{text}");
    let edges = |page: &Value, key: &str| -> Vec<String> {
        page[key]
            .as_array()
            .expect("a list")
            .iter()
            .map(|row| row["edge"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        edges(&page, "unity_crossings"),
        ["rising", "falling", "rising", "falling"]
    );
    // The scalar is the first crossing: a third of the way from 2 Hz to
    // 4 Hz in ln f, where the phase has moved a third of the way from
    // 140 to 110 degrees.
    let first = &page["unity_crossings"][0];
    close(&first["at"], 2.5198420997897464);
    close(&first["phase_deg"], 130.0);
    close(&first["phase_margin_deg"], 130.0);
    assert_eq!(page["phase_margin"]["unity_hz"], first["at"]);
    assert_eq!(page["phase_margin"]["deg"], first["phase_margin_deg"]);
    assert_eq!(page["phase_margin"]["reason"], Value::Null);
    // The band around the 10 dB peak at 4 Hz is bounded by the edges on
    // either side of it.
    assert_eq!(
        edges(&page, "edges"),
        ["rising", "falling", "rising", "falling"]
    );
    assert_eq!(page["bandwidth"]["lower"]["edge"], "rising");
    assert_eq!(page["bandwidth"]["upper"]["edge"], "falling");
    let (lower, upper) = (
        page["bandwidth"]["lower"]["at"].as_f64().unwrap(),
        page["bandwidth"]["upper"]["at"].as_f64().unwrap(),
    );
    assert!(2.0 < lower && lower < 4.0 && 4.0 < upper && upper < 8.0);
    close(&page["bandwidth"]["hz"], upper - lower);
    // With the inversion removed, the critical axis is at -180 degrees.
    let (_, page) = ok(&with(&args, &["--loop-gain", "direct"]));
    assert_eq!(page["loop_gain"], "direct");
    close(&page["phase_margin"]["deg"], -50.0);
    close(&page["unity_crossings"][0]["phase_margin_deg"], -50.0);
    // A gain margin needs the phase to reach the axis: here it never does.
    assert_eq!(page["gain_margin"]["reason"], "no_phase_crossover");
}

#[test]
fn ac_caps_the_lists_but_not_the_scalars() {
    // The gain flips between +5 and -5 dB at every sample: 2000 edges and
    // as many unity-gain crossings, with the phase falling one degree a
    // sample.
    let points: Vec<(f64, Sample, Sample)> = (0..2001)
        .map(|index| {
            (
                1.0 + index as f64,
                polar(if index % 2 == 0 { 5.0 } else { -5.0 }, -(index as f64)),
                ONE,
            )
        })
        .collect();
    let file = ac_file("ac_many.raw", &points);
    let path = file.arg();
    let args = ["ac", &path, "--signal", "v(out)"];
    let (_, whole) = ok(&with(&args, &["--limit", "4000"]));
    for key in ["edges", "unity_crossings"] {
        assert_eq!(whole[key].as_array().unwrap().len(), 2000, "{key}");
    }
    assert_eq!(whole["truncated"], false);
    // The default limit is 1000.
    let (_, page) = ok(&args);
    for key in ["edges", "unity_crossings"] {
        assert_eq!(page[key].as_array().unwrap().len(), 1000, "{key}");
    }
    assert_eq!(page["truncated"], true);
    for key in ["bandwidth", "phase_margin", "gain_margin"] {
        assert_eq!(page[key], whole[key]);
    }
    for (limit, kept, truncated) in [
        ("2", 2, true),
        ("1999", 1999, true),
        ("2000", 2000, false),
        ("0", 0, true),
    ] {
        let (_, page) = ok(&with(&args, &["--limit", limit]));
        assert_eq!(page["limit"], limit.parse::<u64>().unwrap());
        for key in ["edges", "unity_crossings"] {
            let list = page[key].as_array().unwrap();
            assert_eq!(list.len(), kept, "{key} at limit {limit}");
            for (shown, full) in list.iter().zip(whole[key].as_array().unwrap()) {
                assert_eq!(shown, full);
            }
        }
        assert_eq!(page["truncated"], truncated, "limit {limit}");
        // The scalars cover the whole sweep whatever the cap.
        for key in [
            "gain",
            "peak",
            "bandwidth",
            "phase_margin",
            "gain_margin",
            "unwrap",
        ] {
            assert_eq!(page[key], whole[key], "{key} at limit {limit}");
        }
    }
}

#[test]
fn ac_says_why_a_measurement_is_unavailable() {
    // The three-point fixture ends before its corner: the gain and the peak
    // are measured, no edge and no crossing is.
    let file = fixture("ac_ascii.raw");
    let (_, page) = ok(&["ac", &file, "--signal", "v(out)"]);
    assert_eq!(
        page["bandwidth"],
        json!({
            "level_db": -3.010471405844762,
            "lower": {"at": null, "edge": null, "reason": "below_sweep"},
            "upper": {"at": null, "edge": null, "reason": "above_sweep"},
            "hz": null, "reason": "below_sweep"
        })
    );
    assert!(page["gain"]["db"].as_f64().unwrap() < 0.0);
    assert_eq!(page["peak"]["at"], 1.0);
    assert_eq!(page["edges"], json!([]));
    assert_eq!(page["unity_crossings"], json!([]));
    assert_eq!(
        page["phase_margin"],
        json!({"unity_hz": null, "deg": null, "reason": "no_unity_crossing"})
    );
    assert_eq!(
        page["gain_margin"],
        json!({"phase_crossover_hz": null, "db": null, "reason": "no_phase_crossover"})
    );

    // A single point gives its gain and peak and nothing interpolated.
    let file = ac_file("ac_one.raw", &[(1000.0, Sample::Complex(3.0, 4.0), ONE)]);
    let path = file.arg();
    let (text, page) = ok(&["ac", &path, "--signal", "v(out)"]);
    close(&page["gain"]["db"], 13.979400086720375);
    close(&page["gain"]["phase_deg"], 53.13010235415598);
    assert_eq!(page["gain"]["reason"], Value::Null);
    assert_eq!(page["peak"], page["gain"]);
    assert_eq!(
        (
            page["points"].as_u64(),
            page["start"].as_f64(),
            page["end"].as_f64()
        ),
        (Some(1), Some(1000.0), Some(1000.0))
    );
    assert_eq!(page["bandwidth"]["lower"]["reason"], "below_sweep");
    assert_eq!(page["bandwidth"]["upper"]["reason"], "above_sweep");
    assert_eq!(page["bandwidth"]["hz"], Value::Null);
    assert_eq!(page["phase_margin"]["reason"], "no_unity_crossing");
    assert_eq!(page["gain_margin"]["reason"], "no_phase_crossover");
    assert_eq!(
        page["unwrap"],
        json!({"max_step_deg": 0.0, "half_turns": 0})
    );
    assert!(
        text.contains(r#""edges":[],"unity_crossings":[],"truncated":false}"#),
        "{text}"
    );
}

#[test]
fn ac_refuses_what_it_cannot_measure() {
    let counter = Scratch::write("counter.vcd", counter_trace(4));
    assert_eq!(
        err(
            &["ac", &counter.arg(), "--signal", "top.monitor"],
            1,
            "unsupported"
        ),
        format!(
            "`ac` reads a SPICE rawfile plot with a frequency scale; `{}` is a VCD file",
            counter.arg()
        )
    );
    let tran = fixture("tran_ascii.raw");
    assert_eq!(
        err(&["ac", &tran, "--signal", "v(out)"], 1, "unsupported"),
        format!("`ac` needs a plot with a frequency scale; plot 0 of `{tran}` scales by `time`")
    );
    let multi = fixture("multi_ascii.raw");
    let message = err(
        &[
            "ac",
            &multi,
            "--signal",
            "v(in)",
            "--plot",
            "Transient Analysis",
        ],
        1,
        "unsupported",
    );
    assert!(
        message.contains(&format!("plot 2 of `{multi}` scales by `time`")),
        "{message}"
    );
    err(
        &["ac", &fixture("ac_ascii.raw"), "--signal", "v(nope)"],
        1,
        "unknown_signal",
    );

    let file = ac_file(
        "ac_zero.raw",
        &[(1.0, ONE, ONE), (2.0, ONE, Sample::Complex(0.0, 0.0))],
    );
    let path = file.arg();
    let args = ["ac", &path, "--signal", "v(out)", "--reference", "v(in)"];
    assert_eq!(
        err(&args, 1, "invalid_waveform"),
        format!("`v(out)` of `{path}` plot 0: the reference at sample 1 is zero, so the ratio is undefined")
    );
    // A zero frequency has no logarithm, and a plot without samples nothing
    // to measure.
    let file = ac_file("ac_zero_hz.raw", &[(1.0, ONE, ONE), (0.0, ONE, ONE)]);
    let zero = file.arg();
    assert_eq!(
        err(&["ac", &zero, "--signal", "v(out)"], 1, "invalid_waveform"),
        format!("`v(out)` of `{zero}` plot 0: frequency at sample 1 is not positive")
    );
    let file = ac_file("ac_empty.raw", &[]);
    let empty = file.arg();
    assert_eq!(
        err(&["ac", &empty, "--signal", "v(out)"], 1, "invalid_window"),
        format!("`v(out)` of `{empty}` holds no samples to measure")
    );

    let file = ac_file("ac.raw", &[(1.0, ONE, ONE), (2.0, ONE, ONE)]);
    let path = file.arg();
    let base = ["ac", &path, "--signal", "v(out)"];
    assert_eq!(
        err(&["ac", &path], 2, "invalid_arguments"),
        "`ac` needs `--signal`"
    );
    for (extra, message) in [
        (
            vec!["--at", "0"],
            "`--at` expects a finite positive number, got `0`",
        ),
        (
            vec!["--at", "-1"],
            "`--at` expects a finite positive number, got `-1`",
        ),
        (
            vec!["--at", "nan"],
            "`--at` expects a finite positive number, got `nan`",
        ),
        (
            vec!["--loop-gain", "sideways"],
            "`--loop-gain` expects inverted or direct, got `sideways`",
        ),
        (vec!["--threshold", "1"], "`ac` takes no `--threshold`"),
        (vec!["--start", "1"], "`ac` takes no `--start`"),
        (
            vec!["--limit", "x"],
            "`--limit` expects a non-negative whole number, got `x`",
        ),
    ] {
        assert_eq!(
            err(&with(&base, &extra), 2, "invalid_arguments"),
            message,
            "{extra:?}"
        );
    }
    assert_eq!(
        err(&["ac", &path, "--reference", ""], 2, "invalid_arguments"),
        "`--reference` needs a name"
    );
    // Both spellings and positions are accepted.
    for args in [
        vec![
            "ac",
            "--at=3",
            &path,
            "--signal=v(out)",
            "--loop-gain=direct",
        ],
        vec!["--limit", "5", "ac", &path, "--signal", "v(out)"],
    ] {
        ok(&args);
    }
    let (_, page) = ok(&[
        "ac",
        &path,
        "--signal",
        "v(out)",
        "--at=2",
        "--loop-gain=direct",
        "--limit=5",
    ]);
    assert_eq!(
        (
            page["gain"]["at"].as_f64(),
            page["loop_gain"].as_str(),
            page["limit"].as_u64()
        ),
        (Some(2.0), Some("direct"), Some(5))
    );
}

#[test]
fn readme_example_of_ac_matches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    let command = "    wq ac tests/fixtures/ac_corner_ascii.raw --signal 'v(out)'";
    let at = readme
        .lines()
        .position(|line| line == command)
        .expect("the README runs the fixture");
    let shown = readme.lines().nth(at + 1).expect("the document follows");
    let output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .args([
            "ac",
            "tests/fixtures/ac_corner_ascii.raw",
            "--signal",
            "v(out)",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let printed = format!("    {}", stdout.trim_end());
    assert_json_text_close(&printed, shown);
}

// ---- Pairs: the difference or the mean of two real signals ----

/// A transient plot holding a differential pair, and the difference and the
/// mean of it as stored variables, whose values are exactly representable.
fn pair_raw() -> Scratch {
    let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let outp = [3.0, 5.0, 4.0, 1.0, 0.5, 2.5, 2.5];
    let outn = [1.0, 2.0, 7.0, 1.0, 0.5, 0.5, 0.5];
    let points: Vec<Vec<Sample>> = (0..time.len())
        .map(|i| {
            vec![
                Sample::Real(time[i]),
                Sample::Real(outp[i]),
                Sample::Real(outn[i]),
                Sample::Real(outp[i] - outn[i]),
                Sample::Real((outp[i] + outn[i]) / 2.0),
            ]
        })
        .collect();
    let variables = [
        ("time", "time"),
        ("v(outp)", "voltage"),
        ("v(outn)", "voltage"),
        ("v(diff)", "voltage"),
        ("v(mean)", "voltage"),
    ];
    Scratch::write(
        "pair.raw",
        raw_file("Transient Analysis", &variables, &points, true),
    )
}

/// The same pair switched as a square wave: `v(outp) - v(outn)` is ±.
fn clock_pair_raw() -> Scratch {
    let time = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    let points: Vec<Vec<Sample>> = (0..time.len())
        .map(|i| {
            let high = if i % 2 == 0 { 4.0 } else { 0.0 };
            vec![
                Sample::Real(time[i]),
                Sample::Real(high),
                Sample::Real(1.0),
                Sample::Real((high + 1.0) / 2.0),
            ]
        })
        .collect();
    let variables = [
        ("time", "time"),
        ("v(outp)", "voltage"),
        ("v(outn)", "voltage"),
        ("v(mean)", "voltage"),
    ];
    Scratch::write(
        "clock_pair.raw",
        raw_file("Transient Analysis", &variables, &points, true),
    )
}

#[test]
fn a_pair_measures_the_difference_and_the_mean_of_two_signals() {
    let file = pair_raw();
    for (flags, stored) in [
        (vec!["--minus", "v(outn)"], ("v(diff)", "difference")),
        (vec!["--mean", "v(outn)"], ("v(mean)", "mean")),
    ] {
        let (text, pair) = ok(&with(
            &[
                "measure",
                &file.arg(),
                "--signal",
                "v(outp)",
                "--settling-target",
                "0.5",
                "--settling-tol",
                "0.5",
            ],
            &flags,
        ));
        let (_, inline) = ok(&[
            "measure",
            &file.arg(),
            "--signal",
            stored.0,
            "--settling-target",
            "0.5",
            "--settling-tol",
            "0.5",
        ]);
        assert_eq!(
            (
                pair["with"].clone(),
                pair["combine"].clone(),
                pair["start"].clone(),
                pair["end"].clone(),
            ),
            (json!("v(outn)"), json!(stored.1), json!(0.0), json!(6.0)),
            "{text}"
        );
        for key in ["min", "max", "peak_to_peak", "settling_time"] {
            assert_eq!(pair[key], inline[key], "{key}: {text}");
        }
        // A pair's mean and RMS are rounded once from exact values; those of
        // a stored variable are accumulated in floating point.
        for key in ["mean", "rms"] {
            let (exact, float) = (pair[key].as_f64(), inline[key].as_f64());
            let (exact, float) = (exact.unwrap(), float.unwrap());
            assert!(
                (exact - float).abs() <= 1e-15 * float.abs(),
                "{key}: {text}"
            );
        }
    }
    let (_, difference) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outn)",
    ]);
    assert_eq!(difference["min"], json!(-3.0));
    assert_eq!(difference["max"], json!(3.0));
    assert_eq!(difference["peak_to_peak"], json!(6.0));
    close(&difference["mean"], 2.0 / 3.0);
    let (_, mean) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--mean",
        "v(outn)",
    ]);
    assert_eq!(
        (mean["min"].clone(), mean["max"].clone()),
        (json!(0.5), json!(5.5))
    );
    close(&mean["mean"], 55.0 / 24.0);
    // The order of the names is the order of the subtraction.
    let (_, reversed) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "v(outn)",
        "--minus",
        "v(outp)",
        "--start",
        "1",
        "--end",
        "2",
    ]);
    assert_eq!(
        (reversed["min"].clone(), reversed["max"].clone()),
        (json!(-3.0), json!(3.0))
    );
}

#[test]
fn crossings_of_a_pair_equal_those_of_the_stored_difference() {
    let file = pair_raw();
    let args = [
        "crossings",
        &file.arg(),
        "--threshold",
        "1",
        "--hysteresis",
        "0.25",
    ];
    let (_, pair) = ok(&with(&args, &["--signal", "v(outp)", "--minus", "v(outn)"]));
    let (_, inline) = ok(&with(&args, &["--signal", "v(diff)"]));
    assert_eq!(pair["crossings"], json!([4.0 / 3.0, 4.5]));
    assert_eq!(pair["crossings"], inline["crossings"]);
    assert_eq!(pair["start"], inline["start"]);
    assert_eq!(pair["end"], inline["end"]);
    assert_eq!(pair["truncated"], inline["truncated"]);
    // The window and the limit apply to the pair as to any signal.
    let (_, limited) = ok(&[
        "crossings",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outn)",
        "--threshold",
        "1",
        "--hysteresis",
        "0.25",
        "--edge",
        "rising",
        "--start",
        "2",
        "--end",
        "5",
        "--limit",
        "1",
    ]);
    assert_eq!(
        (limited["crossings"].clone(), limited["truncated"].clone()),
        (json!([4.5]), json!(false))
    );
}

#[test]
fn slew_settling_and_overshoot_of_a_pair_follow_the_exact_signal() {
    let file = pair_raw();
    let (_, slew) = ok(&[
        "slew",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outn)",
        "--start",
        "4",
        "--end",
        "6",
    ]);
    assert_eq!(slew["direction"], json!("rising"));
    assert_eq!(slew["from_time"], json!(4.1));
    assert_eq!(slew["to_time"], json!(4.9));
    assert_eq!(slew["transition_time"], json!(0.8));
    assert_eq!(slew["low_level"], json!(0.0));
    assert_eq!(slew["high_level"], json!(2.0));
    let (_, measure) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outn)",
        "--start",
        "3",
        "--end",
        "6",
        "--settling-target",
        "2",
        "--settling-tol",
        "0.25",
        "--overshoot",
        "--initial",
        "0",
        "--final",
        "1",
    ]);
    assert_eq!(measure["settling_time"], json!(4.875));
    assert_eq!(measure["overshoot"]["overshoot"]["amount"], json!(1.0));
    assert_eq!(measure["overshoot"]["overshoot"]["at"], json!(5.0));
    assert_eq!(measure["overshoot"]["undershoot"]["amount"], json!(0.0));
    // A pair that does not move says why, as a signal does.
    let (_, flat) = ok(&[
        "slew",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outp)",
    ]);
    assert_eq!(flat["reason"], json!("no_step"));
}

#[test]
fn period_of_a_pair_counts_the_edges_of_the_combination() {
    let file = clock_pair_raw();
    let (_, period) = ok(&[
        "period",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--minus",
        "v(outn)",
        "--threshold",
        "0",
    ]);
    assert_eq!(period["with"], json!("v(outn)"));
    assert_eq!(period["combine"], json!("difference"));
    assert_eq!(period["periods"], json!(2));
    assert_eq!(
        period["period"],
        json!({"min": 2.0, "max": 2.0, "mean": 2.0})
    );
    close(&period["frequency_hz"], 0.5);
    assert_eq!(period["shortest_period_start"], json!(1.25));
    // The mean of the pair is the square wave shifted, and has the same period.
    let (_, mean) = ok(&[
        "period",
        &file.arg(),
        "--signal",
        "v(outp)",
        "--mean",
        "v(outn)",
        "--threshold",
        "1.5",
    ]);
    assert_eq!(mean["period"], json!({"min": 2.0, "max": 2.0, "mean": 2.0}));
}

#[test]
fn delay_takes_a_pair_on_either_side() {
    let file = clock_pair_raw();
    let (_, report) = ok(&[
        "delay",
        &file.arg(),
        "--trigger",
        "v(outp)",
        "--trigger-minus",
        "v(outn)",
        "--trigger-threshold",
        "0",
        "--response",
        "v(outp)",
        "--response-mean",
        "v(outn)",
        "--response-threshold",
        "1.5",
    ]);
    assert_eq!(report["trigger"]["with"], json!("v(outn)"));
    assert_eq!(report["trigger"]["combine"], json!("difference"));
    assert_eq!(report["response"]["with"], json!("v(outn)"));
    assert_eq!(report["response"]["combine"], json!("mean"));
    assert_eq!(report["delay"]["count"], json!(3));
    assert_eq!(report["delay"]["min"], json!(0.25));
    assert_eq!(report["delay"]["max"], json!(0.25));
    assert_eq!(report["unmatched"], json!(0));
    // Against the falling edges of `v(outp)` alone: the next one is 1.25 later.
    let (_, mixed) = ok(&[
        "delay",
        &file.arg(),
        "--trigger",
        "v(outp)",
        "--trigger-minus",
        "v(outn)",
        "--trigger-threshold",
        "0",
        "--response",
        "v(outp)",
        "--response-edge",
        "falling",
        "--response-threshold",
        "2",
    ]);
    assert_eq!(mixed["delay"]["count"], json!(2));
    assert_eq!(mixed["delay"]["min"], json!(1.25));
    assert_eq!(mixed["delay"]["max"], json!(1.25));
    assert_eq!(mixed["unmatched"], json!(1));
    assert_eq!(mixed["unmatched_triggers"], json!([5.25]));
    assert_eq!(mixed["response"]["with"], json!(null));
}

#[test]
fn vcd_pairs_change_where_either_signal_changes_in_their_overlap() {
    let file = Scratch::write(
        "pair.vcd",
        "$timescale 1 ns $end\n$scope module top $end\n$var wire 1 ! clk $end\n\
         $var real 64 $ a $end\n$var real 64 % b $end\n$upscope $end\n$enddefinitions $end\n\
         $dumpvars\n0!\nr0 $\nr1 %\n$end\n#1 r1 %\n#2 r4 $\n#3 r1 %\n#4 r4 $\n#5 r3 %\n#6 r0 $\n",
    );
    let (_, crossings) = ok(&[
        "crossings",
        &file.arg(),
        "--signal",
        "top.a",
        "--minus",
        "top.b",
        "--threshold",
        "0",
    ]);
    assert_eq!(crossings["start"], json!(0.0));
    assert_eq!(crossings["end"], json!(5.0));
    // -1, 1, 3, 3, 2, -1 at the ticks 0 to 5: up through zero at 0.5, down at 4 + 2/3.
    assert_eq!(crossings["crossings"], json!([0.5, 14.0 / 3.0]));
    let (_, measure) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "top.a",
        "--minus",
        "top.b",
    ]);
    assert_eq!(
        (measure["start"].clone(), measure["end"].clone()),
        (json!(0.0), json!(5.0))
    );
    assert_eq!(
        (measure["min"].clone(), measure["max"].clone()),
        (json!(-1.0), json!(3.0))
    );
    close(&measure["mean"], 1.6);
    // The mean at tick 4.5 interpolates both signals, and need not be an f64.
    let (_, mean) = ok(&[
        "measure",
        &file.arg(),
        "--signal",
        "top.a",
        "--mean",
        "top.b",
        "--start",
        "4.5",
        "--end",
        "4.5",
    ]);
    assert_eq!(mean["mean"], json!(2.75));
    assert_eq!(mean["start"], json!(4.5));
    // A window leaving the overlap, or disjoint ranges, is refused: `top.a`
    // runs to tick 6, but the pair stops where `top.b` does.
    let message = err(
        &[
            "measure",
            &file.arg(),
            "--signal",
            "top.a",
            "--minus",
            "top.b",
            "--end",
            "6",
        ],
        1,
        "invalid_window",
    );
    assert!(message.contains("`top.a` of"), "{message}");
    ok(&["measure", &file.arg(), "--signal", "top.a", "--end", "6"]);
    let disjoint = Scratch::write(
        "disjoint.vcd",
        "$timescale 1 ns $end\n$scope module top $end\n$var real 64 $ a $end\n$var real 64 % b $end\n\
         $upscope $end\n$enddefinitions $end\n$dumpvars\nr0 $\n$end\n#2 r1 $\n#5 r1 %\n#6 r0 %\n",
    );
    let message = err(
        &[
            "crossings",
            &disjoint.arg(),
            "--signal",
            "top.a",
            "--mean",
            "top.b",
            "--threshold",
            "0",
        ],
        1,
        "invalid_window",
    );
    assert!(
        message.contains("`top.a` and `top.b`") && message.contains("do not overlap"),
        "{message}"
    );
}

#[test]
fn a_pair_refuses_what_a_single_signal_refuses_and_what_is_not_real() {
    let file = Scratch::write("counter.vcd", counter_trace(4));
    // A one-bit signal on either side of a pair is not real, in `period` and `delay` too.
    for args in [
        vec![
            "period",
            &file.arg(),
            "--signal",
            "top.clk",
            "--minus",
            "top.monitor",
            "--threshold",
            "0",
        ],
        vec![
            "period",
            &file.arg(),
            "--signal",
            "top.monitor",
            "--mean",
            "top.clk",
            "--threshold",
            "0",
        ],
        vec![
            "crossings",
            &file.arg(),
            "--signal",
            "top.count[7:0]",
            "--minus",
            "top.monitor",
            "--threshold",
            "0",
        ],
    ] {
        err(&args, 1, "not_a_real_signal");
    }
    err(
        &[
            "delay",
            &file.arg(),
            "--trigger",
            "top.clk",
            "--trigger-minus",
            "top.monitor",
            "--response",
            "top.clk",
        ],
        1,
        "not_a_real_signal",
    );
    err(
        &[
            "delay",
            &file.arg(),
            "--trigger",
            "top.clk",
            "--response",
            "top.monitor",
            "--response-mean",
            "top.valid",
            "--response-threshold",
            "0",
        ],
        1,
        "not_a_real_signal",
    );
    // A name that selects no signal, or a complex one.
    err(
        &[
            "measure",
            &file.arg(),
            "--signal",
            "top.monitor",
            "--minus",
            "top.nothing",
        ],
        1,
        "unknown_signal",
    );
    err(
        &[
            "measure",
            &fixture("ac_ascii.raw"),
            "--signal",
            "v(out)",
            "--minus",
            "v(in)",
        ],
        1,
        "complex_signal",
    );
    // The two combinations exclude each other, and the flags stay with their verbs.
    for (verb, extra) in [
        ("measure", vec!["--signal", "v(out)"]),
        ("crossings", vec!["--signal", "v(out)", "--threshold", "0"]),
        ("slew", vec!["--signal", "v(out)"]),
        ("period", vec!["--signal", "v(out)", "--threshold", "0"]),
    ] {
        err(
            &with(
                &[verb, &fixture("tran_ascii.raw")],
                &extra
                    .iter()
                    .copied()
                    .chain(["--minus", "v(in)", "--mean", "v(in)"])
                    .collect::<Vec<_>>(),
            ),
            2,
            "invalid_arguments",
        );
    }
    err(
        &[
            "slew",
            &fixture("tran_ascii.raw"),
            "--signal",
            "v(out)",
            "--trigger-minus",
            "v(in)",
        ],
        2,
        "invalid_arguments",
    );
    // Without a pair, the document has neither field.
    let (_, single) = ok(&["measure", &fixture("tran_ascii.raw"), "--signal", "v(out)"]);
    assert!(single.get("with").is_none() && single.get("combine").is_none());
}

/// Every `tran.raw` example in the README is the output of `wq` on the one
/// transient fixture, so the examples can be compared with each other.
#[test]
fn the_readme_transient_examples_are_those_of_the_fixture() {
    let readme = include_str!("../README.md");
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tran_ascii.raw");
    let mut lines = readme.lines();
    let mut examples = 0;
    while let Some(line) = lines.next() {
        let Some(command) = line.strip_prefix("    wq ") else {
            continue;
        };
        if !command.contains(" tran.raw ") {
            continue;
        }
        // No argument of these examples holds a space.
        let args = command.split_whitespace().map(|arg| match arg {
            "tran.raw" => fixture.to_owned(),
            other => other.trim_matches('\'').to_owned(),
        });
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_wq"))
            .args(args)
            .output()
            .expect("wq runs");
        let printed = String::from_utf8(output.stdout).expect("UTF-8 output");
        let shown = lines.next().expect("an example shows its output");
        let (_, tail) = shown.split_once("...,").expect("the head is elided");
        assert!(printed.trim_end().ends_with(tail), "{command}: {printed}");
        examples += 1;
    }
    assert_eq!(examples, 5);
}

#[test]
fn delay_names_its_own_flags_when_a_side_is_given_both_combinations() {
    for side in ["trigger", "response"] {
        let minus = format!("--{side}-minus");
        let mean = format!("--{side}-mean");
        let message = err(
            &[
                "delay",
                "t.raw",
                "--trigger",
                "a",
                "--response",
                "b",
                &minus,
                "c",
                &mean,
                "c",
            ],
            2,
            "invalid_arguments",
        );
        assert_eq!(
            message,
            format!("`delay` takes `{minus}` or `{mean}`, not both")
        );
    }
}

/// `2^-55`, which `1 ± u` rounds away.
const TINY: f64 = 1.0 / (1u64 << 55) as f64;

/// `v(a)` and `v(b)` at the times 0 and 1.
fn two_point_raw(a: [f64; 2], b: [f64; 2]) -> Scratch {
    let points: Vec<Vec<Sample>> = (0..2)
        .map(|i| {
            vec![
                Sample::Real(i as f64),
                Sample::Real(a[i]),
                Sample::Real(b[i]),
            ]
        })
        .collect();
    let variables = [("time", "time"), ("v(a)", "voltage"), ("v(b)", "voltage")];
    Scratch::write(
        "two.raw",
        raw_file("Transient Analysis", &variables, &points, true),
    )
}

#[test]
fn delay_orders_a_pair_event_by_its_unrounded_time() {
    // The pair crosses 0.5 at `0.5 + 2^-55`, after `v(a)` does at 0.5.
    let file = two_point_raw([0.0, 1.0], [TINY, TINY]);
    let (text, delay) = ok(&[
        "delay",
        &file.arg(),
        "--trigger",
        "v(a)",
        "--trigger-minus",
        "v(b)",
        "--trigger-threshold",
        "0.5",
        "--response",
        "v(a)",
        "--response-threshold",
        "0.5",
    ]);
    assert_eq!(delay["unmatched"], json!(1), "{text}");
    assert_eq!(delay["delays"], json!([]), "{text}");
}

#[test]
fn a_pair_derives_its_statistics_levels_and_band_exactly() {
    let measure = |a, b, extra: &[&str]| {
        let file = two_point_raw(a, b);
        ok(&with(
            &[
                "measure",
                &file.arg(),
                "--signal",
                "v(a)",
                "--minus",
                "v(b)",
            ],
            extra,
        ))
        .1
    };
    let mean = measure([1.0, -1.0], [-TINY, -TINY], &[]);
    assert_eq!(mean["mean"], json!(TINY));
    let peak = measure([1.0, 1.0], [TINY, -5.0 * TINY], &[]);
    assert_eq!(peak["peak_to_peak"], json!(6.0 * TINY));
    let tolerance = (2.0 * TINY).to_string();
    let settled = measure(
        [1.0, 1.0],
        [-TINY, -TINY],
        &["--settling-target", "1", "--settling-tol", &tolerance],
    );
    assert_eq!(settled["settling_time"], json!(0.0));

    let file = two_point_raw([1.0, 1.0], [TINY, -5.0 * TINY]);
    let (text, slew) = ok(&["slew", &file.arg(), "--signal", "v(a)", "--minus", "v(b)"]);
    assert_eq!(slew["direction"], json!("rising"), "{text}");
    assert_eq!(slew["transition_time"], json!(0.8), "{text}");
}

#[test]
fn an_event_window_of_a_pair_stays_inside_its_overlap() {
    let file = Scratch::write(
        "overlap.vcd",
        "$timescale 1 ns $end\n$scope module top $end\n\
         $var real 64 $ a $end\n$var real 64 % b $end\n$upscope $end\n$enddefinitions $end\n\
         $dumpvars\nr0 $\nr1 %\n$end\n#1 r1 %\n#2 r4 $\n#3 r1 %\n#4 r4 $\n#5 r3 %\n#6 r0 $\n",
    );
    let path = file.arg();
    for args in [
        vec!["crossings", &path, "--signal", "top.a", "--minus", "top.b"],
        vec!["period", &path, "--signal", "top.a", "--minus", "top.b"],
    ] {
        err(
            &with(&args, &["--threshold", "0", "--end", "6"]),
            1,
            "invalid_window",
        );
    }
    err(
        &[
            "delay",
            &path,
            "--trigger",
            "top.a",
            "--trigger-minus",
            "top.b",
            "--trigger-threshold",
            "0",
            "--response",
            "top.a",
            "--response-threshold",
            "1",
            "--end",
            "6",
        ],
        1,
        "invalid_window",
    );
}

#[test]
fn integrate_reports_supply_charge_against_ngspice_integ() {
    // ngspice-47: ngspice -b tests/fixtures/tran.cir prints six significant digits.
    let reference = -4.48985e-9;
    for encoding in ["ascii", "binary"] {
        let file = fixture(&format!("tran_{encoding}.raw"));
        let args = ["integrate", &file, "--signal", "i(v1)", "--end", "5e-6"];
        let (_, signed) = ok(&args);
        assert_eq!(signed["average_unit"], "A");
        assert_eq!(signed["integral_unit"], "C");
        let charge = signed["integral"].as_f64().unwrap();
        assert!(
            (charge - reference).abs() <= 5e-15,
            "{charge} vs {reference}"
        );
        let (_, delivered) = ok(&with(&args, &["--negate"]));
        assert_eq!(delivered["integral"], -charge);
        assert_eq!(delivered["average"], -signed["average"].as_f64().unwrap());
    }
}

#[test]
fn integrate_reports_the_selected_raw_kinds_and_a_fixed_shape() {
    use Sample::Real;
    let file = Scratch::write(
        "ramp.raw",
        raw_file(
            "Transient",
            &[
                ("axis", "time"),
                ("rail", "voltage"),
                ("rail", "current"),
                ("other", "unknown"),
            ],
            &[
                vec![Real(0.), Real(0.), Real(0.), Real(2.)],
                vec![Real(1.), Real(2.), Real(-3.), Real(4.)],
            ],
            false,
        ),
    );
    let path = file.arg();
    let args = [
        "integrate",
        &path,
        "--signal",
        "#2",
        "--times",
        "#1",
        "--negate",
    ];
    let (line, parsed) = ok(&args);
    assert_eq!(
        line,
        format!(
            concat!(
                r#"{{"format":"raw","file":"{}","plot":{{"index":0,"plotname":"Transient"}},"scale":{{"name":"axis","kind":"time"}},"#,
                r#""signal":"rail","times":"rail","negate":true,"start":0.0,"end":1.0,"integral":2.0,"integral_unit":"J","average":2.0,"average_unit":"W"}}"#,
                "\n"
            ),
            path
        )
    );
    assert_eq!(parsed["average"], 2.0);
    let (_, swapped) = ok(&["integrate", &path, "--signal", "#1", "--times", "#2"]);
    assert_eq!(swapped["average_unit"], "W");
    assert_eq!(swapped["average"], -2.0);
    let (_, volt) = ok(&[
        "integrate",
        &path,
        "--signal",
        "#1",
        "--start",
        "0.5",
        "--end",
        "0.5",
    ]);
    assert_eq!(volt["integral_unit"], "V*s");
    assert_eq!(volt["average_unit"], "V");
    assert_eq!(volt["integral"], 0.0);
    assert_eq!(volt["average"], 1.0);
    for args in [
        vec!["integrate", &path, "--signal", "other"],
        vec!["integrate", &path, "--signal", "#2", "--times", "other"],
        vec!["integrate", &path, "--signal", "other", "--times", "#1"],
    ] {
        let (_, unknown) = ok(&args);
        assert_eq!(unknown.get("integral_unit"), Some(&Value::Null));
        assert_eq!(unknown.get("average_unit"), Some(&Value::Null));
    }
    let dc = fixture("dc_ascii.raw");
    let (_, swept) = ok(&["integrate", &dc, "--signal", "v(in)", "--times", "i(v1)"]);
    assert_eq!(swept["integral_unit"], Value::Null);
    assert_eq!(swept["average_unit"], Value::Null);
}

#[test]
fn integrate_reads_real_vcd_and_fst_in_ticks_and_retains_typed_errors() {
    for extension in ["vcd", "fst"] {
        let file = fixture(&format!("fst/counter_one_cycle.{extension}"));
        let args = ["integrate", &file, "--signal", "top.monitor"];
        let (_, doc) = ok(&with(&args, &["--start", "1.25", "--end", "1.25"]));
        assert_eq!(doc["average"], -9.3125);
        assert_eq!(doc["integral"], 0.0);
        assert_eq!(doc["integral_unit"], Value::Null);
        assert_eq!(doc["average_unit"], Value::Null);
        err(
            &with(&args, &["--times", "top.clk"]),
            1,
            "not_a_real_signal",
        );
        err(&with(&args, &["--end", "6"]), 1, "invalid_window");
        err(
            &with(&args, &["--end", "1", "--start", "2"]),
            1,
            "invalid_window",
        );
    }
    let ac = fixture("ac_binary.raw");
    err(
        &["integrate", &ac, "--signal", "v(out)"],
        1,
        "complex_signal",
    );
    let repeated = Scratch::write(
        "repeated.raw",
        raw_file(
            "Transient",
            &[("t", "time"), ("i", "current")],
            &[
                vec![Sample::Real(1.), Sample::Real(0.)],
                vec![Sample::Real(1.), Sample::Real(1.)],
            ],
            true,
        ),
    );
    err(
        &["integrate", &repeated.arg(), "--signal", "i"],
        1,
        "invalid_waveform",
    );
}
