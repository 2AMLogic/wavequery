//! Tolerance-aware comparison of digital traces and piecewise-linear waveforms.
//! Reports retain a bounded number of mismatch intervals while counting them all.
//!
//! [`diff_vcd`] matches VCD declarations by hierarchical path on a physical
//! time axis. [`diff_vcd_with_capture`] can align marker edges, map signal
//! names and measure sample skew. [`diff_raw_plots`] compares one named variable from a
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

pub(crate) use sampled::diff_raw_plots_with_values;
pub use sampled::{diff_raw_plots, diff_waveforms, AnalogDiffOptions, WaveformDiff};
pub(crate) use vcd::diff_vcd_with_ticks;
pub use vcd::{
    diff_vcd, diff_vcd_with_capture, CaptureOptions, EdgeMarker, VcdDiff, VcdDiffOptions,
    VcdMismatch, VcdMismatchKind,
};

use crate::{analog, model::SkipReason, spice_raw::Complex};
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
    /// A selected declaration's values were skipped by a trace reader.
    SkippedSignal {
        path: String,
        reason: SkipReason,
    },
    /// A selected FST string has no bit or numeric value to compare.
    StringSignal(String),
    InvalidCaptureOptions(String),
    InvalidMarker(String),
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
            Self::StringSignal(path) => {
                write!(f, "cannot compare signal {path}: variable-length string")
            }
            Self::SkippedSignal { path, reason } => {
                write!(
                    f,
                    "cannot compare signal {path}: values skipped ({})",
                    reason.name()
                )
            }
            Self::InvalidCaptureOptions(message) | Self::InvalidMarker(message) => {
                f.write_str(message)
            }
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

/// A modulus in power-of-two units. Keep these units until reporting so even
/// magnitudes that round to the same subnormal or infinity can be compared.
#[derive(Clone, Copy)]
struct Magnitude {
    scaled: f64,
    multiplier: f64,
}

impl Magnitude {
    fn norm(re: f64, im: f64) -> Self {
        // Lift even the smallest subnormal into the normal range. For larger
        // components, leave room for the modulus of a complex difference.
        let multiplier = if re.abs().max(im.abs()) <= 1. {
            (1_u64 << f64::MANTISSA_DIGITS) as f64
        } else {
            0.25
        };
        Self {
            scaled: (re * multiplier).hypot(im * multiplier),
            multiplier,
        }
    }

    fn difference(a: Complex, b: Complex) -> Self {
        let re = a.re - b.re;
        let im = a.im - b.im;
        if re.is_infinite() || im.is_infinite() {
            let re = a.re * 0.25 - b.re * 0.25;
            let im = a.im * 0.25 - b.im * 0.25;
            Self {
                scaled: re.hypot(im),
                multiplier: 0.25,
            }
        } else {
            Self::norm(re, im)
        }
    }

    fn exceeds(self, other: Self) -> bool {
        self.scaled > other.scaled * (self.multiplier / other.multiplier)
    }

    fn as_f64(self) -> f64 {
        self.scaled / self.multiplier
    }
}

struct ErrorAtPoint {
    absolute: Magnitude,
    relative: f64,
    passes: bool,
}

impl ErrorAtPoint {
    /// All components are finite. A real sample has an imaginary part of zero.
    fn between(a: Complex, b: Complex, abs_tol: f64, rel_tol: f64) -> Self {
        let absolute = Magnitude::difference(a, b);
        let left = Magnitude::norm(a.re, a.im);
        let right = Magnitude::norm(b.re, b.im);
        let scale = if left.exceeds(right) { left } else { right };
        // Express both tolerance terms in the error's units. Apply the unit
        // conversion to the relative coefficient so a large norm can stay finite.
        let conversion = absolute.multiplier / scale.multiplier;
        let threshold = (rel_tol * conversion).mul_add(scale.scaled, abs_tol * absolute.multiplier);
        Self {
            absolute,
            relative: if scale.scaled == 0. {
                0.
            } else {
                (absolute.scaled / scale.scaled) / conversion
            },
            passes: absolute.scaled <= threshold,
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

    #[test]
    fn subnormal_difference_uses_its_own_units_even_with_a_large_common_component() {
        let tiny = f64::from_bits(1);
        let a = Complex::new(1.5, 2. * tiny);
        let b = Complex::new(1.5, 0.);
        assert!(!ErrorAtPoint::between(a, b, 0., tiny).passes);
        assert!(ErrorAtPoint::between(a, b, tiny, tiny).passes);

        let diagonal = Complex::new(tiny, tiny);
        assert!(!ErrorAtPoint::between(diagonal, Complex::new(0., 0.), tiny, 0.).passes);
    }
}
