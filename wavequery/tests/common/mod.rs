//! Fixtures shared by the integration tests: the synthetic VCD corpus,
//! builders for scratch waveform files and a minimal FST writer.

#![allow(dead_code)]

pub mod fst_writer;

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Returns the path to a committed test fixture.
pub fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// Checks a computed JSON number with a relative tolerance of 1e-12.
pub fn close(actual: &serde_json::Value, expected: f64) {
    let actual = actual.as_f64().expect("a number");
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(f64::MIN_POSITIVE),
        "{actual:e} is not {expected:e}"
    );
}

// After reset, valid stays asserted. Ready alternates on falling edges.
// Each accepted transfer increments the bus and steps the analog monitor.
pub fn counter_trace(half_cycles: u32) -> String {
    let mut input = String::from(
        "$date Tuesday noon $end\n$version synthetic bench $end\n$timescale 10 ps $end\n\
         $scope module top $end\n\
         $var wire 1 ! clk $end\n$var reg 1 \" ready $end\n\
         $var logic 8 # count [7:0] $end\n$var real 64 $ monitor $end\n\
         $var reg 1 % valid $end\n$var wire 1 & rst_n $end\n\
         $scope task sink $end\n$var wire 1 ! clk_in $end\n\
         $var wire 8 # data [0:7] $end\n$var real 64 $ sensed $end\n\
         $upscope $end\n$upscope $end\n$enddefinitions $end\n\
         $dumpvars\nx! z\" bx # r-1.25e1 $ 0% x&\n$end\n\
         #1 z&\n#2 0& b0 # 0!\n#4 1& 1% 1\"\n",
    );
    let mut count = 0u8;
    let mut ready = true;
    for edge in 1..=half_cycles {
        writeln!(input, "#{}", 5 * u64::from(edge)).unwrap();
        if edge % 2 == 0 {
            ready = !ready;
            writeln!(input, "{}\" 0!", u8::from(ready)).unwrap();
        } else {
            if ready {
                count = count.wrapping_add(1);
                writeln!(input, "r{} $ b{count:b} #", f64::from(count) / 4.0).unwrap();
            }
            input.push_str("1!\n");
        }
    }
    input
}

/// `wq` run with `args`: its exit status and the one JSON document it
/// printed, on stdout or, for a failure, on stderr.
pub fn wq(args: &[&str]) -> (i32, serde_json::Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_wq"))
        .args(args)
        .output()
        .expect("wq runs");
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).into_owned()
    } else {
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    (
        output.status.code().expect("wq exits with a status"),
        serde_json::from_str(text.trim_end()).expect("one JSON document"),
    )
}

static SCRATCH_SERIAL: AtomicUsize = AtomicUsize::new(0);

/// A file under the system temporary directory, removed when dropped.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn write(name: &str, contents: impl AsRef<[u8]>) -> Self {
        let serial = SCRATCH_SERIAL.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("wavequery-{}-{serial}-{name}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The path as it is spelled on a command line.
    pub fn arg(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One sample of a synthetic rawfile.
#[derive(Clone, Copy, Debug)]
pub enum Sample {
    Real(f64),
    Complex(f64, f64),
}

/// A rawfile holding one plot, in the layout ngspice writes: an ASCII header
/// and an ASCII (`Values:`) or binary (`Binary:`) payload. `points` holds the
/// samples of every variable at one point.
pub fn raw_file(
    plotname: &str,
    variables: &[(&str, &str)],
    points: &[Vec<Sample>],
    binary: bool,
) -> Vec<u8> {
    let complex = points
        .iter()
        .flatten()
        .any(|sample| matches!(sample, Sample::Complex(..)));
    let mut out = format!(
        "Title: synthetic\nDate: Tue Dec 15 23:39:00  2026\nPlotname: {plotname}\nFlags: {}\n\
         No. Variables: {}\nNo. Points: {}\nVariables:\n",
        if complex { "complex" } else { "real" },
        variables.len(),
        points.len()
    );
    for (index, (name, kind)) in variables.iter().enumerate() {
        let _ = writeln!(out, "\t{index}\t{name}\t{kind}");
    }
    if binary {
        out.push_str("Binary:\n");
        let mut bytes = out.into_bytes();
        for point in points {
            for sample in point {
                let [re, im] = match *sample {
                    Sample::Real(re) => [re, 0.0],
                    Sample::Complex(re, im) => [re, im],
                };
                bytes.extend_from_slice(&re.to_le_bytes());
                if complex {
                    bytes.extend_from_slice(&im.to_le_bytes());
                }
            }
        }
        bytes
    } else {
        out.push_str("Values:\n");
        for (index, point) in points.iter().enumerate() {
            for (variable, sample) in point.iter().enumerate() {
                let text = match *sample {
                    Sample::Real(re) => format!("{re}"),
                    Sample::Complex(re, im) => format!("{re},{im}"),
                };
                if variable == 0 {
                    let _ = writeln!(out, "{index}\t\t{text}");
                } else {
                    let _ = writeln!(out, "\t{text}");
                }
            }
        }
        out.into_bytes()
    }
}

/// The VCD documents the FST differential test converts and compares: the
/// constructs of the reader's own corpus, by name.
pub fn vcd_corpus() -> Vec<(&'static str, String)> {
    vec![
        ("counter", counter_trace(4)),
        ("counter_one_cycle", counter_trace(1)),
        (
            "no_header",
            "$var wire 1 ! a $end $enddefinitions $end 0! #6 1!".to_owned(),
        ),
        (
            "reopened_scopes",
            "$scope module tb $end
             $scope module dut $end $var wire 1 ! a $end $upscope $end
             $upscope $end
             $scope module other $end
             $scope module dut $end $var wire 1 ? c $end $upscope $end
             $upscope $end
             $scope module tb $end
             $scope module dut $end $var wire 1 % b $end $upscope $end
             $upscope $end
             $enddefinitions $end
             0! 1? 1%"
                .to_owned(),
        ),
        (
            "paths",
            "$scope module a $end $scope module b.c $end $var wire 8 # bus [7:0] $end \
             $var wire 1 ! bit [3] $end $upscope $end $var real 64 $ \\x[1].y $end \
             $upscope $end $var wire 1 ? root $end $enddefinitions $end \
             b01010101 # 1! r2.5 $ 0?"
                .to_owned(),
        ),
        (
            "dotted_names",
            "$scope module top $end $var wire 1 ! sub.clk $end $scope module sub $end \
             $var wire 1 c clk $end $var wire 8 d bus[7:0] $end \
             $var integer 32 e ram[2] [31:0] $end $upscope $end $upscope $end \
             $enddefinitions $end 0! 1c b1010 d b0 e"
                .to_owned(),
        ),
        (
            "vector_extension",
            "$var wire 9 ! bus[8:0] $end $enddefinitions $end\n\
             #1 b0 ! #2 bx ! #3 bZ ! #4 b10 ! #4 bX01 ! #5 bz1010 !"
                .to_owned(),
        ),
        (
            "all_var_types",
            "$timescale 100 ns $end
             $var event 1 a e $end $var integer 32 b i [31:0] $end $var parameter 8 c p $end \
             $var real 64 d r $end $var reg 4 f reg $end $var supply0 1 g s0 $end \
             $var supply1 1 h s1 $end $var time 64 t t $end $var tri 1 j tri $end \
             $var triand 1 k ta $end $var trior 1 l to $end $var trireg 1 m tr $end \
             $var tri0 1 n t0 $end $var tri1 1 o t1 $end $var wand 1 p wand $end \
             $var wire 2 q w $end $var wor 1 s wor $end $var realtime 64 u rt $end \
             $var logic 3 v logic $end $enddefinitions $end
             #0 1a b0 b r1.5 d b0000 f 0g 1h b0 t 1j 0k 1l 0m 1n 0o 0p b00 q 0s r2.25 u b01z v
             #7 xj b01 q b0001 f r-0.5 u bz01 v r3 d"
                .to_owned(),
        ),
        (
            "scope_kinds",
            "$comment ignored $end
             $scope function f $end $scope begin b $end $scope fork p $end
             $var integer 32 !c ram[2] [31:0] $end
             $var parameter 8 !b value[-4:3] $end
             $var event 1 !! \\pulse[7].a $end
             $upscope $end $upscope $end $upscope $end $enddefinitions $end
             $dumpvars b1 !c b01 !b X!! $end
             #1 0!! b1010 !b b1 !c"
                .to_owned(),
        ),
        (
            "same_tick_writes",
            "$scope module m $end $var wire 1 ! a $end $var wire 1 ? b $end $upscope $end \
             $enddefinitions $end 0! #5 1? 1! 0! #5 1! #6 1?"
                .to_owned(),
        ),
        (
            "reals",
            "$var real 64 $ v $end $enddefinitions $end r0 $ #1 r0.9 $ #2 r1.2 $ #3 r1.2 $ \
             #4 r-1e-3 $ #5 r1e10 $ #6 rnan $ #7 rinf $ #8 r-inf $ #9 r0.1 $"
                .to_owned(),
        ),
        (
            "large_ticks",
            "$var wire 1 ! q $end $enddefinitions $end #9007199254740992 0! \
             #9007199254740993 1! #18446744073709551615 0!"
                .to_owned(),
        ),
        (
            "timescales",
            "$timescale 1 s $end $var wire 1 ! a $end $enddefinitions $end #3 1!".to_owned(),
        ),
        (
            "timescale_100fs",
            "$timescale 100fs $end $var wire 1 ! a $end $enddefinitions $end #3 1!".to_owned(),
        ),
        (
            "wide",
            format!(
                "$var wire {} ! wide $end $enddefinitions $end bZ1 ! #1 b1 !",
                1 << 16
            ),
        ),
        (
            "changes_before_first_time",
            "$var wire 1 ! a $end $enddefinitions $end $dumpvars 1! $end #4 0! $dumpvars x! $end"
                .to_owned(),
        ),
        (
            "late_values",
            "$scope module m $end $var wire 1 ! busy $end $var wire 1 ? late $end \
             $upscope $end $enddefinitions $end 0! 0?\n#5 1!\n#5 1?\n"
                .to_owned(),
        ),
        ("many_changes", {
            let mut text = String::from(
                "$var reg 32 ! cnt [31:0] $end $var wire 1 \" clk $end $var real 64 # v $end \
                     $enddefinitions $end #0 $dumpvars b0 ! 0\" r0.0 # $end",
            );
            for i in 1..3000u32 {
                text.push_str(&format!(
                    "\n#{i} b{:032b} ! {}\" r{} #",
                    i.wrapping_mul(7919),
                    if i % 2 == 0 { "0" } else { "1" },
                    f64::from(i) * 0.5
                ));
            }
            text
        }),
    ]
}

/// The VCD with one directive and one change a line: `vcd2fst` reads only
/// the last change of a line and drops declarations that share one. The
/// trace is unchanged.
pub fn one_change_per_line(vcd: &str) -> String {
    /// Header directives, which end at their `$end`.
    const HEADERS: [&str; 8] = [
        "$date",
        "$version",
        "$timescale",
        "$scope",
        "$upscope",
        "$var",
        "$comment",
        "$enddefinitions",
    ];
    let mut out = String::new();
    let mut tokens = vcd.split_whitespace().peekable();
    let mut directive: Vec<&str> = Vec::new();
    while let Some(token) = tokens.next() {
        if !directive.is_empty() {
            // The identifier of a `$var` may itself be spelled `$end`.
            let is_identifier = directive[0] == "$var" && directive.len() == 3;
            directive.push(token);
            if token == "$end" && !is_identifier {
                out.push_str(&directive.join(" "));
                out.push('\n');
                directive.clear();
            }
        } else if HEADERS.contains(&token) {
            directive.push(token);
        } else if token.starts_with(['b', 'B', 'r', 'R']) && tokens.peek().is_some() {
            out.push_str(token);
            out.push(' ');
            out.push_str(tokens.next().unwrap());
            out.push('\n');
        } else {
            out.push_str(token);
            out.push('\n');
        }
    }
    out
}

/// A VCD whose `$dumpoff` and `$dumpall` blocks carry changes: the VCD
/// reader skips them and an FST writer keeps them.
pub fn dump_blocks_vcd() -> String {
    "$scope module m $end $var wire 2 ! bus $end $upscope $end $enddefinitions $end\n\
     #0 $dumpvars b01 ! $end\n\
     #1 $dumpall b10 ! $end\n\
     #2 $dumpoff bX ! $end\n\
     #3 $dumpon b11 ! $end"
        .to_owned()
}

/// A VCD whose value changes repeat, so that each signal's record in an FST
/// file is worth compressing.
pub fn repeating_vcd() -> String {
    let mut out = String::from(
        "$timescale 1ns $end $scope module top $end\n\
         $var wire 1 ! clk $end $var wire 16 \" bus $end\n\
         $upscope $end $enddefinitions $end\n",
    );
    for tick in 0..200u32 {
        let bus = 0x1234u32.wrapping_mul(tick % 7) & 0xffff;
        out += &format!("#{}\n{}!\nb{bus:016b} \"\n", tick * 5, tick % 2);
    }
    out
}

/// Splits JSON text into its numbers and everything else, each number
/// replaced by `#` in the latter. Digits inside strings stay in the text.
fn split_numbers(text: &str) -> (String, Vec<f64>) {
    let (mut rest, mut numbers, mut number) = (String::new(), Vec::new(), String::new());
    let (mut in_string, mut escaped) = (false, false);
    for c in text.chars().map(Some).chain([None]) {
        if let Some(c) = c {
            let starts = c == '-' || c.is_ascii_digit();
            let continues = !number.is_empty() && matches!(c, '.' | 'e' | 'E' | '+');
            if !in_string && (starts || continues) {
                number.push(c);
                continue;
            }
        }
        if !number.is_empty() {
            numbers.push(number.parse().expect("a JSON number"));
            number.clear();
            rest.push('#');
        }
        let Some(c) = c else { break };
        if escaped {
            escaped = false;
        } else if in_string && c == '\\' {
            escaped = true;
        } else if c == '"' {
            in_string = !in_string;
        }
        rest.push(c);
    }
    (rest, numbers)
}

/// Asserts that two JSON texts have the same fields in the same order with
/// the same values, numbers agreeing to `1e-12` (relative, or absolute
/// below 1). For documents holding the results of `ln`, `exp` and the like,
/// whose last bits differ between the platform math libraries.
#[allow(dead_code)]
pub fn assert_json_text_close(actual: &str, expected: &str) {
    let (actual_rest, actual_numbers) = split_numbers(actual);
    let (expected_rest, expected_numbers) = split_numbers(expected);
    assert_eq!(actual_rest, expected_rest, "{actual}");
    assert_eq!(actual_numbers.len(), expected_numbers.len(), "{actual}");
    for (a, e) in actual_numbers.iter().zip(&expected_numbers) {
        let scale = a.abs().max(e.abs()).max(1.0);
        assert!((a - e).abs() <= 1e-12 * scale, "{a} vs {e} in {actual}");
    }
}
