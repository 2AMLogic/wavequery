use wavequery::analog::Waveform;
use wavequery::diff::{
    diff_raw_plots, diff_vcd, diff_waveforms, AnalogDiffOptions, DiffError, Interval,
    VcdDiffOptions, VcdMismatchKind,
};
use wavequery::spice_raw::RawFile;
use wavequery::{parse_vcd, Trace};

const CLK: &str = "$var wire 1 ! clk $end";

fn trace(scale: &str, declarations: &str, changes: &str) -> Trace {
    let input = format!(
        "$timescale {scale} $end $scope module top $end {declarations}
         $upscope $end $enddefinitions $end {changes}"
    );
    parse_vcd(input.as_bytes()).unwrap()
}

fn ac(points: &str, n: usize) -> RawFile {
    let input = format!("Title: complex response\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: 2\nNo. Points: {n}\nVariables:\n0 frequency frequency\n1 v(out) voltage\nValues:\n{points}\n");
    RawFile::parse(input.as_bytes()).unwrap()
}

#[test]
fn vcd_compares_physical_times_and_effective_values() {
    let a = trace("1ns", CLK, "0! #2 x! 1! #4 z! #6");
    let b = trace("1ps", CLK, "0! #2000 1! #4000 z! #8000 0!");
    let report = diff_vcd(&a, &b, &Default::default()).unwrap();
    assert!(report.pass);
    assert!(!report.truncated);
    assert_eq!(report.total_mismatches, 0);
}

#[test]
fn vcd_skew_is_inclusive_and_limit_does_not_change_totals() {
    let a = trace("1fs", CLK, "0! #10 1! #20 0! #30 1! #40");
    let b = trace("1fs", CLK, "0! #13 1! #23 0! #33 1! #40");
    let mut options = VcdDiffOptions {
        time_tol_fs: 3,
        ..Default::default()
    };
    assert!(diff_vcd(&a, &b, &options).unwrap().pass);
    options.time_tol_fs = 2;
    for limit in [0, 2, 3] {
        options.max_mismatches = limit;
        let report = diff_vcd(&a, &b, &options).unwrap();
        assert_eq!(report.total_mismatches, 3);
        assert_eq!(report.per_signal["top.clk"], 3);
        assert_eq!(report.truncated, limit < 3);
        assert!(!report.pass);
        assert_eq!(report.mismatches.len(), limit);
        for (i, mismatch) in report.mismatches.iter().enumerate() {
            let start = 10 * (i as u128 + 1);
            assert_eq!(
                mismatch.window,
                Some(Interval {
                    start,
                    end: start + 3
                })
            );
        }
        assert_eq!(report, diff_vcd(&a, &b, &options).unwrap());
    }
}

#[test]
fn vcd_reports_declarations_undefined_values_and_four_state_differences() {
    let a = trace(
        "1fs",
        &format!("{CLK} $var wire 2 b bus $end $var wire 1 m missing $end"),
        "1! #10",
    );
    let b = trace(
        "1fs",
        &format!("{CLK} $var wire 3 b bus $end $var wire 1 e extra $end"),
        "#2 1! #5 x! #10",
    );
    let report = diff_vcd(&a, &b, &Default::default()).unwrap();
    let kinds: Vec<_> = report
        .mismatches
        .iter()
        .map(|m| (m.signal.as_str(), &m.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            (
                "top.bus",
                &VcdMismatchKind::Width {
                    expected: 2,
                    actual: 3
                }
            ),
            ("top.clk", &VcdMismatchKind::Undefined),
            ("top.clk", &VcdMismatchKind::Value),
            ("top.extra", &VcdMismatchKind::Extra),
            ("top.missing", &VcdMismatchKind::Missing),
        ]
    );
    assert_eq!(
        report.mismatches[1].window,
        Some(Interval { start: 0, end: 2 })
    );
    assert_eq!(
        report.mismatches[2].window,
        Some(Interval { start: 5, end: 10 })
    );
    let options = VcdDiffOptions {
        signals: Some(vec!["top.clk".into()]),
        ..Default::default()
    };
    assert_eq!(diff_vcd(&a, &b, &options).unwrap().total_mismatches, 2);
    assert_eq!(
        diff_vcd(&Trace::default(), &b, &options),
        Err(DiffError::MissingTimescale)
    );
}

#[test]
fn adaptive_real_grids_report_sample_runs_and_the_worst_coordinate() {
    let a = Waveform::new(&[0., 4.], &[0., 8.]).unwrap();
    let grid = [0., 1., 1.5, 3., 4.];
    let b = Waveform::new(&grid, &[0., 2., 3., 6., 8.]).unwrap();
    let mut options = AnalogDiffOptions {
        abs_tol: 0.25,
        rel_tol: 0.05,
        ..Default::default()
    };
    assert!(diff_waveforms(&a, &b, &options).unwrap().pass);
    let b = Waveform::new(&grid, &[0., 3., 3., 8., 8.]).unwrap();
    options.max_mismatches = 1;
    let report = diff_waveforms(&a, &b, &options).unwrap();
    assert!(!report.pass);
    assert_eq!((report.max_abs_error, report.worst_at), (2., 3.));
    assert_eq!(report.max_rel_error, 1. / 3.);
    assert_eq!(report.total_mismatches, 2);
    assert_eq!(
        report.first_failing_interval,
        Some(Interval { start: 1., end: 1. })
    );
    assert_eq!(report.mismatches, [report.first_failing_interval.unwrap()]);
    assert!(report.truncated);
    options.start = Some(2.25);
    options.end = Some(2.5);
    options.max_mismatches = 0;
    let clipped = diff_waveforms(&a, &b, &options).unwrap();
    assert_eq!(
        clipped.first_failing_interval,
        Some(Interval {
            start: 2.25,
            end: 2.5
        })
    );
    assert_eq!(clipped.worst_at, 2.5);
    assert!(clipped.truncated);
}

#[test]
fn waveform_domain_includes_singletons() {
    let a = Waveform::new(&[1.], &[3.]).unwrap();
    let b = Waveform::new(&[0., 2.], &[2., 4.]).unwrap();
    assert!(diff_waveforms(&a, &b, &Default::default()).unwrap().pass);
    for empty in [
        Waveform::new(&[], &[]).unwrap(),
        Waveform::new(&[3.], &[2.]).unwrap(),
    ] {
        assert_eq!(
            diff_waveforms(&empty, &b, &Default::default()),
            Err(DiffError::NoOverlap)
        );
    }
}

#[test]
fn ac_fixtures_agree_and_complex_drift_is_detected() {
    let ascii = include_str!("fixtures/ac_ascii.raw");
    let a = RawFile::parse(ascii.as_bytes()).unwrap();
    let b = RawFile::parse(include_bytes!("fixtures/ac_binary.raw")).unwrap();
    let options = AnalogDiffOptions {
        abs_tol: 1e-14,
        ..Default::default()
    };
    let compare = |other: &RawFile| {
        diff_raw_plots(&a.plots()[0], &other.plots()[0], "v(out)", &options).unwrap()
    };
    assert!(compare(&b).pass);
    // Conjugation preserves magnitude but changes phase. Alter magnitude separately.
    for replacement in ["6.258477827057170e-02", "-6.258477827057170e+00"] {
        let drift = ascii.replace("-6.258477827057170e-02", replacement);
        let report = compare(&RawFile::parse(drift.as_bytes()).unwrap());
        assert!(!report.pass);
        assert_eq!(report.worst_at, 10.);
        assert_eq!(
            report.mismatches,
            [Interval {
                start: 10.,
                end: 10.
            }]
        );
    }
    let tran = RawFile::parse(include_bytes!("fixtures/tran_ascii.raw")).unwrap();
    assert_eq!(
        diff_raw_plots(&a.plots()[0], &tran.plots()[0], "v(out)", &options),
        Err(DiffError::KindMismatch)
    );
}

#[test]
fn vcd_matches_aliases_ranges_and_literal_dots_in_paths() {
    let declarations = "$var wire 2 ! bus [1:0] $end $var wire 2 ! alias [0:1] $end
        $var wire 1 c sub.clk $end $scope module sub $end $var wire 1 d clk $end $upscope $end";
    let a = trace("100s", declarations, "bx1 ! 1c 0d #18446744073709551615");
    let b = trace("100s", declarations, "bz1 ! 0c 0d #18446744073709551615");
    let report = diff_vcd(&a, &b, &Default::default()).unwrap();
    assert_eq!(report.total_mismatches, 3);
    assert_eq!(report.per_signal["top.sub.clk"], 0);
    assert_eq!(report.per_signal[r"top.sub\.clk"], 1);
    assert_eq!(report.per_signal["top.alias[0:1]"], 1);
    assert_eq!(report.per_signal["top.bus[1:0]"], 1);
    // A report is keyed by the path the trace gives each declaration.
    for trace in [&a, &b] {
        for declaration in trace.declarations() {
            assert!(
                report
                    .per_signal
                    .contains_key(&trace.diff_path(declaration)),
                "{}",
                trace.display_path(declaration)
            );
        }
    }
    assert_eq!(
        report.mismatches[0].window.unwrap().end,
        u128::from(u64::MAX) * 100_000_000_000_000_000
    );
}

#[test]
fn real_vcd_uses_absolute_and_relative_tolerance_and_reports_kind_mismatches() {
    let decl = "$var real 1 ! analog $end";
    let a = trace("1fs", decl, "r1 ! #4 r0 ! #8");
    let b = trace("1fs", decl, "r4 ! #8");
    let options = VcdDiffOptions {
        real_abs_tol: 1.,
        real_rel_tol: 0.5,
        ..Default::default()
    };
    let report = diff_vcd(&a, &b, &options).unwrap();
    assert_eq!(report.total_mismatches, 1);
    assert_eq!(
        report.mismatches[0].window,
        Some(Interval { start: 4, end: 8 })
    );
    let wire = trace("1fs", "$var wire 1 ! analog $end", "0! #8");
    assert_eq!(
        diff_vcd(&a, &wire, &options).unwrap().mismatches[0].kind,
        VcdMismatchKind::Kind
    );
}

#[test]
fn real_raw_fixtures_use_the_time_scale() {
    let a = RawFile::parse(include_bytes!("fixtures/tran_interp_ascii.raw")).unwrap();
    let b = RawFile::parse(include_bytes!("fixtures/tran_ascii.raw")).unwrap();
    let options = AnalogDiffOptions {
        abs_tol: 1e-14,
        end: Some(1e-6),
        ..Default::default()
    };
    assert!(
        diff_raw_plots(&a.plots()[0], &b.plots()[0], "v(in)", &options)
            .unwrap()
            .pass
    );
    assert_eq!(
        diff_raw_plots(&a.plots()[0], &b.plots()[0], "absent", &options),
        Err(DiffError::UnknownSignal("absent".into()))
    );
}

#[test]
fn complex_diff_interpolates_components_on_uneven_frequency_grids() {
    let a = ac("0 1,0\n2,-3\n1 9,0\n18,-27", 2);
    let b = ac("0 2,0\n4,-6\n1 3,0\n6,-9\n2 5,0\n10,-15\n3 8,0\n16,-24", 4);
    let opts = AnalogDiffOptions {
        start: Some(2.5),
        end: Some(6.),
        ..Default::default()
    };
    let report = diff_raw_plots(&a.plots()[0], &b.plots()[0], "v(out)", &opts).unwrap();
    assert!(report.pass);
    assert_eq!((report.max_abs_error, report.worst_at), (0., 2.5));
}

#[test]
fn subnormal_samples_respect_relative_tolerance() {
    let tiny = f64::from_bits(1);
    let samples = [tiny];
    let a = Waveform::new(&[0.], &samples).unwrap();
    let b = Waveform::new(&[0.], &[0.]).unwrap();
    let decl = "$var real 1 ! analog $end";
    let trace_a = trace("1fs", decl, &format!("r{tiny:e} ! #10"));
    let trace_b = trace("1fs", decl, "r0 ! #10");
    let ac_a = ac(&format!("0 1,0\n{tiny:e},{tiny:e}"), 1);
    let ac_b = ac("0 1,0\n0,0", 1);

    for (rel_tol, expected_pass) in [(0.75, false), (1., true)] {
        let opts = AnalogDiffOptions {
            rel_tol,
            ..Default::default()
        };
        for report in [
            diff_waveforms(&a, &b, &opts).unwrap(),
            diff_raw_plots(&ac_a.plots()[0], &ac_b.plots()[0], "v(out)", &opts).unwrap(),
        ] {
            assert_eq!(report.pass, expected_pass);
            assert_eq!(report.max_rel_error, 1.);
            assert_eq!(report.total_mismatches, usize::from(!expected_pass));
        }
        let opts = VcdDiffOptions {
            real_rel_tol: rel_tol,
            ..Default::default()
        };
        let report = diff_vcd(&trace_a, &trace_b, &opts).unwrap();
        assert_eq!(report.pass, expected_pass);
        assert_eq!(report.total_mismatches, usize::from(!expected_pass));
    }
}

#[test]
fn overflowing_errors_retain_the_first_coordinate_of_the_largest_error() {
    let max = f64::MAX;
    let samples = [max; 3];
    let a = Waveform::new(&[1., 2., 3.], &samples).unwrap();
    let negatives = [-max / 2., -max, -max];
    let b = Waveform::new(&[1., 2., 3.], &negatives).unwrap();
    let ac_a = ac(
        &format!("0 1,0\n0,{max:e}\n1 2,0\n0,{max:e}\n2 3,0\n0,{max:e}"),
        3,
    );
    let half = max / 2.;
    let ac_b = ac(
        &format!("0 1,0\n0,-{half:e}\n1 2,0\n0,-{max:e}\n2 3,0\n0,-{max:e}"),
        3,
    );

    for report in [
        diff_waveforms(&a, &b, &Default::default()).unwrap(),
        diff_raw_plots(
            &ac_a.plots()[0],
            &ac_b.plots()[0],
            "v(out)",
            &Default::default(),
        )
        .unwrap(),
    ] {
        assert_eq!(report.max_abs_error, f64::INFINITY);
        assert_eq!(report.worst_at, 2.);
        assert_eq!(report.max_rel_error, 2.);
    }
}

#[test]
fn rejects_invalid_tolerances_and_window_bounds() {
    let a = Waveform::new(&[0., 1.], &[0., 1.]).unwrap();
    for bad in [-1., f64::INFINITY, f64::NAN] {
        let opts = AnalogDiffOptions {
            rel_tol: bad,
            ..Default::default()
        };
        assert_eq!(
            diff_waveforms(&a, &a, &opts),
            Err(DiffError::InvalidTolerance)
        );
    }
    let opts = AnalogDiffOptions {
        start: Some(2.),
        end: Some(1.),
        ..Default::default()
    };
    assert_eq!(diff_waveforms(&a, &a, &opts), Err(DiffError::InvalidWindow));
}
