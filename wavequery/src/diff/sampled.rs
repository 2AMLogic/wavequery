use super::{validate_tolerances, DiffError, ErrorAtPoint, Interval, Magnitude};
use crate::analog::{self, linear_at, Waveform};
use crate::spice_raw::{Complex, Plot, Signal, SignalLookupError};

/// Compare on the shared domain by default, with zero amplitude tolerance.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalogDiffOptions {
    pub abs_tol: f64,
    pub rel_tol: f64,
    /// Optional inclusive limits in units of the independent variable.
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub max_mismatches: usize,
}

impl Default for AnalogDiffOptions {
    fn default() -> Self {
        Self {
            abs_tol: 0.,
            rel_tol: 0.,
            start: None,
            end: None,
            max_mismatches: 100,
        }
    }
}

/// Errors at the union of sample coordinates and both clipped domain endpoints.
/// An interval spans consecutive failing coordinates, inclusively. An isolated
/// failing sample has equal start and end. No threshold crossing is inferred.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveformDiff {
    pub pass: bool,
    /// Maximum absolute error, rounded to infinity on overflow.
    pub max_abs_error: f64,
    /// First coordinate attaining the maximum absolute error.
    pub worst_at: f64,
    /// Maximum of `|a - b| / max(|a|, |b|)`, with zero for two zero values.
    pub max_rel_error: f64,
    /// Available even when the recording limit is zero.
    pub first_failing_interval: Option<Interval<f64>>,
    pub total_mismatches: usize,
    pub mismatches: Vec<Interval<f64>>,
    pub truncated: bool,
}

impl WaveformDiff {
    fn record(
        &mut self,
        (interval, expected, actual): (Interval<f64>, Complex, Complex),
        limit: usize,
        on_mismatch: &mut impl FnMut(Interval<f64>, Complex, Complex),
    ) {
        self.pass = false;
        self.total_mismatches += 1;
        self.first_failing_interval.get_or_insert(interval);
        if self.mismatches.len() < limit {
            self.mismatches.push(interval);
            on_mismatch(interval, expected, actual);
        } else {
            self.truncated = true;
        }
    }
}

/// Compare linearly interpolated real values on the shared time or sweep axis.
/// A point passes when `|a - b| <= abs_tol + rel_tol * max(|a|, |b|)`.
pub fn diff_waveforms(
    a: &Waveform<'_>,
    b: &Waveform<'_>,
    opts: &AnalogDiffOptions,
) -> Result<WaveformDiff, DiffError> {
    compare_real(a, b, opts, |_, _, _| {})
}

fn compare_real(
    a: &Waveform<'_>,
    b: &Waveform<'_>,
    opts: &AnalogDiffOptions,
    on_mismatch: impl FnMut(Interval<f64>, Complex, Complex),
) -> Result<WaveformDiff, DiffError> {
    compare_grids(
        a.sample_times().iter().copied(),
        b.sample_times().iter().copied(),
        opts,
        |t| {
            // compare_grids only visits the closed intersection of both axes.
            (
                Complex::new(a.value_at(t).unwrap(), 0.),
                Complex::new(b.value_at(t).unwrap(), 0.),
            )
        },
        on_mismatch,
    )
}

/// Compare a named variable in two real or two complex plots. Both scales
/// must be finite and strictly increasing. AC uses the real part of frequency,
/// interpolates real and imaginary components linearly in Hz, and applies the
/// same tolerance rule as [`diff_waveforms`] using complex moduli. The
/// variable name must resolve to a single column in each plot.
pub fn diff_raw_plots(
    a: &Plot,
    b: &Plot,
    variable: &str,
    opts: &AnalogDiffOptions,
) -> Result<WaveformDiff, DiffError> {
    diff_raw_plots_with_values(a, b, variable, opts, |_, _, _| {})
}

/// Also visit each retained interval with the values compared at its start.
pub(crate) fn diff_raw_plots_with_values(
    a: &Plot,
    b: &Plot,
    variable: &str,
    opts: &AnalogDiffOptions,
    on_mismatch: impl FnMut(Interval<f64>, Complex, Complex),
) -> Result<WaveformDiff, DiffError> {
    if a.is_complex() != b.is_complex() {
        return Err(DiffError::KindMismatch);
    }
    let lookup_error = |err| match err {
        SignalLookupError::Unknown => DiffError::UnknownSignal(variable.into()),
        SignalLookupError::Ambiguous => DiffError::AmbiguousSignal(variable.into()),
    };
    let left = a.unique_signal(variable).map_err(lookup_error)?;
    let right = b.unique_signal(variable).map_err(lookup_error)?;
    // Each plot stores its scale and all its variables in the same sample format.
    match (a.scale(), left, b.scale(), right) {
        (
            Signal::Real(axis_a),
            Signal::Real(values_a),
            Signal::Real(axis_b),
            Signal::Real(values_b),
        ) => {
            let a = Waveform::new(axis_a, values_a).map_err(DiffError::InvalidSamples)?;
            let b = Waveform::new(axis_b, values_b).map_err(DiffError::InvalidSamples)?;
            compare_real(&a, &b, opts, on_mismatch)
        }
        (
            Signal::Complex(freq_a),
            Signal::Complex(values_a),
            Signal::Complex(freq_b),
            Signal::Complex(values_b),
        ) => {
            let a = AcSignal::new(freq_a, values_a, a.variables()[0].name() == variable)?;
            let b = AcSignal::new(freq_b, values_b, b.variables()[0].name() == variable)?;
            compare_grids(
                freq_a.iter().map(|z| z.re),
                freq_b.iter().map(|z| z.re),
                opts,
                |f| (a.value_at(f), b.value_at(f)),
                on_mismatch,
            )
        }
        _ => Err(DiffError::KindMismatch),
    }
}

struct AcSignal<'a> {
    frequencies: &'a [Complex],
    samples: &'a [Complex],
    is_scale: bool,
}

impl<'a> AcSignal<'a> {
    fn new(
        frequencies: &'a [Complex],
        samples: &'a [Complex],
        is_scale: bool,
    ) -> Result<Self, DiffError> {
        let mut prev = f64::NEG_INFINITY;
        for (i, (freq, value)) in frequencies.iter().zip(samples).enumerate() {
            // ngspice leaves the imaginary component of the frequency column unset.
            if !freq.re.is_finite() || !value.re.is_finite() || (!is_scale && !value.im.is_finite())
            {
                return Err(DiffError::InvalidSamples(analog::Error::NonFiniteSample(i)));
            }
            if freq.re <= prev {
                return Err(DiffError::InvalidSamples(analog::Error::NonIncreasingTime(
                    i,
                )));
            }
            prev = freq.re;
        }
        Ok(Self {
            frequencies,
            samples,
            is_scale,
        })
    }

    fn value_at(&self, f: f64) -> Complex {
        if self.is_scale {
            return Complex::new(f, 0.);
        }
        let i = self.frequencies.partition_point(|z| z.re < f);
        let right = self.samples[i];
        let hi = self.frequencies[i].re;
        if hi == f {
            return right;
        }
        let lo = self.frequencies[i - 1].re;
        let left = self.samples[i - 1];
        Complex::new(
            linear_at(f, lo, hi, left.re, right.re),
            linear_at(f, lo, hi, left.im, right.im),
        )
    }
}

fn bounds(mut grid: impl DoubleEndedIterator<Item = f64>) -> Result<(f64, f64), DiffError> {
    let first = grid.next().ok_or(DiffError::NoOverlap)?;
    Ok((first, grid.next_back().unwrap_or(first)))
}

fn compare_grids(
    a: impl DoubleEndedIterator<Item = f64> + Clone,
    b: impl DoubleEndedIterator<Item = f64> + Clone,
    opts: &AnalogDiffOptions,
    values_at: impl Fn(f64) -> (Complex, Complex),
    mut on_mismatch: impl FnMut(Interval<f64>, Complex, Complex),
) -> Result<WaveformDiff, DiffError> {
    validate_tolerances(opts.abs_tol, opts.rel_tol)?;
    let start = opts.start.unwrap_or(f64::NEG_INFINITY);
    let end = opts.end.unwrap_or(f64::INFINITY);
    if opts.start.is_some_and(|t| !t.is_finite())
        || opts.end.is_some_and(|t| !t.is_finite())
        || start > end
    {
        return Err(DiffError::InvalidWindow);
    }
    let (a0, a1) = bounds(a.clone())?;
    let (b0, b1) = bounds(b.clone())?;
    let start = start.max(a0).max(b0);
    let end = end.min(a1).min(b1);
    if start > end {
        return Err(DiffError::NoOverlap);
    }
    let mut report = WaveformDiff {
        pass: true,
        max_abs_error: 0.,
        worst_at: start,
        max_rel_error: 0.,
        first_failing_interval: None,
        total_mismatches: 0,
        mismatches: Vec::new(),
        truncated: false,
    };
    let (mut a, mut b) = (a.peekable(), b.peekable());
    let mut max_absolute = Magnitude::norm(0., 0.);
    let mut time = start;
    let mut open = None;
    loop {
        let (left, right) = values_at(time);
        let error = ErrorAtPoint::between(left, right, opts.abs_tol, opts.rel_tol);
        if error.absolute.exceeds(max_absolute) {
            max_absolute = error.absolute;
            report.max_abs_error = max_absolute.as_f64();
            report.worst_at = time;
        }
        report.max_rel_error = report.max_rel_error.max(error.relative);
        if error.passes {
            if let Some(interval) = open.take() {
                report.record(interval, opts.max_mismatches, &mut on_mismatch);
            }
        } else {
            let (interval, _, _) = open.get_or_insert((
                Interval {
                    start: time,
                    end: time,
                },
                left,
                right,
            ));
            interval.end = time;
        }
        if time == end {
            break;
        }
        while a.next_if(|&t| t <= time).is_some() {}
        while b.next_if(|&t| t <= time).is_some() {}
        time = end
            .min(*a.peek().unwrap_or(&end))
            .min(*b.peek().unwrap_or(&end));
    }
    if let Some(interval) = open {
        report.record(interval, opts.max_mismatches, &mut on_mismatch);
    }
    Ok(report)
}
