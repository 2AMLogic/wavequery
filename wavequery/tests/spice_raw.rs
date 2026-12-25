use std::f64::consts::TAU;

use wavequery::spice_raw::{Complex, Error, Plot, RawFile};

const DC_TITLE: &str = "wavequery dc fixture: source swept from 0 v to 1 v";
const MULTI_TITLE: &str = "wavequery multi-plot fixture: ac, dc and tran from one run";
const SWEEP: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
const MULTI_PLOTS: [&str; 3] = [
    "AC Analysis",
    "DC transfer characteristic",
    "Transient Analysis",
];

fn fixture_path(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> RawFile {
    let path = fixture_path(name);
    RawFile::open(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn real<'a>(plot: &'a Plot, name: &str) -> &'a [f64] {
    plot.signal(name)
        .expect("the signal")
        .as_real()
        .expect("a real signal")
}

fn complex<'a>(plot: &'a Plot, name: &str) -> &'a [Complex] {
    plot.signal(name)
        .expect("the signal")
        .as_complex()
        .expect("a complex signal")
}

fn kinds(plot: &Plot) -> Vec<(&str, &str)> {
    plot.variables()
        .iter()
        .map(|variable| (variable.name(), variable.kind()))
        .collect()
}

fn assert_close(actual: Complex, expected: Complex) {
    let scale = expected
        .re
        .abs()
        .max(expected.im.abs())
        .max(f64::MIN_POSITIVE);
    assert!(
        (actual.re - expected.re).abs() <= 1e-12 * scale
            && (actual.im - expected.im).abs() <= 1e-12 * scale,
        "{actual:?} is not {expected:?}"
    );
}

fn same_up_to_ascii_rounding(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
}

#[test]
fn dc_fixtures_match_the_source_values() {
    for name in ["dc_ascii.raw", "dc_binary.raw"] {
        let file = fixture(name);
        assert_eq!(file.plots().len(), 1);
        let plot = file.plot(0).unwrap();
        assert_eq!(plot.title(), DC_TITLE);
        assert!(plot.date().is_some());
        assert_eq!(plot.plotname(), "DC transfer characteristic");
        assert_eq!(plot.flags(), &["real"]);
        assert_eq!(plot.num_points(), 5);
        assert_eq!(
            kinds(plot),
            [
                ("v(v-sweep)", "voltage"),
                ("v(in)", "voltage"),
                ("i(v1)", "current")
            ]
        );
        assert_eq!(real(plot, "v(v-sweep)"), &SWEEP);
        assert_eq!(real(plot, "v(in)"), &SWEEP);
        assert_eq!(real(plot, "i(v1)"), &SWEEP.map(|volts| -volts / 1000.0));
        assert_eq!(plot.scale().as_real().unwrap(), &SWEEP);
    }
}

#[test]
fn ac_fixtures_are_complex_and_match_the_low_pass() {
    for name in ["ac_ascii.raw", "ac_binary.raw"] {
        let file = fixture(name);
        let plot = file.plot(0).unwrap();
        assert_eq!(plot.plotname(), "AC Analysis");
        assert_eq!(plot.flags(), &["complex"]);
        assert!(plot.is_complex());
        assert_eq!(plot.num_points(), 3);
        assert_eq!(
            kinds(plot),
            [
                ("frequency", "frequency"),
                ("v(in)", "voltage"),
                ("v(out)", "voltage"),
                ("i(v1)", "current")
            ]
        );
        let frequency = complex(plot, "frequency");
        for decade in 0..3 {
            let nominal = 10f64.powi(decade);
            let re = frequency[decade as usize].re;
            assert!(
                (re - nominal).abs() <= 1e-14 * nominal,
                "{re:?} at decade {decade}"
            );
            let index = decade as usize;
            assert_eq!(complex(plot, "v(in)")[index], Complex::new(1.0, 0.0));
            let x = TAU * re * 1.0e3 * 1.0e-6;
            let expected = Complex::new(1.0 / (1.0 + x * x), -x / (1.0 + x * x));
            assert_close(complex(plot, "v(out)")[index], expected);
        }
    }
}

#[test]
fn tran_fixtures_carry_the_pulse() {
    for name in ["tran_ascii.raw", "tran_binary.raw"] {
        let file = fixture(name);
        let plot = file.plot(0).unwrap();
        assert_eq!(plot.plotname(), "Transient Analysis");
        assert_eq!(plot.flags(), &["real"]);
        assert_eq!(plot.num_points(), 63);
        assert_eq!(
            kinds(plot),
            [
                ("time", "time"),
                ("v(in)", "voltage"),
                ("v(out)", "voltage"),
                ("i(v1)", "current")
            ]
        );
        let time = real(plot, "time");
        assert_eq!(time[0], 0.0);
        assert!(time.windows(2).all(|pair| pair[0] < pair[1]));
        assert!((time[time.len() - 1] - 6e-6).abs() <= 1e-15);
        for (t, v) in time.iter().zip(real(plot, "v(in)")) {
            if *t >= 1e-6 {
                assert_eq!(*v, 1.0, "v(in) at t = {t:e}");
            } else {
                assert!((0.0..=1.0).contains(v), "v(in) = {v} at t = {t:e}");
            }
        }
        assert!(real(plot, "v(out)")
            .windows(2)
            .all(|pair| pair[0] <= pair[1]));
    }
}

#[test]
fn multi_plot_files_enumerate_and_select_plots() {
    for name in ["multi_ascii.raw", "multi_binary.raw"] {
        let file = fixture(name);
        let names: Vec<_> = file.plots().iter().map(Plot::plotname).collect();
        assert_eq!(names, MULTI_PLOTS);
        assert_eq!(file.plot(3), None);
        for (index, plotname) in MULTI_PLOTS.iter().enumerate() {
            assert_eq!(file.plot(index).unwrap().plotname(), *plotname);
            assert_eq!(file.plot_named(plotname), file.plot(index));
            let named = file.plots().iter().filter(|p| p.plotname() == *plotname);
            assert_eq!(named.count(), 1);
            assert_eq!(file.plot(index).unwrap().title(), MULTI_TITLE);
        }
        assert_eq!(file.plot_named("Operating Point"), None);

        let ac = file.plot_named("AC Analysis").unwrap();
        assert!(ac.is_complex());
        assert_eq!(ac.num_points(), 2);
        assert_eq!(complex(ac, "frequency")[0].re, 1.0);

        let dc = file.plot_named("DC transfer characteristic").unwrap();
        assert!(!dc.is_complex());
        assert_eq!(dc.num_points(), 3);
        assert_eq!(real(dc, "v(v-sweep)"), &[0.0, 0.5, 1.0]);
        assert_eq!(real(dc, "v(in)"), &[0.0, 0.5, 1.0]);

        let tran = file.plot_named("Transient Analysis").unwrap();
        assert_eq!(tran.num_points(), 69);
        assert_eq!(real(tran, "time")[0], 0.0);
    }
}

#[test]
fn binary_samples_are_the_bytes_of_the_file() {
    for name in [
        "dc_binary.raw",
        "ac_binary.raw",
        "tran_binary.raw",
        "multi_binary.raw",
    ] {
        let bytes = std::fs::read(fixture_path(name)).unwrap();
        let file = RawFile::parse(&bytes).unwrap();
        let mut at = 0;
        for plot in file.plots() {
            let marker = bytes[at..]
                .windows(8)
                .position(|window| window == b"Binary:\n")
                .expect("the payload marker");
            let width = if plot.is_complex() { 16 } else { 8 };
            let mut sample_at = at + marker + 8;
            for point in 0..plot.num_points() {
                for variable in 0..plot.variables().len() {
                    let sample = &bytes[sample_at..sample_at + width];
                    let in_file = (
                        little_endian(&sample[..8]).to_bits(),
                        little_endian(&sample[8..]).to_bits(),
                    );
                    let parsed = plot
                        .signal_at(variable)
                        .unwrap()
                        .get(point)
                        .expect("a sample");
                    assert_eq!(
                        (parsed.re.to_bits(), parsed.im.to_bits()),
                        in_file,
                        "{name}: point {point}, variable {variable}"
                    );
                    sample_at += width;
                }
            }
            at = sample_at;
        }
        assert_eq!(at, bytes.len(), "{name}: bytes after the last plot");
    }
}

fn little_endian(bytes: &[u8]) -> f64 {
    let mut buffer = [0u8; 8];
    buffer[..bytes.len()].copy_from_slice(bytes);
    f64::from_le_bytes(buffer)
}

#[test]
fn ascii_and_binary_fixtures_agree() {
    for circuit in ["dc", "ac", "tran", "multi"] {
        let ascii = fixture(&format!("{circuit}_ascii.raw"));
        let binary = fixture(&format!("{circuit}_binary.raw"));
        assert_eq!(ascii.plots().len(), binary.plots().len(), "{circuit}");
        for (a, b) in ascii.plots().iter().zip(binary.plots()) {
            assert_eq!(a.plotname(), b.plotname(), "{circuit}");
            assert_eq!(a.variables(), b.variables(), "{circuit}");
            assert_eq!(a.num_points(), b.num_points(), "{circuit}");
            for variable in 0..a.variables().len() {
                let (x, y) = (
                    a.signal_at(variable).unwrap(),
                    b.signal_at(variable).unwrap(),
                );
                for point in 0..a.num_points() {
                    let (x, y) = (x.get(point).unwrap(), y.get(point).unwrap());
                    assert!(
                        same_up_to_ascii_rounding(x.re, y.re),
                        "{circuit} {}: {x:?} vs {y:?}",
                        a.variables()[variable].name()
                    );
                    let scale_of_complex_plot = a.is_complex() && variable == 0;
                    assert!(
                        scale_of_complex_plot || same_up_to_ascii_rounding(x.im, y.im),
                        "{circuit} {}: imaginary {x:?} vs {y:?}",
                        a.variables()[variable].name()
                    );
                }
            }
        }
    }
}

#[test]
fn a_binary_file_whose_header_disagrees_with_its_payload_is_rejected() {
    let bytes = std::fs::read(fixture_path("tran_interp_binary.raw")).unwrap();
    match RawFile::parse(&bytes) {
        Err(Error::MissingHeader {
            key: "Title:",
            offset,
        }) => {
            let marker = bytes
                .windows(8)
                .position(|window| window == b"Binary:\n")
                .unwrap()
                + 8;
            assert_eq!(offset, marker + 3 * 4 * 8);
            assert!(offset < bytes.len());
        }
        other => panic!("expected the reader to reject the file, got {other:?}"),
    }
    let ascii = fixture("tran_interp_ascii.raw");
    assert_eq!(ascii.plot(0).unwrap().num_points(), 3);
}

#[test]
fn opening_a_missing_file_is_an_io_error() {
    let path = fixture_path("no-such-file.raw");
    assert!(matches!(RawFile::open(path), Err(Error::Io(_))));
}
