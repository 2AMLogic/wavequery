//! Exact results for sampled lines and convergence to continuous circuit models.

use num_rational::BigRational;
use num_traits::ToPrimitive;
use std::f64::consts::TAU;
use wavequery::analog::{Error, TimeBound, Waveform};

fn ratio(n: i64, d: i64) -> BigRational {
    BigRational::new(n.into(), d.into())
}

#[test]
fn integrate_visits_both_grids_and_clips_each_linear_factor() {
    let a = Waveform::new(&[0., 1., 4.], &[0., 1., 1.]).unwrap();
    let b = Waveform::new(&[0.5, 2., 3., 5.], &[0.5, 2., 1., 1.]).unwrap();

    // The product is t², t, 4-t, then 1 on the four pieces of the overlap.
    let full = a.integrate(Some(&b), None, None, false).unwrap();
    assert_eq!((full.start, full.end), (0.5, 4.));
    assert_eq!(full.integral, ratio(103, 24));
    assert_eq!(full.average, ratio(103, 84));
    assert_eq!(b.integrate(Some(&a), None, None, false).unwrap(), full);

    let window = (Some(TimeBound::Binary(0.75)), Some(TimeBound::Binary(2.5)));
    let clipped = a.integrate(Some(&b), window.0, window.1, true).unwrap();
    assert_eq!(clipped.integral, ratio(-493, 192));
    assert_eq!(clipped.average, ratio(-493, 336));

    let outside = Some(TimeBound::Binary(0.));
    assert!(matches!(
        a.integrate(Some(&b), outside, None, false),
        Err(Error::Window { .. })
    ));
    let empty: Waveform = Waveform::new(&[], &[]).unwrap();
    assert!(matches!(
        empty.integrate(None, None, None, false),
        Err(Error::Window { .. })
    ));
    let later = Waveform::new(&[5.], &[0.]).unwrap();
    assert!(matches!(
        a.integrate(Some(&later), None, None, false),
        Err(Error::NoOverlap { .. })
    ));
}

#[test]
fn integrate_a_quadratic_and_an_exact_point() {
    let ramp = Waveform::new(&[0., 1.], &[0., 1.]).unwrap();
    // A trapezoid on the endpoint products would give 1/2.
    let square = ramp.integrate(Some(&ramp), None, None, false).unwrap();
    assert_eq!(square.integral, ratio(1, 3));
    let third = ratio(1, 3);
    let at = Some(TimeBound::Exact(&third));
    let square = ramp.integrate(Some(&ramp), None, at, false).unwrap();
    assert_eq!(square.integral, ratio(1, 81));
    assert_eq!(square.average, ratio(1, 27));
    let point = ramp.integrate(Some(&ramp), at, at, true).unwrap();
    assert_eq!(point.integral, ratio(0, 1));
    assert_eq!(point.average, ratio(-1, 9));
    let line = ramp.integrate(None, None, at, false).unwrap();
    assert_eq!(line.integral, ratio(1, 18));
    assert_eq!(line.average, ratio(1, 6));
}

fn close(actual: BigRational, expected: f64, tolerance: f64) {
    let actual = actual.to_f64().unwrap();
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} vs {expected} within {tolerance}"
    );
}

#[test]
fn integrate_sinusoidal_resistor_power() {
    let period = 0.5;
    let steps = 128;
    let times: Vec<_> = (0..=steps)
        .map(|i| period * f64::from(i) / f64::from(steps))
        .collect();
    let voltage: Vec<_> = times
        .iter()
        .map(|&t| 2.0 * (TAU * t / period).sin())
        .collect();
    let current: Vec<_> = voltage.iter().map(|&v| v / 8.0).collect();
    let v = Waveform::new(&times, &voltage).unwrap();
    let i = Waveform::new(&times, &current).unwrap();
    let power = v.integrate(Some(&i), None, None, false).unwrap();
    let watts = 2.0_f64.powi(2) / (2.0 * 8.0);
    // Piecewise-linear sine squared averages (2+cos(h))/3 of its
    // continuous mean square, with h the phase step in radians.
    let relative = (TAU / f64::from(steps)).powi(2) / 6.0;
    close(power.average, watts, watts * relative);
    close(power.integral, watts * period, watts * period * relative);
}

#[test]
fn integrate_charge_and_stored_energy_of_an_rc_step() {
    let (supply, resistance, capacitance) = (2.0, 1000.0, 1e-6);
    let tau = resistance * capacitance;
    let h = 1.0 / 64.0;
    let times: Vec<_> = (0..=256).map(|i| tau * h * f64::from(i)).collect();
    let voltage: Vec<_> = times
        .iter()
        .map(|&t| supply * (1.0 - (-t / tau).exp()))
        .collect();
    // Current into the delivering supply terminal has the opposite sign.
    let current: Vec<_> = times
        .iter()
        .map(|&t| -supply / resistance * (-t / tau).exp())
        .collect();
    let v = Waveform::new(&times, &voltage).unwrap();
    let i = Waveform::new(&times, &current).unwrap();
    let charge = i.integrate(None, None, None, true).unwrap();
    let energy = i.integrate(Some(&v), None, None, true).unwrap();
    let end = 4.0 * tau;
    let charged_to = supply * (1.0 - (-end / tau).exp());
    // In units of tau, exp(-t) has linear interpolation error <= h²/8.
    // For u in [0,1], the derivative of u(1-u) has magnitude <= 1.
    let error = end * supply / resistance * h * h / 8.0;
    close(charge.integral, capacitance * charged_to, error);
    close(
        energy.integral,
        capacitance * charged_to.powi(2) / 2.0,
        supply * error,
    );
}
