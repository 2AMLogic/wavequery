//! Delimited stdin request protocol (`===KEY===\n...`) and pure-`std` base64
//! decoder so `wavequery-wasm` stays 100% external-crate-free while accepting
//! both UTF-8 text (VCD, ASCII SPICE `.raw`) and binary SPICE `.raw` files.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatHint {
    Auto,
    Vcd,
    SpiceRaw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Base64,
}

#[derive(Debug)]
pub struct Request {
    pub format: FormatHint,
    pub plot_index: usize,
    pub signal: Option<String>,
    pub t_start: Option<f64>,
    pub t_end: Option<f64>,
    pub max_events: usize,
    pub threshold: Option<f64>,
    pub hysteresis: f64,
    pub settle_target: Option<f64>,
    pub settle_pct: f64,
    pub diff_time_tol_fs: u64,
    pub diff_abs_tol: f64,
    pub diff_rel_tol: f64,
    pub data: Vec<u8>,
    pub ref_data: Option<Vec<u8>>,
}

const KNOWN_SECTIONS: &[&str] = &[
    "FORMAT",
    "ENCODING",
    "REF_ENCODING",
    "PLOT_INDEX",
    "SIGNAL",
    "T_START",
    "T_END",
    "MAX_EVENTS",
    "THRESHOLD",
    "HYSTERESIS",
    "SETTLE_TARGET",
    "SETTLE_PCT",
    "DIFF_TIME_TOL_FS",
    "DIFF_ABS_TOL",
    "DIFF_REL_TOL",
    "DATA",
    "REF_DATA",
];

fn parse_section_header(line: &[u8]) -> Option<&'static str> {
    let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
    let inner = trimmed.strip_prefix(b"===")?.strip_suffix(b"===")?;
    let name = std::str::from_utf8(inner).ok()?;
    KNOWN_SECTIONS.iter().copied().find(|&k| k == name)
}

impl Request {
    pub fn parse(input: &[u8]) -> Result<Self, String> {
        let mut sections: Vec<(&'static str, &[u8])> = Vec::new();
        let mut current_key: Option<&'static str> = None;
        let mut section_start = 0usize;
        let mut pos = 0usize;

        while pos < input.len() {
            let line_end = input[pos..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(input.len(), |off| pos + off);
            let next_pos = (line_end + 1).min(input.len());
            if let Some(key) = parse_section_header(&input[pos..line_end]) {
                if let Some(prev_key) = current_key {
                    let body = strip_trailing_newline(&input[section_start..pos]);
                    sections.push((prev_key, body));
                }
                current_key = Some(key);
                section_start = next_pos;
            }
            pos = next_pos;
        }

        if let Some(prev_key) = current_key {
            let body = strip_trailing_newline(&input[section_start..]);
            sections.push((prev_key, body));
        } else {
            // Raw payload with no headers: auto-detect directly.
            return Ok(Self {
                format: FormatHint::Auto,
                plot_index: 0,
                signal: None,
                t_start: None,
                t_end: None,
                max_events: 512,
                threshold: None,
                hysteresis: 0.0,
                settle_target: None,
                settle_pct: 2.0,
                diff_time_tol_fs: 0,
                diff_abs_tol: 0.01,
                diff_rel_tol: 0.01,
                data: input.to_vec(),
                ref_data: None,
            });
        }

        let mut format = FormatHint::Auto;
        let mut encoding = Encoding::Utf8;
        let mut ref_encoding = Encoding::Utf8;
        let mut plot_index = 0usize;
        let mut signal = None;
        let mut t_start = None;
        let mut t_end = None;
        let mut max_events = 512usize;
        let mut threshold = None;
        let mut hysteresis = 0.0f64;
        let mut settle_target = None;
        let mut settle_pct = 2.0f64;
        let mut diff_time_tol_fs = 0u64;
        let mut diff_abs_tol = 0.01f64;
        let mut diff_rel_tol = 0.01f64;
        let mut raw_data: Option<&[u8]> = None;
        let mut raw_ref_data: Option<&[u8]> = None;

        for (key, body) in sections {
            match key {
                "DATA" => raw_data = Some(body),
                "REF_DATA" => {
                    if !body.iter().all(u8::is_ascii_whitespace) {
                        raw_ref_data = Some(body);
                    }
                }
                _ => {
                    let text = std::str::from_utf8(body)
                        .map_err(|_| format!("section {key} is not valid UTF-8"))?
                        .trim();
                    if text.is_empty() {
                        continue;
                    }
                    match key {
                        "FORMAT" => {
                            format = match text {
                                "auto" => FormatHint::Auto,
                                "vcd" => FormatHint::Vcd,
                                "spice_raw" | "raw" => FormatHint::SpiceRaw,
                                other => return Err(format!("unknown format '{other}'")),
                            };
                        }
                        "ENCODING" => {
                            encoding = parse_encoding(text)?;
                        }
                        "REF_ENCODING" => {
                            ref_encoding = parse_encoding(text)?;
                        }
                        "PLOT_INDEX" => {
                            plot_index = text
                                .parse::<usize>()
                                .map_err(|_| format!("invalid PLOT_INDEX '{text}'"))?;
                        }
                        "SIGNAL" => {
                            signal = Some(text.to_owned());
                        }
                        "T_START" => {
                            t_start = Some(parse_finite(text, "T_START")?);
                        }
                        "T_END" => {
                            t_end = Some(parse_finite(text, "T_END")?);
                        }
                        "MAX_EVENTS" => {
                            let parsed = text
                                .parse::<usize>()
                                .map_err(|_| format!("invalid MAX_EVENTS '{text}'"))?;
                            max_events = parsed.clamp(1, 4096);
                        }
                        "THRESHOLD" => {
                            threshold = Some(parse_finite(text, "THRESHOLD")?);
                        }
                        "HYSTERESIS" => {
                            hysteresis = parse_finite(text, "HYSTERESIS")?.max(0.0);
                        }
                        "SETTLE_TARGET" => {
                            settle_target = Some(parse_finite(text, "SETTLE_TARGET")?);
                        }
                        "SETTLE_PCT" => {
                            settle_pct = parse_finite(text, "SETTLE_PCT")?.clamp(0.01, 50.0);
                        }
                        "DIFF_TIME_TOL_FS" => {
                            diff_time_tol_fs = text
                                .parse::<u64>()
                                .map_err(|_| format!("invalid DIFF_TIME_TOL_FS '{text}'"))?;
                        }
                        "DIFF_ABS_TOL" => {
                            diff_abs_tol = parse_finite(text, "DIFF_ABS_TOL")?.max(0.0);
                        }
                        "DIFF_REL_TOL" => {
                            diff_rel_tol = parse_finite(text, "DIFF_REL_TOL")?.max(0.0);
                        }
                        _ => {}
                    }
                }
            }
        }

        let data_slice = raw_data.ok_or_else(|| String::from("missing ===DATA=== section"))?;
        let data = decode_payload(data_slice, encoding)?;
        let ref_data = match raw_ref_data {
            Some(bytes) => Some(decode_payload(bytes, ref_encoding)?),
            None => None,
        };

        Ok(Self {
            format,
            plot_index,
            signal,
            t_start,
            t_end,
            max_events,
            threshold,
            hysteresis,
            settle_target,
            settle_pct,
            diff_time_tol_fs,
            diff_abs_tol,
            diff_rel_tol,
            data,
            ref_data,
        })
    }

    pub fn resolved_format(&self) -> FormatHint {
        match self.format {
            FormatHint::Auto => sniff_format(&self.data),
            explicit => explicit,
        }
    }
}

fn strip_trailing_newline(bytes: &[u8]) -> &[u8] {
    let without_lf = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    without_lf.strip_suffix(b"\r").unwrap_or(without_lf)
}

fn parse_encoding(text: &str) -> Result<Encoding, String> {
    match text {
        "utf8" | "ascii" | "raw" => Ok(Encoding::Utf8),
        "base64" => Ok(Encoding::Base64),
        other => Err(format!("unknown encoding '{other}'")),
    }
}

fn parse_finite(text: &str, name: &str) -> Result<f64, String> {
    let v = text
        .parse::<f64>()
        .map_err(|_| format!("invalid {name} '{text}'"))?;
    if !v.is_finite() {
        return Err(format!("{name} must be finite"));
    }
    Ok(v)
}

fn decode_payload(bytes: &[u8], encoding: Encoding) -> Result<Vec<u8>, String> {
    match encoding {
        Encoding::Utf8 => Ok(bytes.to_vec()),
        Encoding::Base64 => decode_base64(bytes),
    }
}

pub fn sniff_format(bytes: &[u8]) -> FormatHint {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let head = &bytes[start..];
    if head.starts_with(b"Title:") {
        FormatHint::SpiceRaw
    } else {
        FormatHint::Vcd
    }
}

/// Pure-`std` RFC 4648 base64 decoder ignoring ASCII whitespace.
pub fn decode_base64(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut quartet = [0u8; 4];
    let mut count = 0usize;
    let mut pad = 0usize;

    for &byte in input {
        if byte.is_ascii_whitespace() {
            continue;
        }
        let val = if byte == b'=' {
            pad += 1;
            0
        } else {
            if pad > 0 {
                return Err(String::from("unexpected base64 character after padding"));
            }
            match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(format!("invalid base64 byte 0x{byte:02x}")),
            }
        };
        quartet[count] = val;
        count += 1;
        if count == 4 {
            out.push((quartet[0] << 2) | (quartet[1] >> 4));
            if pad < 2 {
                out.push((quartet[1] << 4) | (quartet[2] >> 2));
            }
            if pad == 0 {
                out.push((quartet[2] << 6) | quartet[3]);
            } else if pad > 2 {
                return Err(String::from("invalid base64 padding length"));
            }
            count = 0;
            if pad > 0 {
                // Ensure only whitespace follows padding.
                pad = 4;
            }
        }
    }
    if count != 0 {
        return Err(String::from("truncated base64 payload"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_binary_bytes() {
        assert_eq!(decode_base64(b"d2F2ZXF1ZXJ5").unwrap(), b"wavequery");
        assert_eq!(decode_base64(b"YWJjZA==").unwrap(), b"abcd");
        assert_eq!(decode_base64(b"YWI=\n").unwrap(), b"ab");
    }

    #[test]
    fn parses_delimited_request_and_sniffs_format() {
        let payload = b"===FORMAT===\nauto\n===THRESHOLD===\n1.65\n===SETTLE_PCT===\n2.0\n===DATA===\nTitle: test\nPlotname: Transient Analysis\n";
        let req = Request::parse(payload).unwrap();
        assert_eq!(req.resolved_format(), FormatHint::SpiceRaw);
        assert_eq!(req.threshold, Some(1.65));
        assert_eq!(req.settle_pct, 2.0);
        assert!(req.data.starts_with(b"Title: test"));
    }
}
