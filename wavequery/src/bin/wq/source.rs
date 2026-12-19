//! Opening a waveform file: which reader it needs, which plot is selected
//! and how a signal name on the command line finds one signal.

use crate::diagnostic::{Code, Diagnostic};
use crate::json::Context;
use std::fmt::Write;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read};
use std::path::Path;
use wavequery::model::{BitRange, Declaration, SignalId, Trace, VarKind};
use wavequery::parse_vcd;
use wavequery::spice_raw::{Plot, RawFile};

/// Which reader to use, when the user says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Auto,
    Vcd,
    Raw,
}

impl Format {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "vcd" => Some(Self::Vcd),
            "raw" => Some(Self::Raw),
            _ => None,
        }
    }
}

/// One of the two readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reader {
    Vcd,
    Raw,
}

/// A parsed file and what the command line selected from it.
pub struct Source {
    pub data: Data,
    /// The path as the command line spells it.
    pub file: String,
}

pub enum Data {
    Vcd(Vcd),
    Raw(Raw),
}

pub struct Vcd {
    pub trace: Trace,
    /// The canonical name of every declaration, in order.
    pub names: Vec<String>,
}

pub struct Raw {
    pub file: RawFile,
    /// The index of the selected plot in the file.
    pub index: usize,
}

impl Raw {
    pub fn plot(&self) -> &Plot {
        &self.file.plots()[self.index]
    }
}

/// A VCD declaration the command line named.
pub struct VcdSelection {
    /// Its canonical name.
    pub name: String,
    pub index: usize,
    pub signal: SignalId,
    /// Whether the declaration holds real numbers.
    pub real: bool,
    pub kind: VarKind,
}

/// A variable of the selected plot the command line named.
pub struct RawSelection {
    /// Its name.
    pub name: String,
    /// Its index among the variables of the plot.
    pub index: usize,
}

impl Source {
    pub fn context(&self) -> Context<'_> {
        match &self.data {
            Data::Vcd(vcd) => Context::Vcd {
                file: &self.file,
                timescale: vcd.trace.timescale,
            },
            Data::Raw(raw) => Context::Raw {
                file: &self.file,
                index: raw.index,
                plot: raw.plot(),
            },
        }
    }

    /// The VCD behind the file, or the failure of `what`, which only a VCD
    /// can serve.
    pub fn vcd(&self, what: &str) -> Result<&Vcd, Diagnostic> {
        match &self.data {
            Data::Vcd(vcd) => Ok(vcd),
            Data::Raw(_) => Err(Code::Unsupported.with(format!(
                "`{what}` reads VCD files; `{}` holds a SPICE rawfile",
                self.file
            ))),
        }
    }
}

const RAW_SIGNATURE: &[u8] = b"Title:";

/// The first non-blank token opens a rawfile header (`Title:`) or a VCD
/// directive (`$`); anything else is no format this command reads.
fn detect(head: &[u8]) -> Option<Reader> {
    let first = head.iter().position(|byte| !byte.is_ascii_whitespace());
    let first = first.map(|at| &head[at..])?;
    if first.starts_with(RAW_SIGNATURE) {
        Some(Reader::Raw)
    } else if first.first() == Some(&b'$') {
        Some(Reader::Vcd)
    } else {
        None
    }
}

/// Reads `path` and parses it with the reader `format` names, or the one its
/// first bytes name. `plot` selects a plot of a rawfile.
pub fn load(path: &Path, format: Format, plot: Option<&str>) -> Result<Source, Diagnostic> {
    let display = path.to_string_lossy();
    let mut file = File::open(path).map_err(|error| cannot_read(&display, &error))?;
    let head = head(&mut file).map_err(|error| cannot_read(&display, &error))?;
    let path = &display;
    let reader = match format {
        Format::Auto => detect(&head).ok_or_else(|| {
            Code::UndetectableFormat.with(format!(
                "cannot tell the format of `{path}` from its first bytes; \
                 pass `--format vcd` or `--format raw`"
            ))
        })?,
        Format::Vcd => Reader::Vcd,
        Format::Raw => Reader::Raw,
    };
    let data = match reader {
        Reader::Vcd => {
            if plot.is_some() {
                return Err(Code::Unsupported.with(format!(
                    "`--plot` selects a plot of a SPICE rawfile; `{path}` is a VCD file"
                )));
            }
            let reader = BufReader::new(Cursor::new(head).chain(file));
            let trace = parse_vcd(reader)
                .map_err(|error| Code::InvalidVcd.with(format!("`{path}`: {error}")))?;
            let names = trace
                .declarations()
                .iter()
                .map(|declaration| canonical_name(&trace, declaration))
                .collect();
            Data::Vcd(Vcd { trace, names })
        }
        Reader::Raw => {
            let mut bytes = head;
            file.read_to_end(&mut bytes)
                .map_err(|error| cannot_read(path, &error))?;
            let file = RawFile::parse(&bytes)
                .map_err(|error| Code::InvalidRaw.with(format!("`{path}`: {error}")))?;
            let index = select_plot(&file, path, plot)?;
            Data::Raw(Raw { file, index })
        }
    };
    Ok(Source {
        data,
        file: display.into_owned(),
    })
}

fn cannot_read(path: &str, error: &io::Error) -> Diagnostic {
    Code::CannotReadFile.with(format!("`{path}`: cannot read file: {error}"))
}

/// Buffer the file prefix through the first nonblank signature. Stop after
/// 64 KiB of whitespace, but finish a signature that starts before that limit.
fn head(file: &mut File) -> io::Result<Vec<u8>> {
    const WINDOW: usize = 4096;
    const BLANK_ENOUGH: usize = 1 << 16;
    let mut head = Vec::new();
    loop {
        let mut buffer = [0u8; WINDOW];
        let filled = read_full(file, &mut buffer)?;
        if filled == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..filled]);
        if let Some(first) = buffer[..filled]
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
        {
            let prefix = &buffer[first..filled];
            if prefix.len() < RAW_SIGNATURE.len() && RAW_SIGNATURE.starts_with(prefix) {
                let remaining = RAW_SIGNATURE.len() - prefix.len();
                let extra = read_full(file, &mut buffer[..remaining])?;
                head.extend_from_slice(&buffer[..extra]);
            }
            break;
        }
        if head.len() >= BLANK_ENOUGH {
            break;
        }
    }
    Ok(head)
}

fn read_full(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match file.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(read)
}

fn select_plot(file: &RawFile, path: &str, plot: Option<&str>) -> Result<usize, Diagnostic> {
    let Some(selector) = plot else {
        return Ok(0);
    };
    let count = file.plots().len();
    match selector.parse::<usize>() {
        Ok(index) => file.plot(index).map(|_| index).ok_or_else(|| {
            Code::UnknownPlot.with(format!(
                "`{path}` holds {count} {}; there is no plot {index}",
                plots(count)
            ))
        }),
        Err(_) => {
            let named: Vec<usize> = file
                .plots()
                .iter()
                .enumerate()
                .filter(|(_, plot)| plot.plotname() == selector)
                .map(|(index, _)| index)
                .collect();
            match named.as_slice() {
                [] => Err(Code::UnknownPlot.with(format!(
                    "no plot of `{path}` is named `{selector}`; run `wq info` to list them"
                ))),
                [index] => Ok(*index),
                _ => Err(Code::AmbiguousPlot.with(format!(
                    "{} {} of `{path}` are named `{selector}`; select one by index: {}",
                    named.len(),
                    plots(named.len()),
                    list(&named)
                ))),
            }
        }
    }
}

fn plots(count: usize) -> &'static str {
    if count == 1 {
        "plot"
    } else {
        "plots"
    }
}

fn list(items: &[usize]) -> String {
    items
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn numbered(items: &[usize]) -> String {
    items
        .iter()
        .map(|item| format!("#{item}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `#n` selects the signal at index `n`; anything else is a name.
fn number_of(name: &str) -> Option<Option<usize>> {
    name.strip_prefix('#')
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .map(|digits| digits.parse().ok())
}

impl Vcd {
    /// The declaration called `name`, or number `n` when `name` is `#n`.
    pub fn select(&self, path: &str, name: &str) -> Result<VcdSelection, Diagnostic> {
        let index = match number_of(name) {
            Some(Some(index)) if index < self.names.len() => index,
            Some(Some(index)) => {
                return Err(Code::UnknownSignal.with(format!(
                    "no VCD signal number {index} in `{path}` ({} signals)",
                    self.names.len()
                )));
            }
            Some(None) => return Err(self.unknown(path, name)),
            None => self.named(path, name)?,
        };
        let declaration = &self.trace.declarations()[index];
        Ok(VcdSelection {
            name: self.names[index].clone(),
            index,
            signal: declaration.signal,
            real: is_real(declaration.kind),
            kind: declaration.kind,
        })
    }

    fn unknown(&self, path: &str, name: &str) -> Diagnostic {
        Code::UnknownSignal.with(format!("no VCD signal named `{name}` in `{path}`"))
    }

    /// The one declaration called `name`. Declarations that spell it but are
    /// one signal are aliases of it; otherwise nothing is chosen for the user.
    fn named(&self, path: &str, name: &str) -> Result<usize, Diagnostic> {
        let declarations = self.trace.declarations();
        let matching: Vec<usize> = self
            .names
            .iter()
            .enumerate()
            .filter(|(_, candidate)| candidate.as_str() == name)
            .map(|(index, _)| index)
            .collect();
        match matching.as_slice() {
            [] => Err(self.unknown(path, name)),
            [index] => Ok(*index),
            [first, rest @ ..] => {
                let signal = declarations[*first].signal;
                if rest
                    .iter()
                    .all(|index| declarations[*index].signal == signal)
                {
                    return Ok(*first);
                }
                let distinct = 1 + rest
                    .iter()
                    .filter(|index| declarations[**index].signal != signal)
                    .count();
                Err(Code::AmbiguousSignal.with(format!(
                    "`{name}` names {distinct} different signals of `{path}`: {}; \
                     select one as `#{first}`",
                    numbered(&matching),
                )))
            }
        }
    }
}

impl Raw {
    /// The variable called `name`, or number `n` when `name` is `#n`.
    pub fn select(&self, path: &str, name: &str) -> Result<RawSelection, Diagnostic> {
        let variables = self.plot().variables();
        let unknown = || {
            Code::UnknownSignal.with(format!(
                "no variable named `{name}` in `{path}` plot {}",
                self.index
            ))
        };
        let index = match number_of(name) {
            Some(Some(index)) if index < variables.len() => index,
            Some(Some(index)) => {
                return Err(Code::UnknownSignal.with(format!(
                    "no variable number {index} in `{path}` plot {} ({} variables)",
                    self.index,
                    variables.len()
                )));
            }
            Some(None) => return Err(unknown()),
            None => {
                let matching: Vec<usize> = variables
                    .iter()
                    .enumerate()
                    .filter(|(_, variable)| variable.name() == name)
                    .map(|(index, _)| index)
                    .collect();
                match matching.as_slice() {
                    [] => return Err(unknown()),
                    [index] => *index,
                    _ => {
                        return Err(Code::AmbiguousSignal.with(format!(
                            "`{name}` names {} variables of `{path}` plot {}: {}; \
                             select one as `#{}`",
                            matching.len(),
                            self.index,
                            numbered(&matching),
                            matching[0]
                        )));
                    }
                }
            }
        };
        Ok(RawSelection {
            name: variables[index].name().to_owned(),
            index,
        })
    }
}

pub fn is_real(kind: VarKind) -> bool {
    matches!(kind, VarKind::Real | VarKind::Realtime)
}

/// The name under which the command lists and finds a declaration: its scope
/// path, its reference and its bit range, as in `top.sink.data[0:7]`.
pub fn canonical_name(trace: &Trace, declaration: &Declaration) -> String {
    let mut name = scope_path(trace, declaration.scope);
    if !name.is_empty() {
        name.push('.');
    }
    name.push_str(&declaration.reference);
    match declaration.range {
        None => {}
        Some(BitRange::Index(index)) => {
            let _ = write!(name, "[{index}]");
        }
        Some(BitRange::Range(left, right)) => {
            let _ = write!(name, "[{left}:{right}]");
        }
    }
    name
}

/// The scopes around `scope`, outermost first and joined with a dot. The
/// root scope is the empty path.
pub fn scope_path(trace: &Trace, mut scope: Option<usize>) -> String {
    let mut names = Vec::new();
    while let Some(index) = scope {
        let outer = &trace.scopes()[index];
        names.push(outer.name.as_str());
        scope = outer.parent;
    }
    names.reverse();
    names.join(".")
}

/// Whether the scope of `declaration` is `prefix` or lies inside it.
pub fn in_scope(trace: &Trace, declaration: &Declaration, prefix: &str) -> bool {
    let path = scope_path(trace, declaration.scope);
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

pub fn kind_name(kind: VarKind) -> &'static str {
    match kind {
        VarKind::Wire => "wire",
        VarKind::Reg => "reg",
        VarKind::Logic => "logic",
        VarKind::Integer => "integer",
        VarKind::Real => "real",
        VarKind::Parameter => "parameter",
        VarKind::Event => "event",
        VarKind::Time => "time",
        VarKind::Realtime => "realtime",
        VarKind::Supply0 => "supply0",
        VarKind::Supply1 => "supply1",
        VarKind::Tri => "tri",
        VarKind::Tri0 => "tri0",
        VarKind::Tri1 => "tri1",
        VarKind::Triand => "triand",
        VarKind::Trior => "trior",
        VarKind::Trireg => "trireg",
        VarKind::Wand => "wand",
        VarKind::Wor => "wor",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(input: &str) -> Trace {
        parse_vcd(input.as_bytes()).expect("a valid VCD")
    }

    #[test]
    fn detection_reads_the_first_non_blank_token() {
        assert_eq!(detect(b"\n\t Title: x"), Some(Reader::Raw));
        assert_eq!(detect(b"$comment hi"), Some(Reader::Vcd));
        for head in [&b""[..], b" \n", b"#100", b"Titles: x", b"Title"] {
            assert_eq!(detect(head), None, "{head:?}");
        }
    }

    #[test]
    fn a_head_blank_for_64_kib_is_read_no_further() {
        let mut bytes = vec![b' '; 1 << 17];
        bytes.extend_from_slice(b"Title: late");
        let path = std::env::temp_dir().join(format!("wavequery-{}.blank", std::process::id()));
        std::fs::write(&path, &bytes).expect("a scratch file");
        let mut file = File::open(&path).expect("opened");
        assert_eq!(head(&mut file).expect("read").len(), 1 << 16);
        std::fs::remove_file(path).expect("removed");
    }

    #[test]
    fn canonical_names_carry_scope_reference_and_range() {
        let trace = trace(
            "$scope module a $end $scope module b.c $end $var wire 8 # bus [7:0] $end \
             $var wire 1 ! bit [3] $end $upscope $end $var real 64 $ \\x[1].y $end \
             $upscope $end $var wire 1 ? root $end $enddefinitions $end",
        );
        let names: Vec<String> = trace
            .declarations()
            .iter()
            .map(|declaration| canonical_name(&trace, declaration))
            .collect();
        assert_eq!(
            names,
            ["a.b.c.bus[7:0]", "a.b.c.bit[3]", "a.\\x[1].y", "root",]
        );
        assert_eq!(scope_path(&trace, None), "");
        assert_eq!(scope_path(&trace, Some(1)), "a.b.c");
        assert!(in_scope(&trace, &trace.declarations()[0], "a"));
        assert!(in_scope(&trace, &trace.declarations()[0], "a.b.c"));
        assert!(!in_scope(&trace, &trace.declarations()[0], "a."));
        assert!(!in_scope(&trace, &trace.declarations()[3], "a"));
        assert!(!in_scope(&trace, &trace.declarations()[0], "b"));
    }
}
