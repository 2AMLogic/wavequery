//! The FST reader against the VCD reader, and against hostile files.

mod common;

use common::fst_writer as w;
use common::{close, dump_blocks_vcd, one_change_per_line, repeating_vcd, vcd_corpus, Scratch};
use serde_json::{json, Value as Json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use wavequery::assert::Manifest;
use wavequery::fst::{is_fst, parse_fst, ErrorKind, MAX_BLOCK_BYTES};
use wavequery::model::{BitRange, Logic, TimeUnit, Timescale, Value, VarKind};
use wavequery::parse_vcd;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fst")
}

/// `vcd2fst`, from `VCD2FST` or the path, where the converter is installed.
fn vcd2fst() -> Option<&'static PathBuf> {
    static TOOL: OnceLock<Option<PathBuf>> = OnceLock::new();
    TOOL.get_or_init(|| {
        if let Some(path) = std::env::var_os("VCD2FST") {
            return Some(PathBuf::from(path));
        }
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("vcd2fst"))
                .find(|candidate| candidate.is_file())
        })
    })
    .as_ref()
}

enum Conversion {
    Converted(Vec<u8>),
    Rejected(String),
    Missing,
}

/// The FST for corpus entry `name`: what `vcd2fst` writes for it where the
/// converter is installed, else the committed conversion of
/// `tests/fixtures/fst/`. A converter that exits without writing a
/// hierarchy rejected the VCD.
fn conversion(name: &str, vcd: &str) -> Conversion {
    let bytes = match vcd2fst() {
        Some(tool) => convert(tool, name, &one_change_per_line(vcd)),
        None => std::fs::read(fixtures().join(format!("{name}.fst"))).ok(),
    };
    match bytes {
        Some(bytes) if has_hierarchy(&bytes) => Conversion::Converted(bytes),
        Some(bytes) => Conversion::Rejected(format!(
            "vcd2fst wrote {} bytes without a hierarchy or geometry block",
            bytes.len()
        )),
        None => Conversion::Missing,
    }
}

fn convert(tool: &Path, name: &str, vcd: &str) -> Option<Vec<u8>> {
    let source = Scratch::write(&format!("{name}.vcd"), vcd);
    let target = source.path().with_extension("fst");
    let output = Command::new(tool)
        .arg(source.path())
        .arg(&target)
        .output()
        .expect("vcd2fst runs");
    match (output.status.code(), std::fs::read(&target)) {
        (Some(0), Ok(bytes)) => Some(bytes),
        _ => None,
    }
}

fn has_hierarchy(bytes: &[u8]) -> bool {
    let blocks = lengths(bytes);
    blocks.iter().any(|(block, _)| *block == 3)
        && blocks.iter().any(|(block, _)| matches!(block, 4 | 6 | 7))
}

/// The VCDs a conversion exists for, as `(name, vcd, fst)`.
fn converted() -> Vec<(String, String, Vec<u8>)> {
    vcd_corpus()
        .into_iter()
        .filter_map(|(name, vcd)| match conversion(name, &vcd) {
            Conversion::Converted(fst) => Some((name.to_owned(), vcd, fst)),
            _ => None,
        })
        .collect()
}

fn strip(value: &mut Json, keys: &[&str]) {
    match value {
        Json::Object(map) => {
            for key in keys {
                map.remove(*key);
            }
            for child in map.values_mut() {
                strip(child, keys);
            }
        }
        Json::Array(items) => items.iter_mut().for_each(|item| strip(item, keys)),
        _ => {}
    }
}

/// The frame value an FST writer gives a signal nothing was written to:
/// all `x`, or NaN.
fn is_frame_filler(value: &Json) -> bool {
    match value.as_str() {
        Some(text) => !text.is_empty() && text.chars().all(|c| c == 'x') || text == "NaN",
        None => false,
    }
}

/// Drops from the FST answer an `x` at the trace's start that the VCD
/// answer lacks: the frame of a block, where the VCD reader has no value.
fn drop_filler(vcd: &mut Json, fst: &mut Json) {
    let starts_later = vcd["events"]
        .as_array()
        .and_then(|events| events.first())
        .is_none_or(|first| first["at"].as_u64().is_some_and(|at| at > 0));
    let filler = fst["events"]
        .as_array()
        .and_then(|events| events.first())
        .is_some_and(|first| first["at"].as_u64() == Some(0) && is_frame_filler(&first["value"]));
    if starts_later && filler {
        fst["events"].as_array_mut().unwrap().remove(0);
    }
}

fn wq(args: &[&str]) -> (i32, Json) {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_wq"))
        .args(args)
        .output()
        .expect("wq runs");
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr).into_owned()
    } else {
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let code = output.status.code().expect("wq exits with a status");
    let document = serde_json::from_str(text.trim_end()).expect("one JSON document");
    (code, document)
}

/// What `wq` answers about `file`: `info`, `signals`, the transitions of
/// every signal, and a diff of the file against itself.
fn answers(file: &str) -> Vec<(Vec<String>, i32, Json)> {
    let copy = Scratch::write("copy", std::fs::read(file).unwrap());
    let copy = copy.arg();
    let plain = [
        vec!["info", file],
        vec!["signals", file, "--limit", "100000"],
        vec!["diff", file, &copy],
    ];
    let mut out: Vec<(Vec<String>, i32, Json)> = Vec::new();
    for args in plain {
        let (code, document) = wq(&args);
        out.push((spell(&args), code, document));
    }
    let signals = out[1].2["signals"]
        .as_array()
        .expect("a signals list")
        .len();
    for index in 0..signals {
        let signal = format!("#{index}");
        let args = vec![
            "transitions",
            file,
            "--signal",
            &signal,
            "--max-events",
            "1000000",
        ];
        let (code, document) = wq(&args);
        out.push((spell(&args), code, document));
    }
    out
}

fn spell(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The same answer, once the file's name, format and converter stamp are
/// gone: `date` and `version` are compared only where the VCD declares them.
fn agree(vcd: &str, fst: &str, name: &str) -> Result<(), String> {
    let vcd_trace =
        parse_vcd(std::fs::read(vcd).unwrap().as_slice()).map_err(|error| error.to_string())?;
    let mut skip = vec!["file", "format"];
    if vcd_trace.date.is_none() {
        skip.push("date");
    }
    if vcd_trace.version.is_none() {
        skip.push("version");
    }
    if vcd_trace.timescale.is_none() {
        skip.extend(["timescale", "end_fs"]);
    }
    let left = answers(vcd);
    let right = answers(fst);
    // An FST file always has a timescale; a VCD without one cannot be diffed.
    let without = |answers: Vec<(Vec<String>, i32, Json)>| {
        answers
            .into_iter()
            .filter(|(args, _, _)| vcd_trace.timescale.is_some() || args[0] != "diff")
            .collect::<Vec<_>>()
    };
    let (left, right) = (without(left), without(right));
    assert_eq!(left.len(), right.len(), "{name}");
    for ((args, status, mut a), (_, other, mut b)) in left.into_iter().zip(right) {
        strip(&mut a, &skip);
        strip(&mut b, &skip);
        if args[0] == "transitions" {
            drop_filler(&mut a, &mut b);
        }
        if status != other || a != b {
            return Err(format!(
                "{name}: `wq {}` on the VCD:\n  {status} {a}\non the FST:\n  {other} {b}",
                args.join(" ")
            ));
        }
    }
    Ok(())
}

/// Writes `tests/fixtures/fst/` when `WQ_FST_FIXTURES` names a directory:
/// every corpus VCD `vcd2fst` converts with its conversion, and the counter
/// trace under each compression `vcd2fst` offers. A VCD the converter
/// refuses, crashes on or leaves without a hierarchy leaves no file. Run
/// through `tests/fixtures/fst/generate.sh`.
#[test]
fn regenerate_fixtures() {
    let Ok(dir) = std::env::var("WQ_FST_FIXTURES") else {
        return;
    };
    let tool = vcd2fst().expect("vcd2fst: set VCD2FST or put it on PATH");
    let dir = Path::new(&dir);
    for entry in std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        // The fixtures in subdirectories have generators of their own.
        if path.is_dir() {
            continue;
        }
        if path.file_name().is_some_and(|name| name != "generate.sh") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let mut cases = vcd_corpus();
    cases.push(("dump_blocks", dump_blocks_vcd()));
    let target = dir.join("conversion.fst");
    for (name, vcd) in &cases {
        let vcd = one_change_per_line(vcd);
        let source = dir.join(format!("{name}.vcd"));
        std::fs::write(&source, &vcd).unwrap();
        let converted = std::panic::catch_unwind(|| {
            Command::new(tool)
                .arg(&source)
                .arg(&target)
                .output()
                .unwrap()
        })
        .is_ok_and(|output| output.status.success());
        let bytes = std::fs::read(&target).unwrap_or_default();
        let _ = std::fs::remove_file(&target);
        let _ = std::fs::remove_file(dir.join(format!("{name}.fst.hier")));
        if converted && has_hierarchy(&bytes) {
            std::fs::write(dir.join(format!("{name}.fst")), &bytes).unwrap();
        } else {
            println!("{name}: no FST from vcd2fst");
            std::fs::remove_file(&source).unwrap();
        }
    }
    let status = Command::new(tool)
        .arg(fixtures().join("inputs/strings.vcd"))
        .arg(dir.join("strings.fst"))
        .status()
        .unwrap();
    assert!(status.success(), "converting the string fixture");
    let counter = one_change_per_line(&vcd_corpus().remove(0).1);
    let source = dir.join("counter.vcd");
    std::fs::write(&source, &counter).unwrap();
    for (flag, variant) in [("-Z", "zlib"), ("-c", "gzip"), ("-F", "fastlz")] {
        let output = Command::new(tool)
            .arg(flag)
            .arg(&source)
            .arg(dir.join(format!("counter_{variant}.fst")))
            .output()
            .unwrap();
        assert!(output.status.success(), "{variant}: {:?}", output);
    }
    std::fs::remove_file(source).unwrap();
    // Records long and regular enough that `-F` compresses them.
    let source = dir.join("repeating_fastlz.vcd");
    std::fs::write(&source, one_change_per_line(&repeating_vcd())).unwrap();
    let output = Command::new(tool)
        .arg("-F")
        .arg(&source)
        .arg(dir.join("repeating_fastlz.fst"))
        .output()
        .unwrap();
    assert!(output.status.success(), "repeating_fastlz: {output:?}");
    println!("wrote fixtures to {}", dir.display());
}

#[test]
fn the_committed_conversions_cover_the_corpus() {
    let names: Vec<String> = vcd_corpus()
        .iter()
        .filter(|(name, vcd)| matches!(conversion(name, vcd), Conversion::Converted(_)))
        .map(|(name, _)| format!("{name}.fst"))
        .chain(
            [
                "dump_blocks.fst",
                "counter_zlib.fst",
                "counter_gzip.fst",
                "counter_fastlz.fst",
                "repeating_fastlz.fst",
                "strings.fst",
            ]
            .map(str::to_owned),
        )
        .collect();
    let committed: Vec<String> = committed_fixtures()
        .into_iter()
        .map(|(name, _)| name + ".fst")
        .collect();
    let mut names = names;
    names.sort();
    assert_eq!(
        committed, names,
        "run wavequery/tests/fixtures/fst/generate.sh"
    );
}

#[test]
fn each_compression_the_converter_offers_is_read() {
    let counter = &vcd_corpus()[0].1;
    let expected = parse_vcd(counter.as_bytes()).unwrap();
    for variant in ["counter_zlib", "counter_gzip", "counter_fastlz"] {
        let bytes = std::fs::read(fixtures().join(format!("{variant}.fst"))).unwrap();
        assert!(is_fst(&bytes), "{variant}");
        same_trace(variant, &expected, &parse_fst(&bytes).unwrap()).unwrap();
    }
}

#[test]
fn malformed_gzip_headers_keep_their_framing_diagnostics() {
    for (fixture, block) in [("counter_gzip.fst", 254), ("counter_zlib.fst", 4)] {
        let bytes = std::fs::read(fixtures().join(fixture)).unwrap();
        let (_, length_at) = lengths(&bytes)
            .into_iter()
            .find(|&(kind, _)| kind == block)
            .unwrap();
        // The block length and the uncompressed size precede the member.
        let member = length_at + 16;
        let header_error_at = if block == 254 { member } else { length_at - 1 };
        for (field, value) in [(2, 0), (3, 0x08)] {
            let mut malformed = bytes.clone();
            malformed[member + field] = value;
            let error = parse_fst(&malformed).unwrap_err();
            assert_eq!(error.offset, header_error_at as u64, "{fixture}: {error}");
            assert!(
                matches!(&error.kind, ErrorKind::Unsupported(msg) if msg == "a gzip header with options"),
                "{fixture}: {error}"
            );
        }

        // Leave the bytes in place but end the block one byte short of a header.
        let short = patched(&bytes, length_at, 16 + 9);
        let error = parse_fst(&short).unwrap_err();
        if block == 254 {
            assert_eq!(error.offset, 0, "{fixture}: {error}");
            assert!(
                matches!(&error.kind, ErrorKind::Corrupt(msg) if msg == "the gzip wrapper runs past the end of the file"),
                "{fixture}: {error}"
            );
        } else {
            assert_eq!(error.offset, header_error_at as u64, "{fixture}: {error}");
            assert!(
                matches!(&error.kind, ErrorKind::Unsupported(msg) if msg == "a gzip header with options"),
                "{fixture}: {error}"
            );
        }
    }
}

#[test]
fn fastlz_compressed_records_read_as_their_vcd() {
    // Every record of `counter_fastlz.fst` is stored raw; these are not.
    let source = std::fs::read_to_string(fixtures().join("repeating_fastlz.vcd")).unwrap();
    assert_eq!(source, one_change_per_line(&repeating_vcd()));
    let mut bytes = std::fs::read(fixtures().join("repeating_fastlz.fst")).unwrap();
    let expected = parse_vcd(source.as_bytes()).unwrap();
    same_trace("repeating_fastlz", &expected, &parse_fst(&bytes).unwrap()).unwrap();

    // Read as zlib the same records fail, so they really are compressed.
    let data = lengths(&bytes)
        .into_iter()
        .find(|(block, _)| matches!(block, 1 | 5 | 8))
        .unwrap()
        .1;
    let pack = data + bytes[data..].iter().position(|&byte| byte == b'F').unwrap();
    bytes[pack] = b'Z';
    let error = parse_fst(&bytes).expect_err("FastLZ records are not zlib");
    assert!(matches!(error.kind, ErrorKind::Decompress(_)), "{error}");
}

/// The record of an 8-bit vector whose change `i` puts the value `i % 256`
/// one time table entry after the change before: 9 bytes a change.
fn counting_record(changes: usize) -> Vec<u8> {
    (0..changes)
        .flat_map(|i| w::vector(u32::from(i > 0), format!("{:08b}", i % 256).as_bytes()))
        .collect()
}

/// A file with one 8-bit vector whose FastLZ record declares `declared`
/// bytes and holds `stream`, over a time table of `times` entries.
fn fastlz_file(declared: u64, stream: &[u8], times: u64) -> Vec<u8> {
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 16, "v", 8, 0);
    w::upscope(&mut hier);
    let record = [w::uvar(declared), stream.to_vec()].concat();
    let times: Vec<u64> = (0..times).collect();
    let end = times.len() as u64 - 1;
    let mut file = w::header(end, -9, "writer", "");
    file.extend(w::packed_section(
        b'F',
        0,
        end,
        &[8],
        &times,
        Some(&w::frame_of(&[8])),
        &[(0, record)],
    ));
    file.extend(w::geometry(&[8]));
    file.extend(w::hierarchy(&hier));
    w::finish(file)
}

/// Checks that change `i` of the file's one signal holds `value(i)`.
fn holds(file: &[u8], changes: usize, value: impl Fn(usize) -> usize) {
    let trace = parse_fst(file).unwrap();
    let v = trace.find(&["top"], "v", None).unwrap();
    assert_eq!(trace.end_time, changes as u64 - 1);
    for i in 0..changes {
        let expected = format!("{:08b}", value(i) % 256);
        assert_eq!(
            trace.value_at(v.signal, i as u64),
            Some(&Value::Vector(vector(&expected))),
            "change {i}"
        );
    }
}

#[test]
fn fastlz_level_1_records_decode() {
    // 100 changes spelled out; changes 1 to 10 again, from 891 bytes back;
    // then the last of them 20 times more, each match over its own output.
    let mut stream = Vec::new();
    w::fastlz_literals(&mut stream, &counting_record(100));
    w::fastlz_match(&mut stream, 1, 90, 891);
    w::fastlz_match(&mut stream, 1, 180, 9);
    // A short match: all but the last digit of the change before.
    w::fastlz_match(&mut stream, 1, 8, 9);
    w::fastlz_literals(&mut stream, b"1");
    let file = fastlz_file(131 * 9, &stream, 131);
    holds(&file, 131, |i| match i {
        0..100 => i,
        100..110 => i - 99,
        110..130 => 10,
        _ => 11,
    });
}

#[test]
fn fastlz_level_2_records_decode() {
    // 1000 changes spelled out; changes 1 to 10 again, from 8991 bytes back,
    // past what 13 bits reach; then the last of them 40 times more, a match
    // over its own output whose length takes a second byte.
    let mut stream = Vec::new();
    w::fastlz_literals(&mut stream, &counting_record(1000));
    stream[0] |= 1 << 5;
    w::fastlz_match(&mut stream, 2, 90, 8991);
    w::fastlz_match(&mut stream, 2, 360, 9);
    let file = fastlz_file(1050 * 9, &stream, 1050);
    holds(&file, 1050, |i| match i {
        0..1000 => i,
        1000..1010 => i - 999,
        _ => 10,
    });
}

#[test]
fn malformed_fastlz_records_are_typed_errors() {
    let plain = counting_record(2);
    let mut good = Vec::new();
    w::fastlz_literals(&mut good, &plain);
    holds(&fastlz_file(18, &good, 2), 2, |i| i);

    let after = |instruction: &[u8]| [&good[..], instruction].concat();
    let mut unknown_level = good.clone();
    unknown_level[0] |= 2 << 5;
    let cases: [(&str, u64, Vec<u8>); 11] = [
        ("an empty stream", 18, vec![]),
        ("a cut literal run", 18, good[..good.len() - 1].to_vec()),
        ("a match with no offset", 27, after(&[0x20])),
        ("a long match with no length", 27, after(&[0xe0])),
        ("a long match with no offset", 27, after(&[0xe0, 0])),
        ("a match before the output", 27, after(&[0x20, 18])),
        ("an unknown level", 18, unknown_level),
        ("a literal past the length", 17, good.clone()),
        ("a match past the length", 20, after(&[0x20, 8])),
        ("an output short of the length", 19, good.clone()),
        // Level 2 spells a far offset in two more bytes.
        ("a far match cut short", 27, {
            let mut stream = after(&[0x3f, 255, 0]);
            stream[0] |= 1 << 5;
            stream
        }),
    ];
    for (what, declared, stream) in cases {
        let error = parse_fst(&fastlz_file(declared, &stream, 3))
            .err()
            .unwrap_or_else(|| panic!("{what} parses"));
        assert!(
            matches!(error.kind, ErrorKind::Decompress(_) | ErrorKind::Corrupt(_)),
            "{what}: {error:?}"
        );
    }
    for declared in [30_000, MAX_BLOCK_BYTES + 1, u64::MAX] {
        let error = parse_fst(&fastlz_file(declared, &good, 3)).unwrap_err();
        assert!(
            matches!(error.kind, ErrorKind::Limit(_)),
            "{declared}: {error:?}"
        );
    }
}

#[test]
fn the_corpus_reads_the_same_through_both_readers() {
    let cases = converted();
    let mut compared = 0;
    let mut rejected = Vec::new();
    for (name, vcd) in vcd_corpus() {
        if let Conversion::Rejected(reason) = conversion(name, &vcd) {
            rejected.push(format!("{name}: {reason}"));
        }
    }
    let mut failures = Vec::new();
    for (name, vcd, fst) in &cases {
        let expected = parse_vcd(vcd.as_bytes()).expect("the corpus is valid VCD");
        let reflowed = parse_vcd(one_change_per_line(vcd).as_bytes()).unwrap();
        if let Err(difference) =
            same_trace(&format!("{name} (one change a line)"), &expected, &reflowed)
        {
            failures.push(difference);
            continue;
        }
        let actual = parse_fst(fst).unwrap_or_else(|error| panic!("{name}: {error}"));
        compared += 1;
        if let Err(difference) = same_trace(name, &expected, &actual) {
            failures.push(difference);
        }
    }
    println!(
        "compared {compared} corpus VCDs against their FST conversions; {} rejected by vcd2fst",
        rejected.len()
    );
    for line in &rejected {
        println!("  rejected: {line}");
    }
    assert!(compared > 0, "no corpus VCD was compared");
    assert!(
        failures.is_empty(),
        "{} traces differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Whether `value` is what an FST writer puts in a frame for a signal
/// nothing was written to: all `x`, or NaN.
fn is_filler_value(value: &Value) -> bool {
    match value {
        Value::Scalar(Logic::X) => true,
        Value::Vector(bits) => bits.to_string().chars().all(|c| c == 'x'),
        Value::Real(real) => real.is_nan(),
        _ => false,
    }
}

/// Both traces as one text, leaving out the header strings and the
/// timescale the VCD does not declare (a converter stamps its own), and
/// a frame value the FST gives a signal the VCD has no value for yet.
fn same_trace(
    name: &str,
    expected: &wavequery::Trace,
    actual: &wavequery::Trace,
) -> Result<(), String> {
    let start = actual
        .declarations()
        .iter()
        .filter_map(|declaration| actual.transitions(declaration.signal).unwrap().first())
        .map(|change| change.time)
        .min()
        .unwrap_or(0);
    let describe = |trace: &wavequery::Trace, frame: bool| {
        let mut text = format!("end {}", trace.end_time);
        if expected.date.is_some() {
            text.push_str(&format!(" date {:?}", trace.date));
        }
        if expected.version.is_some() {
            text.push_str(&format!(" version {:?}", trace.version));
        }
        if expected.timescale.is_some() {
            text.push_str(&format!(" timescale {:?}", trace.timescale));
        }
        for (index, scope) in trace.scopes().iter().enumerate() {
            text.push_str(&format!(
                " {} {:?} parent {:?}",
                trace.scope_path(Some(index)),
                scope.kind,
                scope.parent
            ));
        }
        for declaration in trace.declarations() {
            text.push_str(&format!(
                " {} {:?} {} {:?} #{:?}",
                trace.display_path(declaration),
                declaration.kind,
                declaration.width,
                declaration.range,
                declaration.signal
            ));
            for change in trace.transitions(declaration.signal).unwrap() {
                let filler = frame
                    && change.time == start
                    && is_filler_value(&change.value)
                    && expected
                        .transitions(declaration.signal)
                        .unwrap()
                        .first()
                        .is_none_or(|first| first.time > start);
                if !filler {
                    text.push_str(&format!(" {:?}={:?}", change.time, change.value));
                }
            }
        }
        text
    };
    let (left, right) = (describe(expected, false), describe(actual, true));
    if left != right {
        return Err(format!("{name}:\n--- VCD\n{left}\n--- FST\n{right}"));
    }
    Ok(())
}

#[test]
fn wq_answers_the_same_on_the_fst_as_on_the_vcd() {
    let cases = converted();
    let mut failures = Vec::new();
    let mut compared = 0;
    for (name, vcd, fst) in &cases {
        let vcd_file = Scratch::write(&format!("{name}.vcd"), vcd);
        let fst_file = Scratch::write(&format!("{name}.fst"), fst);
        compared += 1;
        if let Err(difference) = agree(&vcd_file.arg(), &fst_file.arg(), name) {
            failures.push(difference);
        }
    }
    println!("`wq` compared {compared} corpus VCDs against their FST conversions");
    assert!(compared > 0, "no corpus VCD was compared");
    assert!(
        failures.is_empty(),
        "{} cases differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// `wq activity` on a VCD and on an FST with the same timescale and the same
/// decoded timeline: the reports agree once the file and the format go.
fn activities_agree(vcd: &Scratch, fst: &Scratch, args: &[&str], name: &str) -> Json {
    let run = |file: &Scratch| {
        let path = file.arg();
        let mut own = vec!["activity", path.as_str()];
        own.extend(args.iter().copied());
        wq(&own)
    };
    let (vcd_status, mut left) = run(vcd);
    let (fst_status, mut right) = run(fst);
    assert_eq!((vcd_status, fst_status), (0, 0), "{name}: {left} / {right}");
    strip(&mut left, &["file", "format"]);
    strip(&mut right, &["file", "format"]);
    assert_eq!(left, right, "{name}");
    assert!(
        left["seconds"].is_number(),
        "{name}: the window has a timescale"
    );
    left
}

#[test]
fn activity_agrees_between_a_vcd_and_its_fst() {
    // The committed conversions whose timelines equal their VCD's, in scopes
    // that cover them, with the timescale both files declare.
    for (name, scope) in [
        ("counter", "top"),
        ("timescales", ""),
        ("timescale_100fs", ""),
    ] {
        let (_, vcd, fst) = converted()
            .into_iter()
            .find(|(converted, _, _)| converted == name)
            .expect("a conversion of the corpus");
        let vcd_file = Scratch::write(&format!("{name}.vcd"), vcd);
        let fst_file = Scratch::write(&format!("{name}.fst"), fst);
        activities_agree(&vcd_file, &fst_file, &["--scope", scope], name);
    }

    // An FST laid out by hand, as a converter writes a `$dumpvars` block at
    // the first tick: the frame holds the values in force at tick 0 and the
    // records start at 5. One repeats the frame's value, one the value a
    // write at 5 left in force, and the bus takes three values at 5.
    const WIRE: u8 = 16;
    const REG: u8 = 5;
    let vcd = "$timescale 1 ns $end $scope module top $end $var wire 1 ! clk $end \
         $var reg 2 \" data [1:0] $end $var wire 1 # en $end $upscope $end $enddefinitions $end \
         $dumpvars 0! b00 \" 1# $end \
         #5 1! b01 \" b00 \" b10 \" 1# #7 bxz \" #10 1! b11 \" 0# #12 0! #20";
    let widths = [1u32, 2, 1];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, WIRE, "clk", 1, 0);
    w::var(&mut hier, REG, "data [1:0]", 2, 0);
    w::var(&mut hier, WIRE, "en", 1, 0);
    w::upscope(&mut hier);
    let records: Vec<(usize, Vec<u8>)> = vec![
        (
            0,
            [
                w::one_bit(0, b'1'),
                w::one_bit(2, b'1'),
                w::one_bit(1, b'0'),
            ]
            .concat(),
        ),
        (
            1,
            [
                w::vector(0, b"01"),
                w::vector(0, b"00"),
                w::vector(0, b"10"),
                w::vector(1, b"xz"),
                w::vector(1, b"11"),
            ]
            .concat(),
        ),
        (2, [w::one_bit(0, b'1'), w::one_bit(2, b'0')].concat()),
    ];
    let frame: &[u8] = b"0001";
    let data = w::section(0, 12, &widths, &[5, 7, 10, 12], Some(frame), &records);
    let mut file = w::header(20, -9, "writer", "");
    file.extend(data);
    file.extend(w::geometry(&widths));
    file.extend(w::hierarchy(&hier));
    let vcd_file = Scratch::write("switching.vcd", vcd);
    let fst_file = Scratch::write("switching.fst", w::finish(file));

    // The whole trace, then the window the README's counting rules describe.
    let report = activities_agree(&vcd_file, &fst_file, &["--scope", "top"], "switching");
    assert_eq!(report["skipped"], 0);
    let bus = &report["signals"][1];
    assert_eq!(bus["name"], "top.data[1:0]");
    let report = activities_agree(
        &vcd_file,
        &fst_file,
        &[
            "--signals",
            "top.clk,top.en,top.data[1:0]",
            "--start",
            "2",
            "--end",
            "10",
        ],
        "switching, [2, 10]",
    );
    let signals = report["signals"].as_array().unwrap();
    let (clk, en, bus) = (&signals[0], &signals[1], &signals[2]);
    // Five changes of which two have zero width, five distinct values and
    // three known toggles; the dwell of the high bit is 3, 2, 3, 0.
    for (field, value) in [
        ("changes", json!(5)),
        ("zero_width", json!(2)),
        ("first_change", json!(5)),
        ("last_change", json!(10)),
        ("known_toggles", json!(3)),
        ("distinct_values", json!(5)),
    ] {
        assert_eq!(bus[field], value, "{field}");
    }
    assert_eq!(
        bus["bits"][1]["dwell_ticks"],
        json!({"0": 3, "1": 2, "x": 3, "z": 0})
    );
    assert_eq!(
        bus["bits"][0]["dwell_ticks"],
        json!({"0": 5, "1": 0, "x": 0, "z": 3})
    );
    // Eight ticks of 1 ns.
    close(&report["seconds"], 8e-9);
    close(&bus["changes_per_second"], 6.25e8);
    close(&bus["zero_width_per_second"], 2.5e8);
    // The repeated writes, at 5 and at 10, are inert: one change each.
    for (signal, changes, first, last) in [(clk, 1, 5, 5), (en, 1, 10, 10)] {
        assert_eq!(signal["changes"], changes, "{}", signal["name"]);
        assert_eq!(signal["first_change"], first, "{}", signal["name"]);
        assert_eq!(signal["last_change"], last, "{}", signal["name"]);
        assert_eq!(signal["distinct_values"], 2, "{}", signal["name"]);
    }
    // A VCD without a timescale has no rates, so no FST conversion of one
    // can agree with it on rates: an FST file always carries a timescale.
    let plain = Scratch::write(
        "plain.vcd",
        "$var wire 1 ! a $end $enddefinitions $end 0! #3 1! #5 1!",
    );
    let (status, plain) = wq(&["activity", &plain.arg(), "--signals", "a"]);
    assert_eq!(status, 0);
    assert_eq!(plain["timescale"], Json::Null);
    assert_eq!(plain["seconds"], Json::Null);
    assert_eq!(plain["signals"][0]["changes_per_second"], Json::Null);
    assert_eq!(
        plain["signals"][0]["bits"][0]["rising_per_second"],
        Json::Null
    );
    assert_eq!(plain["signals"][0]["changes"], 1);
}

#[test]
fn assert_verdicts_match_on_both_files() {
    let Some((_, vcd, fst)) = converted()
        .into_iter()
        .find(|(name, _, _)| name == "counter")
    else {
        panic!("the counter corpus entry has no FST");
    };
    let vcd_file = Scratch::write("counter.vcd", vcd);
    let fst_file = Scratch::write("counter.fst", fst);
    let manifest = |path: &str| {
        Manifest::from_json(&format!(
            r#"{{"targets":[{{"source":"files","paths":["{path}"]}}],"assertions":[
                {{"id":"clk_low_at_10","kind":"equals","signal":"top.clk","expected":"0","times":[10]}},
                {{"id":"reset_released","kind":"no_x_z","signal":"top.rst_n","start":4}},
                {{"id":"count_known","kind":"no_x_z","signal":"top.count[7:0]","start":2}},
                {{"id":"valid_at_rising_edges","kind":"equals","signal":"top.valid","expected":"1","clock":"top.clk","edge":"rising","start":6,"end":20}},
                {{"id":"ready_is_one_at_20","kind":"equals","signal":"top.ready","expected":"1","times":[20]}},
                {{"id":"data_alias","kind":"equals","signal":"top.sink.data[0:7]","expected":"00000001","times":[15]}}
            ]}}"#
        ))
        .unwrap()
    };
    let vcd_report = manifest(&vcd_file.arg()).run().to_json().unwrap();
    let fst_report = manifest(&fst_file.arg()).run().to_json().unwrap();
    println!("vcd: {vcd_report}");
    println!("fst: {fst_report}");
    assert_eq!(
        fst_report.replace(&fst_file.arg(), &vcd_file.arg()),
        vcd_report
    );
    assert!(vcd_report.contains("\"pass\":true"), "{vcd_report}");
}

#[test]
fn dump_blocks_are_kept_in_the_fst_and_skipped_in_the_vcd() {
    // `$dumpall` and `$dumpoff` changes: the VCD reader skips them, and the
    // converter keeps them, with a blackout block where dumping was off.
    let vcd = dump_blocks_vcd();
    let Conversion::Converted(fst) = conversion("dump_blocks", &vcd) else {
        panic!("the dump-block VCD has no FST conversion");
    };
    assert!(
        lengths(&fst).iter().any(|(block, _)| *block == 2),
        "a blackout block"
    );
    let from_vcd = parse_vcd(vcd.as_bytes()).unwrap();
    let from_fst = parse_fst(&fst).unwrap();
    let bus = |trace: &wavequery::Trace| trace.find(&["m"], "bus", None).unwrap().signal;
    let changes = |trace: &wavequery::Trace| {
        trace
            .transitions(bus(trace))
            .unwrap()
            .iter()
            .map(|change| (change.time, change.value.to_owned()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        changes(&from_vcd),
        [
            (0, Value::Vector(vector("01"))),
            (3, Value::Vector(vector("11")))
        ],
        "the VCD reader skips `$dumpall` and `$dumpoff`"
    );
    assert_eq!(
        changes(&from_fst),
        [
            (0, Value::Vector(vector("01"))),
            (1, Value::Vector(vector("10"))),
            (2, Value::Vector(vector("xx"))),
            (3, Value::Vector(vector("11")))
        ],
        "the FST keeps every change the converter wrote"
    );
    assert_eq!(from_vcd.end_time, from_fst.end_time);
}

/// The vector `digits` spells, read as the VCD reader spells one.
fn vector(digits: &str) -> wavequery::model::PackedVector {
    let vcd = format!(
        "$var wire {} ! v $end $enddefinitions $end b{digits} !",
        digits.len()
    );
    let trace = parse_vcd(vcd.as_bytes()).unwrap();
    match trace.value_at(trace.declarations()[0].signal, 0) {
        Some(Value::Vector(bits)) => bits.clone(),
        other => panic!("{other:?} is not a vector"),
    }
}

fn committed_fixtures() -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(fixtures())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "fst"))
        .filter_map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            std::fs::read(&path).ok().map(|bytes| (name, bytes))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no committed FST fixtures");
    files
}

#[test]
fn every_cut_of_a_file_is_an_error() {
    for (name, bytes) in committed_fixtures() {
        let whole = parse_fst(&bytes);
        assert!(whole.is_ok(), "{name}: {whole:?}");
        for cut in 0..bytes.len() {
            let error = parse_fst(&bytes[..cut]).err().unwrap_or_else(|| {
                panic!(
                    "{name}: the first {cut} of {} bytes parse as a trace",
                    bytes.len()
                )
            });
            let _ = error;
        }
    }
}

#[test]
fn corrupted_bytes_never_panic_or_abort() {
    let step = |len: usize| (len / 400).max(1);
    let mut tried = 0;
    for (name, bytes) in committed_fixtures() {
        let stride = step(bytes.len());
        for at in (0..bytes.len()).step_by(stride) {
            for mask in [0x01u8, 0x80, 0xff] {
                let mut corrupt = bytes.clone();
                corrupt[at] ^= mask;
                tried += 1;
                let outcome = std::panic::catch_unwind(|| {
                    let _ = parse_fst(&corrupt);
                });
                assert!(outcome.is_ok(), "{name} byte {at} ^ {mask:#x} panics");
            }
        }
        let file = Scratch::write("corrupt.fst", &bytes);
        for at in (0..bytes.len()).step_by(stride * 8) {
            let mut corrupt = bytes.clone();
            corrupt[at] ^= 0xff;
            std::fs::write(file.path(), &corrupt).unwrap();
            let status = Command::new(env!("CARGO_BIN_EXE_wq"))
                .args(["info", &file.arg()])
                .output()
                .expect("wq runs")
                .status;
            assert!(
                matches!(status.code(), Some(0..=2)),
                "{name} byte {at}: wq exits with {status}"
            );
        }
    }
    println!("{tried} corrupted files parsed");
}

/// Where each block's length field sits, by block type.
fn lengths(bytes: &[u8]) -> Vec<(u8, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let block = bytes[at];
        if at + 9 > bytes.len() {
            break;
        }
        out.push((block, at + 1));
        let length = u64::from_be_bytes(bytes[at + 1..at + 9].try_into().unwrap()) as usize;
        at += 1 + length.max(8);
    }
    out
}

fn patched(bytes: &[u8], at: usize, value: u64) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[at..at + 8].copy_from_slice(&value.to_be_bytes());
    out
}

#[test]
fn oversized_declarations_are_refused_without_their_allocation() {
    let (name, bytes) = committed_fixtures()
        .into_iter()
        .find(|(name, _)| name == "counter")
        .expect("the counter fixture");
    assert!(is_fst(&bytes));
    let blocks = lengths(&bytes);
    let data = blocks
        .iter()
        .position(|(block, _)| *block == 1 || *block == 8)
        .unwrap();
    let data_length = u64::from_be_bytes(
        bytes[blocks[data].1..blocks[data].1 + 8]
            .try_into()
            .unwrap(),
    ) as usize;
    let data_end = blocks[data].1 + data_length;
    let geometry = blocks.iter().position(|(block, _)| *block == 3).unwrap();
    let hierarchy = blocks
        .iter()
        .position(|(block, _)| *block == 6 || *block == 4 || *block == 7)
        .unwrap();
    let huge = 1 << 40;
    for (what, corrupt) in [
        (
            "the geometry's signal count",
            patched(&bytes, blocks[geometry].1 + 16, huge),
        ),
        (
            "the geometry's size",
            patched(&bytes, blocks[geometry].1 + 8, huge),
        ),
        (
            "the hierarchy's size",
            patched(&bytes, blocks[hierarchy].1 + 8, huge),
        ),
        (
            "the time table's size",
            patched(&bytes, data_end - 24, huge),
        ),
        (
            "the time table's count",
            patched(&bytes, data_end - 8, huge),
        ),
        (
            "a block's length",
            patched(&bytes, blocks[geometry].1, huge),
        ),
    ] {
        let error = parse_fst(&corrupt)
            .err()
            .unwrap_or_else(|| panic!("{what}: {huge} bytes parse"));
        assert!(
            matches!(
                error.kind,
                ErrorKind::Limit(_) | ErrorKind::Corrupt(_) | ErrorKind::UnexpectedEof(_)
            ),
            "{what}: {error:?}"
        );
        println!("{name}: {what}: {error}");
    }
    assert!(matches!(
        parse_fst(&patched(&bytes, blocks[geometry].1 + 16, huge))
            .unwrap_err()
            .kind,
        ErrorKind::Limit(_)
    ));
    assert!(huge > MAX_BLOCK_BYTES);
}

#[test]
fn constructs_the_model_cannot_hold_are_typed_errors() {
    let widths = [1u32, 8, 0];
    let mut hier = Vec::new();
    w::scope(&mut hier, 0, "top");
    w::var(&mut hier, 16, "clk", 1, 0);
    w::var(&mut hier, 5, "data [7:0]", 8, 0);
    w::var(&mut hier, 3, "analog", 8, 0);
    w::upscope(&mut hier);
    let times = [0u64, 5, 10];
    let records: Vec<(usize, Vec<u8>)> = vec![
        (0, [w::one_bit(1, b'0'), w::one_bit(1, b'1')].concat()),
        (
            1,
            [w::vector(0, b"000101xz"), w::packed(2, &[0xf0])].concat(),
        ),
        (2, [w::real(0, 1.5), w::real(2, 2.25)].concat()),
    ];
    let build = |hier: &[u8], widths: &[u32], records: &[(usize, Vec<u8>)]| {
        let frame = w::frame_of(widths);
        let data = w::section(0, 10, widths, &times, Some(&frame), records);
        let mut file = w::header(10, -9, "writer", "");
        file.extend(data);
        file.extend(w::geometry(widths));
        file.extend(w::hierarchy(hier));
        w::finish(file)
    };
    let file = build(&hier, &widths, &records);
    let trace = parse_fst(&file).unwrap();
    assert_eq!(trace.end_time, 10);
    assert_eq!(
        trace.timescale,
        Some(Timescale {
            magnitude: 1,
            unit: TimeUnit::Ns
        })
    );
    let clk = trace.find(&["top"], "clk", None).unwrap();
    assert_eq!(clk.kind, VarKind::Wire);
    assert_eq!(
        trace.value_at(clk.signal, 0),
        None,
        "a signal has no value before its first change"
    );
    assert_eq!(
        trace.value_at(clk.signal, 5),
        Some(&Value::Scalar(Logic::Zero))
    );
    assert_eq!(
        trace.value_at(clk.signal, 10),
        Some(&Value::Scalar(Logic::One))
    );
    let data = trace
        .find(&["top"], "data", Some(BitRange::Range(7, 0)))
        .unwrap();
    assert_eq!(data.kind, VarKind::Reg);
    assert_eq!(
        trace.value_at(data.signal, 0),
        Some(&Value::Vector(vector("000101xz")))
    );
    assert_eq!(
        trace.value_at(data.signal, 10),
        Some(&Value::Vector(vector("11110000")))
    );
    let analog = trace.find(&["top"], "analog", None).unwrap();
    assert_eq!(analog.width, 64);
    assert_eq!(trace.value_at(analog.signal, 0), Some(&Value::Real(1.5)));
    assert_eq!(trace.value_at(analog.signal, 10), Some(&Value::Real(2.25)));

    let unsupported = |what: &str, file: Vec<u8>| {
        let error = parse_fst(&file)
            .err()
            .unwrap_or_else(|| panic!("{what} parses"));
        assert!(
            matches!(error.kind, ErrorKind::Unsupported(_)),
            "{what}: {error:?}"
        );
    };
    let mut sv = hier.clone();
    sv[7] = 30;
    unsupported(
        "a variable type the reader does not know",
        build(&sv, &widths, &records),
    );
    let mut scope = hier.clone();
    scope[1] = 23;
    unsupported(
        "a scope type the reader does not know",
        build(&scope, &widths, &records),
    );
    let mut method = build(&hier, &widths, &records);
    let position = method.iter().position(|&b| b == b'Z').unwrap();
    method[position] = b'Q';
    unsupported("an unknown pack type", method);
    let mut unknown = build(&hier, &widths, &records);
    let geometry_at = lengths(&unknown)
        .iter()
        .find(|(block, _)| *block == 3)
        .unwrap()
        .1;
    unknown[geometry_at - 1] = 200;
    unsupported("an unknown block type", unknown);
    let mut weak = build(&hier, &widths, &records);
    let at = weak
        .windows(4)
        .position(|bytes| bytes == [b'Z', 0, 0x04, 0x06])
        .unwrap();
    weak[at + 3] = (1 << 3) | (7 << 1) | 1;
    unsupported("a one-bit value with no nine-value form", weak);
}

#[test]
fn hierarchy_names_split_into_references_and_ranges_like_vcd_selects() {
    const WIRE: u8 = 16;
    const REG: u8 = 5;
    const REAL: u8 = 3;
    // An FST whose hierarchy declares one `kind` signal named `name`, its
    // entry saying eight bits and the geometry `width`, with no value
    // change: the file, and the length of its decompressed hierarchy, whose
    // offsets the reader reports errors at.
    let file = |name: &str, kind: u8, width: u32| {
        let mut hier = Vec::new();
        w::scope(&mut hier, 0, "top");
        w::var(&mut hier, kind, name, 8, 0);
        w::upscope(&mut hier);
        let widths = [width];
        let frame = w::frame_of(&widths);
        let data = w::section(0, 0, &widths, &[0], Some(&frame), &[]);
        let mut file = w::header(0, -9, "writer", "");
        file.extend(data);
        file.extend(w::geometry(&widths));
        let hierarchy = hier.len();
        file.extend(w::hierarchy(&hier));
        (w::finish(file), hierarchy)
    };
    let kept = [
        ("data [-4:3]", REG, 8, "data", Some(BitRange::Range(-4, 3))),
        ("data [3:-4]", REG, 8, "data", Some(BitRange::Range(3, -4))),
        (
            "data [ 7 : 0 ]",
            REG,
            8,
            "data",
            Some(BitRange::Range(7, 0)),
        ),
        ("bit [3]", WIRE, 8, "bit", Some(BitRange::Index(3))),
        (
            "analog [63:0]",
            REAL,
            0,
            "analog",
            Some(BitRange::Range(63, 0)),
        ),
        (r"\bus[7:0]", WIRE, 8, r"\bus[7:0]", None),
        ("odd [7:]", WIRE, 8, "odd [7:]", None),
        ("odd [7:", WIRE, 8, "odd [7:", None),
        ("odd [a:b]", WIRE, 8, "odd [a:b]", None),
        ("odd []", WIRE, 8, "odd []", None),
    ];
    for (name, kind, width, reference, range) in kept {
        let (file, _) = file(name, kind, width);
        let trace = parse_fst(&file).unwrap_or_else(|error| panic!("{name}: {error}"));
        let declaration = &trace.declarations()[0];
        assert_eq!(
            (declaration.reference.as_str(), declaration.range),
            (reference, range),
            "{name}"
        );
    }
    let refused = [
        (
            "data [7:1]",
            REG,
            8,
            "range [7:1] spans 7 bits but `data [7:1]` is 8 bits wide",
        ),
        (
            "data [1:7]",
            REG,
            8,
            "range [1:7] spans 7 bits but `data [1:7]` is 8 bits wide",
        ),
        (
            "bus [-9223372036854775808:9223372036854775807]",
            WIRE,
            8,
            "range [-9223372036854775808:9223372036854775807] spans \
             18446744073709551616 bits but `bus [-9223372036854775808:9223372036854775807]` \
             is 8 bits wide",
        ),
        (
            "analog [7:0]",
            REAL,
            0,
            "range [7:0] spans 8 bits but `analog [7:0]` is 64 bits wide",
        ),
    ];
    for (name, kind, width, message) in refused {
        let (file, hierarchy) = file(name, kind, width);
        let error = parse_fst(&file)
            .err()
            .unwrap_or_else(|| panic!("{name} parses"));
        assert!(
            matches!(error.kind, ErrorKind::Corrupt(ref text) if text == message),
            "{name}: {error}"
        );
        // The reader stood past the declaration when it refused the range.
        assert_eq!(error.offset as usize, hierarchy - 1, "{name}: {error}");
    }
}
