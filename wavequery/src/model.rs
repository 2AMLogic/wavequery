//! Hierarchy and timelines for IEEE Std 1364-2005, Clause 18 (VCD).
//! Query times are the unsigned tick counts in the file. The optional
//! [`Timescale`] gives the physical duration of one tick.

use serde::ser::{Serialize, SerializeStruct, Serializer};
use std::fmt::{self, Write};

/// A number as JSON writes it. A finite number is a JSON number in its
/// shortest round-trip form. JSON cannot write anything else, so a value that
/// is not finite is its name as a string: `NaN`, `Infinity` or `-Infinity`.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    S,
    Ms,
    Us,
    Ns,
    Ps,
    Fs,
}

impl TimeUnit {
    /// The unit as a `$timescale` spells it: `s`, `ms`, `us`, `ns`, `ps`, `fs`.
    pub fn name(self) -> &'static str {
        match self {
            Self::S => "s",
            Self::Ms => "ms",
            Self::Us => "us",
            Self::Ns => "ns",
            Self::Ps => "ps",
            Self::Fs => "fs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timescale {
    pub magnitude: u8,
    pub unit: TimeUnit,
}

impl Timescale {
    /// The duration of one tick, in femtoseconds: `10 ns` is `10_000_000`.
    pub fn tick_fs(self) -> u128 {
        let unit = match self.unit {
            TimeUnit::S => 1_000_000_000_000_000,
            TimeUnit::Ms => 1_000_000_000_000,
            TimeUnit::Us => 1_000_000_000,
            TimeUnit::Ns => 1_000_000,
            TimeUnit::Ps => 1_000,
            TimeUnit::Fs => 1,
        };
        u128::from(self.magnitude) * unit
    }
}

/// The kind of a scope: the five a VCD `$scope` spells, then the kinds an
/// FST hierarchy adds for SystemVerilog and VHDL. Each keeps its own name;
/// none is renamed to a VCD kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Module,
    Task,
    Function,
    Begin,
    Fork,
    Generate,
    Struct,
    Union,
    Class,
    Interface,
    Package,
    Program,
    VhdlArchitecture,
    VhdlProcedure,
    VhdlFunction,
    VhdlRecord,
    VhdlProcess,
    VhdlBlock,
    VhdlForGenerate,
    VhdlIfGenerate,
    VhdlGenerate,
    VhdlPackage,
    SvArray,
}

impl ScopeKind {
    /// The kind as a `$scope` declaration spells the VCD kinds; the rest
    /// are named for the construct they hold.
    pub fn name(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Task => "task",
            Self::Function => "function",
            Self::Begin => "begin",
            Self::Fork => "fork",
            Self::Generate => "generate",
            Self::Struct => "struct",
            Self::Union => "union",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Package => "package",
            Self::Program => "program",
            Self::VhdlArchitecture => "vhdl_architecture",
            Self::VhdlProcedure => "vhdl_procedure",
            Self::VhdlFunction => "vhdl_function",
            Self::VhdlRecord => "vhdl_record",
            Self::VhdlProcess => "vhdl_process",
            Self::VhdlBlock => "vhdl_block",
            Self::VhdlForGenerate => "vhdl_for_generate",
            Self::VhdlIfGenerate => "vhdl_if_generate",
            Self::VhdlGenerate => "vhdl_generate",
            Self::VhdlPackage => "vhdl_package",
            Self::SvArray => "sv_array",
        }
    }
}

#[derive(Debug)]
pub struct Scope {
    pub name: String,
    pub kind: ScopeKind,
    /// Index in [`Trace::scopes`], or `None` at the root.
    pub parent: Option<usize>,
}

/// The kind of a variable: the `$var` types of a VCD, then the types an FST
/// hierarchy adds for SystemVerilog and VHDL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Wire,
    Reg,
    Logic,
    Integer,
    Real,
    RealParameter,
    Parameter,
    Event,
    Time,
    Realtime,
    ShortReal,
    Supply0,
    Supply1,
    Tri,
    Tri0,
    Tri1,
    Triand,
    Trior,
    Trireg,
    Wand,
    Wor,
    Port,
    SparseArray,
    String,
    Bit,
    Int,
    ShortInt,
    LongInt,
    Byte,
    Enum,
}

impl VarKind {
    /// Whether a variable of this kind holds real numbers rather than bits.
    pub fn is_real(self) -> bool {
        matches!(
            self,
            Self::Real | Self::Realtime | Self::RealParameter | Self::ShortReal
        )
    }

    /// The kind as a `$var` declaration spells the VCD types, `wire`, `reg`,
    /// `real`; the FST-only types are spelled as SystemVerilog spells them,
    /// or lowercased where it has no spelling.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wire => "wire",
            Self::Reg => "reg",
            Self::Logic => "logic",
            Self::Integer => "integer",
            Self::Real => "real",
            Self::RealParameter => "real_parameter",
            Self::Parameter => "parameter",
            Self::Event => "event",
            Self::Time => "time",
            Self::Realtime => "realtime",
            Self::ShortReal => "shortreal",
            Self::Supply0 => "supply0",
            Self::Supply1 => "supply1",
            Self::Tri => "tri",
            Self::Tri0 => "tri0",
            Self::Tri1 => "tri1",
            Self::Triand => "triand",
            Self::Trior => "trior",
            Self::Trireg => "trireg",
            Self::Wand => "wand",
            Self::Wor => "wor",
            Self::Port => "port",
            Self::SparseArray => "sparse_array",
            Self::String => "string",
            Self::Bit => "bit",
            Self::Int => "int",
            Self::ShortInt => "shortint",
            Self::LongInt => "longint",
            Self::Byte => "byte",
            Self::Enum => "enum",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitRange {
    Index(i64),
    /// Left and right indices in declaration order, including ascending ranges.
    Range(i64, i64),
}

impl BitRange {
    /// The select a `$var` or an FST hierarchy name spells in brackets: `[i]`
    /// or `[left:right]`, with whitespace allowed around each index. `None`
    /// for anything else.
    pub(crate) fn parse(select: &str) -> Option<Self> {
        let indices = select.strip_prefix('[')?.strip_suffix(']')?;
        if let Some((left, right)) = indices.split_once(':') {
            Some(Self::Range(
                left.trim().parse().ok()?,
                right.trim().parse().ok()?,
            ))
        } else {
            Some(Self::Index(indices.trim().parse().ok()?))
        }
    }

    /// The width a range declares: the count of indices from one end to the
    /// other, whichever direction they run, as a `u128` so the span between
    /// the extreme signed indices is exact. `None` for a single index, which
    /// does not say how wide its vector is.
    pub(crate) fn span(self) -> Option<u128> {
        match self {
            Self::Index(_) => None,
            Self::Range(left, right) => Some(u128::from(left.abs_diff(right)) + 1),
        }
    }
}

impl fmt::Display for BitRange {
    /// `[i]` for one bit; `[left:right]` as declared, so `[0:7]` is ascending.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index(index) => write!(f, "[{index}]"),
            Self::Range(left, right) => write!(f, "[{left}:{right}]"),
        }
    }
}

/// All aliases of a signal in a trace carry the same ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SignalId(usize);

impl SignalId {
    pub(crate) fn from_index(index: usize) -> Self {
        Self(index)
    }

    pub(crate) fn index(self) -> usize {
        self.0
    }
}

#[derive(Debug)]
pub struct Declaration {
    pub scope: Option<usize>,
    pub kind: VarKind,
    /// The width in bits; 0 for a variable-length string.
    pub width: usize,
    pub reference: String,
    pub range: Option<BitRange>,
    pub signal: SignalId,
    /// The enumeration this variable takes its values from, as an index into
    /// [`Trace::enums`], where the file says so.
    pub enum_table: Option<usize>,
    /// Whether a value of this signal was read from one of the nine
    /// `std_logic` values that four states cannot spell, and mapped.
    pub nine_value: bool,
    /// Why the reader kept no values of this variable, where it skipped them.
    pub skipped: Option<SkipReason>,
}

impl Declaration {
    /// Variable-length FST geometry has zero width, including on aliases.
    /// A VCD real can also declare a width of zero.
    pub fn is_variable_length_string(&self) -> bool {
        self.width == 0 && !self.kind.is_real() && self.skipped.is_none()
    }
}

/// Why a reader kept no values of a declared variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// Reported by earlier FST readers for variable-length strings.
    VariableLengthString,
    /// An FST port's states and strengths, which [`Value`] cannot hold.
    PortStrength,
}

impl SkipReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::VariableLengthString => "variable_length_string",
            Self::PortStrength => "port_strength",
        }
    }
}

/// An enumeration table of an FST hierarchy: the label of each value of an
/// enumerated variable, in the file's order.
#[derive(Debug, PartialEq, Eq)]
pub struct EnumTable {
    pub name: String,
    pub labels: Vec<EnumLabel>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct EnumLabel {
    /// The value as bits, as the hierarchy spells it: `000`, `001`.
    pub value: String,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Logic {
    Zero,
    One,
    X,
    Z,
}

impl Logic {
    pub(crate) fn parse(digit: u8) -> Option<Self> {
        match digit {
            b'0' => Some(Self::Zero),
            b'1' => Some(Self::One),
            b'x' | b'X' => Some(Self::X),
            b'z' | b'Z' => Some(Self::Z),
            _ => None,
        }
    }

    /// The digit as every output spells it: `0`, `1`, `x`, `z`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zero => "0",
            Self::One => "1",
            Self::X => "x",
            Self::Z => "z",
        }
    }
}

/// Four logic digits per byte. A short VCD literal stores its left extension
/// implicitly, even when the declared width is much larger than the literal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PackedVector {
    bytes: Box<[u8]>,
    width: usize,
    extension: Logic,
}

impl PackedVector {
    pub(crate) fn parse(digits: &[u8], width: usize) -> Option<Self> {
        if digits.len() > width {
            return None;
        }
        let extension = match Logic::parse(*digits.first()?)? {
            Logic::One => Logic::Zero,
            other => other,
        };
        let padding = extension as u8 * 0x55;
        let mut bytes = Vec::with_capacity(digits.len().div_ceil(4));
        for group in digits.rchunks(4) {
            let mut byte = padding;
            for &digit in group {
                byte = (byte << 2) | Logic::parse(digit)? as u8;
            }
            bytes.push(byte);
        }
        // Canonicalize the padding so equality is independent of the spelling.
        while bytes.last() == Some(&padding) {
            bytes.pop();
        }
        Some(Self {
            bytes: bytes.into(),
            width,
            extension,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// How many of the low bits are stored, and the digit every bit above
    /// them repeats, so that a reader need not walk the declared width.
    pub(crate) fn stored(&self) -> (usize, Logic) {
        let stored = self.bytes.len().saturating_mul(4).min(self.width);
        (stored, self.extension)
    }

    /// Bit zero is the rightmost (least significant) digit.
    pub fn bit(&self, index: usize) -> Option<Logic> {
        (index < self.width).then(|| self.digit(index))
    }

    fn digit(&self, index: usize) -> Logic {
        match self.bytes.get(index / 4) {
            Some(byte) => [Logic::Zero, Logic::One, Logic::X, Logic::Z]
                [usize::from(byte >> (2 * (index % 4)) & 3)],
            None => self.extension,
        }
    }
}

impl fmt::Display for PackedVector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for i in (0..self.width).rev() {
            f.write_str(self.digit(i).name())?;
        }
        Ok(())
    }
}

/// The bounded byte prefix of one FST string assignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StringValue {
    /// The first [`Self::MAX_BYTES`] bytes, or the entire payload if shorter.
    pub bytes: Box<[u8]>,
    /// Whether additional bytes followed this prefix in the file.
    pub truncated: bool,
}

impl StringValue {
    /// Maximum number of payload bytes kept per assignment.
    pub const MAX_BYTES: usize = 256;

    pub fn new(payload: &[u8]) -> Self {
        Self {
            bytes: payload[..payload.len().min(Self::MAX_BYTES)].into(),
            truncated: payload.len() > Self::MAX_BYTES,
        }
    }
}

impl Serialize for StringValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = serializer.serialize_struct("StringValue", 2)?;
        match std::str::from_utf8(&self.bytes) {
            Ok(text) => value.serialize_field("text", text)?,
            Err(_) => value.serialize_field("bytes", &self.bytes)?,
        }
        value.serialize_field("truncated", &self.truncated)?;
        value.end()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Scalar(Logic),
    Vector(PackedVector),
    Real(f64),
    String(StringValue),
}

#[derive(Debug, PartialEq)]
pub struct Transition {
    pub time: u64,
    pub value: Value,
}

#[derive(Debug, Default)]
pub struct Trace {
    pub date: Option<String>,
    pub version: Option<String>,
    pub timescale: Option<Timescale>,
    /// Last timestamp, including a timestamp with no changes.
    pub end_time: u64,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) declarations: Vec<Declaration>,
    /// The enumeration tables of the file, in hierarchy order.
    pub enums: Vec<EnumTable>,
    timelines: Vec<Vec<Transition>>,
}

impl Trace {
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    pub fn declarations(&self) -> &[Declaration] {
        &self.declarations
    }

    /// Whether a nine-value `std_logic` digit was mapped to four states
    /// when this trace was read.
    pub fn has_nine_value_mapping(&self) -> bool {
        self.declarations.iter().any(|decl| decl.nine_value)
    }

    /// Resolve an exact declaration by its scope names, reference and select.
    /// Separate path components also support names containing literal dots.
    pub fn find(
        &self,
        scope: &[&str],
        reference: &str,
        range: Option<BitRange>,
    ) -> Option<&Declaration> {
        self.declarations.iter().find(|d| {
            if d.reference != reference || d.range != range {
                return false;
            }
            let mut parent = d.scope;
            for &name in scope.iter().rev() {
                let Some(s) = parent.map(|i| &self.scopes[i]) else {
                    return false;
                };
                if s.name != name {
                    return false;
                }
                parent = s.parent;
            }
            parent.is_none()
        })
    }

    /// The scopes around `scope`, outermost first and joined with a dot. The
    /// root scope is the empty path.
    pub fn scope_path(&self, mut scope: Option<usize>) -> String {
        let mut names = Vec::new();
        while let Some(index) = scope {
            let outer = &self.scopes[index];
            names.push(outer.name.as_str());
            scope = outer.parent;
        }
        names.reverse();
        names.join(".")
    }

    /// The name under which a declaration is listed and found: its scope
    /// path, its reference and its bit range, as in `top.sink.data[0:7]`.
    /// The parts are joined as they are spelled in the file, not escaped.
    pub fn display_path(&self, declaration: &Declaration) -> String {
        let mut name = self.scope_path(declaration.scope);
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&declaration.reference);
        if let Some(range) = declaration.range {
            let _ = write!(name, "{range}");
        }
        name
    }

    /// The path under which [`crate::diff::diff_vcd`] compares a declaration
    /// and which [`VcdDiffOptions::signals`](crate::diff::VcdDiffOptions::signals)
    /// names: its scope path, reference and bit range, as in
    /// `top.sink.data[0:7]`. Each literal dot, bracket and backslash in a
    /// scope or reference name is escaped with a backslash, so `sub.clk`
    /// in `top` is `top.sub\.clk`, distinct from the `clk` of `top.sub`.
    pub fn diff_path(&self, declaration: &Declaration) -> String {
        let mut names = vec![declaration.reference.as_str()];
        let mut parent = declaration.scope;
        while let Some(index) = parent {
            let scope = &self.scopes[index];
            names.push(scope.name.as_str());
            parent = scope.parent;
        }
        let mut path = String::new();
        for (i, name) in names.into_iter().rev().enumerate() {
            if i > 0 {
                path.push('.');
            }
            for c in name.chars() {
                if matches!(c, '.' | '[' | ']' | '\\') {
                    path.push('\\');
                }
                path.push(c);
            }
        }
        if let Some(range) = declaration.range {
            let _ = write!(path, "{range}");
        }
        path
    }

    pub(crate) fn add_signal(&mut self) -> SignalId {
        let id = SignalId(self.timelines.len());
        self.timelines.push(Vec::new());
        id
    }

    pub(crate) fn record(&mut self, signal: SignalId, value: Value) {
        self.timelines[signal.0].push(Transition {
            time: self.end_time,
            value,
        });
    }

    pub fn transitions(&self, signal: SignalId) -> Option<&[Transition]> {
        self.timelines.get(signal.0).map(Vec::as_slice)
    }

    /// Last recorded value at or before `time`. Equal-time writes to a single
    /// signal retain file order. A signal has no value before its first write.
    pub fn value_at(&self, signal: SignalId, time: u64) -> Option<&Value> {
        let changes = self.transitions(signal)?;
        let end = changes.partition_point(|change| change.time <= time);
        Some(&changes.get(end.checked_sub(1)?)?.value)
    }
}
