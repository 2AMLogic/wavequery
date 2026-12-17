//! Hierarchy and timelines for IEEE Std 1364-2005, Clause 18 (VCD).
//! Query times are the unsigned tick counts in the file. The optional
//! [`Timescale`] gives the physical duration of one tick.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    S,
    Ms,
    Us,
    Ns,
    Ps,
    Fs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timescale {
    pub magnitude: u8,
    pub unit: TimeUnit,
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
    pub(crate) fn is_real(self) -> bool {
        matches!(self, Self::Real | Self::Realtime)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitRange {
    Index(i64),
    /// Left and right indices in declaration order, including ascending ranges.
    Range(i64, i64),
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
            f.write_str(["0", "1", "x", "z"][self.digit(i) as usize])?;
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
