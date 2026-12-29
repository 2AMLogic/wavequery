//! FST requests through the stdin protocol, against the committed fixtures.

use crate::run_request;
use serde_json::{json, Value};

#[path = "../../wavequery/tests/common/fst_writer.rs"]
mod w;

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../wavequery/tests/fixtures/fst/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|err| panic!("{path}: {err}"))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0u8; 4];
        word[1..1 + chunk.len()].copy_from_slice(chunk);
        let word = u32::from_be_bytes(word);
        for digit in 0..4 {
            if digit <= chunk.len() {
                out.push(char::from(DIGITS[(word >> (18 - 6 * digit)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn request(format: &str, data: &[u8], reference: Option<&[u8]>, max_events: usize) -> String {
    let mut payload = format!(
        "===FORMAT===\n{format}\n===MAX_EVENTS===\n{max_events}\n\
         ===ENCODING===\nbase64\n===DATA===\n{}",
        base64(data)
    );
    if let Some(reference) = reference {
        payload.push_str(&format!(
            "\n===REF_ENCODING===\nbase64\n===REF_DATA===\n{}",
            base64(reference)
        ));
    }
    run_request(payload.as_bytes())
}

fn ask(format: &str, data: &[u8], reference: Option<&[u8]>) -> Value {
    serde_json::from_str(&request(format, data, reference, 512)).unwrap()
}

fn signal<'a>(response: &'a Value, path: &str) -> &'a Value {
    response["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| {
            signal["path"] == path
                || signal["aliases"]
                    .as_array()
                    .is_some_and(|aliases| aliases.iter().any(|alias| alias == path))
        })
        .unwrap_or_else(|| panic!("no signal {path}: {response}"))
}

#[test]
fn fst_payloads_load_under_an_explicit_and_a_detected_format() {
    for name in [
        "counter_zlib.fst",
        "counter_gzip.fst",
        "repeating_fastlz.fst",
    ] {
        for format in ["fst", "auto"] {
            let response = ask(format, &fixture(name), None);
            assert_eq!(response["ok"], true, "{name} {format}: {response}");
            assert_eq!(response["format"], "fst");
            assert_eq!(response["agentSummary"]["format"], "fst");
            let signals = response["signals"].as_array().unwrap();
            assert!(signals
                .iter()
                .any(|signal| !signal["transitions"].as_array().unwrap().is_empty()));
            assert!(response["windowEvents"]["count"].as_u64().unwrap() > 0);
        }
    }
}

#[test]
fn the_reference_is_read_by_its_own_bytes() {
    let vcd = fixture("repeating_fastlz.vcd");
    let fst = fixture("repeating_fastlz.fst");
    for (format, data, reference) in [
        ("auto", &fst, &vcd),
        ("fst", &fst, &vcd),
        ("auto", &vcd, &fst),
        ("vcd", &vcd, &fst),
        ("fst", &fst, &fst),
        (
            "auto",
            &fixture("counter_zlib.fst"),
            &fixture("counter_gzip.fst"),
        ),
    ] {
        let response = ask(format, data, Some(reference));
        assert_eq!(response["diff"]["pass"], true, "{format}: {response}");
        assert_eq!(response["diff"]["totalMismatches"], 0);
    }
    let response = ask("auto", &fst, Some(&fixture("counter_zlib.fst")));
    assert_eq!(response["diff"]["pass"], false, "{response}");
    assert!(response["diff"]["totalMismatches"].as_u64().unwrap() > 0);
}

#[test]
fn invalid_fst_input_returns_the_error_envelope() {
    let good = fixture("counter_zlib.fst");
    let cut = &good[..good.len() / 2];

    let response = ask("auto", cut, None);
    assert_eq!(response["ok"], false);
    assert!(response["error"].as_str().unwrap().starts_with("FST "));
    assert_eq!(ask("fst", b"$comment $end", None)["ok"], false);
    // An explicit hint selects the primary reader, whatever the bytes are.
    assert_eq!(ask("vcd", &good, None)["ok"], false);

    let response = ask("auto", &good, Some(cut));
    assert!(response["error"]
        .as_str()
        .unwrap()
        .starts_with("reference FST: "));
    let response = ask("auto", &good, Some(b"nonsense"));
    assert!(response["error"]
        .as_str()
        .unwrap()
        .starts_with("reference VCD: "));
}

#[test]
fn enum_labels_are_tied_to_their_signals() {
    let data = fixture("sv/verilator_sv.fst");
    let response = ask("auto", &data, None);
    let enums = response["enums"].as_array().unwrap();
    let at = enums
        .iter()
        .position(|table| table["name"] == "sv_pkg::state_t")
        .unwrap_or_else(|| panic!("{response}"));
    assert!(!enums[at]["labels"].as_array().unwrap().is_empty());
    assert!(enums[at].get("truncated").is_none());
    assert!(response["signals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|signal| signal["enum"] == at));
    assert_eq!(response["agentSummary"]["enums"], response["enums"]);
    assert!(response["agentSummary"]["signals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|signal| signal["enum"] == at));
}

#[test]
fn enum_labels_are_bounded_and_deterministic() {
    let data = fixture("sv/verilator_sv.fst");
    let first = request("auto", &data, None, 1);
    assert_eq!(first, request("auto", &data, None, 1));
    let response: Value = serde_json::from_str(&first).unwrap();
    let enums = response["enums"].as_array().unwrap();
    let labels: usize = enums
        .iter()
        .map(|table| table["labels"].as_array().unwrap().len())
        .sum();
    assert_eq!(labels, 1);
    assert_eq!(enums[0]["truncated"], true);
}

/// One bit declared three times: plain, and as two differently typed
/// enumerations. Each path keeps its own table, or none.
#[test]
fn aliases_keep_their_own_enum_tables() {
    const WIRE: u8 = 16;
    let widths = [1u32];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, WIRE, "bits", 1, 0);
    for (handle, name, table) in [(1, "enable", "enable_t"), (2, "state", "state_t")] {
        let labels = if handle == 1 { "OFF ON" } else { "IDLE RUN" };
        w::enum_table(&mut hier, &format!("{table} 2 {labels} 0 1"), handle);
        w::enum_reference(&mut hier, handle);
        w::var(&mut hier, WIRE, name, 1, 1);
    }
    w::upscope(&mut hier);
    let records = [(0, w::one_bit(0, b'1'))];
    let mut file = w::header(10, -9, "writer", "");
    file.extend(w::section(
        0,
        10,
        &widths,
        &[5],
        Some(&w::frame_of(&widths)),
        &records,
    ));
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    let data = w::finish(file);

    let response = ask("auto", &data, None);
    for view in [&response, &response["agentSummary"]] {
        let table = |at: &Value| view["enums"][at.as_u64().unwrap() as usize]["name"].clone();
        assert_eq!(view["signals"].as_array().unwrap().len(), 1, "{view}");
        let row = &view["signals"][0];
        assert_eq!(row["path"], "top.bits");
        assert!(row.get("enum").is_none(), "{view}");
        let aliases: Vec<_> = row["aliasEnums"]
            .as_array()
            .unwrap()
            .iter()
            .map(|alias| (alias["path"].clone(), table(&alias["enum"])))
            .collect();
        assert_eq!(
            aliases,
            [
                (json!("top.enable"), json!("enable_t")),
                (json!("top.state"), json!("state_t"))
            ]
        );
    }

    // The label budget is shared by every table referred to.
    let response: Value = serde_json::from_str(&request("auto", &data, None, 3)).unwrap();
    assert_eq!(response["enums"][0]["labels"].as_array().unwrap().len(), 2);
    assert_eq!(response["enums"][1]["labels"].as_array().unwrap().len(), 1);
    assert_eq!(response["enums"][1]["truncated"], true);
}

#[test]
fn a_comparison_that_cannot_run_is_reported() {
    let data = fixture("port/port.fst");
    let response = ask("auto", &data, Some(&data));
    for view in [&response, &response["agentSummary"]] {
        assert_eq!(view["diff"]["pass"], false, "{view}");
        assert!(view["diff"]["error"]
            .as_str()
            .unwrap()
            .contains("values skipped (port_strength)"));
    }
}

#[test]
fn mapped_and_skipped_values_are_reported() {
    let response = ask("auto", &fixture("vhdl/nine.fst"), None);
    for path in ["nine.s", "nine.v[8:0]"] {
        assert_eq!(signal(&response, path)["nine_value"], true, "{path}");
    }

    let response = ask("auto", &fixture("port/port.fst"), None);
    let skipped: Vec<_> = response["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|signal| signal["skipped"] == "port_strength")
        .collect();
    assert!(!skipped.is_empty(), "{response}");
    assert_eq!(skipped[0]["transitions"], json!([]));
    assert!(response["agentSummary"]["signals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|signal| signal["skipped"] == "port_strength"));
}

#[test]
fn vcd_responses_carry_no_fst_metadata() {
    let response = ask("auto", &fixture("repeating_fastlz.vcd"), None);
    assert_eq!(response["format"], "vcd");
    assert!(response.get("enums").is_none());
    for signal in response["signals"].as_array().unwrap() {
        for key in ["enum", "nine_value", "skipped"] {
            assert!(signal.get(key).is_none(), "{key}");
        }
    }
}

#[test]
fn fst_strings_report_bounded_values_and_aliases() {
    let response = ask("auto", &fixture("strings.fst"), None);
    let text = signal(&response, "top.text");
    assert_eq!(text["kind"], "string");
    assert_eq!(text["width"], 0);
    assert!(text.get("skipped").is_none());
    assert_eq!(text["aliases"], json!(["top.text_alias"]));
    assert!(text["initialValue"].is_null());
    assert_eq!(
        text["transitions"],
        json!([
            {"t": 5.0, "kind": "string", "text": "hello", "truncated": false},
            {"t": 10.0, "kind": "string", "text": "", "truncated": false},
            {"t": 15.0, "kind": "string", "text": "a".repeat(256), "truncated": false},
            {"t": 20.0, "kind": "string", "text": "b".repeat(256), "truncated": true},
            {"t": 25.0, "kind": "string", "bytes": [255,0,128], "truncated": false},
            {"t": 30.0, "kind": "string", "text": "done", "truncated": false}
        ])
    );
    assert_eq!(
        signal(&response["agentSummary"], "top.text")["valueAtEnd"],
        json!({"text": "done","truncated": false})
    );
}
