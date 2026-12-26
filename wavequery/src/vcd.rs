//! Streaming four-state VCD reader, based on IEEE Std 1364-2005, Clause 18.
//! Declarations and changes are whitespace-delimited and can span input lines.
//! `$dumpvars` and `$dumpon` carry changes. Comments, `$dumpall`, and
//! `$dumpoff` blocks are skipped.

use crate::model::{
    BitRange, Declaration, Logic, PackedVector, Scope, ScopeKind, TimeUnit, Timescale, Trace,
    Value, VarKind,
};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead};

#[derive(Debug)]
pub struct ParseError {
    /// One-based input line.
    pub line: usize,
    pub kind: ErrorKind,
}

#[derive(Debug)]
pub enum ErrorKind {
    Io(io::Error),
    Syntax(String),
    UnexpectedEof(&'static str),
    UnknownIdentifier(String),
    DecreasingTimestamp { previous: u64, next: u64 },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VCD line {}: ", self.line)?;
        match &self.kind {
            ErrorKind::Io(error) => error.fmt(f),
            ErrorKind::Syntax(message) => f.write_str(message),
            ErrorKind::UnexpectedEof(expected) => {
                write!(f, "unexpected end of file reading {expected}")
            }
            ErrorKind::UnknownIdentifier(code) => write!(f, "undeclared identifier code {code:?}"),
            ErrorKind::DecreasingTimestamp { previous, next } => {
                write!(f, "timestamp {next} precedes {previous}")
            }
        }
    }
}

impl std::error::Error for ParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ErrorKind::Io(error) => Some(error),
            _ => None,
        }
    }
}

type Result<T> = std::result::Result<T, ParseError>;

#[derive(Default)]
struct Word {
    bytes: Vec<u8>,
    line: usize,
}

impl Word {
    fn text(&self) -> Result<&str> {
        std::str::from_utf8(&self.bytes).map_err(|_| self.invalid("invalid UTF-8"))
    }

    fn invalid(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            line: self.line,
            kind: ErrorKind::Syntax(message.into()),
        }
    }
}

struct Tokens<R> {
    reader: R,
    line: usize,
}

impl<R: BufRead> Tokens<R> {
    // Reuse the caller's token buffer. Even a single-line simulation trace
    // is consumed a token at a time; newline counts are independent of chunks.
    fn next(&mut self, word: &mut Word) -> Result<bool> {
        word.bytes.clear();
        loop {
            let buf = match self.reader.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result.map_err(|e| ParseError {
                    line: self.line,
                    kind: ErrorKind::Io(e),
                })?,
            };
            if buf.is_empty() {
                return Ok(!word.bytes.is_empty());
            }
            let mut start = 0;
            if word.bytes.is_empty() {
                while start < buf.len() && buf[start].is_ascii_whitespace() {
                    self.line += usize::from(buf[start] == b'\n');
                    start += 1;
                }
                word.line = self.line;
            }
            let len = buf[start..]
                .iter()
                .position(u8::is_ascii_whitespace)
                .unwrap_or(buf.len() - start);
            let end = start + len;
            let complete = end < buf.len();
            word.bytes.extend_from_slice(&buf[start..end]);
            self.reader.consume(end);
            if complete {
                return Ok(true);
            }
        }
    }

    fn require(&mut self, word: &mut Word, context: &'static str) -> Result<()> {
        if self.next(word)? {
            Ok(())
        } else {
            Err(self.eof(context))
        }
    }

    fn eof(&self, context: &'static str) -> ParseError {
        ParseError {
            line: self.line,
            kind: ErrorKind::UnexpectedEof(context),
        }
    }

    fn end(&mut self, word: &mut Word, context: &'static str) -> Result<()> {
        self.require(word, context)?;
        if word.bytes == b"$end" {
            Ok(())
        } else {
            Err(word.invalid(format!("expected $end after {context}")))
        }
    }

    fn block(&mut self, word: &mut Word, mut capture: Option<&mut String>) -> Result<()> {
        loop {
            self.require(word, "$end")?;
            if word.bytes == b"$end" {
                return Ok(());
            }
            if let Some(text) = capture.as_mut() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(word.text()?);
            }
        }
    }

    fn skip_dump(&mut self, word: &mut Word) -> Result<()> {
        loop {
            self.require(word, "dump block")?;
            if word.bytes == b"$end" {
                return Ok(());
            }
            // The identifier after a vector or real literal can itself be "$end".
            if matches!(word.bytes.first(), Some(b'b' | b'B' | b'r' | b'R')) {
                self.require(word, "value change identifier")?;
            }
        }
    }
}

/// Parse a VCD stream and index transitions. Values preceding the first
/// timestamp belong to tick zero. Header metadata may be absent.
///
/// ```
/// use wavequery::{parse_vcd, model::{Logic, Value}};
///
/// let input = b"$scope module top $end $var wire 1 ! clk $end $upscope $end
///               $enddefinitions $end $dumpvars 0! $end #5 1!";
/// let trace = parse_vcd(&input[..])?;
/// let clk = trace.find(&["top"], "clk", None).unwrap().signal;
/// assert_eq!(trace.value_at(clk, 4), Some(&Value::Scalar(Logic::Zero)));
/// assert_eq!(trace.transitions(clk).unwrap()[1].time, 5);
/// # Ok::<(), wavequery::vcd::ParseError>(())
/// ```
pub fn parse_vcd(reader: impl BufRead) -> Result<Trace> {
    let mut tokens = Tokens { reader, line: 1 };
    let mut word = Word::default();
    let mut arg = Word::default();
    let mut trace = Trace::default();
    // One entry per physical identifier, pointing at its first declaration.
    let mut codes = HashMap::new();
    let mut scope_ids = HashMap::new();
    let mut scope = None;
    loop {
        tokens.require(&mut word, "$enddefinitions")?;
        match word.text()? {
            "$date" | "$version" => {
                let mut text = String::new();
                tokens.block(&mut arg, Some(&mut text))?;
                if word.bytes == b"$date" {
                    trace.date = Some(text);
                } else {
                    trace.version = Some(text);
                }
            }
            "$comment" => tokens.block(&mut arg, None)?,
            "$timescale" => trace.timescale = Some(parse_timescale(&mut tokens, &mut arg)?),
            "$scope" => {
                tokens.require(&mut arg, "scope type")?;
                let kind = match arg.text()? {
                    "module" => ScopeKind::Module,
                    "task" => ScopeKind::Task,
                    "function" => ScopeKind::Function,
                    "begin" => ScopeKind::Begin,
                    "fork" => ScopeKind::Fork,
                    _ => return Err(arg.invalid("unknown scope type")),
                };
                tokens.require(&mut arg, "scope name")?;
                let name = arg.text()?.to_owned();
                tokens.end(&mut arg, "$scope")?;
                let index = scope_ids.entry((scope, name.clone())).or_insert_with(|| {
                    let index = trace.scopes.len();
                    trace.scopes.push(Scope {
                        name,
                        kind,
                        parent: scope,
                    });
                    index
                });
                scope = Some(*index);
            }
            "$upscope" => {
                let index = scope.ok_or_else(|| word.invalid("$upscope outside a scope"))?;
                scope = trace.scopes[index].parent;
                tokens.end(&mut arg, "$upscope")?;
            }
            "$var" => parse_var(&mut tokens, &mut arg, scope, &mut trace, &mut codes)?,
            "$enddefinitions" => {
                if scope.is_some() {
                    return Err(word.invalid("unclosed $scope"));
                }
                tokens.end(&mut arg, "$enddefinitions")?;
                break;
            }
            _ => return Err(word.invalid("expected a VCD header directive")),
        }
    }
    drop(scope_ids);

    let mut in_dump = false;
    while tokens.next(&mut word)? {
        match word.bytes.as_slice() {
            b"$end" if in_dump => in_dump = false,
            b"$comment" => tokens.block(&mut arg, None)?,
            b"$dumpvars" | b"$dumpon" if !in_dump => in_dump = true,
            b"$dumpall" | b"$dumpoff" if !in_dump => tokens.skip_dump(&mut arg)?,
            [b'$', ..] => return Err(word.invalid("unexpected simulation directive")),
            [b'#', ..] if !in_dump => {
                let digits = &word.text()?[1..];
                let next = unsigned(digits).ok_or_else(|| word.invalid("invalid timestamp"))?;
                if next < trace.end_time {
                    return Err(ParseError {
                        line: word.line,
                        kind: ErrorKind::DecreasingTimestamp {
                            previous: trace.end_time,
                            next,
                        },
                    });
                }
                trace.end_time = next;
            }
            _ => parse_change(&word, &mut tokens, &mut arg, &codes, &mut trace)?,
        }
    }
    if in_dump {
        return Err(tokens.eof("dump block"));
    }
    Ok(trace)
}

fn unsigned<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

fn parse_timescale(tokens: &mut Tokens<impl BufRead>, word: &mut Word) -> Result<Timescale> {
    tokens.require(word, "timescale magnitude")?;
    let text = word.text()?;
    let split = text.bytes().take_while(u8::is_ascii_digit).count();
    let magnitude = match &text[..split] {
        "1" => 1,
        "10" => 10,
        "100" => 100,
        _ => return Err(word.invalid("timescale magnitude must be 1, 10 or 100")),
    };
    let unit = if split == text.len() {
        tokens.require(word, "timescale unit")?;
        word.text()?
    } else {
        &text[split..]
    };
    let unit = match unit {
        "s" => TimeUnit::S,
        "ms" => TimeUnit::Ms,
        "us" => TimeUnit::Us,
        "ns" => TimeUnit::Ns,
        "ps" => TimeUnit::Ps,
        "fs" => TimeUnit::Fs,
        _ => return Err(word.invalid("unknown timescale unit")),
    };
    tokens.end(word, "$timescale")?;
    Ok(Timescale { magnitude, unit })
}

fn parse_range(s: &str) -> Option<BitRange> {
    let indices = s.strip_prefix('[')?.strip_suffix(']')?;
    if let Some((left, right)) = indices.split_once(':') {
        Some(BitRange::Range(
            left.trim().parse().ok()?,
            right.trim().parse().ok()?,
        ))
    } else {
        Some(BitRange::Index(indices.trim().parse().ok()?))
    }
}

fn parse_reference(
    tokens: &mut Tokens<impl BufRead>,
    word: &mut Word,
    bit_width: Option<usize>,
) -> Result<(String, Option<BitRange>)> {
    tokens.require(word, "variable reference")?;
    let mut reference = word.text()?.to_owned();
    let reference_line = word.line;
    tokens.require(word, "$var terminator")?;
    let mut select = String::new();
    // A separate select leaves a name such as ram[3] intact. Brackets
    // within an escaped identifier are always part of the name.
    if !word.bytes.starts_with(b"[") && !reference.starts_with('\\') {
        if let Some(start) = reference.rfind('[') {
            select = reference.split_off(start);
        }
    }
    if reference.is_empty() || reference == "$end" {
        return Err(ParseError {
            line: reference_line,
            kind: ErrorKind::Syntax("missing variable reference".into()),
        });
    }
    let select_line = if select.is_empty() {
        word.line
    } else {
        reference_line
    };
    while word.bytes != b"$end" {
        if !word
            .bytes
            .iter()
            .all(|b| b.is_ascii_digit() || b"[]:+-".contains(b))
        {
            return Err(word.invalid("expected variable range or $end"));
        }
        if !select.is_empty() {
            select.push(' ');
        }
        select.push_str(word.text()?);
        tokens.require(word, "$var terminator")?;
    }
    let range = if select.is_empty() {
        None
    } else {
        let range = parse_range(&select).ok_or_else(|| ParseError {
            line: select_line,
            kind: ErrorKind::Syntax("invalid variable range".into()),
        })?;
        if let (Some(width), BitRange::Range(left, right)) = (bit_width, range) {
            let span = u128::from(left.abs_diff(right)) + 1;
            if span != width as u128 {
                return Err(ParseError {
                    line: select_line,
                    kind: ErrorKind::Syntax(format!(
                        "variable range [{left}:{right}] spans {span} bits but declared width is {width}"
                    )),
                });
            }
        }
        Some(range)
    };
    Ok((reference, range))
}

fn parse_var(
    tokens: &mut Tokens<impl BufRead>,
    word: &mut Word,
    scope: Option<usize>,
    trace: &mut Trace,
    codes: &mut HashMap<String, usize>,
) -> Result<()> {
    tokens.require(word, "variable type")?;
    let kind = match word.text()? {
        "wire" => VarKind::Wire,
        "reg" => VarKind::Reg,
        "logic" => VarKind::Logic,
        "integer" => VarKind::Integer,
        "real" => VarKind::Real,
        "parameter" => VarKind::Parameter,
        "event" => VarKind::Event,
        "time" => VarKind::Time,
        "realtime" => VarKind::Realtime,
        "supply0" => VarKind::Supply0,
        "supply1" => VarKind::Supply1,
        "tri" => VarKind::Tri,
        "tri0" => VarKind::Tri0,
        "tri1" => VarKind::Tri1,
        "triand" => VarKind::Triand,
        "trior" => VarKind::Trior,
        "trireg" => VarKind::Trireg,
        "wand" => VarKind::Wand,
        "wor" => VarKind::Wor,
        _ => return Err(word.invalid("unknown variable type")),
    };
    tokens.require(word, "variable width")?;
    let width = unsigned(word.text()?)
        .filter(|&n| n > 0 || kind.is_real())
        .ok_or_else(|| word.invalid("invalid variable width"))?;
    tokens.require(word, "variable identifier")?;
    if !word.bytes.iter().all(u8::is_ascii_graphic) {
        return Err(word.invalid("invalid identifier code"));
    }
    let code = word.text()?.to_owned();
    let (reference, range) = parse_reference(tokens, word, (!kind.is_real()).then_some(width))?;
    let signal = if let Some(&index) = codes.get(&code) {
        let original = &trace.declarations[index];
        if original.kind.is_real() != kind.is_real() || original.width != width {
            return Err(word.invalid(format!("incompatible declarations for identifier {code:?}")));
        }
        original.signal
    } else {
        codes.insert(code, trace.declarations.len());
        trace.add_signal()
    };
    trace.declarations.push(Declaration {
        scope,
        kind,
        width,
        reference,
        range,
        signal,
    });
    Ok(())
}

fn parse_change(
    word: &Word,
    tokens: &mut Tokens<impl BufRead>,
    arg: &mut Word,
    codes: &HashMap<String, usize>,
    trace: &mut Trace,
) -> Result<()> {
    let (tag, payload) = word
        .bytes
        .split_first()
        .ok_or_else(|| word.invalid("empty change"))?;
    let scalar = Logic::parse(*tag);
    let (code, line) = match tag {
        b'b' | b'B' | b'r' | b'R' => {
            tokens.require(arg, "value change identifier")?;
            (arg.text()?, arg.line)
        }
        _ if scalar.is_some() && !payload.is_empty() => (&word.text()?[1..], word.line),
        _ => return Err(word.invalid("invalid value change")),
    };
    let index = codes.get(code).ok_or_else(|| ParseError {
        line,
        kind: ErrorKind::UnknownIdentifier(code.to_owned()),
    })?;
    let decl = &trace.declarations[*index];
    let value = match tag {
        b'r' | b'R' if decl.kind.is_real() => {
            let real = word.text()?[1..]
                .parse()
                .map_err(|_| word.invalid("invalid real value"))?;
            Value::Real(real)
        }
        b'b' | b'B' if !decl.kind.is_real() => {
            if decl.width == 1 {
                let [digit] = payload else {
                    return Err(word.invalid("expected one bit"));
                };
                Value::Scalar(Logic::parse(*digit).ok_or_else(|| word.invalid("invalid bit"))?)
            } else {
                Value::Vector(
                    PackedVector::parse(payload, decl.width)
                        .ok_or_else(|| word.invalid("invalid vector digits or width"))?,
                )
            }
        }
        _ if !decl.kind.is_real() && decl.width == 1 => {
            Value::Scalar(scalar.ok_or_else(|| word.invalid("expected scalar change"))?)
        }
        _ => return Err(word.invalid("change does not match the declared variable type")),
    };
    trace.record(decl.signal, value);
    Ok(())
}
