//! Fixtures shared by the integration tests: the synthetic VCD corpus and
//! builders for scratch waveform files.

#![allow(dead_code)]

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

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
