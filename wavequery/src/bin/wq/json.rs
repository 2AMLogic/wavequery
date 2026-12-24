//! How a query is written as JSON. Every document is one line in a fixed
//! field order: the format and the file, the request, then the result.

use serde::ser::{SerializeMap, SerializeStruct, Serializer};
use serde::Serialize;
use wavequery::model::{Logic, TimeUnit, Timescale, Value};
use wavequery::spice_raw::{Complex, Plot, Signal};

/// A sample or a result. A finite number is a JSON number in its shortest
/// round-trip form. JSON cannot write anything else, so a value that is not
/// finite is its name as a string: `NaN`, `Infinity` or `-Infinity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Number(pub f64);

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.is_finite() {
            serializer.serialize_f64(self.0)
        } else {
            serializer.serialize_str(if self.0.is_nan() {
                "NaN"
            } else if self.0 > 0.0 {
                "Infinity"
            } else {
                "-Infinity"
            })
        }
    }
}

/// One value of a row: a four-state logic value as `0`, `1`, `x` and `z`
/// digits at the declared width, a real number, or a complex sample as its
/// `re` and `im` parts.
#[derive(Clone, Copy, Debug)]
pub enum Sample<'a> {
    Logic(&'a Value),
    Real(f64),
    Complex(Complex),
}

impl Serialize for Sample<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Logic(Value::Scalar(logic)) => serializer.serialize_str(match logic {
                Logic::Zero => "0",
                Logic::One => "1",
                Logic::X => "x",
                Logic::Z => "z",
            }),
            Self::Logic(Value::Vector(bits)) => serializer.collect_str(bits),
            Self::Logic(Value::Real(real)) => Number(*real).serialize(serializer),
            Self::Real(real) => Number(real).serialize(serializer),
            Self::Complex(sample) => {
                let mut parts = serializer.serialize_struct("Complex", 2)?;
                parts.serialize_field("re", &Number(sample.re))?;
                parts.serialize_field("im", &Number(sample.im))?;
                parts.end()
            }
        }
    }
}

/// Where a row sits on its axis: an integer tick for VCD, the scale of the
/// plot for a rawfile.
#[derive(Clone, Copy, Debug)]
pub enum Coordinate {
    Tick(u64),
    Decimal { at: f64, places: usize },
    Real(f64),
    Complex(Complex),
}

impl Serialize for Coordinate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Tick(tick) => serializer.serialize_u64(tick),
            Self::Decimal { at, places } => {
                let text = format!("{at:.places$}");
                serde_json::value::RawValue::from_string(text)
                    .expect("finite decimal coordinate")
                    .serialize(serializer)
            }
            Self::Real(real) => Number(real).serialize(serializer),
            Self::Complex(sample) => Sample::Complex(sample).serialize(serializer),
        }
    }
}

impl Sample<'_> {
    /// The real part: the whole of a real sample.
    pub fn re(self) -> f64 {
        match self {
            Self::Real(real) => real,
            Self::Logic(Value::Real(real)) => *real,
            Self::Complex(sample) => sample.re,
            Self::Logic(_) => f64::NAN,
        }
    }

    /// The sample as a coordinate on the axis it scales.
    pub fn coordinate(self) -> Option<Coordinate> {
        match self {
            Self::Real(real) => Some(Coordinate::Real(real)),
            Self::Complex(sample) => Some(Coordinate::Complex(sample)),
            Self::Logic(_) => None,
        }
    }
}

/// Sample `index` of a rawfile variable, as it is stored.
pub fn sample(signal: Signal<'_>, index: usize) -> Option<Sample<'static>> {
    match signal {
        Signal::Real(values) => values.get(index).map(|&real| Sample::Real(real)),
        Signal::Complex(values) => values.get(index).copied().map(Sample::Complex),
    }
}

/// The format, the file and what gives its coordinates meaning: the
/// timescale of a VCD, the selected plot and its scale of a rawfile.
pub enum Context<'a> {
    Vcd {
        file: &'a str,
        timescale: Option<Timescale>,
    },
    Raw {
        file: &'a str,
        index: usize,
        plot: &'a Plot,
    },
}

#[derive(Serialize)]
struct TimescaleOut {
    magnitude: u8,
    unit: &'static str,
}

#[derive(Serialize)]
struct PlotOut<'a> {
    index: usize,
    plotname: &'a str,
}

#[derive(Serialize)]
struct ScaleOut<'a> {
    name: &'a str,
    kind: &'a str,
}

impl Serialize for Context<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        match *self {
            Self::Vcd { file, timescale } => {
                map.serialize_entry("format", "vcd")?;
                map.serialize_entry("file", file)?;
                let timescale = timescale.map(|scale| TimescaleOut {
                    magnitude: scale.magnitude,
                    unit: unit(scale.unit),
                });
                map.serialize_entry("timescale", &timescale)?;
            }
            Self::Raw { file, index, plot } => {
                map.serialize_entry("format", "raw")?;
                map.serialize_entry("file", file)?;
                map.serialize_entry(
                    "plot",
                    &PlotOut {
                        index,
                        plotname: plot.plotname(),
                    },
                )?;
                let first = plot.variables().first();
                map.serialize_entry(
                    "scale",
                    &ScaleOut {
                        name: first.map_or("", |variable| variable.name()),
                        kind: first.map_or("", |variable| variable.kind()),
                    },
                )?;
            }
        }
        map.end()
    }
}

fn unit(unit: TimeUnit) -> &'static str {
    match unit {
        TimeUnit::S => "s",
        TimeUnit::Ms => "ms",
        TimeUnit::Us => "us",
        TimeUnit::Ns => "ns",
        TimeUnit::Ps => "ps",
        TimeUnit::Fs => "fs",
    }
}
