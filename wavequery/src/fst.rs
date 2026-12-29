//! Reader for FST waveforms, bringing them into the same [`Trace`] model as
//! VCD. FST has no published standard: the layout read here follows the
//! permissive reference recorded in `docs/sources.md` and was checked
//! black-box against files `vcd2fst` writes.
//!
//! Value change records are read under zlib, LZ4 and FastLZ.
//!
//! A file is a chain of sized blocks: a header, any number of value change
//! blocks, then a geometry block with one width per signal and a hierarchy
//! block, so a file cut short lacks one of them. Every count and length a
//! file declares is checked against the bytes that carry it before anything is
//! allocated for it, and no block may expand past [`MAX_BLOCK_BYTES`].
//!
//! What the file says is what the trace holds: values written inside a
//! blackout are kept, and the frame of initial values the first block
//! carries is recorded where no change falls on the block's first time, so
//! a signal nothing was written to is `x` there rather than without a
//! value. A real signal is 64 bits wide.
//!
//! The scope and variable kinds an FST hierarchy adds for SystemVerilog and
//! VHDL are read under their own names, and an enumeration table is kept
//! for the variables that refer to it. The nine values of VHDL `std_logic`
//! have no four-state spelling, so `u`, `w` and `-` read as `x`, `l` as `0`
//! and `h` as `1` (the `to_X01Z` rule of IEEE 1164), and a declaration whose
//! values were mapped says so. A variable-length string has no width: it is
//! listed with the width 0 and its changes are not read. A port whose geometry
//! is its encoded length (a state and two strengths per bit, as `vcd2fst`
//! writes it) is listed with its bit width and its changes are not read.
//! Metadata the model
//! has no field for (source locations, comments, array and pack attributes)
//! is skipped. A kind or block this reader does not know, and a value with
//! no four-state form, are [`ErrorKind::Unsupported`].

use crate::fastlz;
use crate::model::{
    BitRange, Declaration, EnumLabel, EnumTable, Logic, PackedVector, Scope, ScopeKind, SignalId,
    SkipReason, TimeUnit, Timescale, Trace, Value, VarKind,
};
use std::collections::HashMap;
use std::fmt;

/// The most any one block may hold after decompression: 1 GiB.
pub const MAX_BLOCK_BYTES: u64 = 1 << 30;
/// The most a deflate stream can expand: 258 bytes of output per two bits
/// of a dynamic Huffman code. LZ4 and FastLZ expand at most 255 times.
const MAX_EXPANSION: u64 = 1032;
/// The header block's length field, and its body once that field is counted.
const HEADER_LENGTH: u64 = 329;
const HEADER_BODY: usize = 321;
const ENDIAN_TEST: f64 = std::f64::consts::E;

const BLOCK_HEADER: u8 = 0;
const BLOCK_GEOMETRY: u8 = 3;
const BLOCK_HIERARCHY_ZLIB: u8 = 4;
const BLOCK_HIERARCHY_LZ4: u8 = 6;
const BLOCK_HIERARCHY_LZ4_DUO: u8 = 7;
const BLOCK_GZIP_WRAPPER: u8 = 254;
const BLOCK_SKIP: u8 = 255;

const ENTRY_SCOPE: u8 = 254;
const ENTRY_UPSCOPE: u8 = 255;
const ENTRY_ATTRIBUTE: u8 = 252;
const ENTRY_ATTRIBUTE_END: u8 = 253;

/// The value a one-bit change may take, by its three-bit code: `x` and `z`,
/// then five of the nine `std_logic` values under the digit a vector
/// spells them, then a code that is no value.
const RCV: &[u8; 8] = b"xzhuwl-?";

/// The most labels one enumeration table may hold.
const MAX_ENUM_LABELS: usize = 1 << 16;

#[derive(Debug)]
pub struct FstError {
    /// The byte offset the reader was at: in the file, or at the start of
    /// the decompressed block it was reading.
    pub offset: u64,
    pub kind: ErrorKind,
}

#[derive(Debug)]
pub enum ErrorKind {
    /// The file does not open like an FST file.
    NotFst,
    UnexpectedEof(&'static str),
    /// A structure the reader knows, with values that do not fit together.
    Corrupt(String),
    /// A construct the [`Trace`] model cannot hold, or a compression the
    /// reader does not decompress.
    Unsupported(String),
    /// A declared count or length is more than its bytes can carry.
    Limit(String),
    Decompress(&'static str),
}

impl fmt::Display for FstError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FST offset 0x{:x}: ", self.offset)?;
        match &self.kind {
            ErrorKind::NotFst => f.write_str("not an FST file"),
            ErrorKind::UnexpectedEof(what) => {
                write!(f, "unexpected end of file reading {what}")
            }
            ErrorKind::Corrupt(message) => f.write_str(message),
            ErrorKind::Unsupported(message) => f.write_str(message),
            ErrorKind::Limit(message) => f.write_str(message),
            ErrorKind::Decompress(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for FstError {}

pub type Result<T> = std::result::Result<T, FstError>;

/// Whether `input` opens like an FST file: the 329-byte header block with
/// its floating-point marker, or a gzip wrapper around one.
pub fn is_fst(input: &[u8]) -> bool {
    opens_header(input) || opens_gzip_wrapper(input)
}

fn opens_header(input: &[u8]) -> bool {
    input.len() >= 33
        && input[0] == BLOCK_HEADER
        && be64(&input[1..9]) == HEADER_LENGTH
        && endian(&input[25..33]).is_some()
}

fn opens_gzip_wrapper(input: &[u8]) -> bool {
    input.len() >= 19 && input[0] == BLOCK_GZIP_WRAPPER && input[17] == 0x1f && input[18] == 0x8b
}

/// Whether `bytes` is `e` as a little-endian `f64`.
fn endian(bytes: &[u8]) -> Option<bool> {
    if bytes == ENDIAN_TEST.to_le_bytes() {
        Some(true)
    } else if bytes == ENDIAN_TEST.to_be_bytes() {
        Some(false)
    } else {
        None
    }
}

fn be64(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes[..8].try_into().expect("eight bytes"))
}

fn at(offset: usize, kind: ErrorKind) -> FstError {
    FstError {
        offset: offset as u64,
        kind,
    }
}

/// Parse an FST file into a trace.
pub fn parse_fst(input: &[u8]) -> Result<Trace> {
    if opens_gzip_wrapper(input) {
        read_chain(&unwrap_gzip(input)?)
    } else {
        read_chain(input)
    }
}

/// The block chain of a file wrapped in gzip as a whole (`vcd2fst -c`).
fn unwrap_gzip(input: &[u8]) -> Result<Vec<u8>> {
    let length = be64(&input[1..9]);
    let declared = be64(&input[9..17]);
    let end = 1u64
        .checked_add(length)
        .filter(|&end| end >= 27 && end <= input.len() as u64)
        .ok_or_else(|| {
            at(
                0,
                ErrorKind::Corrupt("the gzip wrapper runs past the end of the file".into()),
            )
        })?;
    let member = &input[17..end as usize];
    if member[..4] != [0x1f, 0x8b, 8, 0] {
        return Err(at(
            17,
            ErrorKind::Unsupported("a gzip header with options".into()),
        ));
    }
    inflate(&member[10..], declared, Stream::Raw)
}

struct Header {
    start_time: u64,
    end_time: u64,
    exponent: i8,
    version: String,
    date: String,
    little_endian: bool,
}

enum Geometry {
    Bits(u32),
    Real,
    /// A variable-length string: no width, no frame value, and a length
    /// before the bytes of each change.
    String,
    /// A port's payload, this many bytes: a state and two strengths per bit,
    /// which [`Value`] cannot hold. Set by the hierarchy, where the geometry
    /// block spells the encoded length.
    Port(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Plain,
    Alias,
    Alias2,
}

struct Section {
    kind: SectionKind,
    body: (usize, usize),
}

/// Walks the blocks, then builds the trace from them.
fn read_chain(data: &[u8]) -> Result<Trace> {
    if data
        .first()
        .is_none_or(|&block| block != BLOCK_HEADER && block != BLOCK_GZIP_WRAPPER)
    {
        return Err(at(0, ErrorKind::NotFst));
    }
    let mut header = None;
    let mut geometry = None;
    let mut hierarchy = None;
    let mut sections: Vec<Section> = Vec::new();
    let mut cursor = Cursor::new(data, 0);
    while cursor.remaining() {
        let start = cursor.pos;
        let block = cursor.u8()?;
        // A lone skip byte closes the chain early; a file may also just end.
        if block == BLOCK_SKIP && !cursor.remaining() {
            break;
        }
        let length = cursor.u64()?;
        if length < 8 {
            if block == BLOCK_SKIP {
                break;
            }
            return Err(cursor.error(ErrorKind::Corrupt(format!(
                "a block of type {block} is shorter than its length field"
            ))));
        }
        let body = cursor.take(length as usize - 8, "a block body")?;
        let range = (start + 9, start + 9 + body.len());
        match block {
            BLOCK_HEADER => header = Some(read_header(body, start)?),
            1 | 5 | 8 => sections.push(Section {
                kind: match block {
                    5 => SectionKind::Alias,
                    8 => SectionKind::Alias2,
                    _ => SectionKind::Plain,
                },
                body: range,
            }),
            BLOCK_GEOMETRY => geometry = Some(read_geometry(body, start)?),
            BLOCK_HIERARCHY_ZLIB | BLOCK_HIERARCHY_LZ4 | BLOCK_HIERARCHY_LZ4_DUO => {
                hierarchy = Some(read_hierarchy_block(block, body, start)?)
            }
            BLOCK_GZIP_WRAPPER => {
                return Err(at(
                    start,
                    ErrorKind::Corrupt("a gzip wrapper inside the file".into()),
                ))
            }
            // A blackout marks where dumping was off; the values in it stay.
            2 | BLOCK_SKIP => {}
            other => {
                return Err(at(
                    start,
                    ErrorKind::Unsupported(format!("block type {other}")),
                ))
            }
        }
    }
    let header = header.ok_or_else(|| at(0, ErrorKind::Corrupt("no header block".into())))?;
    let mut geometry =
        geometry.ok_or_else(|| at(0, ErrorKind::Corrupt("no geometry block".into())))?;
    let hierarchy =
        hierarchy.ok_or_else(|| at(0, ErrorKind::Corrupt("no hierarchy block".into())))?;
    let mut trace = Trace::default();
    trace.date = (!header.date.is_empty()).then_some(header.date);
    trace.version = (!header.version.is_empty()).then_some(header.version);
    trace.timescale = timescale(header.exponent);
    read_hierarchy(&hierarchy, &mut geometry, &mut trace)?;
    let mut mapped = vec![false; geometry.len()];
    let last = read_sections(
        &sections,
        data,
        &geometry,
        header.little_endian,
        &mut trace,
        &mut mapped,
    )?;
    for declaration in &mut trace.declarations {
        declaration.nine_value = mapped[declaration.signal.index()];
    }
    trace.end_time = header.end_time.max(last).max(header.start_time);
    Ok(trace)
}

fn read_header(body: &[u8], at: usize) -> Result<Header> {
    let Some(little_endian) = (body.len() == HEADER_BODY)
        .then(|| endian(&body[16..24]))
        .flatten()
    else {
        return Err(self::at(at, ErrorKind::NotFst));
    };
    Ok(Header {
        start_time: be64(&body[0..8]),
        end_time: be64(&body[8..16]),
        exponent: body[64] as i8,
        version: text(&body[65..193])?,
        date: text(&body[193..312])?,
        little_endian,
    })
}

/// A fixed-length, NUL-padded header string.
fn text(bytes: &[u8]) -> Result<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8(bytes[..end].to_vec())
        .map_err(|_| at(0, ErrorKind::Corrupt("a header string is not UTF-8".into())))
}

/// The timescale as a power of ten seconds, spelled as `$timescale` spells
/// it: `-9` is `1 ns`, `-8` is `10 ns`, `-11` is `10 ps`.
fn timescale(exponent: i8) -> Option<Timescale> {
    let down = -i32::from(exponent);
    if down < 0 {
        return None;
    }
    let unit_power = (down + 2) / 3 * 3;
    let magnitude = 10u8.checked_pow((unit_power - down) as u32)?;
    let unit = match unit_power {
        0 => TimeUnit::S,
        3 => TimeUnit::Ms,
        6 => TimeUnit::Us,
        9 => TimeUnit::Ns,
        12 => TimeUnit::Ps,
        15 => TimeUnit::Fs,
        _ => return None,
    };
    Some(Timescale { magnitude, unit })
}

enum Stream {
    Zlib,
    Raw,
    Lz4,
    FastLz,
}

/// Decompress `src` into exactly `declared` bytes, refusing a declared size
/// its compressed bytes cannot hold before allocating for it.
fn inflate(src: &[u8], declared: u64, stream: Stream) -> Result<Vec<u8>> {
    if declared > MAX_BLOCK_BYTES {
        return Err(at(
            0,
            ErrorKind::Limit(format!(
                "a block declares {declared} bytes, over the {} MiB a block may hold",
                MAX_BLOCK_BYTES >> 20
            )),
        ));
    }
    if declared > src.len() as u64 * MAX_EXPANSION + 1024 {
        return Err(at(
            0,
            ErrorKind::Limit(format!(
                "a block of {} compressed bytes declares {declared} bytes",
                src.len()
            )),
        ));
    }
    let size = declared as usize;
    let plain = match stream {
        Stream::Zlib => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(src, size)
            .map_err(|_| at(0, ErrorKind::Decompress("a zlib block does not decompress")))?,
        Stream::Raw => {
            miniz_oxide::inflate::decompress_to_vec_with_limit(src, size).map_err(|_| {
                at(
                    0,
                    ErrorKind::Decompress("a deflate stream does not decompress"),
                )
            })?
        }
        Stream::Lz4 => {
            let mut out = vec![0u8; size];
            let written = if size == 0 {
                0
            } else {
                lz4_flex::block::decompress_into(src, &mut out)
                    .map_err(|_| at(0, ErrorKind::Decompress("an LZ4 block does not decompress")))?
            };
            if written != size {
                return Err(at(
                    0,
                    ErrorKind::Corrupt(format!("an LZ4 block holds {written} bytes, not {size}")),
                ));
            }
            out
        }
        Stream::FastLz => {
            fastlz::decompress(src, size).map_err(|what| at(0, ErrorKind::Decompress(what)))?
        }
    };
    if plain.len() != size {
        return Err(at(
            0,
            ErrorKind::Corrupt(format!(
                "a compressed block holds {} bytes, not {size}",
                plain.len()
            )),
        ));
    }
    Ok(plain)
}

/// One width per signal handle, in order.
fn read_geometry(body: &[u8], at: usize) -> Result<Vec<Geometry>> {
    if body.len() < 16 {
        return Err(self::at(at, ErrorKind::UnexpectedEof("a geometry block")));
    }
    let declared = be64(&body[0..8]);
    let count = be64(&body[8..16]);
    let src = &body[16..];
    let plain = if declared == src.len() as u64 {
        src.to_vec()
    } else {
        inflate(src, declared, Stream::Zlib)?
    };
    if count > plain.len() as u64 {
        return Err(self::at(
            at,
            ErrorKind::Limit(format!(
                "the geometry declares {count} signals over {} bytes",
                plain.len()
            )),
        ));
    }
    let mut cursor = Cursor::new(&plain, at);
    let mut widths = Vec::with_capacity(count as usize);
    for _ in 0..count {
        widths.push(match cursor.uvar32()? {
            0 => Geometry::Real,
            u32::MAX => Geometry::String,
            width => Geometry::Bits(width),
        });
    }
    Ok(widths)
}

fn read_hierarchy_block(block: u8, body: &[u8], at: usize) -> Result<Vec<u8>> {
    if body.len() < 8 {
        return Err(self::at(at, ErrorKind::UnexpectedEof("a hierarchy block")));
    }
    let declared = be64(&body[0..8]);
    let src = &body[8..];
    match block {
        BLOCK_HIERARCHY_ZLIB => {
            if src.len() < 10 || src[..4] != [0x1f, 0x8b, 8, 0] {
                return Err(self::at(
                    at,
                    ErrorKind::Unsupported("a gzip header with options".into()),
                ));
            }
            inflate(&src[10..], declared, Stream::Raw)
        }
        BLOCK_HIERARCHY_LZ4 => inflate(src, declared, Stream::Lz4),
        _ => {
            let mut cursor = Cursor::new(src, at);
            let first = cursor.uvar()?;
            let level = inflate(&src[cursor.pos..], first, Stream::Lz4)?;
            inflate(&level, declared, Stream::Lz4)
        }
    }
}

/// The declarations, scopes and signals of the hierarchy block, which names
/// one signal per geometry entry.
fn read_hierarchy(plain: &[u8], geometry: &mut [Geometry], trace: &mut Trace) -> Result<()> {
    let mut cursor = Cursor::new(plain, 0);
    let mut scope = None;
    let mut scopes: HashMap<(Option<usize>, &str), usize> = HashMap::new();
    let mut tables: HashMap<u64, usize> = HashMap::new();
    let mut pending_table = None;
    let mut handles = 0usize;
    while cursor.remaining() {
        let entry = cursor.u8()?;
        match entry {
            ENTRY_SCOPE => {
                let byte = cursor.u8()?;
                let kind = scope_kind(byte).ok_or_else(|| {
                    cursor.error(ErrorKind::Unsupported(format!("scope type {byte}")))
                })?;
                let name = cursor.cstr()?;
                cursor.cstr()?;
                let parent = scope;
                let index = *scopes.entry((parent, name)).or_insert_with(|| {
                    let index = trace.scopes.len();
                    trace.scopes.push(Scope {
                        name: name.to_owned(),
                        kind,
                        parent,
                    });
                    index
                });
                scope = Some(index);
                pending_table = None;
            }
            ENTRY_UPSCOPE => {
                let index = scope.ok_or_else(|| {
                    cursor.error(ErrorKind::Corrupt("an upscope outside every scope".into()))
                })?;
                scope = trace.scopes[index].parent;
                pending_table = None;
            }
            ENTRY_ATTRIBUTE => match read_attribute(&mut cursor)? {
                Attribute::Table(table, handle) => {
                    let index = trace.enums.len();
                    trace.enums.push(table);
                    tables.insert(handle, index);
                }
                // A reference to a table no attribute declared is not an error:
                // the variable is read as one without an enumeration.
                Attribute::Reference(handle) => pending_table = tables.get(&handle).copied(),
                Attribute::Other => {}
            },
            ENTRY_ATTRIBUTE_END => {}
            0..=29 => {
                let kind = var_kind(entry).ok_or_else(|| {
                    cursor.error(ErrorKind::Unsupported(format!("variable type {entry}")))
                })?;
                cursor.u8()?;
                let name = cursor.cstr()?;
                let length = cursor.uvar32()?;
                // A port's length is delimited: three characters per bit and two.
                let expected = if kind == VarKind::Port {
                    length
                        .checked_sub(2)
                        .filter(|rest| rest.is_multiple_of(3))
                        .map(|rest| rest / 3)
                        .ok_or_else(|| {
                            cursor.error(ErrorKind::Corrupt(format!(
                                "`{name}` is a port with invalid encoded length {length}"
                            )))
                        })?
                } else {
                    length
                };
                let alias = cursor.uvar32()?;
                let handle = if alias == 0 {
                    handles += 1;
                    handles
                } else {
                    if alias as usize > handles {
                        return Err(cursor.error(ErrorKind::Corrupt(format!(
                            "`{name}` aliases signal {alias}, which is not declared"
                        ))));
                    }
                    alias as usize
                };
                let signals = geometry.len();
                let Some(declared) = geometry.get_mut(handle - 1) else {
                    return Err(cursor.error(ErrorKind::Corrupt(format!(
                        "the hierarchy declares more than the {signals} signals of the geometry"
                    ))));
                };
                // `vcd2fst` gives a port's geometry the encoded length, not
                // the bit width: each value is that many bytes.
                if kind == VarKind::Port
                    && alias == 0
                    && matches!(declared, Geometry::Bits(bytes) if *bytes == length)
                {
                    *declared = Geometry::Port(length);
                }
                let width = match (&*declared, kind.is_real()) {
                    (Geometry::Real, true) => 64,
                    // A string's length is spelled as 0, or as the geometry spells it.
                    (Geometry::String, false) if length == 0 || length == u32::MAX => 0,
                    (Geometry::Bits(width), false) if *width == expected => *width as usize,
                    (Geometry::Port(bytes), false) if kind == VarKind::Port && *bytes == length => {
                        expected as usize
                    }
                    _ => {
                        return Err(cursor.error(ErrorKind::Corrupt(format!(
                        "`{name}` is declared one way in the hierarchy and another in the geometry"
                    ))))
                    }
                };
                let (reference, range) = reference(name, width, &cursor)?;
                let signal = if alias == 0 {
                    trace.add_signal()
                } else {
                    SignalId::from_index(alias as usize - 1)
                };
                trace.declarations.push(Declaration {
                    scope,
                    kind,
                    width,
                    reference,
                    range,
                    signal,
                    enum_table: pending_table.take(),
                    nine_value: false,
                    skipped: match declared {
                        Geometry::String => Some(SkipReason::VariableLengthString),
                        Geometry::Port(_) => Some(SkipReason::PortStrength),
                        Geometry::Bits(_) | Geometry::Real => None,
                    },
                });
            }
            other => {
                return Err(cursor.error(ErrorKind::Unsupported(format!(
                    "hierarchy entry type {other}"
                ))))
            }
        }
    }
    if handles != geometry.len() {
        return Err(cursor.error(ErrorKind::Corrupt(format!(
            "the hierarchy declares {handles} signals, the geometry {}",
            geometry.len()
        ))));
    }
    Ok(())
}

/// The scope type an FST hierarchy entry spells; `None` for one this reader
/// does not know.
fn scope_kind(kind: u8) -> Option<ScopeKind> {
    Some(match kind {
        0 => ScopeKind::Module,
        1 => ScopeKind::Task,
        2 => ScopeKind::Function,
        3 => ScopeKind::Begin,
        4 => ScopeKind::Fork,
        5 => ScopeKind::Generate,
        6 => ScopeKind::Struct,
        7 => ScopeKind::Union,
        8 => ScopeKind::Class,
        9 => ScopeKind::Interface,
        10 => ScopeKind::Package,
        11 => ScopeKind::Program,
        12 => ScopeKind::VhdlArchitecture,
        13 => ScopeKind::VhdlProcedure,
        14 => ScopeKind::VhdlFunction,
        15 => ScopeKind::VhdlRecord,
        16 => ScopeKind::VhdlProcess,
        17 => ScopeKind::VhdlBlock,
        18 => ScopeKind::VhdlForGenerate,
        19 => ScopeKind::VhdlIfGenerate,
        20 => ScopeKind::VhdlGenerate,
        21 => ScopeKind::VhdlPackage,
        22 => ScopeKind::SvArray,
        _ => return None,
    })
}

/// The variable kind an FST variable type spells: the VCD types, then the
/// SystemVerilog types with no `$var`. `None` for one this reader does not
/// know.
fn var_kind(kind: u8) -> Option<VarKind> {
    Some(match kind {
        0 => VarKind::Event,
        1 => VarKind::Integer,
        2 => VarKind::Parameter,
        3 => VarKind::Real,
        4 => VarKind::RealParameter,
        5 => VarKind::Reg,
        6 => VarKind::Supply0,
        7 => VarKind::Supply1,
        8 => VarKind::Time,
        9 => VarKind::Tri,
        10 => VarKind::Triand,
        11 => VarKind::Trior,
        12 => VarKind::Trireg,
        13 => VarKind::Tri0,
        14 => VarKind::Tri1,
        15 => VarKind::Wand,
        16 => VarKind::Wire,
        17 => VarKind::Wor,
        18 => VarKind::Port,
        19 => VarKind::SparseArray,
        20 => VarKind::Realtime,
        21 => VarKind::String,
        22 => VarKind::Bit,
        23 => VarKind::Logic,
        24 => VarKind::Int,
        25 => VarKind::ShortInt,
        26 => VarKind::LongInt,
        27 => VarKind::Byte,
        28 => VarKind::Enum,
        29 => VarKind::ShortReal,
        _ => return None,
    })
}

/// What a hierarchy attribute says once read. Each kind has one payload
/// layout; a kind this reader does not know cannot be stepped over.
enum Attribute {
    /// An enumeration table, and the handle a reference names it by.
    Table(EnumTable, u64),
    /// A reference to the enumeration table `handle`, for the variable
    /// that follows.
    Reference(u64),
    /// Anything the model keeps nothing of.
    Other,
}

fn read_attribute(cursor: &mut Cursor<'_>) -> Result<Attribute> {
    match cursor.u8()? {
        0 => match cursor.u8()? {
            4 | 5 => {
                cursor.uvar()?;
                if cursor.u8()? != 0 {
                    return Err(cursor.error(ErrorKind::Corrupt(
                        "a source stem attribute is not NUL-terminated".into(),
                    )));
                }
                cursor.uvar()?;
            }
            7 => {
                let table = cursor.cstr_bytes()?;
                let handle = cursor.uvar()?;
                if table.is_empty() {
                    return Ok(Attribute::Reference(handle));
                }
                return Ok(Attribute::Table(enum_table(table, cursor)?, handle));
            }
            0..=8 => {
                cursor.cstr()?;
                cursor.uvar()?;
            }
            misc => {
                return Err(cursor.error(ErrorKind::Unsupported(format!(
                    "misc attribute type {misc}"
                ))))
            }
        },
        1..=3 => {
            cursor.u8()?;
            cursor.cstr()?;
            cursor.uvar()?;
        }
        other => {
            return Err(cursor.error(ErrorKind::Unsupported(format!("attribute type {other}"))))
        }
    }
    Ok(Attribute::Other)
}

/// An enumeration table attribute: its name, the count of labels, that many
/// labels, then as many values, all separated by spaces. A label is escaped
/// so that it holds no space; the name is not.
fn enum_table(text: &[u8], cursor: &Cursor<'_>) -> Result<EnumTable> {
    let corrupt = |what: &str| {
        cursor.error(ErrorKind::Corrupt(format!(
            "an enumeration table attribute {what}"
        )))
    };
    let (name, rest) = enum_name(text).ok_or_else(|| corrupt("names no label count"))?;
    let fields = std::str::from_utf8(rest)
        .map_err(|_| corrupt("contains invalid UTF-8 after the table name"))?;
    let mut parts = fields.split(' ');
    let count: usize = parts
        .next()
        .ok_or_else(|| corrupt("names no label count"))?
        .parse()
        .map_err(|_| corrupt("has a label count that is not a number"))?;
    if count > MAX_ENUM_LABELS {
        return Err(cursor.error(ErrorKind::Limit(format!(
            "an enumeration table declares {count} labels, over the {MAX_ENUM_LABELS} a table may hold"
        ))));
    }
    // Start a second iterator at the values so we can pair them with the
    // labels without collecting the attribute's fields first.
    let mut values = parts.clone().skip(count);
    let labels: Vec<_> = parts
        .take(count)
        .zip(values.by_ref())
        .map(|(label, value)| EnumLabel {
            value: value.to_owned(),
            label: unescape(label),
        })
        .collect();
    if labels.len() != count || values.next().is_some() {
        return Err(corrupt(
            "does not carry exactly the labels and values its count declares",
        ));
    }
    Ok(EnumTable {
        name: enum_text(name.to_vec()),
        labels,
    })
}

/// The name an enumeration table attribute starts with, and what follows it.
/// A VHDL extended identifier (`\state name\`) may hold spaces, so it ends at
/// its closing backslash; a backslash inside it is doubled.
fn enum_name(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut at = 1;
    while bytes.first() == Some(&b'\\') && at < bytes.len() {
        match (bytes[at], bytes.get(at + 1)) {
            (b'\\', Some(b'\\')) => at += 2,
            (b'\\', Some(b' ')) => return Some((&bytes[..=at], &bytes[at + 2..])),
            _ => at += 1,
        }
    }
    let end = bytes.iter().position(|&b| b == b' ')?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

/// An enumeration label from its escaped spelling: C escapes, with a space
/// written `\040`. A sequence that is none of these is kept as it stands.
/// Escaped bytes that are not UTF-8 are read as Latin-1, VHDL's character set.
fn unescape(label: &str) -> String {
    let mut bytes = Vec::with_capacity(label.len());
    let mut rest = label.as_bytes();
    while let Some((&first, mut tail)) = rest.split_first() {
        let mut byte = first;
        if first == b'\\' {
            let octal = tail.get(..3).and_then(|digits| {
                let digits = std::str::from_utf8(digits).ok()?;
                u8::from_str_radix(digits, 8).ok()
            });
            if let Some(value) = octal {
                byte = value;
                tail = &tail[3..];
            } else if let Some((&code, after)) = tail.split_first() {
                let value = match code {
                    b'a' => Some(0x07),
                    b'b' => Some(0x08),
                    b'f' => Some(0x0c),
                    b'n' => Some(b'\n'),
                    b'r' => Some(b'\r'),
                    b't' => Some(b'\t'),
                    b'v' => Some(0x0b),
                    b'\\' | b'\'' | b'"' | b'?' => Some(code),
                    _ => None,
                };
                if let Some(value) = value {
                    byte = value;
                    tail = after;
                }
            }
        }
        bytes.push(byte);
        rest = tail;
    }
    enum_text(bytes)
}

/// Enum names and unescaped labels can contain either UTF-8 or Latin-1 text.
fn enum_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| error.into_bytes().into_iter().map(char::from).collect())
}

/// A hierarchy name into the reference and bit range a `$var` spells them
/// as: `data [7:0]` is `data` with `[7:0]`.
fn reference(name: &str, width: usize, cursor: &Cursor<'_>) -> Result<(String, Option<BitRange>)> {
    let Some(open) = name
        .rfind('[')
        .filter(|_| name.ends_with(']') && !name.starts_with('\\'))
    else {
        return Ok((name.to_owned(), None));
    };
    let Some(range) = BitRange::parse(&name[open..]) else {
        return Ok((name.to_owned(), None));
    };
    if let Some(span) = range.span().filter(|&span| span != width as u128) {
        return Err(cursor.error(ErrorKind::Corrupt(format!(
            "range {range} spans {span} bits but `{name}` is {width} bits wide"
        ))));
    }
    Ok((name[..open].trim_end().to_owned(), Some(range)))
}

#[derive(Clone, Copy)]
enum Location {
    None,
    Offset(u64, u64),
    Alias(u64),
}

#[derive(Clone, Copy)]
enum Pack {
    Lz4,
    Zlib,
    FastLz,
}

/// Decodes every value change block in order and returns the last time any
/// of them reaches. The first block's frame holds the values in effect when
/// it starts, which its records only repeat where a change falls on that
/// time.
fn read_sections(
    sections: &[Section],
    data: &[u8],
    geometry: &[Geometry],
    little_endian: bool,
    trace: &mut Trace,
    mapped: &mut [bool],
) -> Result<u64> {
    let mut last = 0u64;
    let mut previous_end: Option<u64> = None;
    for section in sections {
        let body = &data[section.body.0..section.body.1];
        let at = section.body.0;
        let first = previous_end.is_none();
        if body.len() < 48 {
            return Err(self::at(
                at,
                ErrorKind::Corrupt("a data block too short to hold a time table".into()),
            ));
        }
        if previous_end.is_some_and(|end| be64(&body[0..8]) < end) {
            return Err(self::at(
                at,
                ErrorKind::Corrupt("a data block starts before the one before it ends".into()),
            ));
        }
        previous_end = Some(be64(&body[8..16]));
        let block = read_section(section.kind, body, at, geometry)?;
        let start = be64(&body[0..8]);
        if first && block.times.first().is_none_or(|&time| time > start) {
            last = last.max(decode_frame(
                &block.frame,
                geometry,
                little_endian,
                start,
                at,
                trace,
                mapped,
            )?);
        }
        for (index, location) in block.table.iter().enumerate() {
            let location = match *location {
                Location::None => continue,
                Location::Alias(target) => match block.table.get(target as usize) {
                    Some(Location::Offset(offset, length)) => Location::Offset(*offset, *length),
                    _ => {
                        return Err(self::at(
                            at,
                            ErrorKind::Corrupt(format!(
                                "signal {} aliases one with no value changes",
                                index + 1
                            )),
                        ))
                    }
                },
                offset => offset,
            };
            let Location::Offset(offset, length) = location else {
                continue;
            };
            // A variable-length string's or an encoded port's record holds
            // bytes, not a value the model keeps, so it is left where it lies.
            if matches!(geometry[index], Geometry::String | Geometry::Port(_)) {
                continue;
            }
            let Some(record) = offset
                .checked_add(length)
                .and_then(|end| block.changes.get(offset as usize..end as usize))
            else {
                return Err(self::at(
                    at,
                    ErrorKind::Corrupt("a value change record lies outside its block".into()),
                ));
            };
            last = last.max(decode_record(
                record,
                &block.pack,
                &Context {
                    geometry: &geometry[index],
                    little_endian,
                    times: &block.times,
                    at,
                },
                SignalId::from_index(index),
                trace,
                mapped,
            )?);
        }
        if let Some(&final_time) = block.times.last() {
            last = last.max(final_time);
        }
    }
    Ok(last)
}

/// What one data block holds, once its layout is read.
struct Block<'a> {
    times: Vec<u64>,
    changes: &'a [u8],
    pack: Pack,
    table: Vec<Location>,
    frame: Vec<u8>,
}

/// The time table, the packed value changes and the offset chain of one
/// data block.
fn read_section<'a>(
    kind: SectionKind,
    body: &'a [u8],
    at: usize,
    geometry: &[Geometry],
) -> Result<Block<'a>> {
    let table_start = body.len() - 24;
    let (uncompressed, compressed, count) = (
        be64(&body[table_start..table_start + 8]),
        be64(&body[table_start + 8..table_start + 16]),
        be64(&body[table_start + 16..]),
    );
    if compressed > (table_start - 24) as u64 {
        return Err(self::at(
            at,
            ErrorKind::Corrupt("the time table runs past the start of its block".into()),
        ));
    }
    let time_src = &body[table_start - compressed as usize..table_start];
    let times = read_times(time_src, uncompressed, count, at)?;
    let changes_end = table_start - compressed as usize;
    let mut cursor = Cursor::new(body, at);
    cursor.pos = 24;
    let frame_declared = cursor.uvar()?;
    let frame_compressed = cursor.uvar()?;
    let frame_handles = cursor.uvar()?;
    if frame_handles as usize != geometry.len() {
        return Err(cursor.error(ErrorKind::Corrupt(format!(
            "the frame names {frame_handles} signals, the geometry {}",
            geometry.len()
        ))));
    }
    let frame_src = cursor.take(frame_compressed as usize, "the frame")?;
    if cursor.pos > changes_end {
        return Err(cursor.error(ErrorKind::Corrupt(
            "the frame overlaps the time table".into(),
        )));
    }
    let expected_frame = geometry
        .iter()
        .map(|signal| match signal {
            Geometry::Real => 8,
            Geometry::Bits(width) | Geometry::Port(width) => u64::from(*width),
            Geometry::String => 0,
        })
        .sum::<u64>();
    if frame_declared != expected_frame {
        return Err(cursor.error(ErrorKind::Corrupt(format!(
            "the frame holds {frame_declared} bytes for signals that need {expected_frame}"
        ))));
    }
    let frame = if frame_declared == frame_compressed {
        frame_src.to_vec()
    } else {
        inflate(frame_src, frame_declared, Stream::Zlib)?
    };
    let handles = cursor.uvar()?;
    if handles as usize != geometry.len() {
        return Err(cursor.error(ErrorKind::Corrupt(format!(
            "the offset chain names {handles} signals, the geometry {}",
            geometry.len()
        ))));
    }
    // Offsets in the chain count from the compression method byte.
    let vc_start = cursor.pos;
    let pack = match cursor.u8()? {
        b'4' => Pack::Lz4,
        b'Z' => Pack::Zlib,
        b'F' => Pack::FastLz,
        other => {
            return Err(cursor.error(ErrorKind::Unsupported(format!(
                "value changes compressed with method `{}`",
                char::from(other)
            ))))
        }
    };
    let chain_length_at = changes_end - 8;
    if chain_length_at < cursor.pos {
        return Err(cursor.error(ErrorKind::Corrupt(
            "the offset chain runs into the value changes".into(),
        )));
    }
    let chain_compressed = be64(&body[chain_length_at..chain_length_at + 8]);
    if chain_compressed > (chain_length_at - vc_start) as u64 {
        return Err(cursor.error(ErrorKind::Corrupt(
            "the offset chain runs past the start of the value changes".into(),
        )));
    }
    let chain_start = chain_length_at - chain_compressed as usize;
    if chain_start < cursor.pos {
        return Err(cursor.error(ErrorKind::Corrupt(
            "the offset chain overlaps the value changes".into(),
        )));
    }
    let table = read_chain_table(
        &body[chain_start..chain_length_at],
        kind,
        geometry.len(),
        (chain_start - vc_start) as u64,
        at,
    )?;
    Ok(Block {
        times,
        changes: &body[vc_start..chain_start],
        pack,
        table,
        frame,
    })
}

/// Records every signal's frame value at `time`. A variable-length string
/// has none: the frame holds no bytes for it. An encoded port's bytes are
/// stepped over.
fn decode_frame(
    frame: &[u8],
    geometry: &[Geometry],
    little_endian: bool,
    time: u64,
    at: usize,
    trace: &mut Trace,
    mapped: &mut [bool],
) -> Result<u64> {
    let mut cursor = Cursor::new(frame, at);
    for (index, signal) in geometry.iter().enumerate() {
        let value = match signal {
            Geometry::String => continue,
            Geometry::Port(bytes) => {
                cursor.take(*bytes as usize, "a frame value")?;
                continue;
            }
            Geometry::Real => {
                let bytes: [u8; 8] = cursor
                    .take(8, "a frame value")?
                    .try_into()
                    .expect("eight bytes");
                Value::Real(if little_endian {
                    f64::from_le_bytes(bytes)
                } else {
                    f64::from_be_bytes(bytes)
                })
            }
            Geometry::Bits(1) => {
                let digit = cursor.u8()?;
                let Some((logic, nine)) = nine(digit) else {
                    return Err(cursor.error(ErrorKind::Unsupported(format!(
                        "a one-bit value `{}`",
                        char::from(digit)
                    ))));
                };
                mapped[index] |= nine;
                Value::Scalar(logic)
            }
            Geometry::Bits(width) => {
                let digits = cursor.take(*width as usize, "a frame value")?;
                let Some((vector, nine)) = vector(digits, *width as usize) else {
                    return Err(cursor.error(ErrorKind::Unsupported(
                        "a logic value with no four-state form".into(),
                    )));
                };
                mapped[index] |= nine;
                Value::Vector(vector)
            }
        };
        trace.end_time = time;
        trace.record(SignalId::from_index(index), value);
    }
    Ok(time)
}

/// The four-state value a digit spells, and whether a nine-value digit was
/// mapped to get there: `u`, `w` and `-` are unknown like `x`, a weak `l`
/// or `h` reads as the level it drives. `None` for anything else.
fn nine(digit: u8) -> Option<(Logic, bool)> {
    Some(match digit {
        b'0' => (Logic::Zero, false),
        b'1' => (Logic::One, false),
        b'x' | b'X' => (Logic::X, false),
        b'z' | b'Z' => (Logic::Z, false),
        b'u' | b'U' | b'w' | b'W' | b'-' => (Logic::X, true),
        b'l' | b'L' => (Logic::Zero, true),
        b'h' | b'H' => (Logic::One, true),
        _ => return None,
    })
}

/// A vector from its digits, as [`nine`] reads each; the flag says whether
/// any of them was mapped.
fn vector(digits: &[u8], width: usize) -> Option<(PackedVector, bool)> {
    let nine_value = |&digit: &u8| !matches!(digit, b'0'..=b'1' | b'x' | b'X' | b'z' | b'Z');
    if digits.iter().any(nine_value) {
        let mapped = digits
            .iter()
            .map(|&digit| Some(nine(digit)?.0.name().as_bytes()[0]))
            .collect::<Option<Vec<u8>>>()?;
        PackedVector::parse(&mapped, width).map(|vector| (vector, true))
    } else {
        PackedVector::parse(digits, width).map(|vector| (vector, false))
    }
}

fn read_times(src: &[u8], declared: u64, count: u64, at: usize) -> Result<Vec<u64>> {
    let plain = if declared == src.len() as u64 {
        src.to_vec()
    } else {
        inflate(src, declared, Stream::Zlib)?
    };
    if count > plain.len() as u64 {
        return Err(self::at(
            at,
            ErrorKind::Limit(format!(
                "the time table declares {count} times over {} bytes",
                plain.len()
            )),
        ));
    }
    let mut cursor = Cursor::new(&plain, at);
    let mut times = Vec::with_capacity(count as usize);
    let mut time = 0u64;
    for _ in 0..count {
        let delta = cursor.uvar()?;
        time = time
            .checked_add(delta)
            .ok_or_else(|| cursor.error(ErrorKind::Corrupt("a time overflows".into())))?;
        times.push(time);
    }
    Ok(times)
}

/// Where each signal's value changes sit in a block: the two chain layouts
/// are runs of signals without changes, offsets counted up from the previous
/// offset, and aliases to an earlier signal.
fn read_chain_table(
    chain: &[u8],
    kind: SectionKind,
    handles: usize,
    last: u64,
    at: usize,
) -> Result<Vec<Location>> {
    let mut table = vec![Location::None; handles];
    let mut cursor = Cursor::new(chain, at);
    let mut index = 0usize;
    let mut offset: Option<(u64, usize)> = None;
    let mut previous_alias = 0u64;
    fn fit(cursor: &Cursor<'_>, index: usize, handles: usize) -> Result<()> {
        if index > handles {
            return Err(cursor.error(ErrorKind::Corrupt(format!(
                "the offset chain names more than the {handles} signals of the geometry"
            ))));
        }
        Ok(())
    }
    while cursor.remaining() {
        let step = if kind == SectionKind::Alias2 && chain[cursor.pos] & 1 == 1 {
            match cursor.svar()? >> 1 {
                shifted if shifted > 0 => Step::Offset(shifted as u64),
                shifted if shifted < 0 => {
                    previous_alias = shifted.unsigned_abs() - 1;
                    Step::Alias(previous_alias)
                }
                _ => Step::Alias(previous_alias),
            }
        } else {
            let value = cursor.uvar()?;
            if kind == SectionKind::Alias2 || (value & 1) == 0 && value != 0 {
                Step::Skip(value >> 1)
            } else if value == 0 {
                Step::Alias(cursor.uvar()?.checked_sub(1).ok_or_else(|| {
                    cursor.error(ErrorKind::Corrupt("an alias of signal zero".into()))
                })?)
            } else {
                Step::Offset(value >> 1)
            }
        };
        match step {
            Step::Skip(count) => {
                index = index.checked_add(count as usize).ok_or_else(|| {
                    cursor.error(ErrorKind::Corrupt("the offset chain overflows".into()))
                })?;
                fit(&cursor, index, handles)?;
            }
            Step::Alias(target) => {
                fit(&cursor, index + 1, handles)?;
                table[index] = Location::Alias(target);
                index += 1;
            }
            Step::Offset(delta) => {
                let new = offset
                    .map_or(0, |(previous, _)| previous)
                    .checked_add(delta)
                    .ok_or_else(|| {
                        cursor.error(ErrorKind::Corrupt("an offset overflows".into()))
                    })?;
                fit(&cursor, index + 1, handles)?;
                if let Some((previous, at_index)) = offset {
                    if new <= previous {
                        return Err(
                            cursor.error(ErrorKind::Corrupt("an offset does not advance".into()))
                        );
                    }
                    table[at_index] = Location::Offset(previous, new - previous);
                }
                offset = Some((new, index));
                index += 1;
            }
        }
    }
    if let Some((previous, at_index)) = offset {
        if previous > last {
            return Err(cursor.error(ErrorKind::Corrupt(
                "an offset lies past the value changes".into(),
            )));
        }
        table[at_index] = Location::Offset(previous, last - previous);
    }
    Ok(table)
}

enum Step {
    Skip(u64),
    Alias(u64),
    Offset(u64),
}

/// What a record is read against: its signal's geometry, the file's byte
/// order, the block's time table and where the block lies in the file.
struct Context<'a> {
    geometry: &'a Geometry,
    little_endian: bool,
    times: &'a [u64],
    at: usize,
}

/// Decodes one signal's record into its timeline and returns the last time
/// it changes at.
fn decode_record(
    record: &[u8],
    pack: &Pack,
    context: &Context<'_>,
    signal: SignalId,
    trace: &mut Trace,
    mapped: &mut [bool],
) -> Result<u64> {
    let Context {
        geometry,
        little_endian,
        times,
        at,
    } = *context;
    let mut cursor = Cursor::new(record, at);
    let declared = cursor.uvar()?;
    let plain;
    let source = if declared == 0 {
        &record[cursor.pos..]
    } else {
        let stream = match pack {
            Pack::Lz4 => Stream::Lz4,
            Pack::Zlib => Stream::Zlib,
            Pack::FastLz => Stream::FastLz,
        };
        plain = inflate(&record[cursor.pos..], declared, stream)?;
        plain.as_slice()
    };
    let width = match geometry {
        // Defensive: `read_sections` passes over these records before they
        // get here.
        Geometry::String | Geometry::Port(_) => return Ok(0),
        Geometry::Real => 0,
        Geometry::Bits(width) => *width,
    };
    let mut cursor = Cursor::new(source, at);
    let mut index = 0usize;
    let mut last = 0u64;
    while cursor.remaining() {
        let vli = cursor.uvar32()?;
        let (delta, value) = match width {
            0 => {
                let bytes: [u8; 8] = cursor
                    .take(8, "a real value")?
                    .try_into()
                    .expect("eight bytes");
                let raw = if little_endian {
                    f64::from_le_bytes(bytes)
                } else {
                    f64::from_be_bytes(bytes)
                };
                (vli >> 1, Value::Real(raw))
            }
            1 => {
                let code = vli & 1;
                let digit = if code == 0 {
                    b'0' | ((vli >> 1) & 1) as u8
                } else {
                    RCV[((vli >> 1) & 7) as usize]
                };
                let Some((logic, nine)) = nine(digit) else {
                    return Err(cursor.error(ErrorKind::Unsupported(format!(
                        "a one-bit value `{}`",
                        char::from(digit)
                    ))));
                };
                mapped[signal.index()] |= nine;
                (vli >> (2 << code), Value::Scalar(logic))
            }
            width => {
                let packed = vli & 1 == 0;
                let bytes = if packed {
                    cursor.take(width.div_ceil(8) as usize, "a packed vector value")?
                } else {
                    cursor.take(width as usize, "a vector value")?
                };
                let vector = if packed {
                    let digits: Vec<u8> = (0..width)
                        .map(|bit| b'0' | ((bytes[bit as usize / 8] >> (7 - bit % 8)) & 1))
                        .collect();
                    PackedVector::parse(&digits, width as usize).map(|vector| (vector, false))
                } else {
                    vector(bytes, width as usize)
                };
                let Some((vector, nine)) = vector else {
                    return Err(cursor.error(ErrorKind::Unsupported(
                        "a logic value with no four-state form".into(),
                    )));
                };
                mapped[signal.index()] |= nine;
                (vli >> 1, Value::Vector(vector))
            }
        };
        index = index
            .checked_add(delta as usize)
            .filter(|&index| index < times.len())
            .ok_or_else(|| {
                cursor.error(ErrorKind::Corrupt(
                    "a value change falls past the end of the time table".into(),
                ))
            })?;
        last = times[index];
        trace.end_time = last;
        trace.record(signal, value);
    }
    Ok(last)
}

/// A byte cursor that reports the offset of whatever goes wrong.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    base: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8], base: usize) -> Self {
        Self { data, pos: 0, base }
    }

    fn remaining(&self) -> bool {
        self.pos < self.data.len()
    }

    fn error(&self, kind: ErrorKind) -> FstError {
        at(self.base + self.pos, kind)
    }

    fn take(&mut self, count: usize, what: &'static str) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| self.error(ErrorKind::UnexpectedEof(what)))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1, "a byte")?[0])
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(be64(self.take(8, "a length")?))
    }

    /// A little-endian base-128 integer, at most ten bytes.
    fn uvar(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.u8()?;
            if shift == 63 && byte > 1 {
                return Err(self.error(ErrorKind::Corrupt("an integer overflows 64 bits".into())));
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(self.error(ErrorKind::Corrupt("an integer overflows 64 bits".into())))
    }

    fn uvar32(&mut self) -> Result<u32> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            if shift == 28 && byte > 0x0f {
                return Err(self.error(ErrorKind::Corrupt("an integer overflows 32 bits".into())));
            }
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(self.error(ErrorKind::Corrupt("an integer overflows 32 bits".into())))
    }

    /// A signed little-endian base-128 integer.
    fn svar(&mut self) -> Result<i64> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = self.u8()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                if byte & 0x40 != 0 && shift < 63 {
                    value |= u64::MAX << (shift + 7);
                }
                return Ok(value as i64);
            }
            if shift == 63 {
                break;
            }
        }
        Err(self.error(ErrorKind::Corrupt("an integer overflows 64 bits".into())))
    }

    fn cstr_bytes(&mut self) -> Result<&'a [u8]> {
        let rest = &self.data[self.pos..];
        let end = rest.iter().position(|&b| b == 0).ok_or_else(|| {
            self.error(ErrorKind::Corrupt(
                "a hierarchy name is not NUL-terminated".into(),
            ))
        })?;
        let bytes = &rest[..end];
        self.pos += end + 1;
        Ok(bytes)
    }

    fn cstr(&mut self) -> Result<&'a str> {
        std::str::from_utf8(self.cstr_bytes()?)
            .map_err(|_| self.error(ErrorKind::Corrupt("a hierarchy name is not UTF-8".into())))
    }
}
