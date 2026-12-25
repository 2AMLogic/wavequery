//! Hierarchy and timelines for IEEE Std 1364-2005, Clause 18 (VCD).
//! Query times are the unsigned tick counts in the file. The optional
//! [`Timescale`] gives the physical duration of one tick.

use serde::ser::{Serialize, Serializer};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Module,
    Task,
    Function,
    Begin,
    Fork,
}

#[derive(Debug)]
pub struct Scope {
    pub name: String,
    pub kind: ScopeKind,
    /// Index in [`Trace::scopes`], or `None` at the root.
    pub parent: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Wire,
    Reg,
    Logic,
    Integer,
    Real,
    Parameter,
    Event,
    Time,
    Realtime,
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
}

impl VarKind {
    /// Whether a variable of this kind holds real numbers rather than bits.
    pub fn is_real(self) -> bool {
        matches!(self, Self::Real | Self::Realtime)
    }

    /// The kind as a `$var` declaration spells it: `wire`, `reg`, `real`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Wire => "wire",
            Self::Reg => "reg",
            Self::Logic => "logic",
            Self::Integer => "integer",
            Self::Real => "real",
            Self::Parameter => "parameter",
            Self::Event => "event",
            Self::Time => "time",
            Self::Realtime => "realtime",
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitRange {
    Index(i64),
    /// Left and right indices in declaration order, including ascending ranges.
    Range(i64, i64),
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

#[derive(Debug)]
pub struct Declaration {
    pub scope: Option<usize>,
    pub kind: VarKind,
    pub width: usize,
    pub reference: String,
    pub range: Option<BitRange>,
    pub signal: SignalId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Scalar(Logic),
    Vector(PackedVector),
    Real(f64),
}

#[derive(Debug, PartialEq)]
pub struct Transition {
    pub time: u64,
    pub value: Value,
}

#[derive(Debug, PartialEq)]
pub struct Event<'a> {
    pub time: u64,
    pub signal: SignalId,
    pub value: &'a Value,
}

#[derive(Debug, PartialEq)]
pub struct Window<'a> {
    pub events: Vec<Event<'a>>,
    /// True exactly when the interval contains an event beyond the limit.
    pub truncated: bool,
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
    timelines: Vec<Vec<Transition>>,
}

impl Trace {
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    pub fn declarations(&self) -> &[Declaration] {
        &self.declarations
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

    /// Merge inclusive per-signal windows by tick, then first declaration.
    /// Each physical signal contributes once regardless of its alias count.
    pub fn window(&self, start: u64, end: u64, max_events: usize) -> Window<'_> {
        let mut cursors = BinaryHeap::new();
        for (signal, changes) in self.timelines.iter().enumerate() {
            let index = changes.partition_point(|change| change.time < start);
            if let Some(change) = changes.get(index).filter(|c| c.time <= end) {
                cursors.push(Reverse((change.time, signal, index)));
            }
        }
        let mut events = Vec::new();
        while events.len() < max_events {
            let Some(Reverse((time, signal, index))) = cursors.pop() else {
                break;
            };
            let changes = &self.timelines[signal];
            events.push(Event {
                time,
                signal: SignalId(signal),
                value: &changes[index].value,
            });
            if let Some(next) = changes.get(index + 1).filter(|c| c.time <= end) {
                cursors.push(Reverse((next.time, signal, index + 1)));
            }
        }
        Window {
            events,
            truncated: !cursors.is_empty(),
        }
    }
}
