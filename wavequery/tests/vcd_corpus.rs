mod common;

use common::counter_trace;
use std::io::{BufReader, Cursor};
use wavequery::model::{BitRange, Logic, ScopeKind, TimeUnit, Timescale, Value, VarKind};
use wavequery::{parse_vcd, vcd::ErrorKind};

#[test]
fn hierarchy_aliases_and_sampled_values() {
    let input = counter_trace(4);
    let trace = parse_vcd(BufReader::with_capacity(2, Cursor::new(input))).unwrap();
    assert_eq!(trace.date.as_deref(), Some("Tuesday noon"));
    assert_eq!(trace.version.as_deref(), Some("synthetic bench"));
    assert_eq!(
        trace.timescale,
        Some(Timescale {
            magnitude: 10,
            unit: TimeUnit::Ps
        })
    );
    assert_eq!(trace.end_time, 20);
    assert_eq!(trace.scopes()[1].kind, ScopeKind::Task);
    assert_eq!(trace.scopes()[1].parent, Some(0));
    assert_eq!(trace.declarations().len(), 9);
    let clk = trace.find(&["top"], "clk", None).unwrap().signal;
    let alias = trace.find(&["top", "sink"], "clk_in", None).unwrap().signal;
    assert_eq!(clk, alias);
    assert_eq!(trace.transitions(clk).unwrap().len(), 6);
    for (time, expected) in [
        (0, Logic::X),
        (4, Logic::Zero),
        (5, Logic::One),
        (21, Logic::Zero),
    ] {
        assert_eq!(trace.value_at(alias, time), Some(&Value::Scalar(expected)));
    }
    let ready = trace.find(&["top"], "ready", None).unwrap().signal;
    assert_eq!(trace.value_at(ready, 0), Some(&Value::Scalar(Logic::Z)));
    let monitor = trace.find(&["top"], "monitor", None).unwrap().signal;
    let sensed = trace.find(&["top", "sink"], "sensed", None).unwrap().signal;
    assert_eq!(sensed, monitor);
    assert_eq!(trace.value_at(sensed, 4), Some(&Value::Real(-12.5)));
    assert_eq!(trace.value_at(sensed, 20), Some(&Value::Real(0.25)));
    let count = trace
        .find(&["top"], "count", Some(BitRange::Range(7, 0)))
        .unwrap()
        .signal;
    let data = trace
        .find(&["top", "sink"], "data", Some(BitRange::Range(0, 7)))
        .unwrap()
        .signal;
    assert_eq!(data, count);
    let Some(Value::Vector(bits)) = trace.value_at(data, 17) else {
        panic!("missing count")
    };
    assert_eq!(bits.to_string(), "00000001");
}

#[test]
fn reopened_scopes_share_ids_by_parent_and_name() {
    let input = b"$scope module tb $end
        $scope module dut $end $var wire 1 ! a $end $upscope $end
        $upscope $end
        $scope module other $end
        $scope module dut $end $var wire 1 ? c $end $upscope $end
        $upscope $end
        $scope module tb $end
        $scope module dut $end $var wire 1 % b $end $upscope $end
        $upscope $end
        $enddefinitions $end
        0! 1? 1%";
    let trace = parse_vcd(input.as_slice()).unwrap();
    let a = trace.find(&["tb", "dut"], "a", None).unwrap();
    let b = trace.find(&["tb", "dut"], "b", None).unwrap();
    let c = trace.find(&["other", "dut"], "c", None).unwrap();
    assert_eq!(a.scope, b.scope);
    assert_ne!(a.scope, c.scope);
    assert_eq!(trace.scopes().len(), 4);
}

#[test]
fn ranges_match_declared_width_in_either_direction() {
    for declaration in [
        "$var wire 2 ! bus\n[7:0] $end",
        "$var wire 2 !\nbus[0:7] $end",
        "$var wire 2 ! bus\n[-9223372036854775808:9223372036854775807] $end",
    ] {
        let input = format!("{declaration}\n$enddefinitions $end\nb11 !");
        let error = parse_vcd(input.as_bytes()).unwrap_err();
        assert_eq!(error.line, 2, "{declaration}");
        assert!(matches!(error.kind, ErrorKind::Syntax(_)), "{error}");
    }

    for (left, right) in [(7, 6), (6, 7)] {
        let input = format!("$var wire 2 ! bus [{left}:{right}] $end $enddefinitions $end b11 !");
        let trace = parse_vcd(input.as_bytes()).unwrap();
        let bus = trace
            .find(&[], "bus", Some(BitRange::Range(left, right)))
            .unwrap();
        let Some(Value::Vector(bits)) = trace.value_at(bus.signal, 0) else {
            panic!("missing bus value");
        };
        assert_eq!(bits.width(), 2);
    }
}

#[test]
fn selects_keep_their_endpoints_and_only_bit_vectors_check_their_span() {
    // A range keeps its signed endpoints in declaration order, an index is
    // not held to the declared width, and a real is not checked at all.
    for (kind, width, select, range) in [
        ("wire", 8, "[-4:3]", Some(BitRange::Range(-4, 3))),
        ("wire", 8, "[3:-4]", Some(BitRange::Range(3, -4))),
        ("wire", 8, "[ -4 : 3 ]", Some(BitRange::Range(-4, 3))),
        ("wire", 8, "[3]", Some(BitRange::Index(3))),
        ("real", 64, "[7:0]", Some(BitRange::Range(7, 0))),
    ] {
        let input = format!("$var {kind} {width} ! bus {select} $end $enddefinitions $end");
        let trace = parse_vcd(input.as_bytes()).unwrap();
        assert_eq!(trace.declarations()[0].range, range, "{input}");
        assert!(trace.find(&[], "bus", range).is_some(), "{input}");
    }
    let input = r"$var wire 8 ! \bus[7:0] $end $enddefinitions $end";
    let trace = parse_vcd(input.as_bytes()).unwrap();
    assert_eq!(trace.declarations()[0].reference, r"\bus[7:0]");
    assert_eq!(trace.declarations()[0].range, None);

    for (input, line, message) in [
        (
            "$var wire 8 ! bus [7:1] $end",
            1,
            "variable range [7:1] spans 7 bits but declared width is 8",
        ),
        (
            "$var wire 8 ! bus [1:7] $end",
            1,
            "variable range [1:7] spans 7 bits but declared width is 8",
        ),
        (
            "$var wire 8 ! bus [-9223372036854775808:9223372036854775807] $end",
            1,
            "variable range [-9223372036854775808:9223372036854775807] spans \
             18446744073709551616 bits but declared width is 8",
        ),
        ("$var wire 8 ! bus [7:] $end", 1, "invalid variable range"),
        (
            "$var wire 8 ! bus [1:2:3] $end",
            1,
            "invalid variable range",
        ),
        ("$var wire 8 ! bus\n[7:] $end", 2, "invalid variable range"),
    ] {
        let input = format!("{input} $enddefinitions $end");
        let error = parse_vcd(input.as_bytes()).unwrap_err();
        assert_eq!(error.line, line, "{input}");
        assert!(
            matches!(error.kind, ErrorKind::Syntax(ref text) if text == message),
            "{input}: {error}"
        );
    }
}

#[test]
fn display_paths_carry_scope_reference_and_range() {
    let input = b"$scope module a $end $scope module b.c $end $var wire 8 # bus [7:0] $end \
        $var wire 1 ! bit [3] $end $upscope $end $var real 64 $ \\x[1].y $end \
        $upscope $end $var wire 1 ? root $end $enddefinitions $end";
    let trace = parse_vcd(input.as_slice()).unwrap();
    let names: Vec<String> = trace
        .declarations()
        .iter()
        .map(|declaration| trace.display_path(declaration))
        .collect();
    assert_eq!(
        names,
        ["a.b.c.bus[7:0]", "a.b.c.bit[3]", "a.\\x[1].y", "root"]
    );
    assert_eq!(trace.scope_path(None), "");
    assert_eq!(trace.scope_path(Some(0)), "a");
    assert_eq!(trace.scope_path(Some(1)), "a.b.c");

    let trace = parse_vcd(counter_trace(1).as_bytes()).unwrap();
    assert_eq!(
        trace.display_path(&trace.declarations()[7]),
        "top.sink.data[0:7]"
    );
    for (range, text) in [
        (BitRange::Index(i64::MIN), "[-9223372036854775808]"),
        (BitRange::Index(3), "[3]"),
        (BitRange::Range(-4, 3), "[-4:3]"),
        (BitRange::Range(0, 7), "[0:7]"),
        (BitRange::Range(7, 0), "[7:0]"),
    ] {
        assert_eq!(range.to_string(), text);
    }
}

#[test]
fn diff_paths_escape_literal_separators_and_carry_the_range() {
    let input = b"$scope module a $end $scope module b.c $end $var wire 8 # bus [7:0] $end \
        $var wire 1 ! bit [3] $end $upscope $end $var real 64 $ \\x[1].y $end \
        $upscope $end $var wire 1 ? root $end $enddefinitions $end";
    let trace = parse_vcd(input.as_slice()).unwrap();
    let paths: Vec<String> = trace
        .declarations()
        .iter()
        .map(|declaration| trace.diff_path(declaration))
        .collect();
    assert_eq!(
        paths,
        [
            r"a.b\.c.bus[7:0]",
            r"a.b\.c.bit[3]",
            r"a.\\x\[1\]\.y",
            "root"
        ]
    );

    // A dotted reference in `top` and the clock of `top.sub` stay distinct.
    let input = b"$scope module top $end $var wire 1 ! sub.clk $end $scope module sub $end \
        $var wire 1 c clk $end $upscope $end $upscope $end $enddefinitions $end";
    let trace = parse_vcd(input.as_slice()).unwrap();
    let paths: Vec<String> = trace
        .declarations()
        .iter()
        .map(|declaration| trace.diff_path(declaration))
        .collect();
    assert_eq!(paths, [r"top.sub\.clk", "top.sub.clk"]);

    let trace = parse_vcd(counter_trace(1).as_bytes()).unwrap();
    assert_eq!(
        trace.diff_path(&trace.declarations()[7]),
        "top.sink.data[0:7]"
    );
}

#[test]
fn timescale_ticks_are_in_femtoseconds() {
    for (unit, spelling, unit_fs) in [
        (TimeUnit::S, "s", 1_000_000_000_000_000u128),
        (TimeUnit::Ms, "ms", 1_000_000_000_000),
        (TimeUnit::Us, "us", 1_000_000_000),
        (TimeUnit::Ns, "ns", 1_000_000),
        (TimeUnit::Ps, "ps", 1_000),
        (TimeUnit::Fs, "fs", 1),
    ] {
        for magnitude in [1, 10, 100] {
            let input = format!("$timescale {magnitude} {spelling} $end $enddefinitions $end");
            let trace = parse_vcd(input.as_bytes()).unwrap();
            let scale = trace.timescale.unwrap();
            assert_eq!(
                scale,
                Timescale { magnitude, unit },
                "{magnitude}{spelling}"
            );
            assert_eq!(
                scale.tick_fs(),
                u128::from(magnitude) * unit_fs,
                "{magnitude}{spelling}"
            );
        }
    }
}

#[test]
fn kind_and_unit_names_are_what_the_reader_accepts() {
    let kinds = [
        (VarKind::Wire, "wire", false),
        (VarKind::Reg, "reg", false),
        (VarKind::Logic, "logic", false),
        (VarKind::Integer, "integer", false),
        (VarKind::Real, "real", true),
        (VarKind::Parameter, "parameter", false),
        (VarKind::Event, "event", false),
        (VarKind::Time, "time", false),
        (VarKind::Realtime, "realtime", true),
        (VarKind::Supply0, "supply0", false),
        (VarKind::Supply1, "supply1", false),
        (VarKind::Tri, "tri", false),
        (VarKind::Tri0, "tri0", false),
        (VarKind::Tri1, "tri1", false),
        (VarKind::Triand, "triand", false),
        (VarKind::Trior, "trior", false),
        (VarKind::Trireg, "trireg", false),
        (VarKind::Wand, "wand", false),
        (VarKind::Wor, "wor", false),
    ];
    for (kind, spelling, real) in kinds {
        assert_eq!(kind.name(), spelling);
        assert_eq!(kind.is_real(), real, "{spelling}");
        let input = format!("$var {spelling} 64 ! x $end $enddefinitions $end");
        let trace = parse_vcd(input.as_bytes()).unwrap();
        assert_eq!(trace.declarations()[0].kind, kind, "{spelling}");
    }
    for (unit, spelling) in [
        (TimeUnit::S, "s"),
        (TimeUnit::Ms, "ms"),
        (TimeUnit::Us, "us"),
        (TimeUnit::Ns, "ns"),
        (TimeUnit::Ps, "ps"),
        (TimeUnit::Fs, "fs"),
    ] {
        assert_eq!(unit.name(), spelling);
        let input = format!("$timescale 1 {spelling} $end $enddefinitions $end");
        let trace = parse_vcd(input.as_bytes()).unwrap();
        assert_eq!(trace.timescale, Some(Timescale { magnitude: 1, unit }));
    }
}

#[test]
fn timescale_magnitudes_and_units() {
    for (spelling, unit) in [
        ("s", TimeUnit::S),
        ("ms", TimeUnit::Ms),
        ("us", TimeUnit::Us),
        ("ns", TimeUnit::Ns),
        ("ps", TimeUnit::Ps),
        ("fs", TimeUnit::Fs),
    ] {
        for magnitude in [1, 10, 100] {
            for separator in ["", " ", "\r\n"] {
                let input = format!(
                    "$timescale {magnitude}{separator}{spelling} $end $enddefinitions $end #{}",
                    u64::MAX
                );
                let trace = parse_vcd(input.as_bytes()).unwrap();
                assert_eq!(trace.timescale, Some(Timescale { magnitude, unit }));
                assert_eq!(trace.end_time, u64::MAX);
            }
        }
    }
}

#[test]
fn escaped_references_and_identifiers_in_dump_blocks() {
    let input = r"$comment ignored $end
        $scope function f $end $scope begin b $end $scope fork p $end
        $var integer 32 $end ram[2] [31 : 0] $end
        $var parameter 8 !b value[-4 : 3] $end
        $var event 1 !! \pulse[7].a $end
        $upscope $end $upscope $end $upscope $end $enddefinitions $end
        $dumpvars b1 $end B01 !b X!! $end
        #1 $dumpall b10 $end $end $dumpoff bX $end $end
        #2 $dumpon b11 $end $end";
    let trace = parse_vcd(BufReader::with_capacity(1, input.as_bytes())).unwrap();
    let scope = ["f", "b", "p"];
    let ram = trace
        .find(&scope, "ram[2]", Some(BitRange::Range(31, 0)))
        .unwrap();
    assert_eq!(trace.transitions(ram.signal).unwrap().len(), 2);
    assert!(trace
        .find(&scope, "value", Some(BitRange::Range(-4, 3)))
        .is_some());
    let pulse = trace.find(&scope, r"\pulse[7].a", None).unwrap();
    assert_eq!(
        trace.value_at(pulse.signal, 2),
        Some(&Value::Scalar(Logic::X))
    );
    for declaration in trace.declarations() {
        for change in trace.transitions(declaration.signal).unwrap() {
            assert_ne!(change.time, 1, "{}", declaration.reference);
        }
    }
}

#[test]
fn vector_extension_and_same_tick_updates() {
    let input = "$var wire 9 ! bus[8:0] $end $enddefinitions $end\n\
                 #1 b0 ! #2 bx ! #3 bZ ! #4 b10 ! #4 bX01 ! #5 bz1010 !";
    let trace = parse_vcd(input.as_bytes()).unwrap();
    let signal = trace
        .find(&[], "bus", Some(BitRange::Range(8, 0)))
        .unwrap()
        .signal;
    assert_eq!(trace.value_at(signal, 0), None);
    let transitions = trace.transitions(signal).unwrap();
    let expected = [
        (1, "000000000"),
        (2, "xxxxxxxxx"),
        (3, "zzzzzzzzz"),
        (4, "000000010"),
        (4, "xxxxxxx01"),
        (5, "zzzzz1010"),
    ];
    assert_eq!(transitions.len(), expected.len());
    for (transition, (time, expected)) in transitions.iter().zip(expected) {
        assert_eq!(transition.time, time);
        let Value::Vector(bits) = &transition.value else {
            panic!("missing vector")
        };
        assert_eq!(bits.to_string(), expected);
        assert_eq!(bits.width(), 9);
        assert_eq!(bits.bit(9), None);
    }
    assert_eq!(trace.value_at(signal, 4), Some(&transitions[4].value));
}

#[test]
fn short_literals_in_wide_declarations_have_implicit_high_bits() {
    let input = format!(
        "$var wire {} ! wide $end $enddefinitions $end bZ1 ! #1 bZZZZZ1 !",
        usize::MAX
    );
    let trace = parse_vcd(input.as_bytes()).unwrap();
    let signal = trace.declarations()[0].signal;
    let first = trace.value_at(signal, 0);
    assert_eq!(first, trace.value_at(signal, 1));
    let Some(Value::Vector(bits)) = first else {
        panic!("missing wide vector")
    };
    assert_eq!(bits.bit(usize::MAX - 1), Some(Logic::Z));
    assert_eq!(bits.bit(1), Some(Logic::Z));
    assert_eq!(bits.bit(0), Some(Logic::One));
}

#[test]
fn malformed_inputs_have_lines_and_prefixes_never_panic() {
    for (input, line) in [
        ("\n$var wire 1 ! clk", 2),
        ("$enddefinitions $end\n#2\n0?", 3),
        ("$enddefinitions $end\n#20\n#12", 3),
        ("\n$timescale 3ns $end", 2),
        ("$var wire 2 ! bus $end\n$enddefinitions $end\nb2 !", 3),
        ("$enddefinitions $end\n$dumpvars", 2),
        ("$enddefinitions $end\n#18446744073709551616", 2),
        ("$enddefinitions $end\n$end", 2),
        ("$var real 64 ! out $end\n$enddefinitions $end\nrno !", 3),
        ("$var wire 1 ! a $end\n$var real 64 ! b $end", 2),
        ("$upscope $end", 1),
        ("$scope module m $end\n$enddefinitions $end", 2),
        ("$var wire 2 ! bus [1 2] $end", 1),
    ] {
        assert_eq!(
            parse_vcd(input.as_bytes()).unwrap_err().line,
            line,
            "{input}"
        );
    }
    assert!(matches!(
        parse_vcd(b"$enddefinitions $end\n0?".as_slice())
            .unwrap_err()
            .kind,
        ErrorKind::UnknownIdentifier(_)
    ));
    let corpus = counter_trace(4);
    for end in 0..=corpus.len() {
        let _ = parse_vcd(&corpus.as_bytes()[..end]);
    }
}
