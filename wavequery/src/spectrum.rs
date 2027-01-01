//! Spectrum of a sampled signal: the harmonics of a fundamental, and the
//! distortion, noise and spurious-free range of one record.
//!
//! A **record** is one period of a signal: the window `[start, end]` of a
//! [`Waveform`], from `start` inclusive to `end` exclusive, divided into `N`
//! equal intervals of `(end − start) / N`, where `N` is the number of samples
//! in the window, and resampled at `start + k·(end − start)/N` for `k < N`.
//! A uniformly sampled signal whose window ends on a sample is resampled
//! onto its own samples; uneven timestamps are interpolated linearly, with
//! the error estimated. The discrete Fourier transform of the
//! record, after its mean is removed and a [`Taper`] is applied, gives one
//! power per bin, each noise bin carrying the power of the white noise in it
//! whatever the taper.
//!
//! # Bins
//!
//! The fundamental is supplied or detected as the greatest tone besides DC,
//! and spans `c` cycles of the record, a whole number or not. Harmonic `k` is
//! measured at the bin nearest to `kc`, for `k = 1, 2, ...` while `kc` is at
//! or below the Nyquist frequency; a harmonic above it is not followed to its
//! alias and counts as noise. Under the rectangular taper a
//! tone is its one bin; under the Hann taper, whose kernel is three bins
//! wide, it is the bin and its two neighbours, and DC is bins 0 and 1. Every
//! other bin is noise, which includes tones that are no harmonic. Under the
//! Hann taper the two highest bins are excluded from the harmonic figures:
//! the kernel of a tone there overlaps that of its negative frequency.
//! Harmonic amplitudes come from their assigned bin power. The phase is
//! that of the cosine at `start`, in radians, fitted at the listed frequency
//! for off-bin harmonics.
//!
//! # Figures
//!
//! Every ratio is a ratio of powers. THD is every harmonic from the second up
//! over the fundamental. SNR is the fundamental over the noise. SINAD is the
//! fundamental over the noise and the harmonics together. SFDR is the
//! fundamental over the largest component other than DC and the fundamental,
//! harmonic or not. Effective bits are `(SINAD − 1.76 dB) / 6.02 dB`. A ratio
//! whose denominator is zero is infinite, and not a number when the signal
//! has no power either.

use crate::analog::{linear_at, Waveform};
use num_complex::Complex;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;
use std::fmt;
use std::ops::RangeInclusive;

/// The fewest samples a record holds.
pub const MIN_POINTS: usize = 16;
/// The most samples a record holds.
pub const MAX_POINTS: usize = 1 << 20;

/// A grid point within this fraction of an interval of a sample is on it.
const ON_SAMPLE: f64 = 1e-9;
/// A window spans a whole number of periods when its cycle count is within
/// this of a whole number.
const WHOLE_CYCLE: f64 = 1e-6;
/// The share of the power in the detected bin and its neighbours that one
/// sinusoid may leave unexplained and still be taken for what they hold.
const FIT_RESIDUAL: f64 = 1e-4;
/// The most a fitted offset may leave unexplained, as a share of what the
/// whole bin leaves. A lone off-bin tone puts energy on both sides of its
/// bin, so a tone in one neighbour alone is explained at most by half.
const OFFSET_SHARE: f64 = 0.1;
/// A fitted offset this close to half a bin has run into the edge of the
/// search.
const SEARCH_EDGE: f64 = 1e-3;
/// The largest share of a tone's bin that its negative-frequency image may
/// contribute, rectangular, before it is taken out. Half a bin of scalloping
/// is 3.92 dB; this much cancellation on top stays within 4 dB.
const IMAGE_SHARE: f64 = 0.008;
/// A rectangular tone off a bin and nearer the Nyquist frequency than this
/// many cycles of the record is less than half a bin from its image, and the
/// record hardly holds its quadrature part: it is refused.
const UNRESOLVED_BELOW_NYQUIST: f64 = 0.25;
/// The SINAD of an ideal quantizer, in decibels: `1.76 + 6.02 N` for `N` bits.
const IDEAL_SINAD_OFFSET_DB: f64 = 1.76;
const IDEAL_SINAD_PER_BIT_DB: f64 = 6.02;

/// The spectral window applied to the record, after its mean is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taper {
    /// None: the record as it is. Its kernel is one bin wide, so it is exact
    /// for a window that holds a whole number of periods, and leaks most
    /// when it does not.
    Rectangular,
    /// `0.5 (1 − cos 2πn/N)`. Its kernel is three bins wide, so the
    /// fundamental must lie at bin 3 or above and two bins below the last
    /// one, and it leaks less when the
    /// window spans a fractional number of periods.
    Hann,
}

/// Whether the fundamental was given or found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Given, and measured at the nearest bin.
    Supplied,
    /// The strongest bin besides bin zero, the lowest bin of equals.
    Detected,
}

impl fmt::Display for Taper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rectangular => "rectangular",
            Self::Hann => "hann",
        })
    }
}

/// What to measure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    /// The fundamental, in inverse axis units; `None` detects it.
    pub fundamental: Option<f64>,
    pub taper: Taper,
    /// The most harmonics listed; the figures cover them all.
    pub limit: usize,
}

/// One harmonic of the fundamental.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// 1 is the fundamental.
    pub harmonic: usize,
    /// The bin it was measured at, of `0..=points/2`.
    pub bin: usize,
    /// `harmonic` times the fundamental, in inverse axis units.
    pub frequency: f64,
    /// The peak amplitude, in signal units.
    pub amplitude: f64,
    /// Of the cosine at the listed frequency and window start, in radians.
    /// NaN when a phase cannot be fitted to an off-bin harmonic.
    pub phase: f64,
}

/// The largest component other than DC and the fundamental.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spur {
    pub bin: usize,
    pub frequency: f64,
    /// The peak amplitude, in signal units.
    pub amplitude: f64,
    /// The harmonic it is, or `None` for a tone that is no harmonic.
    pub harmonic: Option<usize>,
}

/// How the record was resampled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resample {
    /// The grid points that fell between two samples.
    pub interpolated: usize,
    /// The largest interpolation error estimated for them, in signal units.
    pub estimated_error: f64,
}

/// The spectrum of one record. Frequencies are in inverse axis units.
#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum {
    /// The samples of the record.
    pub points: usize,
    /// The time between two of them, in axis units.
    pub interval: f64,
    /// Half the sampling rate: the greatest frequency a bin holds.
    pub nyquist: f64,
    /// The fundamental: the given one, or that estimated for the detected
    /// tone.
    pub fundamental: f64,
    /// The bin the fundamental was measured at.
    pub fundamental_bin: usize,
    pub origin: Origin,
    /// The fundamental times the window duration.
    pub cycles: f64,
    /// The cycles are not a whole number, so the tones do not lie on bins.
    pub fractional_cycles: bool,
    /// The bins beside the detected tone hold more than one sinusoid would
    /// leave there, so how far it lies from its bin is not known: it is
    /// taken as on it.
    pub unresolved_fundamental: bool,
    /// The mean of the record.
    pub dc: f64,
    /// Harmonic 1 up, as many as the limit allows.
    pub harmonics: Vec<Tone>,
    /// Whether harmonics below Nyquist were left out of `harmonics`.
    pub harmonics_truncated: bool,
    /// The harmonics below Nyquist, harmonic 1 included.
    pub harmonic_count: usize,
    /// The power of the fundamental.
    pub signal_power: f64,
    /// The power of every harmonic from the second up.
    pub harmonic_power: f64,
    /// Nonharmonic AC power, including fitted Hann spurs near Nyquist
    /// and the residual power in their bins.
    pub noise_power: f64,
    /// `None` when no component other than DC and the fundamental is isolated.
    pub spur: Option<Spur>,
    /// Harmonic power over signal power.
    pub thd_db: f64,
    /// Signal power over noise power.
    pub snr_db: f64,
    /// Signal power over harmonic and noise power.
    pub sinad_db: f64,
    /// Signal power over the power of the spur.
    pub sfdr_db: f64,
    /// `(sinad_db − 1.76) / 6.02`.
    pub enob: f64,
    pub resample: Resample,
}

/// A signal or argument a spectrum cannot be measured from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    /// The window does not lie inside the sampled range, or ends before it
    /// starts. Holds its bounds.
    Window { start: f64, end: f64 },
    /// The window holds fewer samples than a record needs.
    InsufficientPoints { points: usize, min: usize },
    /// The window holds more samples than a record may hold.
    TooManyPoints { points: usize, max: usize },
    /// Every sample of the record is equal, so there is no tone.
    ConstantInput,
    /// The fundamental is not finite or not positive. Holds it.
    InvalidFundamental(f64),
    /// The fundamental is at or beyond the Nyquist frequency. Holds both.
    AboveNyquist { fundamental: f64, nyquist: f64 },
    /// The fundamental is below Nyquist but in a bin the taper cannot tell
    /// from its negative frequency. Holds it, the highest frequency the taper
    /// measures and the taper.
    FundamentalTooHigh {
        fundamental: f64,
        highest: f64,
        taper: Taper,
    },
    /// The fundamental is below what the taper can tell from DC. Holds it,
    /// the lowest frequency the taper measures and the taper.
    FundamentalTooLow {
        fundamental: f64,
        lowest: f64,
        taper: Taper,
    },
    /// A rectangular tone off a bin lies so near the Nyquist frequency that
    /// its amplitude cannot be told from its phase. Holds the harmonic
    /// number (one is the fundamental), its frequency and Nyquist.
    UnresolvedTone {
        harmonic: usize,
        frequency: f64,
        nyquist: f64,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window { start, end } => write!(
                f,
                "window [{start}, {end}] must lie inside the sampled time range, its start no later than its end"
            ),
            Self::InsufficientPoints { points, min } => {
                write!(f, "the window holds {points} samples; a spectrum needs at least {min}")
            }
            Self::TooManyPoints { points, max } => {
                write!(f, "the window holds {points} samples; a spectrum takes at most {max}")
            }
            Self::ConstantInput => {
                write!(f, "the signal is constant over the window, so it has no fundamental")
            }
            Self::InvalidFundamental(fundamental) => {
                write!(f, "fundamental {fundamental} must be finite and positive")
            }
            Self::AboveNyquist {
                fundamental,
                nyquist,
            } => write!(
                f,
                "fundamental {fundamental} is at or above the Nyquist frequency {nyquist}"
            ),
            Self::FundamentalTooHigh {
                fundamental,
                highest,
                taper,
            } => write!(
                f,
                "fundamental {fundamental} is too close to the Nyquist frequency; the {taper} taper measures up to {highest}"
            ),
            Self::FundamentalTooLow {
                fundamental,
                lowest,
                taper,
            } => write!(
                f,
                "fundamental {fundamental} is too low; the {taper} taper measures from {lowest}"
            ),
            Self::UnresolvedTone {
                harmonic,
                frequency,
                nyquist,
            } => write!(
                f,
                "harmonic {harmonic} at {frequency} is too close to the Nyquist frequency {nyquist} to resolve its amplitude; choose a window that holds a whole number of periods"
            ),
        }
    }
}

impl std::error::Error for Error {}

/// The spectrum of the window `[start, end]` of `waveform`, under `spec`.
///
/// The window is one period, from `start` inclusive to `end` exclusive: see
/// the [module documentation](self). It must start at or after the first
/// sample, and its last grid point must fall on or before the last sample;
/// a clocked record's `end` is the edge after the last one sampled. An
/// error otherwise, when the window holds fewer than [`MIN_POINTS`] or more
/// than [`MAX_POINTS`] samples, when the record is constant, or when a
/// supplied fundamental is not usable.
pub fn analyze(
    waveform: &Waveform<'_>,
    start: f64,
    end: f64,
    spec: &Spec,
) -> Result<Spectrum, Error> {
    if !start.is_finite() || !end.is_finite() {
        return Err(Error::Window { start, end });
    }
    let (time, value) = waveform.parts();
    let (Some(&first_sample), Some(&last_sample)) = (time.first(), time.last()) else {
        return Err(Error::Window { start, end });
    };
    if first_sample > start || start >= last_sample || start > end {
        return Err(Error::Window { start, end });
    }
    let first = time.partition_point(|&t| t < start);
    let last = time.partition_point(|&t| t < end);
    let points = last - first;
    if points < MIN_POINTS {
        return Err(Error::InsufficientPoints {
            points,
            min: MIN_POINTS,
        });
    }
    if points > MAX_POINTS {
        return Err(Error::TooManyPoints {
            points,
            max: MAX_POINTS,
        });
    }
    let duration = end - start;
    let interval = duration / points as f64;
    if !duration.is_finite() || interval <= 0.0 {
        return Err(Error::Window { start, end });
    }
    // The end is the period boundary, not a sample: the last grid point
    // must still be on or before the last sample. Allow roundoff only at the
    // scale of the grid offsets.
    let final_offset = (points - 1) as f64 * interval;
    let roundoff = ON_SAMPLE * interval + 4.0 * f64::EPSILON * final_offset;
    if final_offset - (last_sample - start) > roundoff {
        return Err(Error::Window { start, end });
    }
    // Interpolate and analyze about a level of the record: values formed at
    // the height of a large offset would round the signal away.
    let level = reference_level(value, first, last);
    let (mut record, resample) = resample(time, value, level, start, interval, first, last);
    if record.iter().all(|&x| x == record[0]) {
        return Err(Error::ConstantInput);
    }

    // Use a power of two from the largest sample's exponent. Scaling is
    // exact for values near the peak and keeps the FFT, its fit, and all
    // power ratios in range even when the reported power overflows.
    let peak = record.iter().map(|x| x.abs()).fold(0.0, f64::max);
    let exponent_mask = 0x7ff_u64 << 52;
    let exponent = peak.to_bits() & exponent_mask;
    let scale = f64::from_bits(exponent).max(f64::MIN_POSITIVE);
    for x in &mut record {
        *x /= scale;
    }
    let mean = compensated_sum(record.iter().copied()) / points as f64;
    // Removing the rounded mean can leave a fractional sample unit of DC.
    // Subtract that residual before tapering, where it would leak into bin 1.
    let remainder = compensated_sum(record.iter().map(|x| x - mean)) / points as f64;
    let dc = level + mean * scale;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(points);
    let mut scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
    let mut weight_square_sum = 0.0;
    let mut transform: Vec<Complex<f64>> = record
        .iter()
        .enumerate()
        .map(|(n, &x)| {
            let weight = match spec.taper {
                Taper::Rectangular => 1.0,
                Taper::Hann => 0.5 - 0.5 * (TAU * n as f64 / points as f64).cos(),
            };
            weight_square_sum += weight * weight;
            Complex::new(((x - mean) - remainder) * weight, 0.0)
        })
        .collect();
    fft.process_with_scratch(&mut transform, &mut scratch);
    let half = points / 2;
    let norm = points as f64 * weight_square_sum;
    let power: Vec<f64> = (0..=half)
        .map(|k| {
            let mirror = if k == 0 || 2 * k == points { 1.0 } else { 2.0 };
            mirror * transform[k].norm_sqr() / norm
        })
        .collect();
    // A tone is its bin and `width` neighbours on either side; the bins
    // below `dc_bins` are DC.
    let (dc_bins, width, lowest_bin) = match spec.taper {
        Taper::Rectangular => (1, 0, 1),
        Taper::Hann => (2, 1, 3),
    };
    let highest_bin = half - 2 * width;
    // At even lengths the Nyquist coefficient is purely real. It can
    // measure an exact harmonic there, but a nearby fundamental's two
    // images can cancel in that bin depending on phase.
    let highest_fundamental = match spec.taper {
        Taper::Rectangular => (points - 1) / 2,
        Taper::Hann => highest_bin,
    };
    let bins = |bin: usize| bin - width..=(bin + width).min(half);
    let zone = |bin| bins(bin).map(|k| power[k]).sum::<f64>();
    let nyquist = 1.0 / (2.0 * interval);

    // The Nyquist frequency in cycles of the record.
    let limit = points as f64 / 2.0;
    let too_low = |fundamental| Error::FundamentalTooLow {
        fundamental,
        lowest: lowest_bin as f64 / duration,
        taper: spec.taper,
    };
    let above = |fundamental| Error::AboveNyquist {
        fundamental,
        nyquist,
    };
    let too_high = |fundamental| Error::FundamentalTooHigh {
        fundamental,
        highest: highest_fundamental as f64 / duration,
        taper: spec.taper,
    };
    let mut unresolved_fundamental = false;
    let (origin, fundamental, cycles) = match spec.fundamental {
        Some(given) => {
            if !given.is_finite() || given <= 0.0 {
                return Err(Error::InvalidFundamental(given));
            }
            (Origin::Supplied, given, given * duration)
        }
        None => {
            // Under the hann taper the kernel of a tone in the first bins
            // would reach into DC: the greatest one must be above them.
            let peak = greatest(1..=half, |k| power[k]);
            if peak < lowest_bin {
                return Err(too_low(peak as f64 / duration));
            }
            if 2 * peak == points {
                return Err(above(peak as f64 / duration));
            }
            if peak > highest_fundamental {
                return Err(too_high(peak as f64 / duration));
            }
            let cycles = match detect(&transform, peak, spec.taper) {
                Some(fitted) => fitted,
                None => {
                    unresolved_fundamental = true;
                    peak as f64
                }
            };
            (Origin::Detected, cycles / duration, cycles)
        }
    };
    if cycles >= limit - WHOLE_CYCLE {
        return Err(above(fundamental));
    }
    // Below this, neighbouring harmonics would share bins.
    if cycles < lowest_bin as f64 - WHOLE_CYCLE {
        return Err(too_low(fundamental));
    }
    let fundamental_bin = cycles.round() as usize;
    if fundamental_bin > highest_fundamental {
        return Err(too_high(fundamental));
    }
    let fractional_cycles = (cycles - cycles.round()).abs() > WHOLE_CYCLE;
    // The power of the tone of `at` cycles in `bin`, and whether it was
    // separated from its image. Within a quarter cycle of the Nyquist
    // frequency the two cannot be told apart.
    let tone = |harmonic: usize, bin: usize, at: f64| {
        if spec.taper == Taper::Rectangular && (at - at.round()).abs() > WHOLE_CYCLE {
            if at > limit - UNRESOLVED_BELOW_NYQUIST + WHOLE_CYCLE {
                return Err(Error::UnresolvedTone {
                    harmonic,
                    frequency: at / duration,
                    nyquist,
                });
            }
            if let Some(power) = without_image(&transform, bin, at) {
                return Ok((power, true));
            }
        }
        Ok((zone(bin), false))
    };

    let mut assigned = vec![false; half + 1];
    assigned[..dc_bins].fill(true);
    let mut harmonics = Vec::new();
    let mut harmonic_count = 0;
    let mut harmonic_power = 0.0;
    // The largest component besides DC and the fundamental, with its power.
    let mut worst: Option<(f64, Spur)> = None;
    let mut note = |power: f64, spur: Spur| {
        if power > 0.0 && worst.is_none_or(|(best, _)| power > best) {
            worst = Some((power, spur));
        }
    };
    // A Nyquist tone has no distinct mirror image.
    let peak_amplitude = |bin: usize, power: f64| {
        let sides = if 2 * bin == points { 1.0 } else { 2.0 };
        (sides * power).sqrt() * scale
    };
    for harmonic in 1.. {
        let at = harmonic as f64 * cycles;
        let bin = at.round() as usize;
        // A rectangular harmonic at the Nyquist frequency of an odd record
        // rounds past the last bin: `tone` has to refuse it, not lose it.
        if at > limit + WHOLE_CYCLE || (spec.taper == Taper::Hann && bin > highest_bin) {
            break;
        }
        let (power, separated) = tone(harmonic, bin, at)?;
        // A separated tone has both sides, on the Nyquist bin too.
        let amplitude = if separated {
            (2.0 * power).sqrt() * scale
        } else {
            peak_amplitude(bin, power)
        };
        let frequency = harmonic as f64 * fundamental;
        assigned[bins(bin)].fill(true);
        if harmonic >= 2 {
            harmonic_power += power;
            note(
                power,
                Spur {
                    bin,
                    frequency,
                    amplitude,
                    harmonic: Some(harmonic),
                },
            );
        }
        if harmonics.len() < spec.limit {
            let phase = if (at - bin as f64).abs() <= 4.0 * f64::EPSILON * at {
                transform[bin].arg()
            } else {
                Fit::new(&transform, bin, spec.taper)
                    .solve(at)
                    .map_or(f64::NAN, |(coefficient, _)| coefficient.arg())
            };
            harmonics.push(Tone {
                harmonic,
                bin,
                frequency,
                amplitude,
                phase,
            });
        }
        harmonic_count += 1;
    }
    let (signal_power, _) = tone(1, fundamental_bin, cycles)?;

    let mut noise_end = half + 1;
    let mut fitted_noise = 0.0;
    for bin in dc_bins..=half {
        if assigned[bin] {
            continue;
        }
        // A tone that is no harmonic gets its own bins; one next to a
        // harmonic would take in that harmonic's bins.
        if bin < dc_bins + width || bins(bin).any(|k| assigned[k]) {
            continue;
        }
        let peak = width == 0
            || (power[bin] > power[bin - 1] && (bin == half || power[bin] >= power[bin + 1]));
        let spur_power = if bin > highest_bin && 2 * bin != points {
            // The Hann lobes overlap here. Each of the two conjugate
            // coefficients contributes |c|² to the fitted tone's power.
            let Some((coefficient, residual)) =
                Fit::new(&transform, bin, spec.taper).solve(bin as f64)
            else {
                continue;
            };
            // On an odd record a zero-phase tone in the final bin has
            // equal power in its neighbour. The fit can identify the tone
            // even when roundoff puts the neighbour slightly higher.
            if !peak && residual > FIT_RESIDUAL {
                continue;
            }
            let fitted = 2.0 * coefficient.norm_sqr();
            // Only one such group can own the top bins. Replace its
            // windowed power once, retaining the unexplained part.
            if bin == (points - 1) / 2 {
                noise_end = bin - 1;
                fitted_noise = fitted + hann_residual(&transform, bin, coefficient, norm);
            }
            fitted
        } else if peak {
            zone(bin)
        } else {
            continue;
        };
        note(
            spur_power,
            Spur {
                bin,
                frequency: bin as f64 / duration,
                amplitude: peak_amplitude(bin, spur_power),
                harmonic: None,
            },
        );
    }

    let noise_power = fitted_noise
        + (dc_bins..noise_end)
            .filter(|&bin| !assigned[bin])
            .map(|bin| power[bin])
            .sum::<f64>();
    let decibels =
        |numerator: f64, denominator: f64| 10.0 * (numerator.log10() - denominator.log10());
    let sinad_db = decibels(signal_power, harmonic_power + noise_power);
    let in_signal_units = |power| (power * scale) * scale;
    Ok(Spectrum {
        points,
        interval,
        nyquist,
        fundamental,
        fundamental_bin,
        origin,
        cycles,
        fractional_cycles,
        unresolved_fundamental,
        dc,
        harmonics_truncated: harmonic_count > harmonics.len(),
        harmonics,
        harmonic_count,
        signal_power: in_signal_units(signal_power),
        harmonic_power: in_signal_units(harmonic_power),
        noise_power: in_signal_units(noise_power),
        spur: worst.map(|(_, spur)| spur),
        thd_db: decibels(harmonic_power, signal_power),
        snr_db: decibels(signal_power, noise_power),
        sinad_db,
        sfdr_db: worst.map_or(f64::INFINITY, |(power, _)| decibels(signal_power, power)),
        enob: (sinad_db - IDEAL_SINAD_OFFSET_DB) / IDEAL_SINAD_PER_BIT_DB,
        resample,
    })
}

/// Power left after removing a fitted Hann spur whose two images overlap.
/// The Hann weights in frequency are −1/4, 1/2, −1/4. At the last bin of
/// an odd record the image reaches the centre. On an even record the two
/// outer weights meet at Nyquist, which has no mirror to count.
fn hann_residual(
    transform: &[Complex<f64>],
    bin: usize,
    coefficient: Complex<f64>,
    norm: f64,
) -> f64 {
    let n = transform.len();
    let side = coefficient * (-0.25 * n as f64);
    let mut centre = -2.0 * side;
    let mut residual = 0.0;
    if bin == n / 2 {
        centre += side.conj();
    } else {
        residual = (transform[bin + 1] - (side + side.conj())).norm_sqr();
    }
    residual += 2.0 * (transform[bin - 1] - side).norm_sqr();
    residual += 2.0 * (transform[bin] - centre).norm_sqr();
    residual / norm
}

/// Sum while keeping the rounding error of each addition (Neumaier).
fn compensated_sum(values: impl Iterator<Item = f64>) -> f64 {
    let (mut sum, mut error) = (0.0_f64, 0.0);
    for value in values {
        let next = sum + value;
        error += if sum.abs() >= value.abs() {
            (sum - next) + value
        } else {
            (value - next) + sum
        };
        sum = next;
    }
    sum + error
}

/// One sinusoid fitted to the transform at a bin and the bins beside it,
/// with its negative frequency and the removal of the mean.
struct Fit<'a> {
    transform: &'a [Complex<f64>],
    points: usize,
    bin: usize,
    taper: Taper,
}

impl<'a> Fit<'a> {
    /// `transform` holds every bin of the record.
    fn new(transform: &'a [Complex<f64>], bin: usize, taper: Taper) -> Self {
        Self {
            transform,
            points: transform.len(),
            bin,
            taper,
        }
    }

    /// The cycles within half a bin whose tone leaves the least of the
    /// fitted bins unexplained, and the share it leaves.
    fn best(&self) -> (f64, f64) {
        let whole = self.bin as f64;
        let residual = |at| {
            self.solve(at)
                .map_or(f64::INFINITY, |(_, residual)| residual)
        };
        let mut best_residual = residual(whole);
        // Search half a bin either side, ten times finer at each pass.
        // A small frequency offset can shift higher harmonics even when
        // the fit at the integer bin has a small residual.
        let (mut best, mut step) = (whole, 0.05);
        for _ in 0..7 {
            let centre = best;
            for k in -10..=10 {
                let at = centre + f64::from(k) * step;
                if (at - whole).abs() >= 0.5 {
                    continue;
                }
                let error = residual(at);
                if error < best_residual {
                    best = at;
                    best_residual = error;
                }
            }
            step /= 10.0;
        }
        (best, best_residual)
    }

    /// The complex coefficient of the best-fitting sinusoid of `cycles`
    /// and the share of the fitted bins' power that it leaves unexplained.
    fn solve(&self, cycles: f64) -> Option<(Complex<f64>, f64)> {
        self.solve_over(cycles, self.bin - 1..=(self.bin + 1).min(self.points / 2))
    }

    /// [`Fit::solve`] over the bins of `range`.
    fn solve_over(&self, cycles: f64, range: RangeInclusive<usize>) -> Option<(Complex<f64>, f64)> {
        let n = self.points as f64;
        // The sum of `e^(2πixm/N)` over the record.
        let sum = |x: f64| {
            let half_step = std::f64::consts::PI * x / n;
            if half_step.sin().abs() < 1e-12 {
                Complex::new(n, 0.0)
            } else {
                Complex::from_polar(1.0, half_step * (n - 1.0))
                    * ((half_step * n).sin() / half_step.sin())
            }
        };
        // The same sum under the taper.
        let tapered = |x: f64| match self.taper {
            Taper::Rectangular => sum(x),
            Taper::Hann => sum(x) * 0.5 - (sum(x - 1.0) + sum(x + 1.0)) * 0.25,
        };
        // What `e^(±2πi cycles m/N)`, its mean removed, puts in bin `k`.
        let kernel = |cycles: f64, k: f64| tapered(cycles - k) - tapered(-k) * (sum(cycles) / n);
        let (mut uu, mut uv, mut vv, mut ux, mut vx, mut xx) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for (k, &x) in range.clone().zip(&self.transform[range]) {
            let (up, down) = (kernel(cycles, k as f64), kernel(-cycles, k as f64));
            // The real and imaginary parts of the complex amplitude.
            let (u, v) = (up + down, (up - down) * Complex::new(0.0, 1.0));
            let dot = |a: Complex<f64>, b: Complex<f64>| a.re * b.re + a.im * b.im;
            uu += dot(u, u);
            uv += dot(u, v);
            vv += dot(v, v);
            ux += dot(u, x);
            vx += dot(v, x);
            xx += dot(x, x);
        }
        let determinant = uu * vv - uv * uv;
        if xx == 0.0 || determinant <= 1e-12 * uu * vv {
            return None;
        }
        let re = (vv * ux - uv * vx) / determinant;
        let im = (uu * vx - uv * ux) / determinant;
        Some((Complex::new(re, im), (xx - (re * ux + im * vx)) / xx))
    }
}

/// The fitted cycles of the single tone behind the `peak` bin, or `None`
/// if no single tone fits.
/// The negative-frequency image can lift the bin on the far side of a tone
/// that lies near half way, so a fit that runs into the edge of its search is
/// compared with the fit at the bin beyond that edge.
fn detect(transform: &[Complex<f64>], peak: usize, taper: Taper) -> Option<f64> {
    let mut bin = peak;
    let (mut best, mut residual) = Fit::new(transform, bin, taper).best();
    let offset = best - peak as f64;
    if offset.abs() > 0.5 - SEARCH_EDGE {
        let beside = if offset < 0.0 { peak - 1 } else { peak + 1 };
        if (1..=transform.len() / 2).contains(&beside) {
            let other = Fit::new(transform, beside, taper).best();
            if other.1 < residual {
                (best, residual) = other;
                bin = beside;
            }
        }
    }
    // An offset stands only if it explains what the whole bin does not: a
    // weak tone beside a strong one passes the share of the total power, yet
    // the offset it suggests moves high harmonics to other bins.
    let whole = Fit::new(transform, bin, taper).solve(bin as f64);
    let supported = (best - bin as f64).abs() <= WHOLE_CYCLE
        || whole.is_some_and(|(_, unexplained)| residual <= OFFSET_SHARE * unexplained);
    (residual <= FIT_RESIDUAL && supported).then_some(best)
}

/// The power that the tone of `at` cycles puts in `bin` of a rectangular
/// record with its negative-frequency image taken out, when that image would
/// change the reading by more than the documented bound allows. `None` when
/// the image is too weak to matter or the tone lies on a bin, so that the bin
/// power stands.
fn without_image(transform: &[Complex<f64>], bin: usize, at: f64) -> Option<f64> {
    let points = transform.len();
    let offset = at - bin as f64;
    if (at - at.round()).abs() <= WHOLE_CYCLE {
        return None;
    }
    // The magnitude of the rectangular kernel `x` bins from its tone.
    let kernel = |x: f64| {
        let half_step = std::f64::consts::PI * x / points as f64;
        ((half_step * points as f64).sin() / half_step.sin()).abs()
    };
    let (own, image) = (kernel(offset), kernel(at + bin as f64));
    // Only the image across the Nyquist frequency is taken out, not the one
    // across DC.
    if 2.0 * (at + bin as f64) <= points as f64 || image <= IMAGE_SHARE * own {
        return None;
    }
    // One complex bin holds the two real unknowns of the tone. The real
    // Nyquist coefficient holds one, so it needs the bin below as well.
    let lowest = if 2 * bin == points { bin - 1 } else { bin };
    let (coefficient, _) =
        Fit::new(transform, bin, Taper::Rectangular).solve_over(at, lowest..=bin)?;
    // The bin of the tone alone, scaled as the bin powers are.
    Some(2.0 * (coefficient.norm() * own / points as f64).powi(2))
}

/// The first index of `range` at which `value` is greatest.
fn greatest(range: impl Iterator<Item = usize>, value: impl Fn(usize) -> f64) -> usize {
    let mut range = range;
    let mut best = range.next().expect("a non-empty range");
    for k in range {
        if value(k) > value(best) {
            best = k;
        }
    }
    best
}

/// The level the record `[first, last)` is taken about: its median sample,
/// which a few outliers such as a reset value do not move. It is zero when a
/// sample the grid may use lies too far from the median for an `f64`.
fn reference_level(value: &[f64], first: usize, last: usize) -> f64 {
    let mut sorted = value[first..last].to_vec();
    let middle = sorted.len() / 2;
    let level = *sorted.select_nth_unstable_by(middle, f64::total_cmp).1;
    let used = &value[first.saturating_sub(1)..value.len().min(last + 1)];
    if used.iter().all(|&x| (x - level).is_finite()) {
        level
    } else {
        0.0
    }
}

/// The record on its uniform grid, less `level`: the samples in `[first, last)`, and every
/// grid point between two of them, interpolated linearly. A grid point
/// within [`ON_SAMPLE`] of an interval of a sample is that sample.
fn resample(
    time: &[f64],
    value: &[f64],
    level: f64,
    start: f64,
    interval: f64,
    first: usize,
    last: usize,
) -> (Vec<f64>, Resample) {
    let tolerance = ON_SAMPLE * interval;
    let mut record = Vec::with_capacity(last - first);
    let (mut interpolated, mut estimated_error) = (0, 0.0_f64);
    // The first sample at or after the grid point, which never decreases.
    let mut next = first;
    for k in 0..last - first {
        // Times are taken from the window start, so that the grid keeps its
        // offsets however far the window lies from the origin.
        let at = k as f64 * interval;
        let since = |index: usize| time[index] - start;
        while next < last && since(next) < at {
            next += 1;
        }
        // Past the final sample only by roundoff, as `analyze` checked.
        let offset = |index: usize| value[index] - level;
        let on_sample = if next == time.len() {
            Some(offset(next - 1))
        } else if since(next) - at <= tolerance {
            Some(offset(next))
        } else if next > 0 && at - since(next - 1) <= tolerance {
            Some(offset(next - 1))
        } else {
            None
        };
        match on_sample {
            Some(sample) => record.push(sample),
            None => {
                let (before, after) = (next - 1, next);
                record.push(linear_at(
                    at,
                    since(before),
                    since(after),
                    offset(before),
                    offset(after),
                ));
                interpolated += 1;
                // The error of linear interpolation at `at` is bounded by
                // half the product of its distances to the samples times the
                // second derivative, taken at the sample before, or after
                // the first interval.
                let curvature = if before >= 1 {
                    second_derivative(time, value, before)
                } else if after + 1 < time.len() {
                    second_derivative(time, value, after)
                } else {
                    0.0
                };
                estimated_error = estimated_error
                    .max(0.5 * (at - since(before)) * (since(after) - at) * curvature.abs());
            }
        }
    }
    (
        record,
        Resample {
            interpolated,
            estimated_error,
        },
    )
}

/// The second derivative at sample `j` from the three samples around it,
/// which exist for `j >= 1` and `j + 1 < len`.
fn second_derivative(time: &[f64], value: &[f64], j: usize) -> f64 {
    let (t0, t1, t2) = (time[j - 1], time[j], time[j + 1]);
    let before = (value[j] - value[j - 1]) / (t1 - t0);
    let after = (value[j + 1] - value[j]) / (t2 - t1);
    2.0 * (after - before) / (t2 - t0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A signal sampled at every whole tick from `0` to `points − 1`.
    fn uniform(points: usize, signal: impl Fn(f64) -> f64) -> (Vec<f64>, Vec<f64>) {
        let time: Vec<f64> = (0..points).map(|t| t as f64).collect();
        let value: Vec<f64> = time.iter().map(|&t| signal(t)).collect();
        (time, value)
    }

    /// The spectrum of the whole of a uniformly sampled signal of `points`
    /// samples: one period of `points − 1` of them.
    fn whole(points: usize, signal: impl Fn(f64) -> f64, spec: &Spec) -> Spectrum {
        let (time, value) = uniform(points, signal);
        Waveform::new(&time, &value)
            .expect("valid samples")
            .spectrum(0.0, (points - 1) as f64, spec)
            .expect("a spectrum")
    }

    /// The spectrum of one window of a uniformly sampled signal.
    fn window_of(
        points: usize,
        signal: impl Fn(f64) -> f64,
        start: f64,
        end: f64,
        spec: &Spec,
    ) -> Result<Spectrum, Error> {
        let (time, value) = uniform(points, signal);
        Waveform::new(&time, &value)
            .expect("valid samples")
            .spectrum(start, end, spec)
    }

    fn spec(taper: Taper, fundamental: Option<f64>) -> Spec {
        Spec {
            fundamental,
            taper,
            limit: 1000,
        }
    }

    fn db(power_ratio: f64) -> f64 {
        10.0 * power_ratio.log10()
    }

    fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{what}: {actual} is not within {tolerance} of {expected}"
        );
    }

    /// A fundamental of amplitude 1 and phase 0.3 at bin 16, its third
    /// harmonic of amplitude 0.25 and phase −1.1 at bin 48, a tone of
    /// amplitude 0.05 at bin 40 that is no harmonic, and a DC offset of 0.5.
    fn tones(t: f64) -> f64 {
        0.5 + (TAU * 16.0 * t / 4095.0 + 0.3).cos()
            + 0.25 * (TAU * 48.0 * t / 4095.0 - 1.1).cos()
            + 0.05 * (TAU * 40.0 * t / 4095.0 + 2.0).cos()
    }

    #[test]
    fn whole_cycles_recover_a_sum_of_tones() {
        let found = whole(4096, tones, &spec(Taper::Rectangular, None));
        // The record resamples onto the samples themselves.
        assert_eq!((found.points, found.interval), (4095, 1.0));
        assert_eq!(
            found.resample,
            Resample {
                interpolated: 0,
                estimated_error: 0.0
            }
        );
        // The fundamental is detected at the known bin.
        assert_eq!(
            (found.origin, found.fundamental_bin),
            (Origin::Detected, 16)
        );
        assert_close(found.fundamental, 16.0 / 4095.0, 1e-15, "fundamental");
        assert_eq!(found.nyquist, 0.5);
        assert!(!found.fractional_cycles);
        assert_eq!(found.cycles, 16.0);
        assert_close(found.dc, 0.5, 1e-12, "dc");
        let (one, two, three) = (found.harmonics[0], found.harmonics[1], found.harmonics[2]);
        assert_eq!((one.harmonic, one.bin, two.bin, three.bin), (1, 16, 32, 48));
        assert_eq!(found.harmonic_count, 127);
        assert!(!found.harmonics_truncated);
        // Amplitudes within 1e-12 and phases within 1e-12 radians.
        assert_close(one.amplitude, 1.0, 1e-12, "amplitude 1");
        assert_close(one.phase, 0.3, 1e-12, "phase 1");
        assert_close(one.frequency, 16.0 / 4095.0, 1e-15, "frequency 1");
        assert_close(two.amplitude, 0.0, 1e-12, "amplitude 2");
        assert_close(three.amplitude, 0.25, 1e-12, "amplitude 3");
        assert_close(three.phase, -1.1, 1e-12, "phase 3");
        // The figures follow from the component powers: the third harmonic
        // is the spur, and the tone at bin 40 is noise.
        assert_close(found.signal_power, 0.5, 1e-12, "signal power");
        assert_close(
            found.harmonic_power,
            0.25 * 0.25 / 2.0,
            1e-12,
            "harmonic power",
        );
        assert_close(found.noise_power, 0.05 * 0.05 / 2.0, 1e-12, "noise power");
        assert_close(found.thd_db, db(0.25 * 0.25), 1e-9, "thd");
        assert_close(found.snr_db, db(1.0 / (0.05 * 0.05)), 1e-9, "snr");
        assert_close(
            found.sinad_db,
            db(1.0 / (0.25 * 0.25 + 0.05 * 0.05)),
            1e-9,
            "sinad",
        );
        assert_close(found.sfdr_db, db(1.0 / (0.25 * 0.25)), 1e-9, "sfdr");
        assert_eq!(found.spur.unwrap().harmonic, Some(3));
        assert_close(
            found.enob,
            (db(1.0 / (0.25 * 0.25 + 0.05 * 0.05)) - 1.76) / 6.02,
            1e-9,
            "enob",
        );
    }

    #[test]
    fn a_supplied_fundamental_is_measured_at_its_bin_and_fractional_cycles_are_flagged() {
        let end = 4095.0;
        let at = |signal: fn(f64) -> f64, fundamental| {
            window_of(
                4096,
                signal,
                0.0,
                end,
                &spec(Taper::Rectangular, Some(fundamental)),
            )
        };
        // A whole number of cycles: the fundamental is measured at its bin.
        let exact = at(tones, 16.0 / 4095.0).unwrap();
        assert_eq!(exact.origin, Origin::Supplied);
        assert_eq!(exact.fundamental_bin, 16);
        assert!(!exact.fractional_cycles);
        assert_eq!(exact.cycles, 16.0);
        assert_close(exact.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
        // 16.4 cycles of a tone that lies there: measured at the nearest bin,
        // flagged, and the rectangular taper's scalloping shows.
        let off_tone = |t: f64| (TAU * 16.4 * t / 4095.0 + 0.3).cos();
        let off = at(off_tone, 16.4 / 4095.0).unwrap();
        assert_eq!(off.fundamental_bin, 16);
        assert!(off.fractional_cycles);
        assert_close(off.cycles, 16.4, 1e-12, "cycles");
        assert_close(off.harmonics[0].phase, 0.3, 1e-10, "off-bin phase");
        assert!(
            off.harmonics[0].amplitude < 0.8,
            "{}",
            off.harmonics[0].amplitude
        );
        // The flag follows the given frequency, not the signal: the same
        // 16.4 cycles given for the coherent tone of `tones` measure it whole.
        let mismatched = at(tones, 16.4 / 4095.0).unwrap();
        assert!(mismatched.fractional_cycles);
        assert_close(mismatched.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
        // A supplied fundamental below every bin of the signal is measured
        // there anyway: the signal power is round-off and the ratios say so.
        let empty = at(tones, 20.0 / 4095.0).unwrap();
        assert!(empty.signal_power < 1e-20, "{}", empty.signal_power);
        assert!(empty.thd_db > 100.0 && empty.sinad_db < -100.0, "{empty:?}");
        assert!(empty.enob < -20.0);
    }

    #[test]
    fn the_hann_taper_measures_the_same_tones() {
        let found = whole(4096, tones, &spec(Taper::Hann, None));
        assert_eq!(
            (found.origin, found.fundamental_bin),
            (Origin::Detected, 16)
        );
        let (one, two, three) = (found.harmonics[0], found.harmonics[1], found.harmonics[2]);
        assert_close(one.amplitude, 1.0, 1e-12, "amplitude 1");
        assert_close(one.phase, 0.3, 1e-12, "phase 1");
        assert_close(two.amplitude, 0.0, 1e-12, "amplitude 2");
        assert_close(three.amplitude, 0.25, 1e-12, "amplitude 3");
        assert_close(three.phase, -1.1, 1e-12, "phase 3");
        assert_close(found.signal_power, 0.5, 1e-12, "signal power");
        assert_close(
            found.harmonic_power,
            0.25 * 0.25 / 2.0,
            1e-12,
            "harmonic power",
        );
        assert_close(found.noise_power, 0.05 * 0.05 / 2.0, 1e-12, "noise power");
        assert_close(
            found.sinad_db,
            db(1.0 / (0.25 * 0.25 + 0.05 * 0.05)),
            1e-9,
            "sinad",
        );
        // The hann taper needs the fundamental at bin 3 or above, and its
        // highest harmonic below Nyquist by one bin.
        assert_eq!(
            window_of(
                4096,
                tones,
                0.0,
                4095.0,
                &spec(Taper::Hann, Some(2.0 / 4095.0))
            )
            .unwrap_err(),
            Error::FundamentalTooLow {
                fundamental: 2.0 / 4095.0,
                lowest: 3.0 / 4095.0,
                taper: Taper::Hann,
            }
        );
        let low = window_of(
            4096,
            tones,
            0.0,
            4095.0,
            &spec(Taper::Rectangular, Some(0.4 / 4095.0)),
        )
        .unwrap_err();
        assert_eq!(
            low,
            Error::FundamentalTooLow {
                fundamental: 0.4 / 4095.0,
                lowest: 1.0 / 4095.0,
                taper: Taper::Rectangular,
            }
        );
    }

    #[test]
    fn the_hann_taper_leaks_less_on_fractional_cycles() {
        // Nine and a half cycles of a unit sine, given as the fundamental:
        // the rectangular taper spreads the tone over the bins beside it,
        // the hann taper keeps it much closer.
        let sine = |t: f64| (TAU * 9.5 * t / 4095.0).sin();
        let leak =
            |taper| window_of(4096, sine, 0.0, 4095.0, &spec(taper, Some(9.5 / 4095.0))).unwrap();
        let rectangular = leak(Taper::Rectangular);
        let hann = leak(Taper::Hann);
        assert!(rectangular.fractional_cycles && hann.fractional_cycles);
        assert!(rectangular.sfdr_db < 6.0, "{}", rectangular.sfdr_db);
        assert!(hann.sfdr_db > 12.0, "{}", hann.sfdr_db);
        assert!(
            hann.harmonics[0].amplitude > 0.9,
            "{}",
            hann.harmonics[0].amplitude
        );
    }

    #[test]
    fn the_harmonic_limit_bounds_the_list_not_the_figures() {
        let full = whole(4096, tones, &spec(Taper::Rectangular, None));
        let mut limited = spec(Taper::Rectangular, None);
        for limit in [0, 2, 127, 128] {
            limited.limit = limit;
            let found = whole(4096, tones, &limited);
            assert_eq!(found.harmonics.len(), limit.min(127));
            assert_eq!(found.harmonics_truncated, limit < 127);
            assert_eq!(found.harmonic_count, 127);
            assert_eq!(found.harmonics, full.harmonics[..limit.min(127)]);
        }
        let found = whole(4096, tones, &limited);
        for (a, b) in [
            (found.thd_db, full.thd_db),
            (found.snr_db, full.snr_db),
            (found.sinad_db, full.sinad_db),
            (found.sfdr_db, full.sfdr_db),
            (found.enob, full.enob),
            (found.harmonic_power, full.harmonic_power),
        ] {
            assert_eq!(a, b);
        }
        assert_eq!(found.spur, full.spur);
    }

    #[test]
    fn uneven_timestamps_are_resampled_with_an_error_estimate() {
        // A sine of 16 samples per cycle at 129 uneven timestamps, each
        // interval a sample and up to a third more: eight cycles fit in the
        // window [0, 128], whose end falls between samples.
        let mut seed = 7u64;
        let mut extra = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64 / 3.0
        };
        let mut time = vec![0.0];
        while time.len() < 129 {
            let previous = time[time.len() - 1];
            time.push(previous + 1.0 + extra() / 3.0);
        }
        let signal = |t: f64| (TAU * t / 16.0 + 0.2).cos();
        let value: Vec<f64> = time.iter().map(|&t| signal(t)).collect();
        let waveform = Waveform::new(&time, &value).unwrap();
        let found = waveform
            .spectrum(0.0, 128.0, &spec(Taper::Rectangular, None))
            .unwrap();
        assert_eq!(found.fundamental_bin, 8);
        assert!(
            found.points >= 96 && found.points <= 128,
            "{}",
            found.points
        );
        assert!(
            found.resample.interpolated >= found.points - 1,
            "{:?}",
            found.resample
        );
        // The grid points the record was resampled at: the exact
        // piecewise-linear signal there against the sine.
        let mut observed = 0.0_f64;
        for k in 0..found.points {
            let at = k as f64 * found.interval;
            let error = (waveform.value_at(at).unwrap() - signal(at)).abs();
            observed = observed.max(error);
        }
        let estimated = found.resample.estimated_error;
        assert!(observed > 1e-3, "observed {observed}");
        // The estimate is the error bound of linear interpolation with the
        // second difference for the second derivative: within a factor of
        // two of the largest error observed.
        assert!(
            (0.5..=2.0).contains(&(estimated / observed)),
            "estimated {estimated}, observed {observed}"
        );
        // Each sample of the record is off by at most that much, so the
        // amplitude and phase are off by at most twice it.
        assert_close(
            found.harmonics[0].amplitude,
            1.0,
            2.0 * estimated,
            "amplitude",
        );
        assert_close(found.harmonics[0].phase, 0.2, 2.0 * estimated, "phase");
    }

    #[test]
    fn an_ideally_quantized_sine_reaches_the_ideal_sinad() {
        // An ideal N-bit quantizer: mid-tread, rounding half away from zero,
        // a step of one LSB, driven by a full-scale sine of amplitude
        // 2^(N−1) − 1 LSB, the greatest code, so that none clips. The record
        // is coherent, 127 cycles in 65536 samples, so that the codes cover
        // many distinct phases. The 6.02 N + 1.76 dB figure is the ratio of
        // the signal to all of its quantization error, which is SINAD here:
        // the error is periodic with the signal, so it lies at the harmonics
        // of the fundamental, the ones above Nyquist aliased into noise.
        const POINTS: usize = 65536;
        const CYCLES: f64 = 127.0;
        for bits in [8, 10, 12] {
            let amplitude = 2.0_f64.powi(bits - 1) - 1.0;
            let quantized =
                |t: f64| (amplitude * (TAU * CYCLES * t / POINTS as f64 + 0.3).cos()).round();
            let found = window_of(
                POINTS + 1,
                quantized,
                0.0,
                POINTS as f64,
                &spec(Taper::Rectangular, None),
            )
            .unwrap();
            assert_eq!(found.points, POINTS);
            assert_eq!(found.fundamental_bin, CYCLES as usize);
            let ideal = 6.02 * f64::from(bits) + 1.76;
            assert_close(found.sinad_db, ideal, 0.2, "sinad");
            assert_close(found.enob, f64::from(bits), 0.2 / 6.02, "enob");
            // The harmonics the record follows reach only so far: the rest
            // of the quantization error aliases into bins that are no
            // harmonic and counts as noise, so the SNR stays near SINAD.
            assert!(found.snr_db > found.sinad_db, "snr {}", found.snr_db);
            assert!(found.snr_db < ideal + 2.0, "snr {}", found.snr_db);
            // With 8191 cycles the harmonics below Nyquist are few, so the
            // noise holds nearly all of the error and SNR meets the figure.
            let many =
                |t: f64| (amplitude * (TAU * 8191.0 * t / POINTS as f64 + 0.3).cos()).round();
            let found = window_of(
                POINTS + 1,
                many,
                0.0,
                POINTS as f64,
                &spec(Taper::Rectangular, None),
            )
            .unwrap();
            assert_close(found.snr_db, ideal, 0.2, "snr");
        }
    }

    /// One second at 128 Hz.
    fn second(signal: impl Fn(f64) -> f64, spec: &Spec) -> Result<Spectrum, Error> {
        window_of(129, |t| signal(t / 128.0), 0.0, 128.0, spec)
    }

    #[test]
    fn harmonics_of_a_fractional_record_lie_at_their_own_frequencies() {
        let signal = |t: f64| (TAU * 8.4 * t).cos() + 0.25 * (TAU * 42.0 * t + 0.5).cos();
        let found = second(signal, &spec(Taper::Rectangular, Some(8.4 / 128.0))).unwrap();
        let fifth = found.harmonics[4];
        assert_eq!((fifth.harmonic, fifth.bin), (5, 42));
        // The fundamental's leakage falls in the same bin.
        assert_close(fifth.amplitude, 0.25, 0.02, "amplitude");
        assert_close(fifth.phase, 0.5, 0.1, "phase");
        assert_close(
            found.harmonic_power,
            found
                .harmonics
                .iter()
                .skip(1)
                .map(|tone| tone.amplitude * tone.amplitude / 2.0)
                .sum(),
            1e-12,
            "harmonic power",
        );
        // 7 × 8.4 = 58.8 Hz is below Nyquist and 8 × 8.4 = 67.2 Hz above.
        assert_eq!(found.harmonic_count, 7);
    }

    #[test]
    fn detection_flags_a_tone_between_bins() {
        for taper in [Taper::Rectangular, Taper::Hann] {
            for cycles in [8.0078125, 8.4, 8.6] {
                let found = second(|t| (TAU * cycles * t).cos(), &spec(taper, None)).unwrap();
                assert!(found.fractional_cycles, "{taper} {cycles}");
                assert_close(found.cycles, cycles, 1e-6, "cycles");
            }
            let whole = second(|t| (TAU * 8.0 * t).cos(), &spec(taper, None)).unwrap();
            assert!(!whole.fractional_cycles);
            assert_eq!(whole.cycles, 8.0);
        }
    }

    #[test]
    fn detection_uses_the_estimated_offset_for_harmonic_assignment() {
        const POINTS: usize = 8192;
        for (cycles, order, bin) in [(8.0 + 1.0 / 90.0, 270, 2163), (8.0078125, 384, 3075)] {
            let found = window_of(
                POINTS + 1,
                |tick| {
                    let turn = TAU * tick / POINTS as f64;
                    (cycles * turn).cos() + 0.25 * (order as f64 * cycles * turn).cos()
                },
                0.0,
                POINTS as f64,
                &spec(Taper::Hann, None),
            )
            .unwrap();
            assert!(found.fractional_cycles && !found.unresolved_fundamental);
            assert_close(found.cycles, cycles, 1e-6, "cycles");
            let harmonic = found.harmonics[order - 1];
            assert_eq!((harmonic.harmonic, harmonic.bin), (order, bin));
            assert_close(harmonic.amplitude, 0.25, 1e-6, "amplitude");
            assert_close(found.thd_db, db(0.25_f64.powi(2)), 0.001, "thd");
        }
    }

    #[test]
    fn detection_preserves_harmonic_phase_when_the_bin_is_unchanged() {
        const POINTS: usize = 1024;
        for cycles in [8.0, 8.0078125] {
            let found = whole(
                POINTS + 1,
                |tick| {
                    let turn = TAU * cycles * tick / POINTS as f64;
                    turn.cos() + 0.25 * (60.0 * turn).cos()
                },
                &spec(Taper::Hann, None),
            );
            let harmonic = found.harmonics[59];
            assert_eq!((harmonic.harmonic, harmonic.bin), (60, 480));
            assert_close(harmonic.phase, 0.0, 2e-5, "phase at the window start");
            assert_close(found.cycles, cycles, 1e-6, "cycles");
            assert!(!found.unresolved_fundamental);
            assert_eq!(found.fractional_cycles, cycles != 8.0);
        }
    }

    #[test]
    fn detection_refuses_a_fractional_harmonic_just_below_nyquist() {
        let rectangular = spec(Taper::Rectangular, None);
        let cycles = 7.999;
        for phase in [0.0, std::f64::consts::FRAC_PI_2] {
            let error = second(
                |t| (TAU * cycles * t).cos() + 0.25 * (TAU * 8.0 * cycles * t + phase).cos(),
                &Spec {
                    limit: 0,
                    ..rectangular
                },
            )
            .unwrap_err();
            assert!(
                matches!(error, Error::UnresolvedTone { harmonic: 8, .. }),
                "{phase}: {error}"
            );
        }
        let coherent = second(
            |t| (TAU * 8.0 * t).cos() + 0.25 * (TAU * 64.0 * t).cos(),
            &rectangular,
        )
        .unwrap();
        assert_eq!(coherent.cycles, 8.0);
        assert!(!coherent.fractional_cycles && !coherent.unresolved_fundamental);
        assert_eq!(coherent.harmonics[7].bin, 64);
        assert_close(coherent.harmonics[7].amplitude, 0.25, 1e-12, "amplitude");
    }

    #[test]
    fn a_weak_tone_in_one_neighbour_does_not_move_a_high_harmonic() {
        const POINTS: usize = 4096;
        for taper in [Taper::Rectangular, Taper::Hann] {
            for spur in [-0.01, 0.01] {
                let found = whole(
                    POINTS + 1,
                    |tick| {
                        let turn = TAU * tick / POINTS as f64;
                        (8.0 * turn).cos() + spur * (9.0 * turn).cos() + 0.1 * (1280.0 * turn).cos()
                    },
                    &spec(taper, None),
                );
                assert!(found.unresolved_fundamental, "{taper} {spur}");
                assert_eq!(found.cycles, 8.0);
                assert_eq!(found.harmonics[159].bin, 1280);
                // Under hann the lobes of the adjacent tones overlap.
                if taper == Taper::Rectangular {
                    assert_close(found.thd_db, -20.0, 1e-9, "thd");
                    assert_close(found.snr_db, 40.0, 1e-9, "snr");
                }
            }
        }
    }

    #[test]
    fn a_harmonic_at_the_nyquist_frequency_of_an_odd_record_is_refused() {
        let signal = |tick: f64| {
            (TAU * 10.5 * tick / 63.0).cos() + 0.4 * (std::f64::consts::PI * tick).cos()
        };
        for cycles in [10.5, 10.499_999_999_9] {
            for limit in [0, 1000] {
                let spec = Spec {
                    limit,
                    ..spec(Taper::Rectangular, Some(cycles / 63.0))
                };
                let error = window_of(64, signal, 0.0, 63.0, &spec).unwrap_err();
                assert!(
                    matches!(error, Error::UnresolvedTone { harmonic: 3, .. }),
                    "{cycles}: {error}"
                );
            }
        }
    }

    #[test]
    fn a_component_without_power_is_not_a_spur() {
        for taper in [Taper::Rectangular, Taper::Hann] {
            let found = whole(
                65,
                |tick| [1.0, 0.0, -1.0, 0.0][tick as usize % 4],
                &spec(taper, None),
            );
            if found.noise_power == 0.0 && found.harmonic_power == 0.0 {
                assert_eq!(found.spur, None, "{taper}");
                assert_eq!(found.sfdr_db, f64::INFINITY);
            }
            assert!(
                found.spur.is_none_or(|spur| spur.amplitude > 0.0),
                "{taper}"
            );
            if taper == Taper::Rectangular {
                assert_eq!(found.spur, None);
            }
        }
    }

    #[test]
    fn hann_detection_starts_at_the_strongest_bin() {
        let signal = |t: f64| {
            (TAU * 8.0 * t).cos() + 0.8 * ((TAU * 31.0 * t).cos() + (TAU * 33.0 * t).cos())
        };
        let found = second(signal, &spec(Taper::Hann, None)).unwrap();
        assert_eq!(found.fundamental_bin, 8);
        assert_eq!(found.cycles, 8.0);
        assert!(!found.unresolved_fundamental);
        assert_close(found.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
    }

    #[test]
    fn off_bin_harmonic_phase_is_at_its_listed_frequency() {
        // Isolate the second harmonic to measure its phase without leakage
        // from any other tone. It lies 0.2 bin below bin 17.
        let signal = |t: f64| (TAU * 16.8 * t - 0.7).cos();
        for taper in [Taper::Rectangular, Taper::Hann] {
            let found = second(signal, &spec(taper, Some(8.4 / 128.0))).unwrap();
            let harmonic = found.harmonics[1];
            assert_eq!(harmonic.bin, 17);
            assert_eq!(harmonic.frequency, 16.8 / 128.0);
            assert_close(harmonic.phase, -0.7, 1e-10, "off-bin harmonic phase");
        }
    }

    #[test]
    fn rescaling_a_record_preserves_detection_and_ratios() {
        let signal = |t: f64| {
            (TAU * 8.0 * t).cos() + 0.2 * (TAU * 16.0 * t).cos() + 0.3 * (TAU * 11.0 * t).cos()
        };
        for taper in [Taper::Rectangular, Taper::Hann] {
            let spec = spec(taper, None);
            let expected = second(signal, &spec).unwrap();
            for scale in [1e-170, 1e153, 1e200] {
                let found = second(|t| scale * signal(t), &spec).unwrap();
                assert_eq!(found.fundamental_bin, expected.fundamental_bin);
                assert_close(
                    found.harmonics[0].amplitude / scale,
                    1.0,
                    1e-12,
                    "amplitude",
                );
                assert_close(found.thd_db, expected.thd_db, 1e-12, "thd");
                assert_close(found.snr_db, expected.snr_db, 1e-12, "snr");
                assert_close(found.sinad_db, expected.sinad_db, 1e-12, "sinad");
                assert_close(found.sfdr_db, expected.sfdr_db, 1e-12, "sfdr");
                if scale == 1e153 {
                    assert_close(found.signal_power / 5e305, 1.0, 1e-12, "signal power");
                }
            }
        }
    }

    #[test]
    fn a_rectangular_fundamental_cannot_use_the_one_sided_nyquist_bin() {
        let frequency = 63.75 / 128.0;
        for phase in [TAU / 8.0, 3.0 * TAU / 8.0] {
            let signal = |t: f64| (TAU * 63.75 * t + phase).cos();
            assert_eq!(
                second(signal, &spec(Taper::Rectangular, Some(frequency))).unwrap_err(),
                Error::FundamentalTooHigh {
                    fundamental: frequency,
                    highest: 63.0 / 128.0,
                    taper: Taper::Rectangular,
                }
            );
        }
    }

    #[test]
    fn the_nyquist_frequency_is_refused_and_a_harmonic_there_is_one_sided() {
        let alternating = |t: f64| (TAU * 64.0 * t).cos();
        for taper in [Taper::Rectangular, Taper::Hann] {
            for fundamental in [None, Some(0.5)] {
                assert_eq!(
                    second(alternating, &spec(taper, fundamental)).unwrap_err(),
                    Error::AboveNyquist {
                        fundamental: 0.5,
                        nyquist: 0.5
                    }
                );
            }
        }
        let signal = |t: f64| (TAU * 32.0 * t).cos() + 0.25 * (TAU * 64.0 * t).cos();
        let found = second(signal, &spec(Taper::Rectangular, None)).unwrap();
        assert_close(found.harmonics[1].amplitude, 0.25, 1e-12, "amplitude");
        assert_close(found.spur.unwrap().amplitude, 0.25, 1e-12, "spur");
    }

    #[test]
    fn a_nyquist_spur_has_one_sided_amplitude_with_either_taper() {
        // The 30 Hz spur has greater peak amplitude but less mean-square power.
        let signal = |t: f64| {
            (TAU * 20.0 * t).cos() + 0.2 * (TAU * 64.0 * t).cos() + 0.25 * (TAU * 30.0 * t).cos()
        };
        for taper in [Taper::Rectangular, Taper::Hann] {
            let found = second(signal, &spec(taper, None)).unwrap();
            let spur = found.spur.unwrap();
            assert_eq!(spur.bin, 64);
            assert_eq!(spur.frequency, 0.5);
            assert_eq!(spur.harmonic, None);
            assert_close(spur.amplitude, 0.2, 1e-12, "amplitude");
            assert_close(found.sfdr_db, db(0.5 / 0.04), 1e-12, "sfdr");
        }
    }

    #[test]
    fn a_hann_spur_near_nyquist_accounts_for_its_negative_image() {
        for points in [127, 128] {
            // Bin 63 is the top bin for 127 samples and just below Nyquist
            // for 128 samples. In both cases the Hann kernel overlaps.
            let frequency = 63.0 / points as f64;
            for phase in [0.0, 0.4, TAU / 4.0] {
                let signal = |t: f64| {
                    let at = t / points as f64;
                    (TAU * 20.0 * at).cos()
                        + 0.2 * (TAU * 63.0 * at + phase).cos()
                        + 0.19 * (TAU * 30.0 * at).cos()
                };
                let found = whole(points + 1, signal, &spec(Taper::Hann, None));
                let spur = found.spur.unwrap();
                assert_eq!(spur.bin, 63);
                assert_eq!(spur.frequency, frequency);
                assert_close(spur.amplitude, 0.2, 1e-12, "amplitude");
                let noise = (0.2_f64.powi(2) + 0.19_f64.powi(2)) / 2.0;
                assert_close(found.noise_power, noise, 1e-12, "noise power");
                assert_close(found.snr_db, db(0.5 / noise), 1e-12, "snr");
                assert_close(found.sinad_db, db(0.5 / noise), 1e-12, "sinad");
                assert_close(found.sfdr_db, db(25.0), 1e-12, "sfdr");
            }
        }
    }

    #[test]
    fn an_isolated_hann_spur_has_phase_independent_noise_power() {
        for points in [127, 128] {
            let spec = spec(Taper::Hann, Some(20.0 / points as f64));
            for phase in [0.0, TAU / 4.0] {
                let found = whole(
                    points + 1,
                    |tick| {
                        let turn = TAU * tick / points as f64;
                        1.25 + (20.0 * turn).cos() + 0.2 * (63.0 * turn + phase).cos()
                    },
                    &spec,
                );
                assert_close(found.noise_power, 0.02, 1e-12, "noise power");
                assert_close(found.snr_db, db(25.0), 1e-12, "snr");
                assert_close(found.sinad_db, db(25.0), 1e-12, "sinad");
                assert_close(found.enob, (db(25.0) - 1.76) / 6.02, 1e-12, "enob");
            }
        }
    }

    #[test]
    fn the_hann_spur_fit_keeps_the_residual_in_its_bins() {
        // The 61 and 62 tones leave equal real coefficients in bins 62
        // and 63, orthogonal to the fitted 63 tone's (−1/4, 1/4).
        let found = whole(
            128,
            |tick| {
                let turn = TAU * tick / 127.0;
                (19.0 * turn).cos() - 0.06 * (61.0 * turn).cos() - 0.02 * (62.0 * turn).cos()
                    + 0.2 * (63.0 * turn).cos()
            },
            &spec(Taper::Hann, Some(19.0 / 127.0)),
        );
        // In bins 60 through 63 the residual coefficients divided by N
        // are (3, −5, 1, 1) × 0.0025. Count both sides and divide by the
        // Hann mean square, 3/8.
        let residual = 2.0 * 36.0 * 0.0025_f64.powi(2) / 0.375;
        assert_close(found.noise_power, 0.02 + residual, 1e-12, "noise power");
    }

    #[test]
    fn another_tone_beside_the_fundamental_is_not_taken_for_an_offset() {
        let signal = |t: f64| {
            (TAU * 8.0 * t).cos()
                + 0.3 * (TAU * 9.0 * t).cos()
                + 0.25 * (TAU * 40.0 * t + 0.2).cos()
        };
        for taper in [Taper::Rectangular, Taper::Hann] {
            let found = second(signal, &spec(taper, None)).unwrap();
            assert!(found.unresolved_fundamental, "{taper}");
            assert_eq!(found.cycles, 8.0);
            assert_eq!(found.harmonics[4].bin, 40);
        }
        let found = second(signal, &spec(Taper::Rectangular, None)).unwrap();
        assert_close(found.thd_db, db(0.25 * 0.25), 1e-9, "thd");
        // A fraction of a period at bin 1 is found, its neighbour being no
        // harmonic.
        let found = second(|t| (TAU * 1.4 * t).cos(), &spec(Taper::Rectangular, None)).unwrap();
        assert!(found.fractional_cycles && !found.unresolved_fundamental);
        assert_close(found.cycles, 1.4, 1e-6, "cycles");
    }

    #[test]
    fn the_hann_taper_refuses_the_bins_that_overlap_their_negative_frequency() {
        for phase in [0.0, 0.7, std::f64::consts::FRAC_PI_2] {
            let at = |cycles: f64, fundamental| {
                second(
                    |t| (TAU * cycles * t + phase).cos(),
                    &spec(Taper::Hann, fundamental),
                )
            };
            for fundamental in [None, Some(63.0 / 128.0)] {
                assert_eq!(
                    at(63.0, fundamental).unwrap_err(),
                    Error::FundamentalTooHigh {
                        fundamental: 63.0 / 128.0,
                        highest: 62.0 / 128.0,
                        taper: Taper::Hann
                    }
                );
            }
            for fundamental in [None, Some(62.0 / 128.0)] {
                let found = at(62.0, fundamental).unwrap();
                assert!(!found.fractional_cycles, "{phase}");
                assert_close(found.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
            }
        }
    }

    #[test]
    fn non_finite_window_bounds_are_refused() {
        for (start, end) in [(0.0, f64::NAN), (f64::NAN, 30.0), (0.0, f64::INFINITY)] {
            assert!(matches!(
                window_of(40, tones, start, end, &spec(Taper::Rectangular, None)),
                Err(Error::Window { .. })
            ));
        }
    }

    #[test]
    fn a_window_far_from_the_origin_keeps_its_grid_offsets() {
        let origin = 2.0_f64.powi(52);
        let time: Vec<f64> = (0..40).map(|t| origin + f64::from(t)).collect();
        let value: Vec<f64> = (0..40).map(|t| (TAU * f64::from(t) / 8.0).cos()).collect();
        let found = Waveform::new(&time, &value)
            .unwrap()
            .spectrum(origin, origin + 34.0, &spec(Taper::Rectangular, None))
            .unwrap();
        let near: Vec<f64> = (0..40).map(f64::from).collect();
        let expected = Waveform::new(&near, &value)
            .unwrap()
            .spectrum(0.0, 34.0, &spec(Taper::Rectangular, None))
            .unwrap();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_last_grid_point_past_the_final_sample_by_roundoff_is_that_sample() {
        let (time, value) = uniform(20, |t| (TAU * t / 5.0).cos());
        let end = 20.0 + 1e-10;
        let found = Waveform::new(&time, &value)
            .unwrap()
            .spectrum(0.0, end, &spec(Taper::Rectangular, None))
            .unwrap();
        assert_eq!(found.points, 20);
    }

    #[test]
    fn a_window_requiring_extrapolation_is_refused_at_any_origin() {
        let (time, value) = uniform(16, |t| [0.0, 1.0, 2.0, 1.0][t as usize % 4]);
        for origin in [0.0, 2.0_f64.powi(52)] {
            let time: Vec<_> = time.iter().map(|t| t + origin).collect();
            let end = origin + 20.0;
            let error = Waveform::new(&time, &value)
                .unwrap()
                .spectrum(origin, end, &spec(Taper::Rectangular, None))
                .unwrap_err();
            assert_eq!(error, Error::Window { start: origin, end });
        }
    }

    #[test]
    fn unusable_records_and_fundamentals_are_refused() {
        let whole = |points, start, end, fundamental| {
            window_of(
                points,
                tones,
                start,
                end,
                &spec(Taper::Rectangular, fundamental),
            )
        };
        // A constant has no tone.
        let (time, value) = uniform(40, |_| 3.0);
        assert_eq!(
            Waveform::new(&time, &value)
                .unwrap()
                .spectrum(5.0, 25.0, &spec(Taper::Rectangular, None))
                .unwrap_err(),
            Error::ConstantInput
        );
        // Too few points, however the window is given.
        for (start, end) in [(0.0, 15.0), (7.0, 7.0), (30.0, 39.0)] {
            assert_eq!(
                whole(40, start, end, None).unwrap_err(),
                Error::InsufficientPoints {
                    points: (end - start) as usize,
                    min: 16
                },
                "[{start}, {end}]"
            );
        }
        assert_eq!(
            whole(40, 0.0, 45.0, None).unwrap_err(),
            Error::Window {
                start: 0.0,
                end: 45.0
            }
        );
        assert_eq!(
            whole(40, 25.0, 5.0, None).unwrap_err(),
            Error::Window {
                start: 25.0,
                end: 5.0
            }
        );
        assert_eq!(
            whole(40, -1.0, 20.0, None).unwrap_err(),
            Error::Window {
                start: -1.0,
                end: 20.0
            }
        );
        assert_eq!(
            whole(40, 39.0, 40.0, None).unwrap_err(),
            Error::Window {
                start: 39.0,
                end: 40.0
            }
        );
        // A fundamental above Nyquist: bin 23 of 0..=19.
        assert_eq!(
            whole(40, 0.0, 39.0, Some(0.6)).unwrap_err(),
            Error::AboveNyquist {
                fundamental: 0.6,
                nyquist: 0.5
            }
        );
        // At Nyquist itself, which is a bin of an even record.
        assert_eq!(
            whole(41, 0.0, 40.0, Some(0.5)).unwrap_err(),
            Error::AboveNyquist {
                fundamental: 0.5,
                nyquist: 0.5
            }
        );
        assert_eq!(
            whole(41, 0.0, 40.0, Some(0.5000001)).unwrap_err(),
            Error::AboveNyquist {
                fundamental: 0.5000001,
                nyquist: 0.5
            }
        );
        // Under the hann taper the Nyquist bin has no room for a kernel.
        assert_eq!(
            window_of(41, tones, 0.0, 40.0, &spec(Taper::Hann, Some(0.5))).unwrap_err(),
            Error::AboveNyquist {
                fundamental: 0.5,
                nyquist: 0.5
            }
        );
        for bad in [0.0, -1.0, f64::INFINITY] {
            assert_eq!(
                whole(40, 0.0, 39.0, Some(bad)).unwrap_err(),
                Error::InvalidFundamental(bad)
            );
        }
        assert!(matches!(
            whole(40, 0.0, 39.0, Some(f64::NAN)).unwrap_err(),
            Error::InvalidFundamental(_)
        ));
        // The window ends on the last sample, which is the first of the next period.
        let found = whole(40, 0.0, 39.0, Some(4.0 / 39.0)).unwrap();
        assert_eq!(found.points, 39);
        // The end may lie past the last sample as long as the last grid
        // point does not: a clocked record ends one interval after its last
        // sample, which is the first sample of the next period.
        let four = |t: f64| (TAU * 4.0 * t / 40.0).cos();
        let past = window_of(40, four, 0.0, 40.0, &spec(Taper::Rectangular, None)).unwrap();
        assert_eq!(past.points, 40);
        assert_close(past.interval, 1.0, 1e-12, "interval");
        assert_close(past.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
        assert_eq!(
            window_of(40, four, 0.0, 41.0, &spec(Taper::Rectangular, None)).unwrap_err(),
            Error::Window {
                start: 0.0,
                end: 41.0
            }
        );
    }

    #[test]
    fn odd_and_short_records_measure_their_tones() {
        // 17 points: the fewest a record holds, with one cycle in it.
        let cosine = |t: f64| (TAU * t / 17.0 + 0.5).cos();
        let found = window_of(18, cosine, 0.0, 17.0, &spec(Taper::Rectangular, None)).unwrap();
        assert_eq!(found.points, 17);
        assert_eq!(found.fundamental_bin, 1);
        assert_close(found.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
        assert_close(found.harmonics[0].phase, 0.5, 1e-12, "phase");
        assert_eq!(found.harmonic_count, 8);
        // A one-point record is refused.
        let (time, value) = uniform(2, |t| t);
        assert_eq!(
            Waveform::new(&time, &value)
                .unwrap()
                .spectrum(0.0, 1.0, &spec(Taper::Rectangular, None))
                .unwrap_err(),
            Error::InsufficientPoints { points: 1, min: 16 }
        );
        // Under the hann taper a tone at bin 1 reaches into DC: detection
        // refuses it rather than take round-off for the fundamental.
        assert_eq!(
            window_of(18, cosine, 0.0, 17.0, &spec(Taper::Hann, None)).unwrap_err(),
            Error::FundamentalTooLow {
                fundamental: 1.0 / 17.0,
                lowest: 3.0 / 17.0,
                taper: Taper::Hann
            }
        );
        // At bin 3 the hann taper measures it.
        let three = |t: f64| (TAU * 3.0 * t / 17.0 + 0.5).cos();
        let found = window_of(18, three, 0.0, 17.0, &spec(Taper::Hann, None)).unwrap();
        assert_eq!(found.fundamental_bin, 3);
        assert_close(found.harmonics[0].amplitude, 1.0, 1e-12, "amplitude");
        assert_close(found.harmonics[0].phase, 0.5, 1e-12, "phase");
    }

    #[test]
    fn a_window_between_samples_resamples_and_reports_it() {
        // The same signal, with the window ending half a sample past one:
        // every grid point but the first falls between samples.
        let found = window_of(
            4096,
            tones,
            0.0,
            4094.5,
            &spec(Taper::Rectangular, Some(16.0 / 4094.5)),
        )
        .unwrap();
        assert_eq!(found.points, 4095);
        assert_eq!(found.resample.interpolated, 4094);
        // The error bound: each grid point is off by at most half a sample,
        // where the interpolation error of the tones of `tones` is largest.
        let curvature = (TAU / 4095.0).powi(2)
            * (16.0_f64.powi(2) + 0.25 * 48.0_f64.powi(2) + 0.05 * 40.0_f64.powi(2));
        let bound = 0.125 * curvature;
        assert!(
            found.resample.estimated_error > 0.0 && found.resample.estimated_error <= bound,
            "{}",
            found.resample.estimated_error
        );
        assert!(
            (1.0 - 2.0 * bound..1.0).contains(&found.harmonics[0].amplitude),
            "{}",
            found.harmonics[0].amplitude
        );
    }

    #[test]
    fn errors_are_words() {
        let words = |error: Error| error.to_string();
        assert!(words(Error::ConstantInput).contains("constant"));
        assert!(words(Error::InsufficientPoints { points: 9, min: 16 })
            .contains("9 samples; a spectrum needs at least 16"));
        assert!(words(Error::TooManyPoints { points: 9, max: 8 }).contains("at most 8"));
        assert!(words(Error::AboveNyquist {
            fundamental: 0.6,
            nyquist: 0.5
        })
        .contains("Nyquist frequency 0.5"));
        assert!(words(Error::FundamentalTooLow {
            fundamental: 0.1,
            lowest: 0.2,
            taper: Taper::Hann
        })
        .contains("too low"));
        assert!(words(Error::InvalidFundamental(-1.0)).contains("positive"));
        assert!(words(Error::Window {
            start: 1.0,
            end: 0.0
        })
        .contains("sampled time range"));
    }

    #[test]
    fn detection_looks_past_the_edge_of_the_peak_bin() {
        for phase in [0.0, TAU / 8.0, TAU / 4.0, 3.0 * TAU / 8.0] {
            let signal = |t: f64| (TAU * 8.49 * t + phase).cos();
            let found = second(signal, &spec(Taper::Rectangular, None)).unwrap();
            assert_close(found.cycles, 8.49, 1e-6, "cycles");
            assert_eq!(found.fundamental_bin, 8);
            assert!(!found.unresolved_fundamental);
        }
    }

    #[test]
    fn a_tone_near_nyquist_reads_the_same_at_any_phase() {
        // A unit tone 0.4 bin above a bin reads the rectangular kernel there.
        let kernel = |offset: f64, points: f64| {
            let half_step = std::f64::consts::PI * offset / points;
            ((half_step * points).sin() / half_step.sin() / points).abs()
        };
        for (points, cycles) in [(127_usize, 63.25), (128, 63.4), (128, 62.5)] {
            for phase in [0.0, TAU / 8.0, TAU / 4.0, 3.0 * TAU / 8.0] {
                let found = periodic(points, cycles, phase, |_| 0.0).unwrap();
                let tone = &found.harmonics[0];
                let expected = kernel(cycles - tone.bin as f64, points as f64);
                assert_close(tone.amplitude, expected, 1e-9, "amplitude");
                assert_close(found.signal_power, expected * expected / 2.0, 1e-9, "power");
            }
        }
    }

    #[test]
    fn a_harmonic_near_nyquist_reads_the_same_at_any_phase() {
        let found = [TAU / 8.0, 3.0 * TAU / 8.0].map(|phase| {
            let signal =
                move |t: f64| (TAU * 31.875 * t).cos() + 0.25 * (TAU * 63.75 * t + phase).cos();
            second(signal, &spec(Taper::Rectangular, Some(31.875 / 128.0))).unwrap()
        });
        for spectrum in &found {
            // 0.25 read a quarter bin off, within the fundamental's leakage.
            assert_close(spectrum.harmonics[1].amplitude, 0.225, 0.02, "amplitude");
        }
        assert_close(found[0].thd_db, found[1].thd_db, 0.2, "thd");
    }

    #[test]
    fn a_tone_that_nyquist_hides_is_refused() {
        for phase in [0.0, TAU / 4.0] {
            assert!(matches!(
                periodic(127, 63.49, phase, |_| 0.0),
                Err(Error::UnresolvedTone { harmonic: 1, .. })
            ));
            let second_harmonic = move |x: f64| 0.25 * (2.0 * x + phase).cos();
            assert!(matches!(
                periodic(128, 31.95, 0.0, second_harmonic),
                Err(Error::UnresolvedTone { harmonic: 2, .. })
            ));
        }
    }

    /// The README's figures for how low a tone between bins can read.
    #[test]
    fn a_fractional_tone_of_few_cycles_reads_as_low_as_documented() {
        let worst = |cycles: f64, taper| {
            (0..64)
                .map(|p| {
                    let phase = TAU * f64::from(p) / 64.0;
                    let signal = |n: f64| (TAU * cycles * n / 128.0 + phase).cos();
                    let spec = spec(taper, Some(cycles / 128.0));
                    let found = window_of(129, signal, 0.0, 128.0, &spec).unwrap();
                    20.0 * found.harmonics[0].amplitude.log10()
                })
                .fold(0.0_f64, f64::min)
        };
        for (cycles, expected) in [
            (1.4999, -5.85),
            (1.5, -5.26),
            (2.5, -4.75),
            (8.5, -4.18),
            (16.5, -4.07),
            (32.5, -3.92),
        ] {
            assert_close(worst(cycles, Taper::Rectangular), expected, 0.005, "loss");
        }
        assert_close(worst(62.49, Taper::Hann), -0.164, 0.001, "hann loss");
    }

    /// The spectrum of `points` samples of a unit tone of `cycles` plus
    /// `rest` of its angle, the fundamental supplied.
    fn periodic(
        points: usize,
        cycles: f64,
        phase: f64,
        rest: impl Fn(f64) -> f64,
    ) -> Result<Spectrum, Error> {
        let signal = |n: f64| {
            let angle = TAU * cycles * n / points as f64;
            (angle + phase).cos() + rest(angle)
        };
        let fundamental = Some(cycles / points as f64);
        let spec = spec(Taper::Rectangular, fundamental);
        window_of(points + 1, signal, 0.0, points as f64, &spec)
    }
}
