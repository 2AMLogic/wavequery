//! Integrals of linear signals and their products.

use super::{interior_knots, rational, total, Error, Sample, TimeBound, Waveform};
use num_rational::BigRational;

/// An exact area and average over a closed window on the original scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Integral {
    /// First coordinate used, rounded for reporting.
    pub start: f64,
    /// Last coordinate used, rounded for reporting.
    pub end: f64,
    /// Signed area under the signal or product.
    pub integral: BigRational,
    /// Area divided by duration, or the instantaneous value at a point.
    pub average: BigRational,
}

impl<S: Sample> Waveform<'_, S> {
    /// Integrates this signal, optionally multiplied by a second signal.
    /// `negate` reverses the sign of this signal. Omitted bounds default to
    /// the sampled range, or its overlap with the factor's range.
    ///
    /// Each signal is linear between its own samples. The product is thus
    /// quadratic between successive samples of either factor. Interpolation,
    /// integration and division by the duration all use exact arithmetic.
    /// At a point the integral is zero and the average is the signed value.
    ///
    /// ```
    /// use wavequery::analog::Waveform;
    /// use num_rational::BigRational;
    ///
    /// let seconds = [0., 2.];
    /// let volts = Waveform::new(&seconds, &[3., 3.])?;
    /// let amps = Waveform::new(&seconds, &[-2., -4.])?;
    /// let delivered = amps.integrate(Some(&volts), None, None, true)?;
    /// assert_eq!(delivered.integral, BigRational::from_integer(18.into()));
    /// assert_eq!(delivered.average, BigRational::from_integer(9.into()));
    /// # Ok::<(), wavequery::analog::Error>(())
    /// ```
    pub fn integrate(
        &self,
        factor: Option<&Self>,
        start: Option<TimeBound<'_>>,
        end: Option<TimeBound<'_>>,
        negate: bool,
    ) -> Result<Integral, Error> {
        let (first, last) = match factor {
            Some(other) => self.overlap(other)?,
            None => self.range().ok_or_else(|| Error::Window {
                start: start.map_or(f64::NAN, TimeBound::rounded),
                end: end.map_or(f64::NAN, TimeBound::rounded),
            })?,
        };
        let start = start.unwrap_or(TimeBound::Binary(first));
        let end = end.unwrap_or(TimeBound::Binary(last));
        self.check_window(start, end)?;
        if let Some(other) = factor {
            other.check_window(start, end)?;
        }
        let values_at = |at| {
            (
                self.exact_at(at).expect("validated window"),
                factor.map(|wave| wave.exact_at(at).expect("validated overlap")),
            )
        };
        let (mut a, mut b) = values_at(start);
        let (integral, average) = if start == end {
            (
                rational(0.0),
                match b {
                    Some(b) => a * b,
                    None => a,
                },
            )
        } else {
            let knots = interior_knots(
                self.time,
                factor.map_or(&[], |other| other.time),
                start,
                end,
            );
            let mut previous = start;
            let mut areas = Vec::new();
            for at in knots.map(TimeBound::Binary).chain(std::iter::once(end)) {
                let (next_a, next_b) = values_at(at);
                let sum = &a + &next_a;
                // Six times the segment mean of a linear times a linear,
                // or twice the segment mean of the lone linear signal.
                let weight = match (&b, &next_b) {
                    (Some(b0), Some(b1)) => sum * (b0 + b1) + &a * b0 + &next_a * b1,
                    _ => sum,
                };
                areas.push(previous.duration_to(at) * weight);
                (previous, a, b) = (at, next_a, next_b);
            }
            let integral = total(areas) / rational(if factor.is_some() { 6.0 } else { 2.0 });
            let average = &integral / start.duration_to(end);
            (integral, average)
        };
        Ok(Integral {
            start: start.rounded(),
            end: end.rounded(),
            integral: if negate { -integral } else { integral },
            average: if negate { -average } else { average },
        })
    }
}
