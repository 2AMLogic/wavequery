//! Reader for SPICE rawfiles (`.raw`): the plot format ngspice writes for
//! `.tran`, `.dc` and `.ac` analyses, among others.
//!
//! Format source: the ngspice-47 user manual, a permitted source per
//! `CONTRIBUTING.md` — §14.6.2.1 *Rawfile* (an ASCII header followed by the
//! data as ASCII or binary, with every analysis of a run saved
//! consecutively), §13.5.108 *Write: Write data to a file (Spice3f5 format)*
//! (`filetype`, `appendwrite`, the `dims=` variable flag) and §12.13 *Server
//! mode option -s* (a worked header and ASCII data block). What they leave
//! open was fixed against the output of ngspice-47, which is also what the
//! fixtures under `tests/fixtures/` are:
//!
//! - The header is a run of `Key: Value` lines — `Title:`, `Date:`,
//!   `Command:`, `Plotname:`, `Flags:`, `No. Variables:`, `No. Points:` —
//!   then `Variables:` and one line per variable holding its index, name,
//!   unit kind and any further `key=value` fields (`grid=`, `dims=`).
//!   Lines with other keys are ignored.
//! - `Flags:` says `real` or `complex`. Other tokens are kept and otherwise
//!   ignored: the payload size follows from the counts, so `padded` or
//!   `unpadded` changes nothing.
//! - `Values:` opens an ASCII payload. A point starts with a line holding
//!   its index and the first variable, followed by one line per further
//!   variable. A complex value is written `re,im`.
//! - `Binary:` opens a payload of little-endian IEEE-754 `f64` with nothing
//!   before or after it: for each point, every variable as one number, or
//!   as a `re`, `im` pair in a complex plot. The next plot follows at once,
//!   or after whitespace; any other byte where a plot should start is an
//!   error.
//! - ngspice never sets the imaginary part of `frequency` in an AC plot. It
//!   holds arbitrary bits, which are returned as written.
//!
//! The ngspice source was not read.

use std::fmt;
use std::path::Path;

/// A complex sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Complex {
    /// The real part.
    pub re: f64,
    /// The imaginary part.
    pub im: f64,
}

impl Complex {
    /// A sample with real part `re` and imaginary part `im`.
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
}

/// One variable of a plot: a named column of samples.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    name: String,
    kind: String,
    extra: Vec<String>,
}

impl Variable {
    /// The name as the simulator wrote it, for example `v(out)` or `i(v1)`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The unit kind from the header, for example `time`, `voltage`,
    /// `current` or `frequency`.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The further `key=value` fields of the header line, such as `grid=`
    /// or `dims=`.
    pub fn extra(&self) -> &[String] {
        &self.extra
    }
}

/// The samples of one variable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal<'a> {
    /// Samples of a plot flagged `real`.
    Real(&'a [f64]),
    /// Samples of a plot flagged `complex`.
    Complex(&'a [Complex]),
}

impl<'a> Signal<'a> {
    /// The number of samples: one per point of the plot.
    pub fn len(&self) -> usize {
        match self {
            Self::Real(values) => values.len(),
            Self::Complex(values) => values.len(),
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the samples are complex.
    pub fn is_complex(&self) -> bool {
        matches!(self, Self::Complex(_))
    }

    /// The samples of a real plot, or `None` for a complex plot.
    pub fn as_real(&self) -> Option<&'a [f64]> {
        match self {
            Self::Real(values) => Some(values),
            Self::Complex(_) => None,
        }
    }

    /// The samples of a complex plot, or `None` for a real plot.
    pub fn as_complex(&self) -> Option<&'a [Complex]> {
        match self {
            Self::Real(_) => None,
            Self::Complex(values) => Some(values),
        }
    }

    /// The sample at `index`, or `None` past the end. The imaginary part of
    /// a real sample is zero.
    pub fn get(&self, index: usize) -> Option<Complex> {
        match self {
            Self::Real(values) => values.get(index).map(|re| Complex::new(*re, 0.0)),
            Self::Complex(values) => values.get(index).copied(),
        }
    }
}

pub(crate) enum SignalLookupError {
    Unknown,
    Ambiguous,
}

/// One analysis of a rawfile: its header, its variables and their samples.
#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    title: String,
    date: Option<String>,
    plotname: String,
    flags: Vec<String>,
    variables: Vec<Variable>,
    values: Values,
}

impl Plot {
    /// The `Title:` header: the netlist's title line.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The `Date:` header, when the file carries one.
    pub fn date(&self) -> Option<&str> {
        self.date.as_deref()
    }

    /// The `Plotname:` header, for example `Transient Analysis`.
    pub fn plotname(&self) -> &str {
        &self.plotname
    }

    /// The tokens of the `Flags:` header, as written.
    pub fn flags(&self) -> &[String] {
        &self.flags
    }

    /// Whether the samples are complex.
    pub fn is_complex(&self) -> bool {
        self.values.is_complex()
    }

    /// The `No. Points:` header, which is the length of every signal.
    pub fn num_points(&self) -> usize {
        self.values.num_points()
    }

    /// The variables in header order.
    pub fn variables(&self) -> &[Variable] {
        &self.variables
    }

    /// The variable called `name`.
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.iter().find(|variable| variable.name == name)
    }

    /// The samples of the variable called `name`.
    pub fn signal(&self, name: &str) -> Option<Signal<'_>> {
        let index = self
            .variables
            .iter()
            .position(|variable| variable.name == name)?;
        self.signal_at(index)
    }

    pub(crate) fn unique_signal(&self, name: &str) -> Result<Signal<'_>, SignalLookupError> {
        let mut matches = self
            .variables
            .iter()
            .enumerate()
            .filter(|(_, variable)| variable.name == name);
        let (index, _) = matches.next().ok_or(SignalLookupError::Unknown)?;
        if matches.next().is_some() {
            return Err(SignalLookupError::Ambiguous);
        }
        self.signal_at(index).ok_or(SignalLookupError::Unknown)
    }

    /// The samples of the variable at `index` of [`Plot::variables`].
    pub fn signal_at(&self, index: usize) -> Option<Signal<'_>> {
        self.values.column(index)
    }

    /// The samples of the first variable: the scale the others are plotted
    /// against, such as `time`, `frequency` or the swept source. A parsed
    /// plot always has a first variable.
    pub fn scale(&self) -> Signal<'_> {
        self.values.column(0).unwrap_or(Signal::Real(&[]))
    }
}

/// The samples of a plot: one column per variable, in header order.
#[derive(Clone, Debug, PartialEq)]
enum Values {
    Real(Vec<Vec<f64>>),
    Complex(Vec<Vec<Complex>>),
}

impl Values {
    fn empty(kind: SampleKind, num_variables: usize) -> Self {
        match kind {
            SampleKind::Real => Self::Real((0..num_variables).map(|_| Vec::new()).collect()),
            SampleKind::Complex => Self::Complex((0..num_variables).map(|_| Vec::new()).collect()),
        }
    }

    fn push(&mut self, variable: usize, value: Complex) {
        match self {
            Self::Real(columns) => columns[variable].push(value.re),
            Self::Complex(columns) => columns[variable].push(value),
        }
    }

    fn is_complex(&self) -> bool {
        matches!(self, Self::Complex(_))
    }

    fn num_points(&self) -> usize {
        match self {
            Self::Real(columns) => columns.first().map_or(0, Vec::len),
            Self::Complex(columns) => columns.first().map_or(0, Vec::len),
        }
    }

    fn column(&self, index: usize) -> Option<Signal<'_>> {
        match self {
            Self::Real(columns) => columns.get(index).map(|values| Signal::Real(values)),
            Self::Complex(columns) => columns.get(index).map(|values| Signal::Complex(values)),
        }
    }
}

/// Every plot of a rawfile, in file order.
#[derive(Clone, Debug, PartialEq)]
pub struct RawFile {
    plots: Vec<Plot>,
}

impl RawFile {
    /// Parses every plot in the rawfile held in `bytes`.
    ///
    /// Nothing is allocated from the header's counts before the bytes that
    /// back them are in the input, and no input makes this panic.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut plots = Vec::new();
        let mut at = skip_padding(bytes, 0);
        while at < bytes.len() {
            let (plot, next) = parse_plot(bytes, at)?;
            plots.push(plot);
            at = skip_padding(bytes, next);
        }
        if plots.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Self { plots })
    }

    /// Reads the file at `path` and parses every plot in it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::parse(&std::fs::read(path)?)
    }

    /// Every plot, in file order.
    pub fn plots(&self) -> &[Plot] {
        &self.plots
    }

    /// The plot at `index` in file order.
    pub fn plot(&self, index: usize) -> Option<&Plot> {
        self.plots.get(index)
    }

    /// The first plot whose `Plotname:` is `plotname`.
    pub fn plot_named(&self, plotname: &str) -> Option<&Plot> {
        self.plots.iter().find(|plot| plot.plotname == plotname)
    }

    /// Every plot whose `Plotname:` is `plotname`, in file order.
    pub fn plots_named<'a>(&'a self, plotname: &'a str) -> impl Iterator<Item = &'a Plot> + 'a {
        self.plots
            .iter()
            .filter(move |plot| plot.plotname == plotname)
    }

    /// Every plot, in file order, consuming the file.
    pub fn into_plots(self) -> Vec<Plot> {
        self.plots
    }
}

/// Why a rawfile could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be read.
    Io(std::io::Error),
    /// The input holds no plot: it is empty or whitespace only.
    Empty,
    /// The plot header starting at `offset` lacks a line it needs. A plot
    /// that does not start with `Title:` is reported the same way, so this
    /// also covers stray data between or after plots.
    MissingHeader {
        /// Byte offset of the plot the header belongs to.
        offset: usize,
        /// The header line that is lacking, with its colon.
        key: &'static str,
    },
    /// The line at `offset` is not in the form the format requires where it
    /// sits: a header, variable or data line, or a `Flags:` or count that
    /// makes no sense.
    MalformedLine {
        /// Byte offset of the line.
        offset: usize,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A plot declares more than the input holds: `expected` values or
    /// variable lines against the `found` that follow `offset`.
    Truncated {
        /// Byte offset where the lacking data would start.
        offset: usize,
        /// How many the header declares.
        expected: usize,
        /// How many the input holds.
        found: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot read rawfile: {error}"),
            Self::Empty => write!(f, "rawfile holds no plot"),
            Self::MissingHeader { offset, key } => {
                write!(f, "byte {offset}: plot header lacks `{key}`")
            }
            Self::MalformedLine { offset, reason } => write!(f, "byte {offset}: {reason}"),
            Self::Truncated {
                offset,
                expected,
                found,
            } => write!(
                f,
                "byte {offset}: the plot declares {expected} but the input holds {found}"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    Real,
    Complex,
}

impl SampleKind {
    /// The bytes one sample takes in a binary payload.
    fn width(self) -> usize {
        match self {
            Self::Real => 8,
            Self::Complex => 16,
        }
    }
}

/// The value of one header line and the offset of its first byte.
#[derive(Clone, Copy)]
struct Field<'a> {
    value: &'a str,
    offset: usize,
}

struct Header<'a> {
    title: Field<'a>,
    date: Option<Field<'a>>,
    plotname: Option<Field<'a>>,
    flags: Option<Field<'a>>,
    num_variables: Option<Field<'a>>,
    num_points: Option<Field<'a>>,
    /// Offset just past the `Variables:` line.
    at: usize,
}

fn parse_plot(bytes: &[u8], start: usize) -> Result<(Plot, usize), Error> {
    let header = parse_header(bytes, start)?;
    let plotname = required(header.plotname, "Plotname:", start)?;
    let flags = required(header.flags, "Flags:", start)?;
    let num_variables = parse_count(
        required(header.num_variables, "No. Variables:", start)?,
        "No. Variables: is not a whole number of at least 1",
        1,
    )?;
    let num_points = parse_count(
        required(header.num_points, "No. Points:", start)?,
        "No. Points: is not a non-negative whole number",
        0,
    )?;

    let flags_offset = flags.offset;
    let flags: Vec<String> = flags.value.split_whitespace().map(str::to_owned).collect();
    let kind = match (
        flags.iter().any(|flag| flag == "real"),
        flags.iter().any(|flag| flag == "complex"),
    ) {
        (true, false) => SampleKind::Real,
        (false, true) => SampleKind::Complex,
        _ => {
            return Err(Error::MalformedLine {
                offset: flags_offset,
                reason: "Flags: must say real or complex",
            })
        }
    };

    let (variables, at) = parse_variables(bytes, header.at, num_variables)?;
    let Some(marker) = next_content_line(bytes, at) else {
        return Err(Error::MissingHeader {
            offset: start,
            key: "Values: or Binary:",
        });
    };
    let (values, end) = match marker.text()?.trim() {
        "Values:" => parse_ascii(bytes, marker.next, num_variables, num_points, kind)?,
        "Binary:" => parse_binary(bytes, marker.next, num_variables, num_points, kind)?,
        _ => {
            return Err(Error::MalformedLine {
                offset: marker.offset,
                reason: "expected `Values:` or `Binary:` to start the data",
            })
        }
    };

    let plot = Plot {
        title: header.title.value.to_owned(),
        date: header.date.map(|field| field.value.to_owned()),
        plotname: plotname.value.to_owned(),
        flags,
        variables,
        values,
    };
    Ok((plot, end))
}

fn required<'a>(
    field: Option<Field<'a>>,
    key: &'static str,
    offset: usize,
) -> Result<Field<'a>, Error> {
    field.ok_or(Error::MissingHeader { offset, key })
}

fn parse_header(bytes: &[u8], start: usize) -> Result<Header<'_>, Error> {
    let Some(first) = next_content_line(bytes, start) else {
        return Err(Error::MissingHeader {
            offset: start,
            key: "Title:",
        });
    };
    if !first.bytes.starts_with(b"Title:") {
        return Err(Error::MissingHeader {
            offset: first.offset,
            key: "Title:",
        });
    }
    let title = Field {
        value: first.text()?["Title:".len()..].trim(),
        offset: first.offset,
    };
    let mut at = first.next;
    let mut header = Header {
        title,
        date: None,
        plotname: None,
        flags: None,
        num_variables: None,
        num_points: None,
        at,
    };

    loop {
        let Some(line) = next_content_line(bytes, at) else {
            return Err(Error::MissingHeader {
                offset: start,
                key: "Variables:",
            });
        };
        at = line.next;
        let text = line.text()?.trim();
        if text == "Variables:" {
            header.at = at;
            return Ok(header);
        }
        let (key, value) = text.split_once(':').ok_or(Error::MalformedLine {
            offset: line.offset,
            reason: "a header line has no colon",
        })?;
        let field = Field {
            value: value.trim(),
            offset: line.offset,
        };
        let slot = match key.trim() {
            "Title" => {
                return Err(Error::MissingHeader {
                    offset: line.offset,
                    key: "Variables:",
                })
            }
            "Date" => &mut header.date,
            "Plotname" => &mut header.plotname,
            "Flags" => &mut header.flags,
            "No. Variables" => &mut header.num_variables,
            "No. Points" => &mut header.num_points,
            _ => continue,
        };
        if slot.is_some() {
            return Err(Error::MalformedLine {
                offset: line.offset,
                reason: "a header line is repeated",
            });
        }
        *slot = Some(field);
    }
}

fn parse_count(field: Field<'_>, reason: &'static str, min: usize) -> Result<usize, Error> {
    field
        .value
        .parse::<usize>()
        .ok()
        .filter(|count| *count >= min)
        .ok_or(Error::MalformedLine {
            offset: field.offset,
            reason,
        })
}

fn parse_variables(
    bytes: &[u8],
    mut at: usize,
    count: usize,
) -> Result<(Vec<Variable>, usize), Error> {
    let mut variables = Vec::new();
    while variables.len() < count {
        let Some(line) = next_content_line(bytes, at) else {
            return Err(Error::Truncated {
                offset: at,
                expected: count,
                found: variables.len(),
            });
        };
        at = line.next;
        let mut fields = line.text()?.split_whitespace();
        let (index, name, kind) = (fields.next(), fields.next(), fields.next());
        let (Some(index), Some(name), Some(kind)) = (index, name, kind) else {
            return Err(Error::MalformedLine {
                offset: line.offset,
                reason: "a variable line needs an index, a name and a unit kind",
            });
        };
        if index.parse::<usize>() != Ok(variables.len()) {
            return Err(Error::MalformedLine {
                offset: line.offset,
                reason: "the index of a variable line does not match its position",
            });
        }
        variables.push(Variable {
            name: name.to_owned(),
            kind: kind.to_owned(),
            extra: fields.map(str::to_owned).collect(),
        });
    }
    Ok((variables, at))
}

fn parse_ascii(
    bytes: &[u8],
    mut at: usize,
    num_variables: usize,
    num_points: usize,
    kind: SampleKind,
) -> Result<(Values, usize), Error> {
    let mut values = Values::empty(kind, num_variables);
    let declared = num_variables.saturating_mul(num_points);
    let mut read = 0;
    for point in 0..num_points {
        for variable in 0..num_variables {
            let Some(line) = next_line(bytes, at) else {
                return Err(Error::Truncated {
                    offset: at,
                    expected: declared,
                    found: read,
                });
            };
            at = line.next;
            let mut fields = line.text()?.split_whitespace();
            let value = if variable == 0 {
                let (index, value, extra) = (fields.next(), fields.next(), fields.next());
                let (Some(index), Some(value), None) = (index, value, extra) else {
                    return Err(Error::MalformedLine {
                        offset: line.offset,
                        reason: "a point must start with its index and a value",
                    });
                };
                if index.parse::<usize>() != Ok(point) {
                    return Err(Error::MalformedLine {
                        offset: line.offset,
                        reason: "point indices are out of order",
                    });
                }
                value
            } else {
                let (value, extra) = (fields.next(), fields.next());
                let (Some(value), None) = (value, extra) else {
                    return Err(Error::MalformedLine {
                        offset: line.offset,
                        reason: "expected a line holding one value",
                    });
                };
                value
            };
            values.push(variable, parse_ascii_value(value, kind, line.offset)?);
            read += 1;
        }
    }
    Ok((values, at))
}

fn parse_ascii_value(value: &str, kind: SampleKind, offset: usize) -> Result<Complex, Error> {
    let not_a_number = || Error::MalformedLine {
        offset,
        reason: "a value is not a number of the plot's kind",
    };
    match (value.split_once(','), kind) {
        (Some((re, im)), SampleKind::Complex) => Ok(Complex::new(
            re.parse().map_err(|_| not_a_number())?,
            im.parse().map_err(|_| not_a_number())?,
        )),
        (Some(_), SampleKind::Real) => Err(not_a_number()),
        (None, _) => Ok(Complex::new(
            value.parse().map_err(|_| not_a_number())?,
            0.0,
        )),
    }
}

fn parse_binary(
    bytes: &[u8],
    at: usize,
    num_variables: usize,
    num_points: usize,
    kind: SampleKind,
) -> Result<(Values, usize), Error> {
    let width = kind.width();
    let found = (bytes.len() - at) / width;
    let declared = num_variables.saturating_mul(num_points);
    if declared > found {
        return Err(Error::Truncated {
            offset: at,
            expected: declared,
            found,
        });
    }
    let data = &bytes[at..at + declared * width];
    let row = num_variables * width;
    let values = match kind {
        SampleKind::Real => Values::Real(fill_columns(data, row, width, num_variables, |sample| {
            f64_at(sample, 0)
        })),
        SampleKind::Complex => {
            Values::Complex(fill_columns(data, row, width, num_variables, |sample| {
                Complex::new(f64_at(sample, 0), f64_at(sample, 8))
            }))
        }
    };
    Ok((values, at + declared * width))
}

/// Splits a binary payload into columns, allocating no more than the bytes
/// of `data`.
fn fill_columns<T>(
    data: &[u8],
    row: usize,
    width: usize,
    num_variables: usize,
    decode: impl Fn(&[u8]) -> T,
) -> Vec<Vec<T>> {
    let mut columns: Vec<Vec<T>> = (0..num_variables)
        .map(|_| Vec::with_capacity(data.len() / row))
        .collect();
    for samples in data.chunks_exact(row) {
        for (variable, sample) in samples.chunks_exact(width).enumerate() {
            columns[variable].push(decode(sample));
        }
    }
    columns
}

/// The little-endian `f64` at `at`; the caller guarantees eight bytes follow.
fn f64_at(bytes: &[u8], at: usize) -> f64 {
    let mut buffer = [0u8; 8];
    buffer.copy_from_slice(&bytes[at..at + 8]);
    f64::from_le_bytes(buffer)
}

/// A line of the input.
#[derive(Clone, Copy)]
struct Line<'a> {
    /// The bytes of the line, without its terminator.
    bytes: &'a [u8],
    /// Offset of the first byte.
    offset: usize,
    /// Offset just past the line's terminator.
    next: usize,
}

impl<'a> Line<'a> {
    /// The line as text.
    fn text(self) -> Result<&'a str, Error> {
        std::str::from_utf8(self.bytes).map_err(|_| Error::MalformedLine {
            offset: self.offset,
            reason: "a line is not UTF-8",
        })
    }
}

/// The line starting at `at`, without its newline and any `\r` before it.
/// `None` at the end of the input.
fn next_line(bytes: &[u8], at: usize) -> Option<Line<'_>> {
    let rest = bytes.get(at..).filter(|rest| !rest.is_empty())?;
    let end = rest
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(rest.len());
    let whole = &rest[..end];
    Some(Line {
        bytes: whole.strip_suffix(b"\r").unwrap_or(whole),
        offset: at,
        next: (at + end + 1).min(bytes.len()),
    })
}

/// The next line that is not blank, without its leading whitespace. `None`
/// at the end of the input.
fn next_content_line(bytes: &[u8], mut at: usize) -> Option<Line<'_>> {
    loop {
        let line = next_line(bytes, at)?;
        let skip = line
            .bytes
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
            .unwrap_or(line.bytes.len());
        if skip < line.bytes.len() {
            return Some(Line {
                bytes: &line.bytes[skip..],
                offset: line.offset + skip,
                next: line.next,
            });
        }
        at = line.next;
    }
}

/// The end of the input when only whitespace follows `at`, so that a file
/// of whitespace holds no plot; `at` otherwise, since a plot may begin with
/// whitespace.
fn skip_padding(bytes: &[u8], at: usize) -> usize {
    if bytes[at..].iter().all(u8::is_ascii_whitespace) {
        bytes.len()
    } else {
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIABLES: &str = "\t0\ttime\ttime\n\t1\tv(out)\tvoltage\n\t2\ti(v1)\tcurrent\n";
    const POINTS: [[f64; 3]; 2] = [[0.0, -0.0, 1.5], [1e-9, 0.25, -2.5]];
    const COMPLEX_HEADER: &str = "Title: ac\nPlotname: AC Analysis\nFlags: complex\n\
        No. Variables: 2\nNo. Points: 2\nVariables:\n\
        \t0\tfrequency\tfrequency\tgrid=2\n\t1\tv(out)\tvoltage\n";
    const COMPLEX_POINTS: [[Complex; 2]; 2] = [
        [Complex::new(1.0, 5e-310), Complex::new(0.5, -0.25)],
        [Complex::new(10.0, -0.0), Complex::new(-2.0, 3.5)],
    ];

    fn header(flags: &str, num_points: usize) -> String {
        format!(
            "Title: hand-written: with colons\nDate: Sun Jan 15 18:57:13 2012\n\
             Plotname: Transient Analysis\nFlags: {flags}\nNo. Variables: 3\n\
             No. Points: {num_points}       \nVariables:\n{VARIABLES}"
        )
    }

    fn ascii_file(flags: &str, declared: usize, points: &[[f64; 3]]) -> String {
        let mut file = format!("{}Values:\n", header(flags, declared));
        for (index, point) in points.iter().enumerate() {
            let mut values = point.iter();
            file.push_str(&format!("{index}\t\t{:?}\n", values.next().unwrap()));
            for value in values {
                file.push_str(&format!("\t{:?}\n", value));
            }
        }
        file
    }

    fn binary_file(declared: usize, points: &[[f64; 3]]) -> Vec<u8> {
        let mut file = header("real", declared).into_bytes();
        file.extend_from_slice(b"Binary:\n");
        for value in points.iter().flatten() {
            file.extend_from_slice(&value.to_le_bytes());
        }
        file
    }

    fn complex_ascii_file(points: &[[Complex; 2]]) -> String {
        let mut file = format!("{COMPLEX_HEADER}Values:\n");
        for (index, point) in points.iter().enumerate() {
            file.push_str(&format!(
                "{index}\t\t{:?},{:?}\n\t{:?},{:?}\n",
                point[0].re, point[0].im, point[1].re, point[1].im
            ));
        }
        file
    }

    fn complex_binary_file(declared: usize, points: &[[Complex; 2]]) -> Vec<u8> {
        let mut file = COMPLEX_HEADER
            .replace("No. Points: 2", &format!("No. Points: {declared}"))
            .into_bytes();
        file.extend_from_slice(b"Binary:\n");
        for sample in points.iter().flatten() {
            file.extend_from_slice(&sample.re.to_le_bytes());
            file.extend_from_slice(&sample.im.to_le_bytes());
        }
        file
    }

    fn real(plot: &Plot, name: &str) -> Vec<f64> {
        plot.signal(name).unwrap().as_real().unwrap().to_vec()
    }

    fn complex(plot: &Plot, name: &str) -> Vec<Complex> {
        plot.signal(name).unwrap().as_complex().unwrap().to_vec()
    }

    fn error(bytes: &[u8]) -> Error {
        RawFile::parse(bytes).expect_err("the input must not parse")
    }

    fn without_line(file: &str, prefix: &str) -> String {
        let line = file
            .lines()
            .find(|line| line.starts_with(prefix))
            .expect("the line is there");
        file.replacen(&format!("{line}\n"), "", 1)
    }

    fn assert_missing_header(bytes: &[u8], key: &str) {
        assert!(
            matches!(error(bytes), Error::MissingHeader { key: found, .. } if found == key),
            "{:?}",
            error(bytes)
        );
    }

    fn assert_malformed(bytes: &[u8], reason_part: &str) {
        match error(bytes) {
            Error::MalformedLine { offset, reason } => {
                assert!(reason.contains(reason_part), "{reason:?} at {offset}")
            }
            other => panic!("expected MalformedLine mentioning {reason_part:?}, got {other:?}"),
        }
    }

    #[test]
    fn empty_input_holds_no_plot() {
        assert!(matches!(RawFile::parse(b""), Err(Error::Empty)));
        assert!(matches!(RawFile::parse(b" \n\r\n\t"), Err(Error::Empty)));
        assert_missing_header(b"\0\0\0", "Title:");
    }

    #[test]
    fn reads_a_real_ascii_plot() {
        let file = RawFile::parse(ascii_file("real", 2, &POINTS).as_bytes()).unwrap();
        assert_eq!(file.plots().len(), 1);
        let plot = file.plot(0).unwrap();
        assert_eq!(plot.title(), "hand-written: with colons");
        assert_eq!(plot.date(), Some("Sun Jan 15 18:57:13 2012"));
        assert_eq!(plot.plotname(), "Transient Analysis");
        assert_eq!(plot.flags(), &["real"]);
        assert!(!plot.is_complex());
        assert_eq!(plot.num_points(), 2);
        assert_eq!(plot.variables().len(), 3);
        assert_eq!(plot.variables()[1].name(), "v(out)");
        assert_eq!(plot.variables()[1].kind(), "voltage");
        assert!(plot.variables()[1].extra().is_empty());
        assert_eq!(plot.variable("i(v1)").unwrap().kind(), "current");
        assert_eq!(plot.variable("v(in)"), None);
        assert_eq!(real(plot, "time"), [0.0, 1e-9]);
        assert_eq!(real(plot, "v(out)")[0].to_bits(), (-0.0f64).to_bits());
        assert_eq!(real(plot, "i(v1)"), [1.5, -2.5]);
        assert_eq!(plot.signal_at(3), None);
        assert_eq!(plot.scale().as_real().unwrap(), &[0.0, 1e-9]);
        assert_eq!(
            plot.signal("time").unwrap().get(1),
            Some(Complex::new(1e-9, 0.0))
        );
        assert_eq!(plot.signal("time").unwrap().len(), 2);
        assert_eq!(file.plot(1), None);
        assert_eq!(file.into_plots().len(), 1);
    }

    #[test]
    fn reads_a_real_binary_plot() {
        let ascii = RawFile::parse(ascii_file("real", 2, &POINTS).as_bytes()).unwrap();
        let binary = RawFile::parse(&binary_file(2, &POINTS)).unwrap();
        assert_eq!(ascii, binary);
        let plot = binary.plot(0).unwrap();
        assert_eq!(real(plot, "v(out)")[0].to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn binary_samples_keep_their_bits() {
        let points = [[f64::NAN, f64::INFINITY, f64::NEG_INFINITY]];
        let file = RawFile::parse(&binary_file(1, &points)).unwrap();
        let plot = file.plot(0).unwrap();
        for (value, expected) in real(plot, "time")
            .iter()
            .chain(&real(plot, "v(out)"))
            .chain(&real(plot, "i(v1)"))
            .zip(points[0])
        {
            assert_eq!(value.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn reads_a_complex_ascii_plot() {
        let text = complex_ascii_file(&COMPLEX_POINTS).replace("10.0,-0.0", "10.0");
        let file = RawFile::parse(text.as_bytes()).unwrap();
        let plot = file.plot(0).unwrap();
        assert!(plot.is_complex());
        assert_eq!(plot.flags(), &["complex"]);
        assert_eq!(plot.variable("frequency").unwrap().extra(), &["grid=2"]);
        let frequency = complex(plot, "frequency");
        assert_eq!(frequency[0].re, 1.0);
        assert_eq!(frequency[0].im.to_bits(), 5e-310f64.to_bits());
        assert_eq!(frequency[1], Complex::new(10.0, 0.0));
        assert_eq!(
            complex(plot, "v(out)"),
            [Complex::new(0.5, -0.25), Complex::new(-2.0, 3.5)]
        );
        assert_eq!(plot.signal("v(out)").unwrap().as_real(), None);
        assert_eq!(plot.signal("frequency").unwrap().get(2), None);
    }

    #[test]
    fn reads_a_complex_binary_plot() {
        let ascii = RawFile::parse(complex_ascii_file(&COMPLEX_POINTS).as_bytes()).unwrap();
        let binary = RawFile::parse(&complex_binary_file(2, &COMPLEX_POINTS)).unwrap();
        assert_eq!(ascii, binary);
        let plot = binary.plot(0).unwrap();
        assert!(plot.is_complex());
        assert_eq!(
            complex(plot, "v(out)"),
            [Complex::new(0.5, -0.25), Complex::new(-2.0, 3.5)]
        );
        assert_eq!(
            complex(plot, "frequency")[1].im.to_bits(),
            (-0.0f64).to_bits()
        );
    }

    #[test]
    fn reads_plots_back_to_back() {
        let mut file = Vec::new();
        file.extend_from_slice(b"\n\n");
        file.extend_from_slice(
            ascii_file("real", 2, &POINTS)
                .replace('\n', "\r\n")
                .as_bytes(),
        );
        file.extend_from_slice(b"\n\n");
        file.extend_from_slice(&binary_file(2, &POINTS));
        file.extend_from_slice(complex_ascii_file(&COMPLEX_POINTS).as_bytes());
        let parsed = RawFile::parse(&file).unwrap();
        let names: Vec<_> = parsed.plots().iter().map(Plot::plotname).collect();
        assert_eq!(
            names,
            ["Transient Analysis", "Transient Analysis", "AC Analysis"]
        );
        assert_eq!(parsed.plot(1).unwrap().title(), "hand-written: with colons");
        assert_eq!(parsed.plots_named("Transient Analysis").count(), 2);
        assert!(parsed.plot_named("AC Analysis").unwrap().is_complex());
        assert_eq!(parsed.plot_named("Operating Point"), None);
        assert_eq!(parsed.plots()[0], parsed.plots()[1]);
        let plot = parsed.plot(2).unwrap();
        assert_eq!(complex(plot, "v(out)")[1], Complex::new(-2.0, 3.5));
    }

    #[test]
    fn a_plot_with_no_points_is_empty_but_valid() {
        for file in [
            format!("{}Values:\n", header("real", 0)),
            format!("{}Binary:\n", header("complex", 0)),
        ] {
            let parsed = RawFile::parse(file.as_bytes()).unwrap();
            let plot = parsed.plot(0).unwrap();
            assert_eq!(plot.num_points(), 0);
            assert!(plot.scale().is_empty());
            assert!(plot.signal("i(v1)").unwrap().is_empty());
        }
    }

    #[test]
    fn every_header_line_is_required() {
        for prefix in [
            "Title:",
            "Plotname:",
            "Flags:",
            "No. Variables:",
            "No. Points:",
        ] {
            let file = format!(
                "{}Values:\n0\t\t0\n\t0\n\t0\n",
                without_line(&header("real", 1), prefix)
            );
            assert_missing_header(file.as_bytes(), prefix);
        }
        let without_table = without_line(&header("real", 1), "Variables:");
        let end = without_table.find("\t0\ttime").unwrap();
        assert_missing_header(&without_table.as_bytes()[..end], "Variables:");
        assert_missing_header(header("real", 1).as_bytes(), "Values: or Binary:");
        assert_missing_header(b"hello\n", "Title:");
    }

    #[test]
    fn counts_must_be_whole_numbers() {
        let points_line = "No. Points: 1       ";
        for (good, bad, reason) in [
            (points_line, "No. Points: x", "No. Points:"),
            (points_line, "No. Points: -1", "No. Points:"),
            (points_line, "No. Points: 1.5", "No. Points:"),
            ("No. Variables: 3", "No. Variables: 0", "No. Variables:"),
            ("No. Variables: 3", "No. Variables: abc", "No. Variables:"),
        ] {
            let file = format!(
                "{}Values:\n0\t\t0\n\t0\n\t0\n",
                header("real", 1).replace(good, bad)
            );
            assert_malformed(file.as_bytes(), reason);
        }
    }

    #[test]
    fn flags_must_say_real_or_complex() {
        assert_malformed(
            ascii_file("real complex", 1, &POINTS[..1]).as_bytes(),
            "Flags:",
        );
        assert_malformed(ascii_file("padded", 1, &POINTS[..1]).as_bytes(), "Flags:");
        let parsed = RawFile::parse(ascii_file("real padded", 1, &POINTS[..1]).as_bytes()).unwrap();
        let plot = parsed.plot(0).unwrap();
        assert_eq!(plot.flags(), &["real", "padded"]);
        let parsed =
            RawFile::parse(ascii_file("complex unpadded", 1, &POINTS[..1]).as_bytes()).unwrap();
        let plot = parsed.plot(0).unwrap();
        assert!(plot.is_complex());
    }

    #[test]
    fn variable_lines_are_checked() {
        let good = format!("{}Values:\n0\t\t0\n\t0\n\t0\n", header("real", 1));
        let table = |replacement: &str| good.replace("\t1\tv(out)\tvoltage\n", replacement);
        assert_malformed(table("\tv(out)\tvoltage\n").as_bytes(), "index, a name");
        assert_malformed(
            table("\t2\tv(out)\tvoltage\n").as_bytes(),
            "does not match its position",
        );
        assert_malformed(
            table("\tx\tv(out)\tvoltage\n").as_bytes(),
            "does not match its position",
        );
        assert_malformed(
            good.replace("No. Variables: 3", "No. Variables: 4")
                .as_bytes(),
            "index, a name",
        );
        let end = good.find("\t2\ti(v1)").unwrap();
        match error(&good.as_bytes()[..end]) {
            Error::Truncated {
                expected: 3,
                found: 2,
                ..
            } => {}
            other => panic!("expected Truncated, got {other:?}"),
        }
    }

    #[test]
    fn the_payload_marker_is_required() {
        assert_malformed(
            format!("{}Data:\n", header("real", 1)).as_bytes(),
            "`Values:` or `Binary:`",
        );
        let second_title =
            header("real", 1).replacen("Variables:\n", "Title: again\nVariables:\n", 1);
        assert_missing_header(second_title.as_bytes(), "Variables:");
        let no_colon = header("real", 1).replacen("Flags: real\n", "Flags real\n", 1);
        assert_malformed(no_colon.as_bytes(), "no colon");
    }

    #[test]
    fn a_header_may_lack_a_date_and_carry_unknown_lines() {
        let file = "Title: t\nCommand: ngspice-47\nNo. of Data Columns : 3\nPlotname: op\n\
                    Flags: real\nNo. Variables: 1\nNo. Points: 1\nVariables:\n\
                    \t0\tv(in)\tvoltage\nValues:\n0\t\t1\n";
        let parsed = RawFile::parse(file.as_bytes()).unwrap();
        let plot = parsed.plot(0).unwrap();
        assert_eq!(plot.date(), None);
        assert_eq!(plot.title(), "t");
        assert_eq!(real(plot, "v(in)"), [1.0]);
        let repeated = header("real", 1).replacen("Flags: real\n", "Flags: real\nFlags: real\n", 1);
        assert_malformed(repeated.as_bytes(), "repeated");
    }

    #[test]
    fn a_broken_plot_after_a_good_one_is_an_error() {
        let mut file = ascii_file("real", 2, &POINTS);
        file.push_str(&without_line(&header("real", 1), "Flags:"));
        file.push_str("Values:\n0\t\t0\n\t0\n\t0\n");
        assert_missing_header(file.as_bytes(), "Flags:");
    }

    #[test]
    fn a_truncated_binary_payload_is_an_error() {
        let whole = binary_file(2, &POINTS);
        let header_len = whole.len() - 48;
        for len in [header_len, header_len + 1, header_len + 8, header_len + 47] {
            match RawFile::parse(&whole[..len]) {
                Err(Error::Truncated {
                    expected: 6, found, ..
                }) => assert_eq!(found, (len - header_len) / 8),
                other => panic!("expected Truncated at {len} bytes, got {other:?}"),
            }
        }
        let complex = complex_binary_file(2, &COMPLEX_POINTS);
        let header_len = complex.len() - 64;
        match error(&complex[..header_len + 15]) {
            Error::Truncated {
                expected: 4,
                found: 0,
                ..
            } => {}
            other => panic!("expected Truncated, got {other:?}"),
        }
    }

    #[test]
    fn a_binary_payload_longer_than_declared_is_an_error() {
        let file = binary_file(1, &POINTS);
        let header_len = file.len() - 48;
        match error(&file) {
            Error::MissingHeader { offset, key } => {
                assert_eq!(key, "Title:");
                assert_eq!(offset, header_len + 24);
            }
            other => panic!("expected the next plot's Title: to be lacking, got {other:?}"),
        }
    }

    #[test]
    fn counts_beyond_the_input_are_rejected_without_allocating() {
        let huge = usize::MAX;
        let binary = header("real", 1)
            .replace("No. Points: 1       ", &format!("No. Points: {huge}"))
            + "Binary:\n\0\0\0";
        match error(binary.as_bytes()) {
            Error::Truncated {
                expected, found: 0, ..
            } => assert_eq!(expected, huge),
            other => panic!("expected Truncated, got {other:?}"),
        }
        let table =
            header("real", 1).replace("No. Variables: 3", &format!("No. Variables: {huge}"));
        match error(table.as_bytes()) {
            Error::Truncated {
                expected, found: 3, ..
            } => assert_eq!(expected, huge),
            other => panic!("expected Truncated, got {other:?}"),
        }
        let ascii = header("real", 1)
            .replace("No. Points: 1       ", &format!("No. Points: {huge}"))
            + "Values:\n0\t\t0\n\t0\n\t0\n";
        match error(ascii.as_bytes()) {
            Error::Truncated {
                expected, found: 3, ..
            } => assert_eq!(expected, huge),
            other => panic!("expected Truncated, got {other:?}"),
        }
    }

    #[test]
    fn an_ascii_plot_with_fewer_values_than_declared_is_truncated() {
        for (body, found) in [
            ("0\t\t0\n\t0\n\t0\n1\t\t1\n", 4),
            ("0\t\t0\n\t0\n", 2),
            ("", 0),
        ] {
            let file = format!("{}Values:\n{body}", header("real", 2));
            match error(file.as_bytes()) {
                Error::Truncated {
                    expected: 6,
                    found: actual,
                    ..
                } => assert_eq!(actual, found),
                other => panic!("expected Truncated, got {other:?}"),
            }
        }
    }

    #[test]
    fn ascii_values_are_checked() {
        let file = |body: &str| format!("{}Values:\n{body}", header("real", 1));
        assert_malformed(file("0\t\tabc\n\t0\n\t0\n").as_bytes(), "not a number");
        assert_malformed(file("0\t\t1,2\n\t0\n\t0\n").as_bytes(), "not a number");
        assert_malformed(file("1\t\t0\n\t0\n\t0\n").as_bytes(), "out of order");
        assert_malformed(file("0\n\t0\n\t0\n").as_bytes(), "index and a value");
        assert_malformed(file("0\t\t0 1\n\t0\n\t0\n").as_bytes(), "index and a value");
        assert_malformed(file("0\t\t0\n\t0 1\n\t0\n").as_bytes(), "one value");
        assert_malformed(file("0\t\t0\n\n\t0\n").as_bytes(), "one value");
        let not_utf8 = [
            header("real", 1).as_bytes(),
            &b"Values:\n0\t\t0\n\t\xff\n\t0\n"[..],
        ]
        .concat();
        assert_malformed(&not_utf8, "UTF-8");
        let not_utf8_title = [b"Title: \xff\n".as_slice(), header("real", 1).as_bytes()].concat();
        assert_malformed(&not_utf8_title, "UTF-8");
    }

    #[test]
    fn trailing_whitespace_is_fine_and_trailing_data_is_not() {
        let mut padded = binary_file(2, &POINTS);
        let end = padded.len();
        padded.extend_from_slice(b"\n\n \n");
        assert_eq!(RawFile::parse(&padded).unwrap().plots().len(), 1);
        let mut unterminated = binary_file(2, &POINTS);
        unterminated.extend_from_slice(b" \t\r");
        assert_eq!(RawFile::parse(&unterminated).unwrap().plots().len(), 1);
        let mut stray = binary_file(2, &POINTS);
        stray.extend_from_slice(b"\0\0");
        match error(&stray) {
            Error::MissingHeader { offset, key } => {
                assert_eq!(key, "Title:");
                assert_eq!(offset, end);
            }
            other => panic!("expected the next plot's Title: to be lacking, got {other:?}"),
        }
        let stray = format!("{}garbage\n", ascii_file("real", 2, &POINTS));
        assert_missing_header(stray.as_bytes(), "Title:");
    }

    #[test]
    fn errors_say_where_they_are() {
        let found = error(b"hello\n");
        assert_eq!(found.to_string(), "byte 0: plot header lacks `Title:`");
        let whole = binary_file(2, &POINTS);
        let cut = whole.len() - 48;
        let found = error(&whole[..cut]);
        assert_eq!(
            found.to_string(),
            format!("byte {cut}: the plot declares 6 but the input holds 0")
        );
        let _: &dyn std::error::Error = &found;
        assert!(matches!(
            RawFile::open("tests/fixtures/does-not-exist.raw"),
            Err(Error::Io(_))
        ));
    }
}
