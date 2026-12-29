//! A minimal FST writer for the reader's tests: plain data blocks with
//! uncompressed records, an LZ4 hierarchy and a raw geometry, so a test can
//! lay out every block by hand.

#![allow(dead_code)]

pub const HEADER_LENGTH: usize = 329;

pub fn uvar(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

pub fn header(end_time: u64, exponent: i8, version: &str, date: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(&(HEADER_LENGTH as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&end_time.to_be_bytes());
    out.extend_from_slice(&std::f64::consts::E.to_le_bytes());
    out.extend_from_slice(&[0u8; 40]);
    out.push(exponent as u8);
    let mut version_field = [0u8; 128];
    version_field[..version.len()].copy_from_slice(version.as_bytes());
    let mut date_field = [0u8; 119];
    date_field[..date.len()].copy_from_slice(date.as_bytes());
    out.extend_from_slice(&version_field);
    out.extend_from_slice(&date_field);
    out.push(0);
    out.extend_from_slice(&0u64.to_be_bytes());
    out
}

pub fn geometry(widths: &[u32]) -> Vec<u8> {
    let mut plain = Vec::new();
    for &width in widths {
        plain.extend(uvar(u64::from(width)));
    }
    let mut out = vec![3];
    out.extend_from_slice(&((24 + plain.len()) as u64).to_be_bytes());
    out.extend_from_slice(&(plain.len() as u64).to_be_bytes());
    out.extend_from_slice(&(widths.len() as u64).to_be_bytes());
    out.extend(plain);
    out
}

/// Compresses `plain` for a hierarchy block, which the writer emits as LZ4.
pub fn hierarchy(plain: &[u8]) -> Vec<u8> {
    let packed = lz4_flex::block::compress(plain);
    let mut out = vec![6];
    out.extend_from_slice(&((16 + packed.len()) as u64).to_be_bytes());
    out.extend_from_slice(&(plain.len() as u64).to_be_bytes());
    out.extend(packed);
    out
}

pub fn scope(out: &mut Vec<u8>, kind: u8, name: &str) {
    out.push(254);
    out.push(kind);
    out.extend(name.as_bytes());
    out.push(0);
    out.push(0);
}

pub fn upscope(out: &mut Vec<u8>) {
    out.push(255);
}

pub fn var(out: &mut Vec<u8>, kind: u8, name: &str, length: u32, alias: u32) {
    out.push(kind);
    out.push(0);
    out.extend(name.as_bytes());
    out.push(0);
    out.extend(uvar(u64::from(length)));
    out.extend(uvar(u64::from(alias)));
}

/// An enumeration table attribute: `text` is the table as the file spells
/// it, and `handle` what a reference names it by.
pub fn enum_table(out: &mut Vec<u8>, text: &str, handle: u64) {
    out.extend([252, 0, 7]);
    out.extend(text.as_bytes());
    out.push(0);
    out.extend(uvar(handle));
}

/// Gives the next variable the enumeration table `handle` names.
pub fn enum_reference(out: &mut Vec<u8>, handle: u64) {
    enum_table(out, "", handle);
}

/// A comment attribute, which the reader steps over.
pub fn comment(out: &mut Vec<u8>, text: &str) {
    out.extend([252, 0, 0]);
    out.extend(text.as_bytes());
    out.push(0);
    out.push(0);
    out.push(253);
}

/// An array attribute, which the reader steps over.
pub fn array(out: &mut Vec<u8>, name: &str, left: i32, right: i32) {
    out.extend([252, 1, 1]);
    out.extend(name.as_bytes());
    out.push(0);
    let packed = ((left as u32 as u64) << 32) | u64::from(right as u32);
    out.extend(uvar(packed));
    out.push(253);
}

fn real_bytes(value: f64) -> [u8; 8] {
    value.to_le_bytes()
}

/// A one-bit change: `delta` time table entries after the previous one.
pub fn one_bit(delta: u32, digit: u8) -> Vec<u8> {
    match digit {
        b'0' | b'1' => uvar((u64::from(delta) << 2) | u64::from(digit & 1) << 1),
        b'x' => uvar((u64::from(delta) << 3) | 1),
        _ => uvar((u64::from(delta) << 3) | 3),
    }
}

/// A four-state vector change, one character per bit.
pub fn vector(delta: u32, digits: &[u8]) -> Vec<u8> {
    let mut out = uvar((u64::from(delta) << 1) | 1);
    out.extend(digits);
    out
}

/// A two-state vector change, packed from the most significant bit.
pub fn packed(delta: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = uvar(u64::from(delta) << 1);
    out.extend(bytes);
    out
}

pub fn real(delta: u32, value: f64) -> Vec<u8> {
    let mut out = uvar((u64::from(delta) << 1) | 1);
    out.extend(real_bytes(value));
    out
}

/// A change to a variable-length string signal.
pub fn string(delta: u32, text: &[u8]) -> Vec<u8> {
    let mut out = uvar(u64::from(delta) << 1);
    out.extend(uvar(text.len() as u64));
    out.extend(text);
    out
}

/// One data block in the plain layout: `records` are the changes of the
/// signals that have any, in handle order, stored uncompressed.
pub fn section(
    start: u64,
    end: u64,
    widths: &[u32],
    times: &[u64],
    frame: Option<&[u8]>,
    records: &[(usize, Vec<u8>)],
) -> Vec<u8> {
    let stored: Vec<(usize, Vec<u8>)> = records
        .iter()
        .map(|(at, record)| (*at, [&[0u8][..], record].concat()))
        .collect();
    packed_section(b'Z', start, end, widths, times, frame, &stored)
}

/// As [`section`], with the pack type byte given and each record written as
/// it stands: its declared length, then its bytes.
pub fn packed_section(
    pack: u8,
    start: u64,
    end: u64,
    widths: &[u32],
    times: &[u64],
    frame: Option<&[u8]>,
    records: &[(usize, Vec<u8>)],
) -> Vec<u8> {
    let frame = frame.unwrap_or(&[]);
    let mut body = Vec::new();
    body.extend(start.to_be_bytes());
    body.extend(end.to_be_bytes());
    body.extend(0u64.to_be_bytes());
    body.extend(uvar(frame.len() as u64));
    body.extend(uvar(frame.len() as u64));
    body.extend(uvar(widths.len() as u64));
    body.extend(frame);
    body.extend(uvar(widths.len() as u64));
    body.push(pack);
    let mut chain = Vec::new();
    let mut data = Vec::new();
    let mut handle = 0;
    let mut offset = 0;
    for (at, record) in records {
        let run = at - handle;
        if run > 0 {
            chain.extend(uvar((run as u64) << 1));
        }
        let new_offset = 1 + data.len() as u64;
        data.extend(record);
        chain.extend(uvar(((new_offset - offset) << 1) | 1));
        offset = new_offset;
        handle = at + 1;
    }
    if handle < widths.len() {
        chain.extend(uvar(((widths.len() - handle) as u64) << 1));
    }
    body.extend(&data);
    body.extend(&chain);
    body.extend((chain.len() as u64).to_be_bytes());
    let mut table = Vec::new();
    let mut previous = 0;
    for &time in times {
        table.extend(uvar(time - previous));
        previous = time;
    }
    body.extend(&table);
    body.extend((table.len() as u64).to_be_bytes());
    body.extend((table.len() as u64).to_be_bytes());
    body.extend((times.len() as u64).to_be_bytes());
    let mut out = vec![1];
    out.extend(((8 + body.len()) as u64).to_be_bytes());
    out.extend(body);
    out
}

/// The frame a data block carries: `x` for every bit, NaN for every real.
pub fn frame_of(widths: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    for &width in widths {
        if width == 0 {
            out.extend(real_bytes(f64::NAN));
        } else {
            out.extend(std::iter::repeat_n(b'x', width as usize));
        }
    }
    out
}

/// A blackout block: `times` alternate between dumping off and on.
pub fn blackout(times: &[u64]) -> Vec<u8> {
    let mut body = uvar(times.len() as u64);
    let mut previous = 0;
    for (index, &time) in times.iter().enumerate() {
        body.push(u8::from(index % 2 == 1));
        body.extend(uvar(time - previous));
        previous = time;
    }
    let mut out = vec![2];
    out.extend(((8 + body.len()) as u64).to_be_bytes());
    out.extend(body);
    out
}

/// Closes the chain.
pub fn finish(mut blocks: Vec<u8>) -> Vec<u8> {
    blocks.push(255);
    blocks
}

/// FastLZ instructions, encoded from the block format so that a test knows
/// what a stream holds without asking the decoder.
pub fn fastlz_literals(out: &mut Vec<u8>, bytes: &[u8]) {
    for run in bytes.chunks(32) {
        out.push(run.len() as u8 - 1);
        out.extend(run);
    }
}

/// A match of `length` bytes starting `distance` bytes back.
pub fn fastlz_match(out: &mut Vec<u8>, level: u8, length: usize, distance: usize) {
    let (length, back) = (length - 2, distance - 1);
    let far = level == 2 && back >= 8191;
    let (high, low) = if far {
        (31, 255)
    } else {
        ((back >> 8) as u8, back as u8)
    };
    if length < 7 {
        out.push((length as u8) << 5 | high);
    } else {
        out.push(7 << 5 | high);
        let mut more = length - 7;
        while level == 2 && more >= 255 {
            out.push(255);
            more -= 255;
        }
        out.push(u8::try_from(more).expect("a level 1 match is at most 264 bytes"));
    }
    out.push(low);
    if far {
        out.extend(((back - 8191) as u16).to_be_bytes());
    }
}
