//! Opening a waveform file: which reader it needs, which plot is selected
//! and how a signal name on the command line finds one signal.

use crate::diagnostic::{Code, Diagnostic};
use crate::json::Context;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read};
use std::path::Path;
use wavequery::fst::parse_fst;
use wavequery::model::{Declaration, SignalId, Trace, VarKind};
use wavequery::parse_vcd;
use wavequery::spice_raw::{Plot, RawFile};

/// Which reader to use, when the user says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Auto,
    Vcd,
    Fst,
    Raw,
}

impl Format {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "vcd" => Some(Self::Vcd),
            "fst" => Some(Self::Fst),
            "raw" => Some(Self::Raw),
            _ => None,
        }
    }
}

/// One of the three readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reader {
    Vcd,
    Fst,
    Raw,
}

/// Which file a trace came from, as the JSON `format` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceFormat {
    Vcd,
    Fst,
}

impl TraceFormat {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vcd => "vcd",
            Self::Fst => "fst",
        }
    }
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
    /// Whether the file was a VCD or an FST file.
    pub format: TraceFormat,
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
                format: vcd.format.name(),
                timescale: vcd.trace.timescale,
                nine_value: vcd.trace.has_nine_value_mapping(),
            },
            Data::Raw(raw) => Context::Raw {
                file: &self.file,
                index: raw.index,
                plot: raw.plot(),
            },
        }
    }

    /// The trace behind the file, or the failure of `what`, which only a VCD
    /// or an FST file can serve.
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
/// directive (`$`); an FST file opens with its own header block. Anything
/// else is no format this command reads.
fn detect(head: &[u8]) -> Option<Reader> {
    if wavequery::fst::is_fst(head) {
        return Some(Reader::Fst);
    }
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
                 pass `--format vcd`, `--format fst` or `--format raw`"
            ))
        })?,
        Format::Vcd => Reader::Vcd,
        Format::Fst => Reader::Fst,
        Format::Raw => Reader::Raw,
    };
    let data = match reader {
        Reader::Vcd | Reader::Fst => {
            if plot.is_some() {
                let is = match reader {
                    Reader::Fst => "an FST file",
                    _ => "a VCD file",
                };
                return Err(Code::Unsupported.with(format!(
                    "`--plot` selects a plot of a SPICE rawfile; `{path}` is {is}"
                )));
            }
            let (trace, format) = match reader {
                Reader::Fst => {
                    let mut bytes = head;
                    file.read_to_end(&mut bytes)
                        .map_err(|error| cannot_read(path, &error))?;
                    (
                        parse_fst(&bytes)
                            .map_err(|error| Code::InvalidFst.with(format!("`{path}`: {error}")))?,
                        TraceFormat::Fst,
                    )
                }
                _ => {
                    let source = BufReader::new(Cursor::new(head).chain(file));
                    (
                        parse_vcd(source)
                            .map_err(|error| Code::InvalidVcd.with(format!("`{path}`: {error}")))?,
                        TraceFormat::Vcd,
                    )
                }
            };
            let names = trace
                .declarations()
                .iter()
                .map(|declaration| trace.display_path(declaration))
                .collect();
            Data::Vcd(Vcd {
                trace,
                names,
                format,
            })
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
    const WINDOW: u64 = 4096;
    const BLANK_ENOUGH: usize = 1 << 16;
    let mut head = Vec::new();
    loop {
        let start = head.len();
        if file.take(WINDOW).read_to_end(&mut head)? == 0 {
            break;
        }
        let prefix = head[start..].trim_ascii_start();
        if !prefix.is_empty() {
            if prefix.len() < RAW_SIGNATURE.len() && RAW_SIGNATURE.starts_with(prefix) {
                let remaining = RAW_SIGNATURE.len() - prefix.len();
                file.take(remaining as u64).read_to_end(&mut head)?;
            }
            break;
        }
        if head.len() >= BLANK_ENOUGH {
            break;
        }
    }
    Ok(head)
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
            real: declaration.kind.is_real(),
            kind: declaration.kind,
        })
    }

    fn unknown(&self, path: &str, name: &str) -> Diagnostic {
        Code::UnknownSignal.with(format!("no VCD signal named `{name}` in `{path}`"))
    }

    /// Select a bit or numeric measurement input.
    pub fn select_numeric(&self, path: &str, name: &str) -> Result<VcdSelection, Diagnostic> {
        let selection = self.select(path, name)?;
        let declaration = &self.trace.declarations()[selection.index];
        if declaration.is_variable_length_string() {
            return Err(Code::Unsupported.with(format!(
                "`{}` in `{path}` is a variable-length string",
                selection.name
            )));
        }
        if let Some(reason) = declaration.skipped {
            return Err(Code::Unsupported.with(format!(
                "values of `{}` in `{path}` were skipped ({})",
                selection.name,
                reason.name()
            )));
        }
        Ok(selection)
    }

    /// Every declaration in the scope `prefix` or in one inside it, aliases
    /// included, in file order.
    pub fn scope(&self, prefix: &str) -> Vec<VcdSelection> {
        self.names
            .iter()
            .zip(self.trace.declarations())
            .enumerate()
            .filter(|(_, (_, declaration))| in_scope(&self.trace, declaration, prefix))
            .map(|(index, (name, declaration))| VcdSelection {
                name: name.clone(),
                index,
                signal: declaration.signal,
                real: declaration.kind.is_real(),
                kind: declaration.kind,
            })
            .collect()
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

/// Whether the scope of `declaration` is `prefix` or lies inside it.
pub fn in_scope(trace: &Trace, declaration: &Declaration, prefix: &str) -> bool {
    let path = trace.scope_path(declaration.scope);
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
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
    fn head_keeps_exact_bytes_through_eof_or_a_split_signature() {
        let mut split = vec![b' '; 4095];
        split.extend_from_slice(b"Title: payload");
        let path = std::env::temp_dir().join(format!("wavequery-{}.head", std::process::id()));
        for (input, end) in [
            (&b""[..], 0),
            (b" \tTit", 5),
            (b"$\0\xff", 3),
            (split.as_slice(), 4095 + RAW_SIGNATURE.len()),
        ] {
            std::fs::write(&path, input).expect("a scratch file");
            let mut file = File::open(&path).expect("opened");
            assert_eq!(head(&mut file).expect("read"), input[..end]);
            let mut rest = Vec::new();
            file.read_to_end(&mut rest).expect("read remainder");
            assert_eq!(rest, input[end..]);
        }
        std::fs::remove_file(path).expect("removed");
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
    fn scope_prefix_matches_the_scope_or_one_inside_it() {
        let trace = trace(
            "$scope module a $end $scope module b.c $end $var wire 8 # bus [7:0] $end \
             $var wire 1 ! bit [3] $end $upscope $end $var real 64 $ \\x[1].y $end \
             $upscope $end $var wire 1 ? root $end $enddefinitions $end",
        );
        let declarations = trace.declarations();
        assert!(in_scope(&trace, &declarations[0], "a"));
        assert!(in_scope(&trace, &declarations[0], "a.b.c"));
        assert!(!in_scope(&trace, &declarations[0], "a."));
        assert!(!in_scope(&trace, &declarations[3], "a"));
        assert!(!in_scope(&trace, &declarations[0], "b"));
    }
}
