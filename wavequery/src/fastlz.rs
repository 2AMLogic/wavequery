//! A decompressor for FastLZ blocks, levels 1 and 2, written for this reader
//! from the MIT block format recorded in `docs/sources.md`.
//!
//! A block is a run of instructions, the first a literal run whose top three
//! bits name the level instead of an opcode. An opcode below 32 copies that
//! many bytes plus one from the block; any other copies a match from the
//! output already written, which may overlap the bytes it produces. Neither
//! level expands a byte into more than 255.

/// The distance from which level 2 spells a match with a 16-bit offset.
const L2_FAR: usize = 8191;

/// Decompress `src`, writing no more than `size` bytes. The output may be
/// shorter than `size`; the caller decides whether that is an error.
pub(crate) fn decompress(src: &[u8], size: usize) -> Result<Vec<u8>, &'static str> {
    let (&first, mut input) = src.split_first().ok_or("a FastLZ block is empty")?;
    let level_two = match first >> 5 {
        0 => false,
        1 => true,
        _ => return Err("a FastLZ block names an unknown level"),
    };
    let mut out = Vec::with_capacity(size);
    let mut opcode = first & 31;
    loop {
        if opcode < 32 {
            let run = usize::from(opcode) + 1;
            let (literals, rest) = input
                .split_at_checked(run)
                .ok_or("a FastLZ literal run is cut short")?;
            if run > size - out.len() {
                return Err("a FastLZ block holds more bytes than it declares");
            }
            out.extend_from_slice(literals);
            input = rest;
        } else {
            let mut byte = || {
                let (&next, rest) = input.split_first().ok_or("a FastLZ match is cut short")?;
                input = rest;
                Ok::<u8, &str>(next)
            };
            let mut length = usize::from(opcode >> 5) + 2;
            if opcode >> 5 == 7 {
                // Level 1 has one length byte; level 2 goes on past each 255.
                loop {
                    let more = byte()?;
                    length = length.saturating_add(usize::from(more));
                    if !level_two || more != 255 {
                        break;
                    }
                }
            }
            let high = usize::from(opcode & 31);
            let low = byte()?;
            let mut distance = (high << 8 | usize::from(low)) + 1;
            if level_two && high == 31 && low == 255 {
                let far = usize::from(byte()?) << 8 | usize::from(byte()?);
                distance = L2_FAR + far + 1;
            }
            let Some(mut from) = out.len().checked_sub(distance) else {
                return Err("a FastLZ match starts before the output");
            };
            if length > size - out.len() {
                return Err("a FastLZ block holds more bytes than it declares");
            }
            // An overlapping match repeats its last `distance` bytes, so it
            // is copied in pieces no longer than what is already there.
            while length > 0 {
                let piece = length.min(distance);
                out.extend_from_within(from..from + piece);
                from += piece;
                length -= piece;
            }
        }
        let Some((&next, rest)) = input.split_first() else {
            return Ok(out);
        };
        opcode = next;
        input = rest;
    }
}

#[cfg(test)]
mod tests {
    use super::decompress;

    /// The examples of the block format's own description.
    #[test]
    fn the_format_examples_decompress() {
        let cases: [(&[u8], &[u8]); 4] = [
            (&[0x02, 0x41, 0x42, 0x43], b"ABC"),
            (&[0x03, 0x41, 0x42, 0x43, 0x44, 0x20, 0x02], b"ABCDBCD"),
            (&[0x00, 0x61, 0x40, 0x00], b"aaaaa"),
            (&[0x01, 0x44, 0x45, 0xe0, 0x01, 0x01], b"DEDEDEDEDEDE"),
        ];
        for (packed, plain) in cases {
            assert_eq!(decompress(packed, plain.len()).unwrap(), plain);
        }
    }

    #[test]
    fn output_never_passes_the_size_asked_for() {
        // A literal run and a match, each one byte too long.
        assert!(decompress(&[0x02, 1, 2, 3], 2).is_err());
        assert!(decompress(&[0x00, 7, 0x40, 0x00], 4).is_err());
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..20_000 {
            let mut block: Vec<u8> = (0..next() % 64).map(|_| next() as u8).collect();
            if let Some(first) = block.first_mut() {
                // Both levels, not the unknown ones alone.
                *first = (*first & 31) | ((round % 2) << 5) as u8;
            }
            let size = (next() % 600) as usize;
            if let Ok(out) = decompress(&block, size) {
                assert!(out.len() <= size);
            }
        }
    }
}
