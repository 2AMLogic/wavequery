//! `wavequery-wasm`: WASI preview1 JSON query runner over `wavequery`.
//!
//! Reads a delimited request from `stdin` (`===FORMAT===`, `===THRESHOLD===`,
//! `===SETTLE_PCT===`, `===DATA===`, optional `===REF_DATA===`) and emits a
//! bounded, deterministic JSON envelope to `stdout`.

#[cfg(test)]
mod fst_tests;
mod protocol;
mod raw_query;
mod response;
mod vcd_query;

use protocol::{FormatHint, Request};
use response::error_envelope;
use std::io::{self, Read, Write};

pub fn run_request(input: &[u8]) -> String {
    let req = match Request::parse(input) {
        Ok(r) => r,
        Err(msg) => return error_envelope(&msg),
    };
    match req.resolved_format() {
        FormatHint::Vcd | FormatHint::Fst | FormatHint::Auto => vcd_query::execute_digital(&req),
        FormatHint::SpiceRaw => raw_query::execute_raw(&req),
    }
}

fn main() {
    let mut input = Vec::new();
    if let Err(err) = io::stdin().read_to_end(&mut input) {
        let _ = writeln!(io::stdout(), "{}", error_envelope(&err.to_string()));
        return;
    }
    let output = run_request(&input);
    let _ = io::stdout().write_all(output.as_bytes());
    let _ = io::stdout().write_all(b"\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vcd_query_extracts_bus_hex_and_narrow_glitch() {
        let vcd = "\
$timescale 100ps $end
$scope module tb $end
$var wire 1 ! clk $end
$var reg 8 # rx_byte [7:0] $end
$var wire 1 % fault_glitch $end
$upscope $end
$enddefinitions $end
$dumpvars
0! bx # 0%
$end
#10 1! b10100101 #
#20 0!
#21 1%
#23 0%
#30 1! b00111100 #
#40 0!
";
        let payload = format!("===FORMAT===\nvcd\n===DATA===\n{vcd}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        assert!(json.contains(r#""format":"vcd""#), "{json}");
        assert!(json.contains(r#""hex":"0xA5""#), "{json}");
        assert!(json.contains(r#""hex":"0x3C""#), "{json}");
        assert!(json.contains(r#""durationTicks":2"#), "{json}");
        assert!(json.contains(r#""polarity":"high""#), "{json}");
    }

    #[test]
    fn spice_raw_query_computes_crossings_slew_and_settling() {
        let mut raw = String::from(
            "Title: rc step response\n\
             Plotname: Transient Analysis\n\
             Flags: real\n\
             No. Variables: 2\n\
             No. Points: 41\n\
             Variables:\n\
             \t0\ttime\ttime\n\
             \t1\tv(out)\tvoltage\n\
             Values:\n",
        );
        for i in 0..=40 {
            let t = f64::from(i) * 0.2;
            let v = 1.0 - (-t).exp();
            raw.push_str(&format!("{i}\t{t:.6e}\n\t{v:.6e}\n"));
        }
        let payload = format!(
            "===FORMAT===\nspice_raw\n===THRESHOLD===\n0.5\n===SETTLE_PCT===\n2.0\n===DATA===\n{raw}"
        );
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        assert!(json.contains(r#""format":"spice_raw""#), "{json}");
        assert!(json.contains(r#""focusSignal":"v(out)""#), "{json}");
        assert!(json.contains(r#""risingCount":1"#), "{json}");
        assert!(json.contains(r#""settledAt":"#), "{json}");
        assert!(json.contains(r#""transitionTime":"#), "{json}");
    }

    /// `wq slew` pins the same number for the same file and window, in
    /// `wavequery/tests/cli.rs`.
    #[test]
    fn spice_raw_query_transition_time_agrees_with_wq() {
        let mut payload = b"===FORMAT===\nspice_raw\n===SIGNAL===\nv(out)\n===DATA===\n".to_vec();
        payload.extend_from_slice(include_bytes!(
            "../../wavequery/tests/fixtures/tran_ascii.raw"
        ));
        let json = run_request(&payload);
        assert!(
            json.contains(r#""transitionTime":4.399963592075687e-6}"#),
            "{json}"
        );
    }

    #[test]
    fn spice_raw_query_times_one_edge_of_a_nanoampere_step() {
        // Crosses 10 % of the step three times before it leaves for the top.
        let mut raw = String::from(
            "Title: small ringing step\n\
             Plotname: Transient Analysis\n\
             Flags: real\n\
             No. Variables: 2\n\
             No. Points: 6\n\
             Variables:\n\
             \t0\ttime\ttime\n\
             \t1\ti(v1)\tcurrent\n\
             Values:\n",
        );
        for (i, v) in [0, 2, 0, 2, 10, 10].iter().enumerate() {
            raw.push_str(&format!("{i}\t{i}\n\t{v}e-10\n"));
        }
        let payload = format!("===FORMAT===\nspice_raw\n===DATA===\n{raw}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""t10":2.5,"t50":3.375,"#), "{json}");
        assert!(json.contains(r#""transitionTime":1.375}"#), "{json}");
    }

    #[test]
    fn spice_raw_query_orders_rising_and_falling_crossings_by_time() {
        let mut raw = String::from(
            "Title: triangle wave\n\
             Plotname: Transient Analysis\n\
             Flags: real\n\
             No. Variables: 2\n\
             No. Points: 5\n\
             Variables:\n\
             \t0\ttime\ttime\n\
             \t1\tv(out)\tvoltage\n\
             Values:\n",
        );
        for (i, v) in [0, 1, 0, 1, 0].iter().enumerate() {
            raw.push_str(&format!("{i}\t{i}\n\t{v}\n"));
        }
        let payload = format!("===FORMAT===\nspice_raw\n===THRESHOLD===\n0.5\n===DATA===\n{raw}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""risingCount":2"#), "{json}");
        assert!(json.contains(r#""fallingCount":2"#), "{json}");
        let events = concat!(
            r#""events":[{"t":0.5,"edge":"rising"},{"t":1.5,"edge":"falling"},"#,
            r#"{"t":2.5,"edge":"rising"},{"t":3.5,"edge":"falling"}]"#,
        );
        assert!(json.contains(events), "{json}");
    }

    /// `minAt` and `maxAt` come from `Waveform::extrema_at`, so the workbench
    /// and the library name the same coordinate for an extreme.
    #[test]
    fn spice_raw_query_reports_the_first_coordinate_of_each_extreme() {
        // A peak at 1, a floor held from 2 to 3, the peak again at 4, then a
        // fall to the end.
        let mut raw = String::from(
            "Title: extrema\n\
             Plotname: Transient Analysis\n\
             Flags: real\n\
             No. Variables: 2\n\
             No. Points: 7\n\
             Variables:\n\
             \t0\ttime\ttime\n\
             \t1\tv(out)\tvoltage\n\
             Values:\n",
        );
        for (i, v) in [0.0, 3.0, -1.0, -1.0, 3.0, 2.0, 1.0].iter().enumerate() {
            raw.push_str(&format!("{i}\t{i}\n\t{v}\n"));
        }
        let extrema = |t_start: f64, t_end: f64| -> (f64, f64) {
            let payload = format!(
                "===FORMAT===\nspice_raw\n===T_START===\n{t_start}\n===T_END===\n{t_end}\n===DATA===\n{raw}"
            );
            let json: serde_json::Value =
                serde_json::from_str(&run_request(payload.as_bytes())).unwrap();
            assert_eq!(json["ok"], true, "{json}");
            let extrema = &json["agentSummary"]["measurements"]["extrema"];
            (
                extrema["minAt"].as_f64().unwrap(),
                extrema["maxAt"].as_f64().unwrap(),
            )
        };
        assert_eq!(extrema(0.0, 6.0), (2.0, 1.0));
        // A window that cuts a monotonic segment takes both extrema from its
        // interpolated edges.
        assert_eq!(extrema(4.25, 4.75), (4.75, 4.25));
        assert_eq!(extrema(1.5, 2.5), (2.0, 1.5));
        // A zero-length window holds one value, at its coordinate.
        assert_eq!(extrema(1.5, 1.5), (1.5, 1.5));
    }

    #[test]
    fn spice_raw_query_extrema_prefer_a_sample_to_a_rounded_tie_at_an_edge() {
        // v(t) rises from 1 - ε to 1, so v(0.875) rounds to the value of the
        // sample at 1. Only that sample holds the maximum.
        let mut raw = String::from(
            "Title: rounded tie\n\
             Plotname: Transient Analysis\n\
             Flags: real\n\
             No. Variables: 2\n\
             No. Points: 3\n\
             Variables:\n\
             \t0\ttime\ttime\n\
             \t1\tv(out)\tvoltage\n\
             Values:\n",
        );
        for (i, v) in [1.0 - f64::EPSILON, 1.0, 0.0].iter().enumerate() {
            raw.push_str(&format!("{i}\t{i}\n\t{v}\n"));
        }
        let payload = format!(
            "===FORMAT===\nspice_raw\n===T_START===\n0.875\n===T_END===\n2\n===DATA===\n{raw}"
        );
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""minAt":2.0,"maxAt":1.0,"#), "{json}");
    }

    #[test]
    fn vcd_diff_query_reports_mismatches_and_respects_time_tolerance() {
        let golden = "\
$timescale 100ps $end
$scope module top $end
$var wire 1 ! valid $end
$var wire 8 # data [7:0] $end
$upscope $end
$enddefinitions $end
0! b00010000 #
#10 1! b10100101 #
#30 0!
";
        let revised = "\
$timescale 100ps $end
$scope module top $end
$var wire 1 ! valid $end
$var wire 8 # data [7:0] $end
$upscope $end
$enddefinitions $end
0! b00010000 #
#5 1!
#7 0!
#10 1! b10100100 #
#30 0!
";
        let strict_req = format!(
            "===FORMAT===\nvcd\n===DIFF_TIME_TOL_FS===\n0\n===DATA===\n{revised}\n===REF_DATA===\n{golden}"
        );
        let strict_json = run_request(strict_req.as_bytes());
        assert!(strict_json.contains(r#""pass":false"#), "{strict_json}");
        assert!(
            strict_json.contains(r#""totalMismatches":2"#),
            "{strict_json}"
        );

        // 250ps (250_000 fs) tolerance filters out the 200ps (#5..#7) glitch on `valid`.
        let filtered_req = format!(
            "===FORMAT===\nvcd\n===DIFF_TIME_TOL_FS===\n250000\n===DATA===\n{revised}\n===REF_DATA===\n{golden}"
        );
        let filtered_json = run_request(filtered_req.as_bytes());
        assert!(
            filtered_json.contains(r#""totalMismatches":1"#),
            "{filtered_json}"
        );
    }

    #[test]
    fn diff_paths_join_each_signal_to_its_reference_and_to_the_report() {
        let declarations = "\
$scope module top $end
$var wire 1 ! sub.clk $end
$var wire 1 & \\x[1].y $end
$var wire 2 # bus [1:0] $end
$scope module sub $end
$var wire 1 c clk $end
$upscope $end
$upscope $end
$enddefinitions $end
";
        let revised = format!(
            "$timescale 1ns $end\n{declarations}0! 0& b01 # 0c\n#10 1! 1c\n#20 0! b10 #\n#30 1!\n"
        );
        let golden = format!(
            "$timescale 10ps $end\n{declarations}0! 0& b01 # 0c\n#1000 1! 1c\n#1500 1&\n\
             #2000 0! b11 #\n#3000 1!\n"
        );
        let payload = format!("===FORMAT===\nvcd\n===DATA===\n{revised}===REF_DATA===\n{golden}");
        let json: serde_json::Value =
            serde_json::from_str(&run_request(payload.as_bytes())).unwrap();

        let member = |at: &str| -> Vec<String> {
            json["signals"]
                .as_array()
                .unwrap()
                .iter()
                .map(|signal| signal[at].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            member("path"),
            ["top.sub.clk", r"top.\x[1].y", "top.bus[1:0]", "top.sub.clk"]
        );
        let dotted = r"top.sub\.clk";
        let escaped = r"top.\\x\[1\]\.y";
        let diff_paths = member("diffPath");
        assert_eq!(diff_paths, [dotted, escaped, "top.bus[1:0]", "top.sub.clk"]);

        // The workbench groups mismatches by diffPath, so the report names
        // signals by the same paths.
        let reported: Vec<&str> = json["agentSummary"]["diff"]["mismatches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|mismatch| mismatch["signal"].as_str().unwrap())
            .collect();
        assert_eq!(reported, [escaped, "top.bus[1:0]"]);
        assert!(reported
            .iter()
            .all(|signal| diff_paths.iter().any(|path| path == signal)));

        // Each reference timeline is the 10 ps golden scaled into 1 ns ticks.
        let reference_times = |index: usize| -> Vec<f64> {
            json["signals"][index]["reference"]["transitions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|transition| transition["t"].as_f64().unwrap())
                .collect()
        };
        assert_eq!(reference_times(0), [0.0, 10.0, 20.0, 30.0]);
        assert_eq!(reference_times(1), [0.0, 15.0]);
        assert_eq!(json["timescale"]["tickFs"].as_u64(), Some(1_000_000));
    }

    #[test]
    fn binary_spice_raw_via_base64_parses_cleanly() {
        let mut raw_bytes = Vec::from(
            &b"Title: binary dc\nPlotname: DC transfer characteristic\nFlags: real\nNo. Variables: 2\nNo. Points: 3\nVariables:\n0 v(in) voltage\n1 v(out) voltage\nBinary:\n"[..],
        );
        for (vin, vout) in [(0.0f64, 0.0f64), (0.5, 0.48), (1.0, 0.96)] {
            raw_bytes.extend_from_slice(&vin.to_le_bytes());
            raw_bytes.extend_from_slice(&vout.to_le_bytes());
        }
        let b64 = encode_base64(&raw_bytes);
        let req = format!("===FORMAT===\nauto\n===ENCODING===\nbase64\n===DATA===\n{b64}");
        let json = run_request(req.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        assert!(json.contains(r#""format":"spice_raw""#), "{json}");
        assert!(json.contains(r#""numPoints":3"#), "{json}");
    }

    #[test]
    fn spice_raw_diff_query_detects_analog_drift() {
        let golden = "\
Title: golden ldo
Plotname: Transient Analysis
Flags: real
No. Variables: 2
No. Points: 3
Variables:
\t0\ttime\ttime
\t1\tv(out)\tvoltage
Values:
0\t0.000000e+00
\t1.800000e+00
1\t1.000000e-06
\t1.750000e+00
2\t2.000000e-06
\t1.800000e+00
";
        let revised = "\
Title: revised ldo
Plotname: Transient Analysis
Flags: real
No. Variables: 2
No. Points: 3
Variables:
\t0\ttime\ttime
\t1\tv(out)\tvoltage
Values:
0\t0.000000e+00
\t1.800000e+00
1\t1.000000e-06
\t1.680000e+00
2\t2.000000e-06
\t1.800000e+00
";
        let req = format!(
            "===FORMAT===\nspice_raw\n===SIGNAL===\nv(out)\n===DIFF_ABS_TOL===\n0.02\n===DIFF_REL_TOL===\n0.0\n===DATA===\n{revised}\n===REF_DATA===\n{golden}"
        );
        let json = run_request(req.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        assert!(json.contains(r#""pass":false"#), "{json}");
        assert!(json.contains(r#""totalMismatches":1"#), "{json}");
        assert!(json.contains(r#""referenceSamples":"#), "{json}");
    }

    #[test]
    fn complex_spice_raw_stats_omit_placeholder_mean_and_rms() {
        let ac = include_str!("../../wavequery/tests/fixtures/ac_ascii.raw");
        let payload = format!("===FORMAT===\nspice_raw\n===DATA===\n{ac}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        assert!(json.contains(r#""isComplex":true"#), "{json}");
        assert!(
            json.contains(r#""stats":{"min":1.0,"max":1.0,"peakToPeak":0.0}"#),
            "{json}"
        );
        for keys in stats_keys(&json) {
            assert_eq!(keys, ["min", "max", "peakToPeak"], "{json}");
        }
        assert!(!json.contains(r#""mean":"#), "{json}");
        assert!(!json.contains(r#""rms":"#), "{json}");
    }

    #[test]
    fn real_spice_raw_stats_keep_mean_and_rms() {
        let tran = include_str!("../../wavequery/tests/fixtures/tran_ascii.raw");
        let payload = format!("===FORMAT===\nspice_raw\n===DATA===\n{tran}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        let all_keys = stats_keys(&json);
        assert!(!all_keys.is_empty(), "{json}");
        for keys in all_keys {
            assert_eq!(keys, ["min", "max", "peakToPeak", "mean", "rms"], "{json}");
        }
    }

    #[test]
    fn vcd_signal_paths_carry_scopes_ranges_and_kinds() {
        let vcd = "\
$timescale 10 us $end
$scope module top $end
$var wire 1 & root [3] $end
$scope module mid $end
$var wire 1 ! clk $end
$var wire 1 ! clk_again $end
$var reg 8 # bus [7:0] $end
$var real 64 $ analog $end
$var realtime 64 % rt $end
$upscope $end
$upscope $end
$enddefinitions $end
$dumpvars
0! bx # r1.5 $ r0 % 1&
$end
#10 1! b00001111 # r2 $
";
        let payload = format!("===FORMAT===\nvcd\n===DATA===\n{vcd}");
        let json = run_request(payload.as_bytes());
        assert!(json.contains(r#""ok":true"#), "{json}");
        for expected in [
            r#""unit":"us""#,
            r#""label":"10us""#,
            r#"{"path":"top.mid.clk","kind":"wire","width":1,"aliasCount":1,"windowTransitions":2,"risingEdges":1,"fallingEdges":0,"valueAtEnd":"1"}"#,
            r#"{"path":"top.mid.analog","kind":"real","width":64,"windowTransitions":2,"valueAtEnd":"2"}"#,
            r#"{"path":"top.mid.clk","diffPath":"top.mid.clk","name":"clk","scope":"top.mid","kind":"wire","width":1,"isReal":false,"totalTransitions":2,"aliases":["top.mid.clk_again"]"#,
            r#"{"path":"top.mid.bus[7:0]","diffPath":"top.mid.bus[7:0]","name":"bus[7:0]","scope":"top.mid","kind":"reg","width":8,"isReal":false,"totalTransitions":2,"aliases":[],"#,
            r#"{"path":"top.mid.analog","diffPath":"top.mid.analog","name":"analog","scope":"top.mid","kind":"real","width":64,"isReal":true,"totalTransitions":2,"aliases":[],"#,
            r#"{"path":"top.mid.rt","diffPath":"top.mid.rt","name":"rt","scope":"top.mid","kind":"realtime","width":64,"isReal":true,"totalTransitions":1,"aliases":[],"#,
            r#"{"path":"top.root[3]","diffPath":"top.root[3]","name":"root[3]","scope":"top","kind":"wire","width":1,"isReal":false,"totalTransitions":1,"aliases":[],"#,
        ] {
            assert!(json.contains(expected), "missing {expected}\n{json}");
        }
    }

    #[test]
    fn vcd_window_events_count_each_physical_signal_once() {
        // Nine changes: five on clk, two on data and two on analog. The alias
        // `clk_alias` is the same signal as `clk` and adds none.
        let vcd = "\
$scope module top $end
$var wire 1 ! clk $end
$var wire 1 ! clk_alias $end
$var reg 8 # data [7:0] $end
$var real 64 $ analog $end
$upscope $end
$enddefinitions $end
$dumpvars
0! b0 # r0 $
$end
#1 1!
#2 0! b1 #
#3 1!
#4 0! r1.5 $
#6
";
        let query =
            |t_start: Option<u64>, t_end: Option<u64>, max_events: usize| -> serde_json::Value {
                let mut payload = String::from("===FORMAT===\nvcd\n");
                for (key, bound) in [("T_START", t_start), ("T_END", t_end)] {
                    if let Some(bound) = bound {
                        payload.push_str(&format!("==={key}===\n{bound}\n"));
                    }
                }
                payload.push_str(&format!(
                    "===MAX_EVENTS===\n{max_events}\n===DATA===\n{vcd}"
                ));
                serde_json::from_str(&run_request(payload.as_bytes())).unwrap()
            };
        for (t_start, t_end, max_events, count, truncated) in [
            (None, None, 10, 9, false),
            (None, None, 9, 9, false),
            (None, None, 8, 8, true),
            (None, None, 1, 1, true),
            (Some(1), Some(3), 5, 4, false),
            (Some(1), Some(3), 4, 4, false),
            (Some(1), Some(3), 3, 3, true),
            (Some(2), Some(2), 1, 1, true),
            (Some(0), Some(0), 2, 2, true),
            (Some(5), None, 1, 0, false),
            (Some(4), Some(2), 9, 2, false),
        ] {
            let json = query(t_start, t_end, max_events);
            let case = format!("{t_start:?}..{t_end:?} with max_events={max_events}");
            assert_eq!(
                json["windowEvents"],
                serde_json::json!({"count": count, "truncated": truncated}),
                "{case}"
            );
            assert_eq!(json["agentSummary"]["windowEventCount"], count, "{case}");
            assert_eq!(json["agentSummary"]["windowTruncated"], truncated, "{case}");
        }

        let json = query(None, None, 9);
        let rows: Vec<(&str, u64, u64)> = json["agentSummary"]["signals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["path"].as_str().unwrap(),
                    row["aliasCount"].as_u64().unwrap_or(0),
                    row["windowTransitions"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("top.clk", 1, 5),
                ("top.data[7:0]", 0, 2),
                ("top.analog", 0, 2)
            ]
        );
    }

    #[test]
    fn numbers_that_are_not_finite_are_null() {
        let rawfile = |title: &str, vout: &str| {
            format!(
                "Title: {title}\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n0\t0.000000e+00\n\t{vout}\n1\t1.000000e-06\n\t{vout}\n"
            )
        };
        let payload = format!(
            "===FORMAT===\nspice_raw\n===THRESHOLD===\n0\n===DATA===\n{}\n===REF_DATA===\n{}",
            rawfile("big", "1.000000e+308"),
            rawfile("negative", "-1.000000e+308")
        );
        let json = run_request(payload.as_bytes());
        assert!(
            json.contains(r#""maxAbsError":null,"maxRelError":2.0"#),
            "{json}"
        );
    }

    #[test]
    fn responses_list_their_members_in_a_fixed_order() {
        let vcd = run_request(
            b"===FORMAT===\nvcd\n===DATA===\n$scope module top $end\n$var wire 1 ! a $end\n$upscope $end\n$enddefinitions $end\n0!\n#5 1!\n",
        );
        assert_eq!(
            outer_keys(&vcd).join(" "),
            "ok format date version timescale endTime windowStart windowEnd maxEvents scopeCount declarationCount windowEvents tokenMetrics agentSummary scopes signals diff",
            "{vcd}"
        );

        let tran = include_str!("../../wavequery/tests/fixtures/tran_ascii.raw");
        let real = run_request(format!("===FORMAT===\nspice_raw\n===DATA===\n{tran}").as_bytes());
        assert_eq!(
            outer_keys(&real).join(" "),
            "ok format isComplex plotIndex title date plotname numPoints scale windowStart windowEnd focusSignal maxEvents plots tokenMetrics agentSummary measurements signals diff",
            "{real}"
        );

        let ac = include_str!("../../wavequery/tests/fixtures/ac_ascii.raw");
        let complex = run_request(format!("===FORMAT===\nspice_raw\n===DATA===\n{ac}").as_bytes());
        assert_eq!(
            outer_keys(&complex).join(" "),
            "ok format isComplex plotIndex title date plotname numPoints scale windowStart windowEnd focusSignal plots tokenMetrics agentSummary measurements signals diff",
            "{complex}"
        );
    }

    fn outer_keys(json: &str) -> Vec<String> {
        let mut keys = Vec::new();
        let mut depth = 0usize;
        let mut chars = json.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' | '[' => depth += 1,
                '}' | ']' => depth -= 1,
                '"' => {
                    let mut text = String::new();
                    loop {
                        match chars.next() {
                            Some('\\') => {
                                chars.next();
                            }
                            Some('"') => break,
                            Some(c) => text.push(c),
                            None => break,
                        }
                    }
                    if depth == 1 && chars.peek() == Some(&':') {
                        keys.push(text);
                    }
                }
                _ => {}
            }
        }
        keys
    }

    fn stats_keys(json: &str) -> Vec<Vec<&str>> {
        json.match_indices("\"stats\":{")
            .map(|(at, needle)| {
                let open = at + needle.len();
                let close = open + json[open..].find('}').expect("unterminated stats");
                json[open..close]
                    .split(',')
                    .map(|field| field.split(':').next().unwrap_or("").trim_matches('"'))
                    .collect()
            })
            .collect()
    }

    fn encode_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(char::from(TABLE[usize::from(b0 >> 2)]));
            out.push(char::from(
                TABLE[usize::from(((b0 & 0x03) << 4) | (b1 >> 4))],
            ));
            if chunk.len() > 1 {
                out.push(char::from(
                    TABLE[usize::from(((b1 & 0x0f) << 2) | (b2 >> 6))],
                ));
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(char::from(TABLE[usize::from(b2 & 0x3f)]));
            } else {
                out.push('=');
            }
        }
        out
    }
}
