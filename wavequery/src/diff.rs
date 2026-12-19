//! Tolerance-aware comparison of digital traces and piecewise-linear waveforms.
//! Reports retain a bounded number of mismatch intervals while counting them all.
//!
//! [`diff_vcd`] matches VCD declarations by hierarchical path and measures edge
//! skew in femtoseconds. [`diff_raw_plots`] compares one named variable from a
//! pair of SPICE plots. Use [`diff_waveforms`] for sampled real signals directly.
//!
//! ```
//! use wavequery::analog::Waveform;
//! use wavequery::diff::{diff_waveforms, AnalogDiffOptions};
//!
//! let reference = Waveform::new(&[0., 2.], &[0., 4.])?;
//! let measured = Waveform::new(&[0., 1., 2.], &[0., 2.1, 4.])?;
//! let options = AnalogDiffOptions { abs_tol: 0.05, ..Default::default() };
//! let report = diff_waveforms(&reference, &measured, &options)?;
//! assert_eq!(report.total_mismatches, 1);
//! assert_eq!(report.worst_at, 1.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod sampled;
mod vcd;

pub use sampled::{diff_raw_plots, diff_waveforms, AnalogDiffOptions, WaveformDiff};
pub use vcd::{diff_vcd, VcdDiff, VcdDiffOptions, VcdMismatch, VcdMismatchKind};

use crate::{analog, spice_raw::Complex};
use std::fmt;

/// A counterexample in femtoseconds (VCD) or in the units of the sampled axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval<T> {
    pub start: T,
    pub end: T,
}

/// A comparison could not be evaluated.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffError {
    MissingTimescale,
    InvalidTolerance,
    InvalidWindow,
    NoOverlap,
    KindMismatch,
    UnknownSignal(String),
    AmbiguousSignal(String),
    InvalidSamples(analog::Error),
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTimescale => f.write_str("both traces need a VCD timescale"),
            Self::InvalidTolerance => f.write_str("tolerances must be finite and nonnegative"),
            Self::InvalidWindow => f.write_str("window bounds must be finite and ordered"),
            Self::NoOverlap => f.write_str("the waveforms and window have no common coordinate"),
            Self::KindMismatch => f.write_str("cannot compare a real plot with a complex plot"),
            Self::UnknownSignal(path) => write!(f, "unknown signal {path}"),
            Self::AmbiguousSignal(path) => write!(f, "multiple signals declared at {path}"),
            Self::InvalidSamples(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for DiffError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidSamples(err) => Some(err),
            _ => None,
        }
    }
}

fn validate_tolerances(abs: f64, rel: f64) -> Result<(), DiffError> {
    if abs.is_finite() && abs >= 0.0 && rel.is_finite() && rel >= 0.0 {
        Ok(())
    } else {
        Err(DiffError::InvalidTolerance)
    }
}

struct ErrorAtPoint {
    absolute: f64,
    relative: f64,
    passes: bool,
}

impl ErrorAtPoint {
    /// All components are finite. A real sample has an imaginary part of zero.
    fn between(a: Complex, b: Complex, abs_tol: f64, rel_tol: f64) -> Self {
        fn norms(a: Complex, b: Complex) -> (f64, f64) {
            let error = (a.re - b.re).hypot(a.im - b.im);
            (error, a.re.hypot(a.im).max(b.re.hypot(b.im)))
        }
        let (absolute, scale) = norms(a, b);
        // A difference or norm can exceed f64::MAX even for finite samples.
        // Compare in common scaled units in that case, including the absolute tolerance.
        let (error, scale, abs_tol) = if absolute.is_infinite() || scale.is_infinite() {
            let quarter = |z: Complex| Complex::new(z.re * 0.25, z.im * 0.25);
            let (error, scale) = norms(quarter(a), quarter(b));
            (error, scale, abs_tol * 0.25)
        } else {
            (absolute, scale, abs_tol)
        };
        Self {
            absolute,
            relative: if scale == 0.0 { 0.0 } else { error / scale },
            passes: error <= abs_tol + rel_tol * scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerance_includes_equality_and_handles_overflowing_differences() {
        let error = |a, b, abs, rel| {
            ErrorAtPoint::between(Complex::new(a, 0.), Complex::new(b, 0.), abs, rel)
        };
        assert!(error(1., 4., 1., 0.5).passes);
        assert!(!error(1., 4., 0.99, 0.5).passes);
        assert_eq!(error(0., 0., 0., 0.).relative, 0.);
        assert!(!error(f64::MAX, -f64::MAX, 0., 1.5).passes);
        assert_eq!(error(f64::MAX, -f64::MAX, 0., 2.).relative, 2.);
    }
}
