//! Declarative batch assertions over VCD traces and SPICE rawfile sweeps.
//!
//! A [`Manifest`] names the traces to check and an ordered list of named
//! assertions. [`Manifest::run`] evaluates every assertion on every trace and
//! returns a [`Report`] that serializes to one deterministic line of JSON, fit
//! for a CI gate: `pass` is true only when no assertion failed, nothing kept
//! an assertion from being evaluated, and at least one trace was found.
//!
//! # The manifest
//!
//! A manifest is JSON. Unknown keys and unknown check kinds are errors, so a
//! misspelt field never passes unnoticed.
//!
//! ```json
//! {
//!   "targets": [
//!     { "source": "files", "paths": ["regression/tt.vcd"] },
//!     { "source": "directory", "path": "corners", "extensions": ["raw"] }
//!   ],
//!   "max_events": 16,
//!   "max_counterexamples": 16,
//!   "max_records": 1000,
//!   "assertions": [
//!     { "id": "reset_released", "kind": "equals", "signal": "top.rst_n", "expected": "1", "clock": "top.clk", "start": 26 },
//!     { "id": "bus_known", "kind": "no_x_z", "signal": "top.bus", "start": 15 },
//!     { "id": "vout_max", "kind": "bounds", "signal": "v(out)", "max": 1.05 },
//!     { "id": "vdiff_range", "kind": "bounds", "signal": "v(outp)", "with": "v(outn)", "min": -0.8, "max": 0.8 },
//!     { "id": "vout_settles", "kind": "settling", "signal": "v(out)", "target": 1.0, "tolerance": 0.02, "max_settle_time": 5e-6 },
//!     { "id": "one_rise", "kind": "crossings", "signal": "v(out)", "threshold": 0.5, "edge": "rising", "max_count": 1 },
//!     { "id": "clk_to_ack", "kind": "delay", "from": "v(in)", "from_threshold": 0.5, "to": "v(out)", "to_threshold": 0.5, "max": 1e-6 },
//!     { "id": "quiet", "kind": "rms", "signal": "v(out)", "max": 0.6 },
//!     { "id": "corner", "kind": "gain", "signal": "v(out)", "at": 159.15494309189535, "min": -3.2, "max": -2.8 },
//!     { "id": "clock", "kind": "period", "signal": "top.clk", "min_freq_hz": 9e7, "max_cycle_to_cycle_jitter": 1 },
//!     { "id": "edges", "kind": "slew", "signal": "v(out)", "low": 0.0, "high": 1.0, "max": 2e-9 },
//!     { "id": "captured", "kind": "margin", "signal": "top.d", "clock": "top.clk", "min_setup": 2, "min_hold": 1 },
//!     { "id": "gated", "kind": "activity", "signal": "top.gated_clk", "max_changes": 0, "max_x_dwell": 0 },
//!     { "id": "golden", "kind": "diff", "reference": "golden/tran.raw", "signals": ["v(out)"], "abs_tol": 1e-3 }
//!   ]
//! }
//! ```
//!
//! - **Targets** are explicit files, or a directory swept non-recursively for
//!   `*.vcd`, `*.fst` and `*.raw` files (`extensions` narrows that). The file
//!   contents determine the format. Each canonical path is checked once under the first
//!   target spelling in path-byte order. A rawfile contributes one trace per
//!   plot. A relative target path, like a relative `diff` `reference`, is
//!   taken from the working directory, or from the directory
//!   [`Manifest::run_in`] names.
//! - **Digital checks** (`equals`, `no_x_z`, `activity`) need a VCD or an FST
//!   trace. A
//!   signal of either is
//!   named as [`crate::diff`] names it: `top.clk`, `top.bus[7:0]`. A value is
//!   a four-state literal; a short literal is extended on the left as in VCD.
//! - **Analog checks** (`bounds`, `overshoot`, `settling`, `crossings`,
//!   `delay`, `mean`, `rms`) need a real rawfile plot and measure with
//!   [`crate::analog`]. `start` and `end` are coordinates on the plot's scale,
//!   default to the whole sampled range, and must lie inside it. Each named
//!   variable must be unique within its plot. `bounds`, `overshoot` and the
//!   `mean` and `rms` of a point window are decided on exact values, including
//!   at a window edge between samples; the reported `actual` is the nearest
//!   `f64`, so it can equal a bound it exceeds by less than that.
//! - **Pairs.** An analog check measures a pair when `with` names a second
//!   variable of the same plot: `signal` minus `with`, or their mean with
//!   `"combine": "mean"`. [`crate::analog::Waveform::pair`] builds it, and
//!   every decision is made on the exact combination of the two stored
//!   samples. A `delay` check takes `from_with` and `to_with` the same way,
//!   each with its own `from_combine` or `to_combine`. A failure record
//!   repeats `with` and `combine`, and its samples list both variables. A
//!   `delay` record with a pair on either side also names the response in
//!   `to_signal`, `to_with` and `to_combine`.
//! - `integral` bounds the signed area of `signal`, or its time average
//!   with `"quantity": "average"`. `times` names an optional second factor
//!   and `negate` reverses the first signal. The check accepts real rawfile,
//!   VCD and FST signals. [`Waveform::integrate`] integrates exactly and
//!   the inclusive `min` and `max` limits apply before reporting rounds.
//! - **Timing checks** (`period`, `eye`, `slew`, `margin`) share their measurement
//!   with the `wq` verbs of the same name, so a check decides on the numbers
//!   the verb prints. `period` and `slew` read real rawfile plots and real
//!   VCD or FST variables, with `with` and `combine` pairs; `period` also
//!   reads one-bit signals, and needs a time scale on a rawfile. `margin`
//!   reads VCD and FST traces only. None passes vacuously: no period (or
//!   fewer than `min_periods`), no complete transition (or fewer than
//!   `min_count`) and no clean clock edge are failures or errors, and so is a
//!   bound on a quantity the trace does not define.
//! - `period` bounds `min_period` and `max_period` hold every period, in
//!   scale units (ticks of a VCD trace). `min_freq_hz`/`max_freq_hz` hold
//!   1 / the mean period, `min_duty_cycle`/`max_duty_cycle` the high time
//!   over all paired periods, `max_jitter_stddev` the population standard
//!   deviation and `max_cycle_to_cycle_jitter` the change between each two
//!   adjacent periods. A period never spans an `x` or `z` stretch.
//! - `eye` checks the signed height and 20/80 width from [`crate::eye`] on real
//!   time-domain data. A closed eye fails even at zero minima. An unmeasurable
//!   eye errors with `unavailable`.
//! - `slew` checks every complete transition as
//!   [`Waveform::transitions_in`](crate::analog::Waveform::transitions_in)
//!   enumerates them: a high-threshold crossing paired with the latest
//!   low-threshold crossing since the previous one (mirrored when falling).
//!   The first is the one `wq slew` prints. Without `low` and `high` the
//!   levels are the window ends, so a periodic signal that ends where it
//!   began needs both levels; otherwise it is `unavailable`.
//! - `margin` checks each clean edge of `clock` (a change from `x` or `z` is
//!   not one). Data that is `x`, `z` or not yet written at the edge fails
//!   (`unknown_at_edge`), whichever bound is named. Setup is the time since
//!   the last data change and hold the time to the next, zero for both when
//!   the data changes on the edge's tick; a change to `x` or `z` is a change,
//!   so one inside a required interval fails. With no later change, hold
//!   holds when the trace extends at least `min_hold` past the edge and is
//!   `hold_unobserved` otherwise.
//! - **Frequency-response checks** (`gain`, `bandwidth`, `phase_margin`,
//!   `gain_margin`, `unity_frequency`) need a rawfile plot with a frequency
//!   scale, an AC sweep, and measure the signal divided by `reference` with
//!   [`crate::ac`]: `gain` is in dB at `at` Hz, the lowest sampled frequency
//!   by default; `bandwidth` is the width in Hz between the half-power edges
//!   around the peak of the sweep; `phase_margin` is in degrees at the first
//!   unity-gain crossing, `gain_margin` in dB at the first phase crossover
//!   and `unity_frequency` in Hz at the first unity-gain crossing, each under
//!   the `loop_gain` convention. A measurement the sweep does not hold is an
//!   error, `unavailable`: a frequency outside the sweep, an edge outside it,
//!   or no crossing.
//! - `activity` bounds the switching activity of a logic signal as
//!   [`crate::activity::summarize`] measures it, over `[start, end]` ticks:
//!   see [`Check::Activity`] for the bounds and the failure reasons. A
//!   failure carries the count or ticks as `actual`, the `bit` of a per-bit
//!   bound, and writes of the signal, those replaced at their own tick
//!   included: for a maximum on changes or toggles from the first change to
//!   the last, for `max_zero_width` at the first zero-width change, for a
//!   dwell bound over the stretch that takes the bit's cumulative dwell
//!   above its bound, and for a minimum over the whole window. A window
//!   without duration has no dwell. An `event`, a `real`, a variable-length string,
//!   a skipped variable or a signal wider than 65,536 bits is an `unsupported` error.
//! - **`diff`** compares each trace against a reference file with
//!   [`crate::diff`]: plot `i` of a candidate against plot `i` of the
//!   reference. An unfiltered rawfile comparison requires matching plot indices
//!   and uniquely named dependent variables. `time_tol_fs` applies to VCD
//!   traces only. When their tick sizes differ, counterexample coordinates
//!   use exact femtoseconds, serialized as `{"fs": 5000000}`.
//! - `plot` restricts an assertion to one rawfile plot by index, or to every
//!   plot with that `Plotname:`.
//!
//! # The report
//!
//! A report counts traces and checks, then lists one record per failure and
//! per error, ordered by trace path, plot index and assertion order. A failure
//! carries the violating coordinate, the bound and the measure, and a slice of
//! the signal's samples around it. Three limits bound the output while the
//! counts stay exact: `max_events` samples per slice, `max_counterexamples`
//! per failing check, and `max_records` in the whole report. `truncated` says
//! what was cut. For the manifest above, a corner whose output peaks too high
//! reports:
//!
//! ```json
//! {"pass":false,"total_traces":1,"total_assertions":1,"passed":0,"failed":1,"errored":0,"total_records":1,"truncated":false,"records":[
//!   {"status":"failed","trace_path":"corners/tt.raw","plot_index":0,"assertion":"vout_max","signal":"v(out)",
//!    "reason":"above_max","at":1.5e-6,"expected":1.05,"actual":1.2,
//!    "window":{"start":1.4e-6,"end":1.6e-6},
//!    "samples":[{"at":1.4e-6,"signal":"v(out)","value":1.1},{"at":1.5e-6,"signal":"v(out)","value":1.2}],
//!    "truncated":false}]}
//! ```
//!
//! An assertion that cannot be evaluated is an `errored` record with a
//! `message` instead, and it keeps `pass` false as well. So does a trace that
//! cannot be read or a target that names none; [`Report::unchecked`] says
//! whether the run produced any error record at all, cut or not.
//!
//! ```
//! use wavequery::assert::Manifest;
//! let manifest: Manifest = r#"{
//!     "targets": [{"source": "files", "paths": ["regression/tt.vcd"]}],
//!     "assertions": [{"id": "reset_released", "kind": "equals", "signal": "top.rst_n", "expected": "1", "times": [40]}]
//! }"#.parse()?;
//! assert_eq!(manifest.assertions.len(), 1);
//! assert_eq!(manifest.max_events, 16);
//! # Ok::<(), wavequery::assert::ManifestError>(())
//! ```

use crate::ac::{self, LoopGain, Reason};
use crate::analog::{self, Exact, TimeBound, Waveform};
pub use crate::analog::{Combine, Edge};
use crate::diff::{
    self, diff_raw_plots_with_values, diff_vcd, AnalogDiffOptions, DiffError, VcdDiffOptions,
    VcdMismatchKind,
};
use crate::fst::parse_fst;
use crate::model::{self, Declaration, Logic, Number, SignalId, Value};
use crate::sample::{clock_edges, effective_changes};
use crate::spice_raw::{Complex, Plot, RawFile, Signal, SignalLookupError};
use crate::vcd::parse_vcd;
use num_rational::BigRational;
use num_traits::ToPrimitive;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

mod activity;
mod sampled;
mod timing;

/// The default [`Manifest::max_events`].
pub const DEFAULT_MAX_EVENTS: usize = 16;
/// The default [`Manifest::max_counterexamples`].
pub const DEFAULT_MAX_COUNTEREXAMPLES: usize = 16;
/// The default [`Manifest::max_records`].
pub const DEFAULT_MAX_RECORDS: usize = 1000;

fn default_max_events() -> usize {
    DEFAULT_MAX_EVENTS
}

fn default_max_counterexamples() -> usize {
    DEFAULT_MAX_COUNTEREXAMPLES
}

fn default_max_records() -> usize {
    DEFAULT_MAX_RECORDS
}

/// The traces to check and the assertions to check them with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Where the traces come from. A trace several targets name is checked
    /// once.
    pub targets: Vec<Target>,
    /// The checks in the order a report lists them for each trace.
    pub assertions: Vec<Assertion>,
    /// The most samples one counterexample slice retains. At least 1.
    #[serde(default = "default_max_events")]
    pub max_events: usize,
    /// The most counterexamples one failing check retains on one trace. At
    /// least 1.
    #[serde(default = "default_max_counterexamples")]
    pub max_counterexamples: usize,
    /// The most failure and error records one report retains. At least 1.
    #[serde(default = "default_max_records")]
    pub max_records: usize,
}

/// Where the traces of a manifest come from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    /// The listed trace files.
    Files {
        /// A path each. A relative path is taken from the working directory,
        /// or from the base directory [`Manifest::run_in`] names.
        paths: Vec<PathBuf>,
    },
    /// Every trace file directly inside a directory. Subdirectories are not
    /// entered.
    Directory {
        /// The directory. Relative paths resolve as a [`Target::Files`] path
        /// does.
        path: PathBuf,
        /// The file extensions to sweep, each without a dot and matched
        /// without case. `vcd`, `fst` and `raw` when absent.
        #[serde(default)]
        extensions: Option<Vec<String>>,
    },
}

/// One named check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Assertion {
    /// What names the check in a report. Unique within a manifest.
    pub id: String,
    /// The rawfile plots the check applies to; every plot, and a VCD trace,
    /// when absent.
    #[serde(default)]
    pub plot: Option<PlotSelector>,
    /// What to check.
    #[serde(flatten)]
    pub check: Check,
}

/// The rawfile plots an [`Assertion`] applies to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlotSelector {
    /// The plot at this index, in file order.
    Index(usize),
    /// Every plot whose `Plotname:` is this name.
    Name(String),
}

/// Which result of an integration is held to the assertion's limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegralQuantity {
    /// Signed area over the window.
    #[default]
    Integral,
    /// Time average, or the instantaneous value in a point window.
    Average,
}

/// What one assertion checks. Digital checks, `margin` and `activity` need a
/// VCD or FST trace, analog checks a real rawfile plot, and `integral`, `period`,
/// `eye`, `slew` and `diff` read both.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    /// A signal equals `expected` at each sample time: every listed tick, or
    /// the tick of each edge of a clock inside the window. The value is the
    /// one in effect after every change at that tick. Clock edges are changes
    /// between the final values at successive ticks.
    Equals {
        /// The signal, by its VCD path.
        signal: String,
        /// A four-state literal, such as `0`, `1` or `01xz`.
        expected: String,
        /// The ticks to sample at. Exactly one of `times` and `clock`.
        #[serde(default)]
        times: Option<Vec<u64>>,
        /// A one-bit signal whose edges give the sample times. Exactly one of
        /// `times` and `clock`.
        #[serde(default)]
        clock: Option<String>,
        /// The clock edges to sample at. Rising when absent. Requires `clock`.
        #[serde(default)]
        edge: Option<Edge>,
        /// The first tick of the clock window. Defaults to zero. Requires `clock`.
        #[serde(default)]
        start: Option<u64>,
        /// The last tick of the clock window. Defaults to the last timestamp.
        /// Requires `clock`.
        #[serde(default)]
        end: Option<u64>,
    },
    /// A signal holds no `x` or `z` bit, and is never without a value, over
    /// the closed window. At each tick, only its final write takes effect.
    #[serde(rename = "no_x_z")]
    NoXz {
        /// The signal, by its VCD path.
        signal: String,
        /// The first tick of the window. Zero when absent.
        #[serde(default)]
        start: Option<u64>,
        /// The last tick of the window. The last timestamp when absent.
        #[serde(default)]
        end: Option<u64>,
    },
    /// A signal stays above `min` and below `max` over the window, its
    /// interpolated edges included. At least one bound is named.
    Bounds {
        /// The rawfile variable, for example `v(out)`.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The least allowed value.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed value.
        #[serde(default)]
        max: Option<f64>,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// A signal departs from `target` by no more than `max` beyond the band
    /// of `± tolerance` around it, on either side, over the window.
    Overshoot {
        /// The rawfile variable.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The level the signal settles at.
        target: f64,
        /// The half-width of the band around `target` that is in range.
        #[serde(default)]
        tolerance: f64,
        /// The greatest allowed departure beyond the band.
        max: f64,
        /// The first coordinate of the window. The first sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// A signal stays within `tolerance` of `target` until the end of the
    /// window, from a time no later than `max_settle_time` after `start`.
    Settling {
        /// The rawfile variable.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The level the signal settles at.
        target: f64,
        /// The half-width of the band around `target`.
        tolerance: f64,
        /// The latest allowed settling time, measured from `start`.
        max_settle_time: f64,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// A signal crosses `threshold` a number of times inside the window that
    /// lies between `min_count` and `max_count`. At least one is named.
    Crossings {
        /// The rawfile variable.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The level crossed, interpolated on the segment where it happens.
        threshold: f64,
        /// The crossings to count. Both directions when absent.
        #[serde(default)]
        edge: Option<Edge>,
        /// Crossings within this deadband around `threshold` are ignored.
        #[serde(default)]
        hysteresis: f64,
        /// The least allowed number of crossings.
        #[serde(default)]
        min_count: Option<usize>,
        /// The greatest allowed number of crossings.
        #[serde(default)]
        max_count: Option<usize>,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// Each crossing of one signal inside the window is followed by a
    /// crossing of another, inside the window, and the time between lies
    /// between `min` and `max`. At least one bound is named.
    Delay {
        /// The rawfile variable that triggers.
        from: String,
        /// The second variable of the trigger pair; see `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_with: Option<String>,
        /// How `from_with` is combined with `from`; see `combine`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_combine: Option<Combine>,
        /// The level the trigger crosses.
        from_threshold: f64,
        /// The trigger crossings to take. Rising when absent.
        #[serde(default)]
        from_edge: Option<Edge>,
        /// The rawfile variable that answers.
        to: String,
        /// The second variable of the response pair; see `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_with: Option<String>,
        /// How `to_with` is combined with `to`; see `combine`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_combine: Option<Combine>,
        /// The level the response crosses.
        to_threshold: f64,
        /// The response crossings to take. Rising when absent.
        #[serde(default)]
        to_edge: Option<Edge>,
        /// The least allowed delay.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed delay.
        #[serde(default)]
        max: Option<f64>,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// The time-weighted mean of a signal over the window lies between `min`
    /// and `max`. At least one bound is named.
    Mean {
        /// The rawfile variable.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The least allowed mean.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed mean.
        #[serde(default)]
        max: Option<f64>,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// The signed integral or average of a real signal or product lies
    /// between the inclusive limits. At least one limit is required.
    Integral {
        /// First signal of the integrand.
        signal: String,
        /// Optional second factor.
        times: Option<String>,
        /// Negate the first signal before integration.
        #[serde(default)]
        negate: bool,
        /// Check the integral by default, or the average.
        #[serde(default)]
        quantity: IntegralQuantity,
        /// Least allowed value.
        min: Option<f64>,
        /// Greatest allowed value.
        max: Option<f64>,
        /// First coordinate, defaulting to the start of the sampled overlap.
        start: Option<f64>,
        /// Last coordinate, defaulting to the end of the sampled overlap.
        end: Option<f64>,
    },
    /// The gain of a frequency response in dB at `at` Hz, the lowest
    /// sampled frequency when absent, lies between `min` and `max`. At least
    /// one bound is named.
    Gain {
        /// The rawfile variable, for example `v(out)`.
        signal: String,
        /// The rawfile variable the signal is divided by; the signal is
        /// taken alone when absent.
        #[serde(default)]
        reference: Option<String>,
        /// The frequency of the gain in Hz.
        #[serde(default)]
        at: Option<f64>,
        /// The least allowed gain in dB.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed gain in dB.
        #[serde(default)]
        max: Option<f64>,
    },
    /// The bandwidth of a frequency response, the width in Hz between the
    /// half-power edges around the peak of the sweep, lies between `min` and
    /// `max`. At least one bound is named.
    Bandwidth {
        /// The rawfile variable.
        signal: String,
        /// The rawfile variable the signal is divided by; the signal is
        /// taken alone when absent.
        #[serde(default)]
        reference: Option<String>,
        /// The least allowed bandwidth in Hz.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed bandwidth in Hz.
        #[serde(default)]
        max: Option<f64>,
    },
    /// The phase margin of a loop gain in degrees, at its first unity-gain
    /// crossing, lies between `min` and `max`. At least one bound is named.
    PhaseMargin {
        /// The rawfile variable, the response of the loop.
        signal: String,
        /// The rawfile variable the signal is divided by, the stimulus of
        /// the loop; the signal is taken alone when absent.
        #[serde(default)]
        reference: Option<String>,
        /// The sign convention of the loop gain. `inverted` when absent.
        #[serde(default)]
        loop_gain: Option<LoopGain>,
        /// The least allowed phase margin in degrees.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed phase margin in degrees.
        #[serde(default)]
        max: Option<f64>,
    },
    /// The gain margin of a loop gain in dB, at its first phase crossover
    /// where the phase reaches the critical axis, lies between `min` and
    /// `max`. At least one bound is named.
    GainMargin {
        /// The rawfile variable, the response of the loop.
        signal: String,
        /// The rawfile variable the signal is divided by, the stimulus of
        /// the loop; the signal is taken alone when absent.
        #[serde(default)]
        reference: Option<String>,
        /// The sign convention of the loop gain. `inverted` when absent.
        #[serde(default)]
        loop_gain: Option<LoopGain>,
        /// The least allowed gain margin in dB.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed gain margin in dB.
        #[serde(default)]
        max: Option<f64>,
    },
    /// The unity-gain frequency of a loop gain in Hz, at its first crossing
    /// of 0 dB, lies between `min` and `max`. At least one bound is named.
    UnityFrequency {
        /// The rawfile variable, the response of the loop.
        signal: String,
        /// The rawfile variable the signal is divided by, the stimulus of
        /// the loop; the signal is taken alone when absent.
        #[serde(default)]
        reference: Option<String>,
        /// The sign convention of the loop gain, accepted as `phase_margin`
        /// takes it: the crossing does not depend on it. `inverted` when
        /// absent.
        #[serde(default)]
        loop_gain: Option<LoopGain>,
        /// The least allowed unity-gain frequency in Hz.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed unity-gain frequency in Hz.
        #[serde(default)]
        max: Option<f64>,
    },
    /// The time-weighted root mean square of a signal over the window lies
    /// between `min` and `max`. At least one bound is named.
    Rms {
        /// The rawfile variable.
        signal: String,
        /// The second variable of a pair, combined with `signal` as `combine`
        /// says: their difference, or their mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The least allowed value.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed value.
        #[serde(default)]
        max: Option<f64>,
        /// The first coordinate of the window, on the plot's scale. The first
        /// sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
    },
    /// The folded serial eye of real data on an exact unit interval.
    Eye {
        signal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        ui: f64,
        /// Sampling phase after the bit boundary. Defaults to the best phase.
        phase: Option<f64>,
        /// Optional clock whose first rising edge anchors the boundary grid.
        clock: Option<String>,
        min_height: Option<f64>,
        min_width: Option<f64>,
    },
    /// The periods of a one-bit or real signal of a VCD or an FST trace, or
    /// of a real variable of a transient plot, measured as `wq period`
    /// measures them. At least one bound, or `min_periods`, is named.
    Period {
        /// The signal or variable.
        signal: String,
        /// The second real signal of a pair; see `combine`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The level whose crossings are the edges of a real signal. Not for
        /// a one-bit signal.
        #[serde(default)]
        threshold: Option<f64>,
        /// The deadband around `threshold`. Not for a one-bit signal.
        #[serde(default)]
        hysteresis: Option<f64>,
        /// The edge that delimits periods, `rising` (the default) or
        /// `falling`.
        #[serde(default)]
        edge: Option<Edge>,
        /// The first coordinate of the window: a whole tick for a one-bit
        /// signal. The first sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
        /// The least allowed length of every period.
        #[serde(default)]
        min_period: Option<f64>,
        /// The greatest allowed length of every period.
        #[serde(default)]
        max_period: Option<f64>,
        /// The least allowed frequency in Hz, of the mean period.
        #[serde(default)]
        min_freq_hz: Option<f64>,
        /// The greatest allowed frequency in Hz, of the mean period.
        #[serde(default)]
        max_freq_hz: Option<f64>,
        /// The least allowed duty cycle, high time over all paired periods.
        #[serde(default)]
        min_duty_cycle: Option<f64>,
        /// The greatest allowed duty cycle.
        #[serde(default)]
        max_duty_cycle: Option<f64>,
        /// The greatest allowed population standard deviation of the period.
        #[serde(default)]
        max_jitter_stddev: Option<f64>,
        /// The greatest allowed change between two adjacent periods.
        #[serde(default)]
        max_cycle_to_cycle_jitter: Option<f64>,
        /// The least allowed number of periods; one when absent.
        #[serde(default)]
        min_periods: Option<u64>,
    },
    /// Every complete transition of a real signal inside the window takes a
    /// time between `min` and `max`. At least one of `min`, `max` and
    /// `min_count` is named.
    Slew {
        /// The signal or variable.
        signal: String,
        /// The second real signal of a pair; see `combine`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<String>,
        /// How `with` is combined with `signal`: `difference` (the default)
        /// or `mean`. Needs `with`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        combine: Option<Combine>,
        /// The transitions to check; `either` when absent.
        #[serde(default)]
        edge: Option<Edge>,
        /// The low level, with `high`; the window ends when both are absent.
        #[serde(default)]
        low: Option<f64>,
        /// The high level, with `low`.
        #[serde(default)]
        high: Option<f64>,
        /// Where the low threshold lies between the levels; 0.1 when absent.
        #[serde(default)]
        low_fraction: Option<f64>,
        /// Where the high threshold lies between the levels; 0.9 when absent.
        #[serde(default)]
        high_fraction: Option<f64>,
        /// The first coordinate of the window. The first sample when absent.
        #[serde(default)]
        start: Option<f64>,
        /// The last coordinate of the window. The last sample when absent.
        #[serde(default)]
        end: Option<f64>,
        /// The least allowed transition time.
        #[serde(default)]
        min: Option<f64>,
        /// The greatest allowed transition time.
        #[serde(default)]
        max: Option<f64>,
        /// The least allowed number of transitions; one when absent.
        #[serde(default)]
        min_count: Option<usize>,
    },
    /// The data of a VCD or an FST trace keeps its setup and hold time at
    /// every clean clock edge, measured as `wq margin` measures them. At
    /// least one of `min_setup` and `min_hold` is named.
    Margin {
        /// The data signal.
        signal: String,
        /// The one-bit clock.
        clock: String,
        /// The clock edges to check; `rising` when absent.
        #[serde(default)]
        edge: Option<Edge>,
        /// The first tick of the window. Zero when absent.
        #[serde(default)]
        start: Option<u64>,
        /// The last tick of the window. The last timestamp when absent.
        #[serde(default)]
        end: Option<u64>,
        /// The least allowed setup time in ticks.
        #[serde(default)]
        min_setup: Option<u64>,
        /// The least allowed hold time in ticks.
        #[serde(default)]
        min_hold: Option<u64>,
    },
    /// The switching activity of a logic signal of a VCD or an FST trace,
    /// scalar or vector, over the closed window `[start, end]`, as
    /// [`crate::activity::summarize`] and `wq activity` measure it. At least
    /// one bound is named, and a value equal to its bound holds. A `real`
    /// variable, an `event`, a variable-length string, a skipped variable,
    /// or a signal wider than 65,536 bits cannot be checked. A window that is reversed or ends past
    /// the last timestamp is an error of the check, not of the manifest.
    ///
    /// Bounds of the signal are reported first, in the order below, then
    /// those of each bit from the least significant, as `bit` numbers it.
    /// The reasons are `too_few_changes`, `too_many_changes`,
    /// `too_many_zero_width`, `too_few_toggles`, `too_many_toggles`,
    /// `too_few_distinct_values`, `too_few_bit_rises`, `too_few_bit_falls`,
    /// `x_dwell_too_long` and `z_dwell_too_long`.
    Activity {
        /// The signal, by its VCD path.
        signal: String,
        /// The first tick of the window. Zero when absent.
        #[serde(default)]
        start: Option<u64>,
        /// The last tick of the window. The last timestamp when absent.
        #[serde(default)]
        end: Option<u64>,
        /// The least allowed number of value changes.
        #[serde(default)]
        min_changes: Option<u64>,
        /// The greatest allowed number of value changes.
        #[serde(default)]
        max_changes: Option<u64>,
        /// The greatest allowed number of zero-width changes: values another
        /// change at the same tick replaced. A pulse one tick or more wide
        /// is not one.
        #[serde(default)]
        max_zero_width: Option<u64>,
        /// The least allowed rising plus falling edges over every bit.
        #[serde(default)]
        min_known_toggles: Option<u64>,
        /// The greatest allowed rising plus falling edges over every bit.
        #[serde(default)]
        max_known_toggles: Option<u64>,
        /// The least allowed number of distinct values observed.
        #[serde(default)]
        min_distinct_values: Option<u64>,
        /// The least allowed changes from `0` to `1` of every bit.
        #[serde(default)]
        min_bit_rising: Option<u64>,
        /// The least allowed changes from `1` to `0` of every bit.
        #[serde(default)]
        min_bit_falling: Option<u64>,
        /// The most ticks any bit may spend at `x`, the time before its
        /// first value included.
        #[serde(default)]
        max_x_dwell: Option<u64>,
        /// The most ticks any bit may spend at `z`.
        #[serde(default)]
        max_z_dwell: Option<u64>,
    },
    /// A trace agrees with a reference file within the tolerances.
    Diff {
        /// The reference trace. A relative path resolves as a [`Target::Files`]
        /// path does.
        reference: PathBuf,
        /// The signals to compare: VCD paths, or rawfile variables. Each
        /// selected name is compared once. Every signal, or every variable
        /// beyond the scale, when absent.
        #[serde(default)]
        signals: Option<Vec<String>>,
        /// Disagreements of a VCD trace no longer than this are ignored.
        /// VCD traces only.
        #[serde(default)]
        time_tol_fs: Option<u64>,
        /// The allowed absolute difference of a real value.
        #[serde(default)]
        abs_tol: f64,
        /// The allowed difference relative to the larger of the two values.
        #[serde(default)]
        rel_tol: f64,
    },
}

impl Check {
    fn name(&self) -> &'static str {
        match self {
            Self::Equals { .. } => "equals",
            Self::NoXz { .. } => "no_x_z",
            Self::Bounds { .. } => "bounds",
            Self::Overshoot { .. } => "overshoot",
            Self::Settling { .. } => "settling",
            Self::Crossings { .. } => "crossings",
            Self::Delay { .. } => "delay",
            Self::Mean { .. } => "mean",
            Self::Rms { .. } => "rms",
            Self::Integral { .. } => "integral",
            Self::Gain { .. } => "gain",
            Self::Bandwidth { .. } => "bandwidth",
            Self::PhaseMargin { .. } => "phase_margin",
            Self::GainMargin { .. } => "gain_margin",
            Self::UnityFrequency { .. } => "unity_frequency",
            Self::Diff { .. } => "diff",
            Self::Period { .. } => "period",
            Self::Eye { .. } => "eye",
            Self::Slew { .. } => "slew",
            Self::Margin { .. } => "margin",
            Self::Activity { .. } => "activity",
        }
    }

    /// Whether the check measures a frequency response.
    fn is_frequency(&self) -> bool {
        matches!(
            self,
            Self::Gain { .. }
                | Self::Bandwidth { .. }
                | Self::PhaseMargin { .. }
                | Self::GainMargin { .. }
                | Self::UnityFrequency { .. }
        )
    }

    /// The signal an analog check measures, its pair, and its window.
    fn analog_subject(&self) -> Option<(Subject<'_>, Option<f64>, Option<f64>)> {
        let (subject, start, end) = match self {
            Self::Bounds {
                signal,
                with,
                combine,
                start,
                end,
                ..
            }
            | Self::Overshoot {
                signal,
                with,
                combine,
                start,
                end,
                ..
            }
            | Self::Settling {
                signal,
                with,
                combine,
                start,
                end,
                ..
            }
            | Self::Crossings {
                signal,
                with,
                combine,
                start,
                end,
                ..
            }
            | Self::Mean {
                signal,
                with,
                combine,
                start,
                end,
                ..
            }
            | Self::Rms {
                signal,
                with,
                combine,
                start,
                end,
                ..
            } => (Subject::new(signal, with, combine), start, end),
            Self::Delay {
                from: signal,
                from_with: with,
                from_combine: combine,
                start,
                end,
                ..
            } => (Subject::new(signal, with, combine), start, end),
            Self::Integral { .. }
            | Self::Equals { .. }
            | Self::NoXz { .. }
            | Self::Gain { .. }
            | Self::Bandwidth { .. }
            | Self::PhaseMargin { .. }
            | Self::GainMargin { .. }
            | Self::UnityFrequency { .. }
            | Self::Period { .. }
            | Self::Eye { .. }
            | Self::Slew { .. }
            | Self::Margin { .. }
            | Self::Activity { .. }
            | Self::Diff { .. } => return None,
        };
        Some((subject, *start, *end))
    }

    /// The response a `delay` check measures, with its pair.
    fn analog_response(&self) -> Option<Subject<'_>> {
        let Self::Delay {
            to: signal,
            to_with: with,
            to_combine: combine,
            ..
        } = self
        else {
            return None;
        };
        Some(Subject::new(signal, with, combine))
    }

    /// The first signal the check names.
    fn signal(&self) -> Option<&str> {
        match self {
            Self::Equals { signal, .. }
            | Self::NoXz { signal, .. }
            | Self::Bounds { signal, .. }
            | Self::Overshoot { signal, .. }
            | Self::Settling { signal, .. }
            | Self::Crossings { signal, .. }
            | Self::Mean { signal, .. }
            | Self::Integral { signal, .. }
            | Self::Rms { signal, .. }
            | Self::Gain { signal, .. }
            | Self::Bandwidth { signal, .. }
            | Self::PhaseMargin { signal, .. }
            | Self::GainMargin { signal, .. }
            | Self::UnityFrequency { signal, .. }
            | Self::Period { signal, .. }
            | Self::Eye { signal, .. }
            | Self::Slew { signal, .. }
            | Self::Margin { signal, .. }
            | Self::Activity { signal, .. } => Some(signal),
            Self::Delay { from, .. } => Some(from),
            Self::Diff { .. } => None,
        }
    }
}

/// Why a manifest cannot be used.
#[derive(Debug)]
pub enum ManifestError {
    /// The manifest is not well-formed JSON or does not match the schema.
    Json(serde_json::Error),
    /// The manifest matches the schema but a value makes no sense.
    Invalid(String),
    /// The manifest file could not be read.
    Io(std::io::Error),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(f, "invalid manifest: {error}"),
            Self::Invalid(message) => write!(f, "invalid manifest: {message}"),
            Self::Io(error) => write!(f, "cannot read manifest: {error}"),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

impl FromStr for Manifest {
    type Err = ManifestError;

    fn from_str(json: &str) -> Result<Self, Self::Err> {
        Self::from_json(json)
    }
}

fn invalid(message: impl fmt::Display) -> ManifestError {
    ManifestError::Invalid(message.to_string())
}

/// Two optional bounds of which at least one is named and which do not cross.
fn bounds<T: PartialOrd + fmt::Display>(
    id: &str,
    low: Option<T>,
    high: Option<T>,
    low_name: &str,
    high_name: &str,
) -> Result<(), ManifestError> {
    match (low, high) {
        (None, None) => Err(invalid(format!(
            "assertion `{id}` names at least one of `{low_name}` and `{high_name}`"
        ))),
        (Some(low), Some(high)) if low > high => Err(invalid(format!(
            "assertion `{id}`: `{low_name}` {low} is above `{high_name}` {high}"
        ))),
        _ => Ok(()),
    }
}

fn ordered<T: PartialOrd + fmt::Display>(
    id: &str,
    start: Option<T>,
    end: Option<T>,
) -> Result<(), ManifestError> {
    match (start, end) {
        (Some(start), Some(end)) if start > end => Err(invalid(format!(
            "assertion `{id}`: `start` {start} is after `end` {end}"
        ))),
        _ => Ok(()),
    }
}

fn nonnegative(id: &str, name: &str, value: f64) -> Result<(), ManifestError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(invalid(format!(
            "assertion `{id}`: `{name}` must be finite and nonnegative, not {value}"
        )))
    }
}

fn finite(id: &str, name: &str, value: f64) -> Result<(), ManifestError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(invalid(format!(
            "assertion `{id}`: `{name}` must be a finite number"
        )))
    }
}

fn analog_window(id: &str, start: Option<f64>, end: Option<f64>) -> Result<(), ManifestError> {
    for (name, value) in [("start", start), ("end", end)] {
        if let Some(value) = value {
            finite(id, name, value)?;
        }
    }
    ordered(id, start, end)
}

fn value_bounds(id: &str, min: Option<f64>, max: Option<f64>) -> Result<(), ManifestError> {
    for (name, value) in [("min", min), ("max", max)] {
        if let Some(value) = value {
            finite(id, name, value)?;
        }
    }
    bounds(id, min, max, "min", "max")
}

impl Manifest {
    /// Parses and validates a manifest held in `json`.
    pub fn from_json(json: &str) -> Result<Self, ManifestError> {
        let manifest: Self = serde_json::from_str(json).map_err(ManifestError::Json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Reads, parses and validates the manifest file at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ManifestError> {
        let text = std::fs::read_to_string(path).map_err(ManifestError::Io)?;
        Self::from_json(&text)
    }

    /// Checks what the schema cannot express: that ids are unique, that a
    /// window starts before it ends, that a check names what it needs and
    /// that every number can be measured.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.targets.is_empty() {
            return Err(invalid("a manifest names at least one target"));
        }
        if self.assertions.is_empty() {
            return Err(invalid("a manifest holds at least one assertion"));
        }
        for (name, value) in [
            ("max_events", self.max_events),
            ("max_counterexamples", self.max_counterexamples),
            ("max_records", self.max_records),
        ] {
            if value == 0 {
                return Err(invalid(format!("{name} is at least 1")));
            }
        }
        for target in &self.targets {
            match target {
                Target::Files { paths } if paths.is_empty() => {
                    return Err(invalid("a files target lists at least one path"));
                }
                Target::Directory {
                    extensions: Some(extensions),
                    ..
                } if extensions.is_empty() => {
                    return Err(invalid("extensions lists at least one extension"));
                }
                _ => {}
            }
        }
        let mut ids = BTreeSet::new();
        for assertion in &self.assertions {
            let id = assertion.id.as_str();
            if id.is_empty() {
                return Err(invalid("an assertion id is not empty"));
            }
            if !ids.insert(id) {
                return Err(invalid(format!("assertion id `{id}` is declared twice")));
            }
            self.validate_check(id, &assertion.check)?;
        }
        Ok(())
    }

    fn validate_check(&self, id: &str, check: &Check) -> Result<(), ManifestError> {
        match check {
            Check::Equals {
                expected,
                times,
                clock,
                edge,
                start,
                end,
                ..
            } => {
                if expected.is_empty() || !expected.bytes().all(|b| b"01xXzZ".contains(&b)) {
                    return Err(invalid(format!(
                        "assertion `{id}`: `expected` {expected:?} is not a four-state literal of `0`, `1`, `x` and `z` digits"
                    )));
                }
                match (times, clock) {
                    (Some(_), None) if edge.is_some() || start.is_some() || end.is_some() => {
                        return Err(invalid(format!(
                            "assertion `{id}`: `edge`, `start` and `end` require `clock` and cannot be used with `times`"
                        )));
                    }
                    (Some(times), None) if !times.is_empty() => {}
                    (None, Some(_)) => {}
                    (Some(_), None) => {
                        return Err(invalid(format!(
                            "assertion `{id}`: `times` lists at least one tick"
                        )));
                    }
                    _ => {
                        return Err(invalid(format!(
                            "assertion `{id}`: `equals` names exactly one of `times` and `clock`"
                        )));
                    }
                }
                ordered(id, *start, *end)
            }
            Check::NoXz { start, end, .. } => ordered(id, *start, *end),
            Check::Integral {
                times: Some(name), ..
            } if name.is_empty() => {
                Err(invalid(format!("assertion `{id}`: `times` names a signal")))
            }
            Check::Integral {
                min,
                max,
                start,
                end,
                ..
            }
            | Check::Bounds {
                min,
                max,
                start,
                end,
                ..
            }
            | Check::Mean {
                min,
                max,
                start,
                end,
                ..
            }
            | Check::Rms {
                min,
                max,
                start,
                end,
                ..
            } => {
                value_bounds(id, *min, *max)?;
                analog_window(id, *start, *end)
            }
            Check::Overshoot {
                target,
                tolerance,
                max,
                start,
                end,
                ..
            } => {
                finite(id, "target", *target)?;
                nonnegative(id, "tolerance", *tolerance)?;
                nonnegative(id, "max", *max)?;
                analog_window(id, *start, *end)
            }
            Check::Settling {
                target,
                tolerance,
                max_settle_time,
                start,
                end,
                ..
            } => {
                finite(id, "target", *target)?;
                nonnegative(id, "tolerance", *tolerance)?;
                nonnegative(id, "max_settle_time", *max_settle_time)?;
                analog_window(id, *start, *end)
            }
            Check::Crossings {
                threshold,
                hysteresis,
                min_count,
                max_count,
                start,
                end,
                ..
            } => {
                finite(id, "threshold", *threshold)?;
                nonnegative(id, "hysteresis", *hysteresis)?;
                bounds(id, *min_count, *max_count, "min_count", "max_count")?;
                analog_window(id, *start, *end)
            }
            Check::Delay {
                from_threshold,
                to_threshold,
                min,
                max,
                start,
                end,
                ..
            } => {
                finite(id, "from_threshold", *from_threshold)?;
                finite(id, "to_threshold", *to_threshold)?;
                value_bounds(id, *min, *max)?;
                analog_window(id, *start, *end)
            }
            Check::Gain { at, min, max, .. } => {
                if let Some(at) = *at {
                    finite(id, "at", at)?;
                    if at <= 0.0 {
                        return Err(invalid(format!(
                            "assertion `{id}`: `at` must be above zero, not {at}"
                        )));
                    }
                }
                value_bounds(id, *min, *max)
            }
            Check::Bandwidth { min, max, .. }
            | Check::PhaseMargin { min, max, .. }
            | Check::GainMargin { min, max, .. }
            | Check::UnityFrequency { min, max, .. } => value_bounds(id, *min, *max),
            Check::Eye { .. }
            | Check::Period { .. }
            | Check::Slew { .. }
            | Check::Margin { .. } => timing::validate(id, check),
            Check::Activity { .. } => activity::validate(id, check),
            Check::Diff {
                signals,
                abs_tol,
                rel_tol,
                ..
            } => {
                if signals.as_ref().is_some_and(Vec::is_empty) {
                    return Err(invalid(format!(
                        "assertion `{id}`: `signals` lists at least one signal"
                    )));
                }
                nonnegative(id, "abs_tol", *abs_tol)?;
                nonnegative(id, "rel_tol", *rel_tol)
            }
        }?;
        self.validate_pairs(id, check)
    }

    /// A `combine` says how a `with` is combined, so it needs one.
    fn validate_pairs(&self, id: &str, check: &Check) -> Result<(), ManifestError> {
        let pairs: [(&str, &Option<String>, &Option<Combine>); 2] = match check {
            Check::Bounds { with, combine, .. }
            | Check::Overshoot { with, combine, .. }
            | Check::Settling { with, combine, .. }
            | Check::Crossings { with, combine, .. }
            | Check::Mean { with, combine, .. }
            | Check::Rms { with, combine, .. }
            | Check::Period { with, combine, .. }
            | Check::Eye { with, combine, .. }
            | Check::Slew { with, combine, .. } => [("with", with, combine), ("", &None, &None)],
            Check::Delay {
                from_with,
                from_combine,
                to_with,
                to_combine,
                ..
            } => [
                ("from_with", from_with, from_combine),
                ("to_with", to_with, to_combine),
            ],
            _ => return Ok(()),
        };
        for (name, with, combine) in pairs {
            if name.is_empty() {
                continue;
            }
            if with.as_ref().is_some_and(|name| name.is_empty()) {
                return Err(invalid(format!(
                    "assertion `{id}`: `{name}` names a variable"
                )));
            }
            if combine.is_some() && with.is_none() {
                return Err(invalid(format!(
                    "assertion `{id}`: `{}combine` says how `{name}` is combined with the signal, so it needs `{name}`",
                    name.strip_suffix("with").unwrap_or("")
                )));
            }
        }
        Ok(())
    }

    /// Evaluates every assertion on every trace the targets resolve to, with
    /// the relative paths of the manifest taken from the working directory
    /// ([`Manifest::run_in`] names another directory).
    ///
    /// Validates the manifest before reading any traces. An invalid manifest,
    /// unreadable trace or unevaluable assertion produces an error record and
    /// makes the report fail.
    pub fn run(&self) -> Report {
        self.run_in("")
    }

    /// [`Manifest::run`] with every relative path of the manifest resolved
    /// against `base`: a target path and a `diff` `reference` that are
    /// relative name a file inside `base`, and an absolute one is taken as it
    /// is. A report then spells `trace_path` as the path was resolved.
    pub fn run_in(&self, base: impl AsRef<Path>) -> Report {
        run(self, base.as_ref())
    }
}

/// The outcome of one run: exact counts and the records it retained.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// No record was produced and at least one trace was found.
    pub pass: bool,
    /// A target or diff reference contains nine-value digits mapped to four
    /// states. Omitted from JSON when false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub nine_value: bool,
    /// The traces the targets resolved to, a rawfile counting one per plot.
    /// A trace that could not be read counts.
    pub total_traces: usize,
    /// The checks that ran or were attempted, one per trace and assertion:
    /// `passed + failed + errored`.
    pub total_assertions: usize,
    /// The checks that held.
    pub passed: usize,
    /// The checks that found a counterexample.
    pub failed: usize,
    /// The checks that could not be evaluated.
    pub errored: usize,
    /// Every failure and error the run produced, counted before the record
    /// limit.
    pub total_records: usize,
    /// `total_records` exceeds the number of records retained.
    pub truncated: bool,
    /// The retained failures and errors, ordered by trace path, plot index
    /// and assertion order.
    pub records: Vec<Record>,
    /// The error records the run produced, retained or not.
    #[serde(skip)]
    error_records: usize,
}

impl Report {
    /// The report as one line of JSON in a fixed field order.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// An error record was produced: a check that could not be evaluated, a
    /// trace that could not be read, a directory that could not be swept, an
    /// invalid manifest or targets that name no trace. Exact under
    /// truncation, unlike [`Report::errored`] and the retained records: a
    /// run that is not `pass` either is unchecked or has a failed check.
    pub fn unchecked(&self) -> bool {
        self.error_records > 0
    }
}

/// One failure or one error, on one trace.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Record {
    /// An assertion did not hold.
    Failed(Failure),
    /// An assertion could not be evaluated, or a trace could not be read.
    Errored(Fault),
}

/// The response signal of a `delay` counterexample, written as `to_signal`,
/// `to_with` and `to_combine`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Response {
    /// The response signal.
    pub to_signal: String,
    /// The second signal of the response pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_with: Option<String>,
    /// How the response pair was combined; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_combine: Option<Combine>,
}

/// The operands and result selected by an integral assertion, alongside
/// the first operand in [`Failure::signal`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IntegratedSignal {
    /// Second factor, when requested.
    pub times: Option<String>,
    /// Whether the first operand was negated.
    pub negate: bool,
    /// Which result exceeded its limits.
    pub quantity: IntegralQuantity,
}

/// One counterexample: the coordinate where an assertion did not hold, what it
/// expected and what it measured, and a slice of the signal around it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Failure {
    /// The trace: its target path as the run resolved it.
    pub trace_path: String,
    /// The plot of a rawfile. `None` for a VCD trace.
    pub plot_index: Option<usize>,
    /// The id of the assertion.
    pub assertion: String,
    /// The signal that did not hold.
    pub signal: Option<String>,
    /// The bit whose bound an `activity` check missed, the least significant
    /// being 0; absent for every other failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit: Option<usize>,
    /// The second signal of the pair `signal` was combined with; absent
    /// for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub with: Option<String>,
    /// How the pair was combined, `difference` or `mean`; absent for one
    /// signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combine: Option<Combine>,
    /// The response of a `delay` check that measures a pair on either side;
    /// absent otherwise. `signal`, `with` and `combine` are then those of the
    /// trigger.
    #[serde(flatten)]
    pub response: Option<Box<Response>>,
    /// The integrand and quantity of an integral check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration: Option<Box<IntegratedSignal>>,
    /// What did not hold.
    pub reason: Violation,
    /// The coordinate of the counterexample.
    pub at: Option<Time>,
    /// The bound or the value the signal was held to.
    pub expected: Option<Sample>,
    /// What the signal did.
    pub actual: Option<Sample>,
    /// The closed window the slice samples.
    pub window: Option<Window>,
    /// Waveform samples inside the window, at most `max_events`. An `equals` or
    /// `no_x_z` slice includes a value held at its start. Analog
    /// measurements may include interpolated values at the reported events.
    /// Those event values take priority over surrounding samples.
    pub samples: Vec<Event>,
    /// The window holds samples beyond the slice.
    pub truncated: bool,
}

/// Why an assertion could not be evaluated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fault {
    /// The trace, as [`Failure::trace_path`] spells it. `None` when no trace
    /// is involved.
    pub trace_path: Option<String>,
    /// The plot of a rawfile.
    pub plot_index: Option<usize>,
    /// The id of the assertion. `None` for a manifest or trace-level fault.
    pub assertion: Option<String>,
    /// The signal the fault is about.
    pub signal: Option<String>,
    /// What went wrong.
    pub reason: Problem,
    /// What went wrong, in full.
    pub message: String,
}

/// What did not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Violation {
    /// A sampled value differs from the expected one.
    ValueMismatch,
    /// A signal holds an `x` or `z` bit, or has no value.
    UnknownState,
    /// A measure is below its least allowed value.
    BelowMin,
    /// A measure is above its greatest allowed value.
    AboveMax,
    /// A signal is out of band at the end of the window.
    NeverSettled,
    /// A signal settled later than allowed.
    LateSettle,
    /// Fewer crossings than allowed.
    TooFewCrossings,
    /// More crossings than allowed.
    TooManyCrossings,
    /// A trigger crossing has no response crossing in the window.
    NoResponse,
    /// A trace departs from its reference.
    ReferenceMismatch,
    /// There is no positive vertical opening or no horizontal opening.
    EyeClosed,
    /// The sampled eye height is below its required minimum.
    EyeTooLow,
    /// The common horizontal opening is shorter than required.
    EyeTooNarrow,
    /// Fewer periods than required.
    TooFewPeriods,
    /// A period is shorter than allowed.
    PeriodTooShort,
    /// A period is longer than allowed.
    PeriodTooLong,
    /// The frequency is below its least allowed value.
    FrequencyTooLow,
    /// The frequency is above its greatest allowed value.
    FrequencyTooHigh,
    /// The duty cycle is below its least allowed value.
    DutyCycleTooLow,
    /// The duty cycle is above its greatest allowed value.
    DutyCycleTooHigh,
    /// The standard deviation of the period is above its bound.
    JitterTooHigh,
    /// Two adjacent periods differ by more than allowed.
    CycleToCycleJitterTooHigh,
    /// Fewer complete transitions than required.
    TooFewTransitions,
    /// The data is not known at a clock edge.
    UnknownAtEdge,
    /// The data changed too close before a clock edge.
    SetupViolation,
    /// The data changed too close after a clock edge.
    HoldViolation,
    /// The trace ends before the required hold time of a clock edge is over,
    /// with no data change seen.
    HoldUnobserved,
    /// Fewer value changes than required.
    TooFewChanges,
    /// More value changes than allowed.
    TooManyChanges,
    /// More zero-width changes than allowed.
    TooManyZeroWidth,
    /// Fewer rising and falling edges than required.
    TooFewToggles,
    /// More rising and falling edges than allowed.
    TooManyToggles,
    /// Fewer distinct values than required.
    TooFewDistinctValues,
    /// A bit rose fewer times than required.
    TooFewBitRises,
    /// A bit fell fewer times than required.
    TooFewBitFalls,
    /// A bit was `x` for longer than allowed.
    XDwellTooLong,
    /// A bit was `z` for longer than allowed.
    ZDwellTooLong,
}

/// What went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The supplied manifest failed validation before any trace was read.
    InvalidManifest,
    /// A file or directory could not be read.
    CannotRead,
    /// A trace opens like neither format.
    UnknownFormat,
    /// A reader rejects the trace.
    InvalidTrace,
    /// No signal or variable has that name.
    UnknownSignal,
    /// Several signals have that name.
    AmbiguousSignal,
    /// The check does not apply to this signal or trace.
    Unsupported,
    /// A measurement the check needs is not in the sweep: a frequency
    /// outside it, a half-power edge outside it, or no crossing of a level.
    Unavailable,
    /// A measurement needs a real plot, and this plot is complex.
    ComplexSignal,
    /// A rawfile has no such plot.
    UnknownPlot,
    /// A window does not lie inside what the trace holds.
    InvalidWindow,
    /// The samples are not a function of their scale.
    InvalidWaveform,
    /// A level or a width cannot be measured.
    InvalidMeasurement,
    /// Two traces cannot be compared.
    DiffError,
    /// A check found nothing to sample.
    NoSamples,
    /// The targets name no trace.
    NoTraces,
}

/// A coordinate on a VCD timeline or a rawfile's scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Time {
    /// A tick count of a VCD trace.
    Tick(u64),
    /// Physical time in a comparison of VCD traces with different tick sizes.
    /// Serialized as an object with a single integer field, `fs`.
    Femtoseconds(u128),
    /// A coordinate on the scale of a rawfile plot.
    Real(f64),
}

impl Time {
    fn real(self) -> f64 {
        match self {
            Self::Tick(tick) => tick as f64,
            Self::Femtoseconds(fs) => fs as f64,
            Self::Real(at) => at,
        }
    }
}

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Tick(tick) => serializer.serialize_u64(tick),
            Self::Femtoseconds(fs) => serializer.serialize_newtype_variant("Time", 0, "fs", &fs),
            Self::Real(at) => Number(at).serialize(serializer),
        }
    }
}

/// A closed window on a trace.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Window {
    /// The first coordinate of the window.
    pub start: Time,
    /// The last coordinate of the window.
    pub end: Time,
}

/// A four-state value, FST string, real number, complex sample, or count.
#[derive(Clone, Debug, PartialEq)]
pub enum Sample {
    /// `0`, `1`, `x` and `z` digits, as [`crate::diff`] spells a VCD value.
    Logic(String),
    /// A bounded FST string value.
    String(Box<model::StringValue>),
    /// A real sample, or a real measure.
    Real(f64),
    /// A complex sample.
    Complex(f64, f64),
    /// An integer count, width, or duration in ticks.
    Count(u64),
}

impl Serialize for Sample {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Logic(text) => serializer.serialize_str(text),
            Self::String(value) => value.serialize(serializer),
            Self::Real(value) => Number(*value).serialize(serializer),
            Self::Count(count) => serializer.serialize_u64(*count),
            Self::Complex(re, im) => {
                let mut parts = serializer.serialize_struct("Complex", 2)?;
                parts.serialize_field("re", &Number(*re))?;
                parts.serialize_field("im", &Number(*im))?;
                parts.end()
            }
        }
    }
}

/// One sample of a slice.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    /// Where the sample sits.
    pub at: Time,
    /// The signal it belongs to.
    pub signal: String,
    /// The value of the signal.
    pub value: Sample,
}

fn logic_text(value: &Value) -> Sample {
    match value {
        Value::Scalar(logic) => Sample::Logic(logic.name().to_owned()),
        Value::Vector(bits) => Sample::Logic(bits.to_string()),
        Value::Real(real) => Sample::Real(*real),
        Value::String(value) => Sample::String(Box::new(value.clone())),
    }
}

enum Loaded {
    Vcd(model::Trace),
    Raw(RawFile),
}

fn load(path: &Path) -> Result<Loaded, (Problem, String)> {
    let shown = path.display().to_string();
    let bytes = std::fs::read(path)
        .map_err(|err| (Problem::CannotRead, format!("cannot read `{shown}`: {err}")))?;
    let head = bytes.iter().position(|b| !b.is_ascii_whitespace());
    let rest = &bytes[head.unwrap_or(0)..];
    if rest.starts_with(b"Title:") {
        RawFile::parse(&bytes).map(Loaded::Raw).map_err(|err| {
            (
                Problem::InvalidTrace,
                format!("`{shown}` is not a rawfile: {err}"),
            )
        })
    } else if rest.starts_with(b"$") {
        parse_vcd(&bytes[..]).map(Loaded::Vcd).map_err(|err| {
            (
                Problem::InvalidTrace,
                format!("`{shown}` is not a VCD: {err}"),
            )
        })
    } else if crate::fst::is_fst(&bytes) {
        parse_fst(&bytes).map(Loaded::Vcd).map_err(|err| {
            (
                Problem::InvalidTrace,
                format!("`{shown}` is not an FST file: {err}"),
            )
        })
    } else {
        Err((
            Problem::UnknownFormat,
            format!(
                "`{shown}` opens like neither a VCD (`$`), an FST file nor a rawfile (`Title:`)"
            ),
        ))
    }
}

fn sweep(dir: &Path, extensions: Option<&[String]>) -> std::io::Result<Vec<PathBuf>> {
    let default = ["vcd", "fst", "raw"].map(str::to_owned);
    let wanted: Vec<String> = extensions
        .map(|list| {
            list.iter()
                .map(|ext| ext.trim_start_matches('.').to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_else(|| default.to_vec());
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // A link is taken as it is named: reading it says what it is.
        if !(entry.file_type()?.is_file() || entry.file_type()?.is_symlink()) {
            continue;
        }
        let path = entry.path();
        let extension = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase());
        if extension.is_some_and(|ext| wanted.contains(&ext)) {
            found.push(path);
        }
    }
    found.sort_by(|a, b| {
        a.as_os_str()
            .as_encoded_bytes()
            .cmp(b.as_os_str().as_encoded_bytes())
    });
    Ok(found)
}

// Path equality ignores some spelling differences that affect whether a
// file can be opened (such as a trailing separator on a regular file).
#[derive(Default)]
struct References(BTreeMap<OsString, Result<Loaded, (Problem, String)>>);

impl References {
    fn load(manifest: &Manifest, base: &Path) -> Self {
        let mut references = BTreeMap::new();
        for assertion in &manifest.assertions {
            if let Check::Diff { reference, .. } = &assertion.check {
                references
                    .entry(reference.as_os_str().to_owned())
                    .or_insert_with(|| load(&base.join(reference)));
            }
        }
        Self(references)
    }

    fn get(&self, path: &Path) -> Option<&Result<Loaded, (Problem, String)>> {
        self.0.get(path.as_os_str())
    }

    fn has_nine_value_mapping(&self) -> bool {
        self.0.values().any(|reference| {
            matches!(reference, Ok(Loaded::Vcd(trace)) if trace.has_nine_value_mapping())
        })
    }
}

#[derive(Clone, Copy)]
struct Limits {
    events: usize,
    counterexamples: usize,
}

enum Outcome {
    Pass,
    Failed { kept: Vec<Failure>, omitted: usize },
    Errored(Fault),
}

/// What a run counts before it is turned into a [`Report`].
struct State {
    max_records: usize,
    nine_value: bool,
    total_traces: usize,
    total_assertions: usize,
    passed: usize,
    failed: usize,
    errored: usize,
    total_records: usize,
    records: Vec<Record>,
    error_records: usize,
}

impl State {
    fn limits(&self, manifest: &Manifest) -> Limits {
        Limits {
            events: manifest.max_events,
            counterexamples: manifest
                .max_counterexamples
                .min(self.max_records - self.records.len()),
        }
    }

    fn push(&mut self, record: Record) {
        self.total_records += 1;
        if matches!(record, Record::Errored(_)) {
            self.error_records += 1;
        }
        if self.records.len() < self.max_records {
            self.records.push(record);
        }
    }

    fn record(&mut self, outcome: Outcome) {
        self.total_assertions += 1;
        match outcome {
            Outcome::Pass => self.passed += 1,
            Outcome::Failed { kept, omitted } => {
                self.failed += 1;
                self.total_records += omitted;
                for failure in kept {
                    self.push(Record::Failed(failure));
                }
            }
            Outcome::Errored(fault) => {
                self.errored += 1;
                self.push(Record::Errored(fault));
            }
        }
    }

    fn unreadable(&mut self, path: &str, reason: Problem, message: String, assertions: usize) {
        self.total_traces += 1;
        self.total_assertions += assertions;
        self.errored += assertions;
        self.push(Record::Errored(Fault {
            trace_path: Some(path.to_owned()),
            plot_index: None,
            assertion: None,
            signal: None,
            reason,
            message,
        }));
    }

    fn finish(self) -> Report {
        Report {
            pass: self.total_records == 0 && self.total_traces > 0,
            nine_value: self.nine_value,
            total_traces: self.total_traces,
            total_assertions: self.total_assertions,
            passed: self.passed,
            failed: self.failed,
            errored: self.errored,
            total_records: self.total_records,
            truncated: self.total_records > self.records.len(),
            records: self.records,
            error_records: self.error_records,
        }
    }
}

fn selected(selector: &PlotSelector, raw: &RawFile) -> Vec<bool> {
    raw.plots()
        .iter()
        .enumerate()
        .map(|(index, plot)| match selector {
            PlotSelector::Index(i) => index == *i,
            PlotSelector::Name(name) => plot.plotname() == name,
        })
        .collect()
}

/// What the targets of a manifest resolved to.
enum Found {
    /// A trace file.
    Trace(PathBuf),
    /// A directory that could not be swept, and why.
    Unswept(PathBuf, std::io::Error),
}

impl Found {
    fn path(&self) -> &Path {
        match self {
            Self::Trace(path) | Self::Unswept(path, _) => path,
        }
    }
}

/// Evaluates a manifest, resolving its relative paths against `base`. See
/// [`Manifest::run`].
fn run(manifest: &Manifest, base: &Path) -> Report {
    let mut state = State {
        max_records: manifest.max_records.max(1),
        nine_value: false,
        total_traces: 0,
        total_assertions: 0,
        passed: 0,
        failed: 0,
        errored: 0,
        total_records: 0,
        records: Vec::new(),
        error_records: 0,
    };
    if let Err(error) = manifest.validate() {
        state.push(Record::Errored(Fault {
            trace_path: None,
            plot_index: None,
            assertion: None,
            signal: None,
            reason: Problem::InvalidManifest,
            message: error.to_string(),
        }));
        return state.finish();
    }
    let references = References::load(manifest, base);
    state.nine_value = references.has_nine_value_mapping();
    let mut paths = Vec::new();
    let mut unswept = Vec::new();
    for target in &manifest.targets {
        match target {
            Target::Files { paths: listed } => {
                paths.extend(listed.iter().map(|path| base.join(path)))
            }
            Target::Directory { path, extensions } => {
                let path = base.join(path);
                match sweep(&path, extensions.as_deref()) {
                    Ok(found) => paths.extend(found),
                    Err(err) => unswept.push((path, err)),
                }
            }
        }
    }
    paths.sort_by(|a, b| {
        a.as_os_str()
            .as_encoded_bytes()
            .cmp(b.as_os_str().as_encoded_bytes())
    });
    let mut seen = BTreeSet::new();
    // Keep the sorted display spelling and use the resolved path only as a
    // deduplication key. Unresolvable paths still need a read diagnostic.
    paths.retain(|path| seen.insert(std::fs::canonicalize(path).map_err(|_| path.clone())));
    if paths.is_empty() && unswept.is_empty() {
        state.push(Record::Errored(Fault {
            trace_path: None,
            plot_index: None,
            assertion: None,
            signal: None,
            reason: Problem::NoTraces,
            message: "the targets name no trace: list trace files, or a directory that holds `.vcd`, `.fst` or `.raw` files directly inside it".to_owned(),
        }));
    }
    // A directory that could not be swept is reported where its path falls.
    let mut found: Vec<Found> = paths.into_iter().map(Found::Trace).collect();
    found.extend(
        unswept
            .into_iter()
            .map(|(path, err)| Found::Unswept(path, err)),
    );
    found.sort_by(|a, b| {
        a.path()
            .as_os_str()
            .as_encoded_bytes()
            .cmp(b.path().as_os_str().as_encoded_bytes())
    });
    for entry in &found {
        let path = entry.path();
        if let Found::Unswept(path, err) = entry {
            state.push(Record::Errored(Fault {
                trace_path: Some(path.display().to_string()),
                plot_index: None,
                assertion: None,
                signal: None,
                reason: Problem::CannotRead,
                message: format!("cannot read directory `{}`: {err}", path.display()),
            }));
            continue;
        }
        let name = path.display().to_string();
        match load(path) {
            Err((reason, message)) => {
                state.unreadable(&name, reason, message, manifest.assertions.len())
            }
            Ok(Loaded::Vcd(trace)) => {
                state.nine_value = state.nine_value || trace.has_nine_value_mapping();
                state.total_traces += 1;
                for assertion in &manifest.assertions {
                    state.record(evaluate(
                        assertion,
                        Unit::Vcd {
                            path: &name,
                            trace: &trace,
                        },
                        &references,
                        state.limits(manifest),
                    ));
                }
            }
            Ok(Loaded::Raw(raw)) => {
                state.total_traces += raw.plots().len();
                let selection: Vec<Option<Vec<bool>>> = manifest
                    .assertions
                    .iter()
                    .map(|assertion| assertion.plot.as_ref().map(|s| selected(s, &raw)))
                    .collect();
                for (assertion, mask) in manifest.assertions.iter().zip(&selection) {
                    let none = matches!(mask, Some(mask) if !mask.iter().any(|&on| on));
                    if let (true, Some(selector)) = (none, &assertion.plot) {
                        state.record(Outcome::Errored(unknown_plot(
                            selector,
                            &assertion.id,
                            &name,
                            raw.plots().len(),
                        )));
                    }
                }
                for (index, plot) in raw.plots().iter().enumerate() {
                    for (assertion, mask) in manifest.assertions.iter().zip(&selection) {
                        if matches!(mask, Some(mask) if !mask[index]) {
                            continue;
                        }
                        state.record(evaluate(
                            assertion,
                            Unit::Raw {
                                path: &name,
                                index,
                                plot,
                            },
                            &references,
                            state.limits(manifest),
                        ));
                    }
                }
                record_missing_plots(
                    &mut state,
                    &name,
                    raw.plots().len(),
                    &manifest.assertions,
                    &references,
                );
            }
        }
    }
    state.finish()
}

/// Account for reference plots beyond the end of the candidate. A plot
/// selector restricts comparison to the matching candidate plots.
fn record_missing_plots(
    state: &mut State,
    path: &str,
    candidate_len: usize,
    assertions: &[Assertion],
    references: &References,
) {
    let missing: Vec<_> = assertions
        .iter()
        .filter_map(|assertion| {
            let Check::Diff { reference, .. } = &assertion.check else {
                return None;
            };
            let Ok(Loaded::Raw(raw)) = references.get(reference)? else {
                return None;
            };
            (assertion.plot.is_none() && raw.plots().len() > candidate_len).then_some((
                &assertion.id,
                reference,
                raw.plots().len(),
            ))
        })
        .collect();
    let end = missing
        .iter()
        .map(|(_, _, len)| *len)
        .max()
        .unwrap_or(candidate_len);
    for index in candidate_len..end {
        for &(id, reference, _) in missing.iter().filter(|(_, _, len)| index < *len) {
            state.record(Outcome::Errored(Fault {
                trace_path: Some(path.to_owned()),
                plot_index: Some(index),
                assertion: Some(id.clone()),
                signal: None,
                reason: Problem::UnknownPlot,
                message: format!(
                    "plot {index} of the reference `{}` has no counterpart in `{path}`",
                    reference.display()
                ),
            }));
        }
    }
}

/// The fault for an assertion whose `plot` selector names no plot of the
/// rawfile `name`, which holds `plots` plots.
fn unknown_plot(selector: &PlotSelector, id: &str, name: &str, plots: usize) -> Fault {
    let named = match selector {
        PlotSelector::Index(index) => format!("at index {index}"),
        PlotSelector::Name(name) => format!("named `{name}`"),
    };
    Fault {
        trace_path: Some(name.to_owned()),
        plot_index: None,
        assertion: Some(id.to_owned()),
        signal: None,
        reason: Problem::UnknownPlot,
        message: format!(
            "no plot {named} in `{name}`, which holds {}",
            plural(plots, "plot")
        ),
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[derive(Clone, Copy)]
enum Unit<'a> {
    Vcd {
        path: &'a str,
        trace: &'a model::Trace,
    },
    Raw {
        path: &'a str,
        index: usize,
        plot: &'a Plot,
    },
}

impl Unit<'_> {
    fn frame<'a>(&'a self, assertion: &'a str, limits: Limits) -> Frame<'a> {
        Frame {
            path: match self {
                Self::Vcd { path, .. } | Self::Raw { path, .. } => path,
            },
            plot: match self {
                Self::Vcd { .. } => None,
                Self::Raw { index, .. } => Some(*index),
            },
            assertion,
            limits,
        }
    }
}

/// Where a check runs: one assertion on one trace.
#[derive(Clone, Copy)]
struct Frame<'a> {
    path: &'a str,
    plot: Option<usize>,
    assertion: &'a str,
    limits: Limits,
}

impl Frame<'_> {
    /// The trace for a message: the plot of a rawfile, or a VCD file.
    fn place(&self) -> String {
        match self.plot {
            Some(index) => format!("plot {index} of `{}`", self.path),
            None => format!("`{}`", self.path),
        }
    }

    fn fault(&self, signal: Option<&str>, reason: Problem, message: impl fmt::Display) -> Fault {
        Fault {
            trace_path: Some(self.path.to_owned()),
            plot_index: self.plot,
            assertion: Some(self.assertion.to_owned()),
            signal: signal.map(str::to_owned),
            reason,
            message: message.to_string(),
        }
    }

    /// A counterexample with only its subject filled in.
    fn failure(&self, signal: &str, reason: Violation) -> Failure {
        Failure {
            trace_path: self.path.to_owned(),
            plot_index: self.plot,
            assertion: self.assertion.to_owned(),
            signal: Some(signal.to_owned()),
            bit: None,
            with: None,
            combine: None,
            response: None,
            integration: None,
            reason,
            at: None,
            expected: None,
            actual: None,
            window: None,
            samples: Vec::new(),
            truncated: false,
        }
    }

    fn failures(&self) -> Failures {
        Failures {
            limit: self.limits.counterexamples,
            total: 0,
            kept: Vec::new(),
        }
    }

    fn one_failure(&self, evidence: impl FnOnce() -> Failure) -> Outcome {
        let mut failures = self.failures();
        failures.record(evidence);
        failures.finish()
    }
}

/// Count every violation, but build evidence only for retained records.
struct Failures {
    limit: usize,
    total: usize,
    kept: Vec<Failure>,
}

impl Failures {
    fn record(&mut self, evidence: impl FnOnce() -> Failure) {
        self.total += 1;
        if self.kept.len() < self.limit {
            self.kept.push(evidence());
        }
    }

    fn finish(self) -> Outcome {
        Outcome::from_failures(self.total, self.kept)
    }
}

impl Outcome {
    fn from_failures(total: usize, kept: Vec<Failure>) -> Self {
        if total == 0 {
            Self::Pass
        } else {
            Self::Failed {
                omitted: total - kept.len(),
                kept,
            }
        }
    }
}

/// A check that reached an evaluator it does not belong to.
fn misrouted(frame: &Frame) -> Outcome {
    Outcome::Errored(frame.fault(
        None,
        Problem::Unsupported,
        "the check does not belong to this evaluator",
    ))
}

fn evaluate(
    assertion: &Assertion,
    unit: Unit<'_>,
    references: &References,
    limits: Limits,
) -> Outcome {
    let frame = unit.frame(&assertion.id, limits);
    let check = &assertion.check;
    let four_state = matches!(check, Check::Equals { .. } | Check::NoXz { .. });
    match unit {
        Unit::Vcd { trace, .. } => {
            if assertion.plot.is_some() {
                return Outcome::Errored(frame.fault(
                    None,
                    Problem::Unsupported,
                    format!(
                        "`plot` selects a rawfile plot; `{}` is a VCD trace",
                        frame.path
                    ),
                ));
            }
            match check {
                Check::Diff { .. } => reference_diff(&frame, check, unit, references),
                Check::Equals { .. } | Check::NoXz { .. } => four_state_check(&frame, trace, check),
                Check::Integral { .. } => sampled::integral(&frame, sampled::Input::Vcd(trace), check).unwrap_or_else(Outcome::Errored),
                Check::Period { .. } => timing::period(&frame, sampled::Input::Vcd(trace), check),
                Check::Eye { .. } => timing::eye(&frame, sampled::Input::Vcd(trace), check),
                Check::Slew { .. } => timing::slew(&frame, sampled::Input::Vcd(trace), check),
                Check::Margin { .. } => timing::margin(&frame, trace, check),
                Check::Activity { .. } => activity::activity(&frame, trace, check),
                _ if check.is_frequency() => Outcome::Errored(frame.fault(
                    check.signal(),
                    Problem::Unsupported,
                    format!(
                        "`{}` needs a rawfile plot with a frequency scale; `{}` is a VCD trace",
                        check.name(),
                        frame.path
                    ),
                )),
                _ => Outcome::Errored(frame.fault(
                    check.signal(),
                    Problem::Unsupported,
                    format!(
                        "`{}` is an analog measurement and needs a real rawfile plot; `{}` is a VCD trace",
                        check.name(),
                        frame.path
                    ),
                )),
            }
        }
        Unit::Raw { plot, .. } => match check {
            Check::Diff { .. } => reference_diff(&frame, check, unit, references),
            _ if check.is_frequency() => frequency(&frame, plot, check),
            Check::Integral { .. } => sampled::integral(&frame, sampled::Input::Raw(plot), check)
                .unwrap_or_else(Outcome::Errored),
            Check::Period { .. } => timing::period(&frame, sampled::Input::Raw(plot), check),
            Check::Eye { .. } => timing::eye(&frame, sampled::Input::Raw(plot), check),
            Check::Slew { .. } => timing::slew(&frame, sampled::Input::Raw(plot), check),
            Check::Margin { .. } => Outcome::Errored(frame.fault(
                check.signal(),
                Problem::Unsupported,
                format!(
                    "`margin` needs a VCD or an FST trace; {} is a rawfile plot",
                    frame.place()
                ),
            )),
            Check::Activity { .. } => Outcome::Errored(frame.fault(
                check.signal(),
                Problem::Unsupported,
                format!(
                    "`activity` needs a VCD or an FST trace; {} is a rawfile plot",
                    frame.place()
                ),
            )),
            _ if four_state => Outcome::Errored(frame.fault(
                check.signal(),
                Problem::Unsupported,
                format!(
                    "`{}` is a four-state check and needs a VCD trace; {} is a rawfile plot",
                    check.name(),
                    frame.place()
                ),
            )),
            _ => analog(&frame, plot, check),
        },
    }
}

/// A four-state check on one signal of one VCD trace.
struct Digital<'a, 'f> {
    frame: &'a Frame<'f>,
    trace: &'a model::Trace,
    signal: &'a str,
    start: Option<u64>,
    end: Option<u64>,
}

impl<'a, 'f> Digital<'a, 'f> {
    fn declaration(&self) -> Result<&Declaration, Fault> {
        digital_signal(self.frame, self.trace, self.signal)
    }

    fn window(&self) -> Result<(u64, u64), Fault> {
        vcd_window(self.frame, self.trace, self.signal, self.start, self.end)
    }

    fn slice(&self, signal: SignalId, from: u64, to: u64) -> (Vec<Event>, bool) {
        let changes = self.trace.transitions(signal).unwrap_or_default();
        // Include the value already in effect at the start of the window.
        let first = changes
            .partition_point(|change| change.time <= from)
            .saturating_sub(1);
        let last = changes.partition_point(|change| change.time <= to);
        vcd_events(
            &changes[first..last],
            self.signal,
            self.frame.limits.events,
            |tick| Time::Tick(tick.max(from)),
        )
    }

    fn equals(
        &self,
        expected: &str,
        times: Option<&[u64]>,
        clock: Option<&str>,
        edge: Edge,
    ) -> Outcome {
        let declaration = match self.declaration() {
            Ok(declaration) => declaration,
            Err(fault) => return Outcome::Errored(fault),
        };
        let Some(expected) = expected_value(expected, declaration.width) else {
            return Outcome::Errored(self.frame.fault(
                Some(self.signal),
                Problem::Unsupported,
                format!(
                    "`expected` {expected:?} does not fit `{}`, which is {} wide",
                    self.signal,
                    plural(declaration.width, "bit")
                ),
            ));
        };
        let ticks = match self.sample_ticks(times, clock, edge) {
            Ok(ticks) => ticks,
            Err(fault) => return Outcome::Errored(fault),
        };
        let empty: &[model::Transition] = &[];
        let changes = self.trace.transitions(declaration.signal).unwrap_or(empty);
        let mut failures = self.frame.failures();
        for tick in ticks {
            let actual = self.trace.value_at(declaration.signal, tick);
            if actual == Some(&expected) {
                continue;
            }
            failures.record(|| {
                let mut failure = self.frame.failure(self.signal, Violation::ValueMismatch);
                failure.at = Some(Time::Tick(tick));
                failure.expected = Some(logic_text(&expected));
                failure.actual = actual.map(logic_text);
                // The wrong value held from its last change at or before the tick.
                let since = changes
                    .partition_point(|change| change.time <= tick)
                    .checked_sub(1)
                    .map_or(tick, |index| changes[index].time);
                failure.window = Some(Window {
                    start: Time::Tick(since),
                    end: Time::Tick(tick),
                });
                let (samples, truncated) = self.slice(declaration.signal, since, tick);
                failure.samples = samples;
                failure.truncated = truncated;
                failure
            });
        }
        failures.finish()
    }

    /// The ticks to sample at, each inside what the trace holds.
    fn sample_ticks(
        &self,
        times: Option<&[u64]>,
        clock: Option<&str>,
        edge: Edge,
    ) -> Result<Vec<u64>, Fault> {
        match (times, clock) {
            (Some(ticks), None) if !ticks.is_empty() => {
                ticks_within(self.frame, self.trace, self.signal, ticks).map(|ticks| ticks.to_vec())
            }
            (None, Some(name)) => {
                let hand = digital_signal(self.frame, self.trace, name)?;
                if hand.width != 1 {
                    return Err(self.frame.fault(
                        Some(name),
                        Problem::Unsupported,
                        format!(
                            "`{name}` is {} wide; a clock is a one-bit signal",
                            plural(hand.width, "bit")
                        ),
                    ));
                }
                let (start, end) = self.window()?;
                let ticks: Vec<u64> = clock_edges(self.trace, hand.signal, edge, start, end)
                    .map(|edge| edge.time)
                    .collect();
                if ticks.is_empty() {
                    return Err(self.frame.fault(
                        Some(name),
                        Problem::NoSamples,
                        format!(
                            "`{name}` has no {} edge in [{start}, {end}] to sample at",
                            edge_name(edge)
                        ),
                    ));
                }
                Ok(ticks)
            }
            (Some(_), None) => Err(self.frame.fault(
                Some(self.signal),
                Problem::NoSamples,
                "`times` lists no tick to sample at",
            )),
            _ => Err(self.frame.fault(
                Some(self.signal),
                Problem::Unsupported,
                "`equals` names exactly one of `times` and `clock`",
            )),
        }
    }

    fn unknown_states(&self) -> Outcome {
        let declaration = match self.declaration() {
            Ok(declaration) => declaration,
            Err(fault) => return Outcome::Errored(fault),
        };
        let (start, end) = match self.window() {
            Ok(window) => window,
            Err(fault) => return Outcome::Errored(fault),
        };
        let signal = declaration.signal;
        let unknown = |value: Option<&Value>| match value {
            None => true,
            Some(Value::Scalar(logic)) => matches!(logic, Logic::X | Logic::Z),
            Some(Value::Vector(bits)) => {
                (0..bits.width()).any(|bit| matches!(bits.bit(bit), Some(Logic::X | Logic::Z)))
            }
            Some(Value::Real(_) | Value::String(_)) => false,
        };
        let initial = self.trace.value_at(signal, start);
        let mut failures = self.frame.failures();
        let mut record_run = |from, to, value: Option<&Value>| {
            failures.record(|| {
                let mut failure = self.frame.failure(self.signal, Violation::UnknownState);
                failure.at = Some(Time::Tick(from));
                failure.actual = value.map(logic_text);
                failure.window = Some(Window {
                    start: Time::Tick(from),
                    end: Time::Tick(to),
                });
                let (samples, truncated) = self.slice(signal, from, to);
                failure.samples = samples;
                failure.truncated = truncated;
                failure
            });
        };
        let mut open = unknown(initial).then_some((start, initial));
        let changes = self.trace.transitions(signal).unwrap_or_default();
        let first = changes.partition_point(|change| change.time <= start);
        let last = changes.partition_point(|change| change.time <= end);
        for change in effective_changes(&changes[first..last]) {
            if open.is_some_and(|(_, value)| value == Some(&change.value)) {
                continue;
            }
            if let Some(run) = open.take() {
                record_run(run.0, change.time, run.1);
            }
            if unknown(Some(&change.value)) {
                open = Some((change.time, Some(&change.value)));
            }
        }
        if let Some(run) = open {
            record_run(run.0, end, run.1);
        }
        failures.finish()
    }
}

fn four_state_check(frame: &Frame, trace: &model::Trace, check: &Check) -> Outcome {
    match check {
        Check::Equals {
            signal,
            expected,
            times,
            clock,
            edge,
            start,
            end,
        } => Digital {
            frame,
            trace,
            signal,
            start: *start,
            end: *end,
        }
        .equals(
            expected,
            times.as_deref(),
            clock.as_deref(),
            edge.unwrap_or(Edge::Rising),
        ),
        Check::NoXz { signal, start, end } => Digital {
            frame,
            trace,
            signal,
            start: *start,
            end: *end,
        }
        .unknown_states(),
        _ => misrouted(frame),
    }
}

fn edge_name(edge: Edge) -> &'static str {
    match edge {
        Edge::Rising => "rising",
        Edge::Falling => "falling",
        Edge::Either => "rising or falling",
    }
}

fn ticks_within<'t>(
    frame: &Frame,
    trace: &model::Trace,
    signal: &str,
    ticks: &'t [u64],
) -> Result<&'t [u64], Fault> {
    for &tick in ticks {
        if tick > trace.end_time {
            return Err(frame.fault(
                Some(signal),
                Problem::InvalidWindow,
                format!(
                    "tick {tick} is past the last timestamp {} of `{}`",
                    trace.end_time, frame.path
                ),
            ));
        }
    }
    Ok(ticks)
}

fn find_declaration<'a>(trace: &'a model::Trace, name: &str) -> Result<&'a Declaration, Problem> {
    let mut found = None;
    for declaration in trace.declarations() {
        if trace.diff_path(declaration) != name {
            continue;
        }
        match found {
            None => found = Some(declaration),
            Some(first) if first.signal != declaration.signal => {
                return Err(Problem::AmbiguousSignal);
            }
            Some(_) => {}
        }
    }
    found.ok_or(Problem::UnknownSignal)
}

/// A bit or numeric measurement input.
fn numeric_declaration<'a>(
    frame: &Frame,
    trace: &'a model::Trace,
    name: &str,
) -> Result<&'a Declaration, Fault> {
    let declaration = find_declaration(trace, name).map_err(|reason| {
        let message = match reason {
            Problem::AmbiguousSignal => {
                format!("several VCD signals are named `{name}` in `{}`", frame.path)
            }
            _ => format!("no VCD signal named `{name}` in `{}`", frame.path),
        };
        frame.fault(Some(name), reason, message)
    })?;
    if declaration.is_variable_length_string() {
        return Err(frame.fault(
            Some(name),
            Problem::Unsupported,
            format!("`{name}` in `{}` is a variable-length string", frame.path),
        ));
    }
    match declaration.skipped {
        Some(reason) => Err(frame.fault(
            Some(name),
            Problem::Unsupported,
            format!(
                "values of `{name}` in `{}` were skipped ({})",
                frame.path,
                reason.name()
            ),
        )),
        None => Ok(declaration),
    }
}

fn digital_signal<'a>(
    frame: &Frame,
    trace: &'a model::Trace,
    name: &str,
) -> Result<&'a Declaration, Fault> {
    let declaration = numeric_declaration(frame, trace, name)?;
    if declaration.kind.is_real() {
        Err(frame.fault(
            Some(name),
            Problem::Unsupported,
            format!("`{name}` is a real variable; a four-state check needs a digital signal"),
        ))
    } else {
        Ok(declaration)
    }
}

/// The value a four-state literal stands for on a signal `width` bits wide.
fn expected_value(literal: &str, width: usize) -> Option<Value> {
    let digits = literal.as_bytes();
    if digits.len() == 1 && width == 1 {
        Logic::parse(digits[0]).map(Value::Scalar)
    } else if !digits.is_empty() && digits.len() <= width {
        model::PackedVector::parse(digits, width).map(Value::Vector)
    } else {
        None
    }
}

fn vcd_window(
    frame: &Frame,
    trace: &model::Trace,
    signal: &str,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<(u64, u64), Fault> {
    let (start, end) = (start.unwrap_or(0), end.unwrap_or(trace.end_time));
    if start <= end && end <= trace.end_time {
        Ok((start, end))
    } else {
        Err(frame.fault(
            Some(signal),
            Problem::InvalidWindow,
            format!(
                "window [{start}, {end}] does not lie inside [0, {}], the ticks `{}` holds",
                trace.end_time, frame.path
            ),
        ))
    }
}

fn vcd_slice(
    trace: &model::Trace,
    signal: SignalId,
    name: &str,
    start: u64,
    end: u64,
    max_events: usize,
    coordinate: impl Fn(u64) -> Time,
) -> (Vec<Event>, bool) {
    let changes = trace.transitions(signal).unwrap_or_default();
    let first = changes.partition_point(|change| change.time < start);
    let last = changes.partition_point(|change| change.time <= end);
    vcd_events(&changes[first..last], name, max_events, coordinate)
}

fn vcd_events(
    changes: &[model::Transition],
    name: &str,
    max_events: usize,
    coordinate: impl Fn(u64) -> Time,
) -> (Vec<Event>, bool) {
    let mut changes = effective_changes(changes);
    let samples = changes
        .by_ref()
        .take(max_events)
        .map(|change| Event {
            at: coordinate(change.time),
            signal: name.to_owned(),
            value: logic_text(&change.value),
        })
        .collect();
    (samples, changes.next().is_some())
}

/// The samples of a signal inside `[start, end]`, the first `max_events` of
/// them, and whether the window holds more.
fn sample_slice(
    time: &[f64],
    name: &str,
    start: f64,
    end: f64,
    max_events: usize,
    value: impl Fn(usize) -> Sample,
) -> (Vec<Event>, bool) {
    let first = time.partition_point(|&t| t < start);
    let last = time.partition_point(|&t| t <= end);
    let kept = (last - first).min(max_events);
    let samples = (first..first + kept)
        .map(|index| Event {
            at: Time::Real(time[index]),
            signal: name.to_owned(),
            value: value(index),
        })
        .collect();
    (samples, last - first > kept)
}

/// A level crossed in one direction.
#[derive(Clone, Copy)]
struct Search {
    threshold: f64,
    edge: Edge,
}

/// The signal an analog check measures: a variable of the plot, or that
/// variable combined with a second one as [`Combine`] says.
#[derive(Clone, Copy)]
struct Subject<'a> {
    signal: &'a str,
    with: Option<&'a str>,
    combine: Option<Combine>,
}

impl<'a> Subject<'a> {
    fn new(signal: &'a str, with: &'a Option<String>, combine: &Option<Combine>) -> Self {
        Self {
            signal,
            with: with.as_deref(),
            combine: *combine,
        }
    }

    /// The combination of a pair, and the default for a signal on its own.
    fn combine(&self) -> Combine {
        self.combine.unwrap_or(Combine::Difference)
    }
}

/// The measured signal, lent by [`Real`]: the stored samples, or the exact
/// combination of a pair.
enum Wave<'a> {
    One(Waveform<'a>),
    Pair(Waveform<'a, Exact<'a>>),
}

impl Wave<'_> {
    fn stats(&self, start: f64, end: f64) -> Result<analog::Stats, analog::Error> {
        match self {
            Self::One(wave) => wave.stats(start, end),
            Self::Pair(wave) => wave.stats(start, end),
        }
    }

    fn exact_extrema(&self, start: TimeBound<'_>, end: TimeBound<'_>) -> analog::Extrema {
        match self {
            Self::One(wave) => wave.exact_extrema(start, end),
            Self::Pair(wave) => wave.exact_extrema(start, end),
        }
    }

    /// The exact mean and mean square of a pair over a validated window.
    fn moments(&self, (start, end): Span) -> Option<(BigRational, BigRational)> {
        match self {
            Self::One(_) => None,
            Self::Pair(wave) => {
                Some(wave.exact_moments(TimeBound::Binary(start), TimeBound::Binary(end)))
            }
        }
    }

    /// The unrounded band entry of a pair that `settling_time` settles.
    fn exact_settling_time(
        &self,
        start: f64,
        end: f64,
        target: f64,
        tolerance: f64,
    ) -> Option<(f64, BigRational)> {
        match self {
            Self::One(_) => None,
            Self::Pair(wave) => wave.exact_settling_time(start, end, target, tolerance),
        }
    }

    fn settling_time(
        &self,
        start: f64,
        end: f64,
        target: f64,
        tolerance: f64,
    ) -> Result<Option<f64>, analog::Error> {
        match self {
            Self::One(wave) => wave.settling_time(start, end, target, tolerance),
            Self::Pair(wave) => wave.settling_time(start, end, target, tolerance),
        }
    }

    /// The crossings inside the closed window, decided on the exact segment
    /// for a pair and with `exact`, which also gives each its unrounded time.
    fn crossings(
        &self,
        search: &Search,
        hysteresis: f64,
        span: Span,
        exact: bool,
    ) -> Result<Vec<Instant>, analog::Error> {
        fn inside<S: analog::Sample>(
            wave: &Waveform<'_, S>,
            Search { threshold, edge }: Search,
            hysteresis: f64,
            (start, end): Span,
            exact: bool,
            exact_window: bool,
        ) -> Result<Vec<Instant>, analog::Error> {
            let mut found = wave
                .crossings(threshold)
                .edge(edge)
                .hysteresis(hysteresis)
                .iter()?;
            Ok(std::iter::from_fn(move || found.next_crossing())
                .filter(|hit| {
                    if exact_window {
                        !hit.compare_time(start).is_lt() && !hit.compare_time(end).is_gt()
                    } else {
                        start <= hit.time() && hit.time() <= end
                    }
                })
                .map(|hit| (hit.time(), exact.then(|| hit.exact_time())))
                .collect())
        }
        match self {
            // A single signal outside a paired query counts by the rounded
            // time, as it did before pairs.
            Self::One(wave) => inside(wave, *search, hysteresis, span, exact, exact),
            Self::Pair(wave) => inside(wave, *search, hysteresis, span, exact, true),
        }
    }

    fn value_at(&self, at: f64) -> Option<f64> {
        match self {
            Self::One(wave) => wave.value_at(at),
            Self::Pair(wave) => wave.value_at(at),
        }
    }
}

/// The stored samples of a variable, or the pair of two combined, linear
/// between its samples.
enum Samples<'a> {
    One(Waveform<'a>),
    Pair(analog::Pair),
}

/// A real variable of a plot, linear between its samples, or a pair of two
/// of them combined into one signal.
struct Real<'a> {
    time: &'a [f64],
    /// Each operand: its name and its samples against `time`. A pair has
    /// two, a signal on its own one.
    operands: Vec<(String, &'a [f64])>,
    /// Each operand as a waveform, validated once at load.
    waves: Vec<Waveform<'a>>,
    samples: Samples<'a>,
    combine: Option<Combine>,
}

impl<'a> Real<'a> {
    fn load(frame: &Frame, plot: &'a Plot, subject: Subject<'_>) -> Result<Self, Fault> {
        let mut operands = Vec::new();
        let mut waves = Vec::new();
        let mut scale = None;
        for name in std::iter::once(subject.signal).chain(subject.with) {
            if plot.is_complex() {
                return Err(frame.fault(
                    Some(name),
                    Problem::ComplexSignal,
                    format!(
                        "{} is complex, so `{name}` has no real samples to measure",
                        frame.place()
                    ),
                ));
            }
            let signal = plot.unique_signal(name).map_err(|err| match err {
                SignalLookupError::Unknown => frame.fault(
                    Some(name),
                    Problem::UnknownSignal,
                    format!("no variable named `{name}` in {}", frame.place()),
                ),
                SignalLookupError::Ambiguous => frame.fault(
                    Some(name),
                    Problem::AmbiguousSignal,
                    format!("several variables are named `{name}` in {}", frame.place()),
                ),
            })?;
            let (Signal::Real(time), Signal::Real(value)) = (plot.scale(), signal) else {
                return Err(frame.fault(
                    Some(name),
                    Problem::InvalidWaveform,
                    format!("the samples of `{name}` in {} are not real", frame.place()),
                ));
            };
            scale = Some(time);
            waves.push(
                Waveform::new(time, value).map_err(|err| measurement_fault(frame, name, err))?,
            );
            operands.push((name.to_owned(), value));
        }
        let samples = match waves.as_slice() {
            [one] => Samples::One(*one),
            [first, second] => Samples::Pair(
                first
                    .pair(second, subject.combine())
                    .map_err(|err| measurement_fault(frame, subject.signal, err))?,
            ),
            _ => unreachable!("a subject names one signal or two"),
        };
        Ok(Self {
            time: scale.expect("a subject names a signal"),
            operands,
            waves,
            samples,
            combine: subject.with.map(|_| subject.combine()),
        })
    }

    fn name(&self) -> &str {
        &self.operands[0].0
    }

    /// Lends the measured signal, with the exact samples of a pair built
    /// for the call.
    fn measured<R>(&self, measure: impl FnOnce(&Wave<'_>) -> R) -> R {
        match &self.samples {
            Samples::One(wave) => measure(&Wave::One(*wave)),
            Samples::Pair(pair) => {
                let samples = pair.samples();
                let wave = pair
                    .waveform(&samples)
                    .expect("the pair of validated samples is a valid waveform");
                measure(&Wave::Pair(wave))
            }
        }
    }

    /// The window asked for, which must lie inside the sampled range.
    fn window(&self, frame: &Frame, start: Option<f64>, end: Option<f64>) -> Result<Span, Fault> {
        let Some(&first) = self.time.first() else {
            return Err(frame.fault(
                Some(self.name()),
                Problem::InvalidWindow,
                format!("`{}` has no samples in {}", self.name(), frame.place()),
            ));
        };
        let last = self.time[self.time.len() - 1];
        let (start, end) = (start.unwrap_or(first), end.unwrap_or(last));
        if first <= start && start <= end && end <= last {
            Ok((start, end))
        } else {
            Err(frame.fault(
                Some(self.name()),
                Problem::InvalidWindow,
                format!(
                    "window [{start}, {end}] does not lie inside [{first}, {last}], the sampled range of `{}` in {}",
                    self.name(),
                    frame.place()
                ),
            ))
        }
    }

    /// The stored samples of every operand inside `[start, end]`.
    fn slice(&self, (start, end): Span, max_events: usize) -> (Vec<Event>, bool) {
        let first = self.time.partition_point(|&t| t < start);
        let last = self.time.partition_point(|&t| t <= end);
        let count = (last - first) * self.operands.len();
        let samples = (first..last)
            .flat_map(|index| {
                let at = Time::Real(self.time[index]);
                self.operands.iter().map(move |(name, value)| Event {
                    at,
                    signal: name.clone(),
                    value: Sample::Real(value[index]),
                })
            })
            .take(max_events.min(count))
            .collect();
        (samples, count > max_events)
    }

    /// The values of every operand at `at`, known to be inside the sampled
    /// range: the sample, or the interpolation on its segment.
    fn events_at(&self, at: f64) -> Vec<Event> {
        self.operands
            .iter()
            .zip(&self.waves)
            .map(|((name, _), wave)| Event {
                at: Time::Real(at),
                signal: name.clone(),
                value: Sample::Real(wave.value_at(at).expect("event in the sampled range")),
            })
            .collect()
    }

    /// The part of the window around `at` that shows the samples on both
    /// sides of it.
    fn around(&self, at: f64, (start, end): Span) -> Window {
        let next = self.time.partition_point(|&t| t <= at);
        let before = self.time[..next].iter().rev().find(|&&t| t < at);
        Window {
            start: Time::Real(before.copied().unwrap_or(at).max(start)),
            end: Time::Real(self.time.get(next).copied().unwrap_or(at).min(end)),
        }
    }
}

/// The exact value of a finite sample, bound or level.
fn exact(value: f64) -> BigRational {
    BigRational::from_float(value).expect("finite sample or validated bound")
}

/// The `f64` a report shows for an exact measure.
fn nearest(value: &BigRational) -> f64 {
    value.to_f64().expect("rational converts to floating point")
}

/// A closed window on the scale of a plot.
type Span = (f64, f64);

/// The time of a crossing: rounded, and exact where rounding could reorder
/// two of them. Instants order by the first, then the second.
type Instant = (f64, Option<BigRational>);

fn measurement_fault(frame: &Frame, name: &str, err: analog::Error) -> Fault {
    let reason = match err {
        analog::Error::Window { .. } | analog::Error::NoOverlap { .. } => Problem::InvalidWindow,
        analog::Error::NegativeWidth(_)
        | analog::Error::NonFiniteLevel(_)
        | analog::Error::LevelOrder { .. }
        | analog::Error::Fractions { .. } => Problem::InvalidMeasurement,
        analog::Error::LengthMismatch { .. }
        | analog::Error::NonFiniteSample(_)
        | analog::Error::NonIncreasingTime(_) => Problem::InvalidWaveform,
    };
    frame.fault(Some(name), reason, err)
}

/// An analog check on one signal of one real plot, or on a pair of two.
struct Analog<'a, 'f> {
    frame: &'a Frame<'f>,
    plot: &'a Plot,
    subject: Subject<'a>,
    start: Option<f64>,
    end: Option<f64>,
}

impl<'a, 'f> Analog<'a, 'f> {
    fn new(
        frame: &'a Frame<'f>,
        plot: &'a Plot,
        subject: Subject<'a>,
        start: Option<f64>,
        end: Option<f64>,
    ) -> Self {
        Self {
            frame,
            plot,
            subject,
            start,
            end,
        }
    }

    fn load(&self) -> Result<Real<'_>, Fault> {
        Real::load(self.frame, self.plot, self.subject)
    }

    /// The signal, its window and its statistics over the window.
    fn over(&self) -> Result<(Real<'_>, Span, analog::Stats), Fault> {
        let real = self.load()?;
        let span = real.window(self.frame, self.start, self.end)?;
        let stats = real
            .measured(|wave| wave.stats(span.0, span.1))
            .map_err(|err| measurement_fault(self.frame, real.name(), err))?;
        Ok((real, span, stats))
    }

    /// A counterexample with the signal, and its pair, named.
    fn failure(&self, real: &Real<'_>, reason: Violation) -> Failure {
        let mut failure = self.frame.failure(real.name(), reason);
        if let Some((with, _)) = real.operands.get(1) {
            failure.with = Some(with.clone());
            failure.combine = real.combine;
        }
        failure
    }

    /// A counterexample over the whole window, which no one coordinate shows.
    fn whole(
        &self,
        real: &Real<'_>,
        (start, end): Span,
        reason: Violation,
        expected: Option<f64>,
        actual: f64,
    ) -> Failure {
        let mut failure = self.failure(real, reason);
        failure.expected = expected.map(Sample::Real);
        failure.actual = Some(Sample::Real(actual));
        failure.window = Some(Window {
            start: Time::Real(start),
            end: Time::Real(end),
        });
        let (samples, truncated) = real.slice((start, end), self.frame.limits.events);
        failure.samples = samples;
        failure.truncated = truncated;
        failure
    }

    /// A counterexample at one coordinate, shown with the samples around it.
    fn zoom(
        &self,
        real: &Real<'_>,
        span: Span,
        at: Option<f64>,
        reason: Violation,
        expected: f64,
        actual: f64,
    ) -> Failure {
        let mut failure = self.failure(real, reason);
        failure.expected = Some(Sample::Real(expected));
        failure.actual = Some(Sample::Real(actual));
        if let Some(at) = at {
            self.point_evidence(&mut failure, real, span, at);
        }
        failure
    }

    /// Preserve the event itself under the cap, then fill from its immediate
    /// neighbours inside the assertion window.
    fn point_evidence(&self, failure: &mut Failure, real: &Real<'_>, span: Span, at: f64) {
        let window = real.around(at, span);
        // This window holds at most one sample on each side of the event.
        let (mut samples, context_cut) = real.slice(
            (window.start.real(), window.end.real()),
            self.frame.limits.events,
        );
        let mut events = real.events_at(at);
        // A pair has an event per operand, which the cap may not have room for.
        let events_cut = events.len() > self.frame.limits.events;
        events.truncate(self.frame.limits.events);
        samples.retain(|sample| sample.at != Time::Real(at));
        let context_limit = self.frame.limits.events.saturating_sub(events.len());
        failure.truncated = events_cut || context_cut || samples.len() > context_limit;
        samples.truncate(context_limit);
        samples.extend(events);
        samples.sort_by(|a, b| a.at.real().total_cmp(&b.at.real()));
        failure.at = Some(Time::Real(at));
        failure.window = Some(window);
        failure.samples = samples;
    }

    fn statistic(&self, statistic: Statistic, min: Option<f64>, max: Option<f64>) -> Outcome {
        let (real, span, stats) = match self.over() {
            Ok(measured) => measured,
            Err(fault) => return Outcome::Errored(fault),
        };
        // Each side is the coordinate that shows it, if one does, and the
        // exact value the bound is compared with. A bounds check and a point
        // window read the signal itself, so they are not decided on a value
        // already rounded onto the bound.
        let extrema = || {
            real.measured(|wave| {
                wave.exact_extrema(TimeBound::Binary(span.0), TimeBound::Binary(span.1))
            })
        };
        // A pair is compared before rounding: its mean, and for the RMS its
        // mean square against the square of the bound.
        let moments = match statistic {
            Statistic::Bounds => None,
            _ if span.0 == span.1 => None,
            _ => real.measured(|wave| wave.moments(span)),
        };
        // The RMS of a pair is decided on its exact mean square, and can lie
        // beyond the finite range, so it has no exact value of its own.
        let pair_rms = match (statistic, &moments) {
            (Statistic::Rms, Some((_, square))) => Some(square),
            _ => None,
        };
        let (low, high) = match statistic {
            Statistic::Bounds => {
                let extrema = extrema();
                let (low_at, low) = extrema.min;
                let (high_at, high) = extrema.max;
                ((Some(low_at), low), (Some(high_at), high))
            }
            Statistic::Mean | Statistic::Rms => {
                let value = if span.0 == span.1 {
                    let (_, point) = extrema().max;
                    if statistic == Statistic::Rms && point < exact(0.0) {
                        -point
                    } else {
                        point
                    }
                } else if statistic == Statistic::Mean {
                    match &moments {
                        Some((mean, _)) => mean.clone(),
                        None => exact(stats.mean),
                    }
                } else if pair_rms.is_some() {
                    // Not compared: the mean square is.
                    exact(0.0)
                } else {
                    exact(stats.rms)
                };
                ((None, value.clone()), (None, value))
            }
        };
        let mut violations = Vec::new();
        for (reason, bound, (at, measure), side) in [
            (Violation::BelowMin, min, low, Ordering::Less),
            (Violation::AboveMax, max, high, Ordering::Greater),
        ] {
            let compare = |bound: f64| match pair_rms {
                Some(square) => {
                    if bound < 0.0 {
                        Ordering::Greater
                    } else {
                        square.cmp(&(exact(bound) * exact(bound)))
                    }
                }
                _ => measure.cmp(&exact(bound)),
            };
            if let Some(bound) = bound.filter(|&bound| compare(bound) == side) {
                let actual = match pair_rms {
                    Some(_) => stats.rms,
                    None => nearest(&measure),
                };
                violations.push((at, reason, bound, actual));
            }
        }
        violations.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
        let mut failures = self.frame.failures();
        for (at, reason, bound, measure) in violations {
            failures.record(|| match statistic {
                Statistic::Bounds => self.zoom(&real, span, at, reason, bound, measure),
                _ => self.whole(&real, span, reason, Some(bound), measure),
            });
        }
        failures.finish()
    }

    fn overshoot(&self, target: f64, tolerance: f64, max: f64) -> Outcome {
        let (real, span, _) = match self.over() {
            Ok(measured) => measured,
            Err(fault) => return Outcome::Errored(fault),
        };
        let extrema = real.measured(|wave| {
            wave.exact_extrema(TimeBound::Binary(span.0), TimeBound::Binary(span.1))
        });
        let (high, high_at) =
            extrema.excursion(Ordering::Greater, exact(target) + exact(tolerance));
        let (low, low_at) = extrema.excursion(Ordering::Less, exact(target) - exact(tolerance));
        let (excursion, at) = if high >= low {
            (high, high_at)
        } else {
            (low, low_at)
        };
        if excursion <= exact(max) {
            return Outcome::Pass;
        }
        self.frame.one_failure(|| {
            let actual = nearest(&excursion);
            self.zoom(&real, span, Some(at), Violation::AboveMax, max, actual)
        })
    }

    fn settling(&self, target: f64, tolerance: f64, max_settle_time: f64) -> Outcome {
        let (real, span, _) = match self.over() {
            Ok(measured) => measured,
            Err(fault) => return Outcome::Errored(fault),
        };
        let settled = real
            .measured(|wave| wave.settling_time(span.0, span.1, target, tolerance))
            .map_err(|err| measurement_fault(self.frame, real.name(), err));
        let late = |at: f64, delay: f64| {
            self.frame.one_failure(|| {
                self.zoom(
                    &real,
                    span,
                    Some(at),
                    Violation::LateSettle,
                    max_settle_time,
                    delay,
                )
            })
        };
        match settled {
            // A pair meets its deadline on the unrounded band entry.
            Ok(Some(_)) if real.combine.is_some() => {
                let (at, entry) = real
                    .measured(|wave| wave.exact_settling_time(span.0, span.1, target, tolerance))
                    .expect("a settled pair");
                let delay = entry - exact(span.0);
                if delay <= exact(max_settle_time) {
                    Outcome::Pass
                } else {
                    late(at, nearest(&delay))
                }
            }
            Ok(Some(at)) if at - span.0 <= max_settle_time => Outcome::Pass,
            Ok(Some(at)) => late(at, at - span.0),
            Ok(None) => self.frame.one_failure(|| {
                let mut failure = self.failure(&real, Violation::NeverSettled);
                failure.actual = real
                    .measured(|wave| wave.value_at(span.1))
                    .map(Sample::Real);
                self.point_evidence(&mut failure, &real, span, span.1);
                failure
            }),
            Err(fault) => Outcome::Errored(fault),
        }
    }

    fn crossing_count(
        &self,
        search: Search,
        hysteresis: f64,
        min_count: Option<usize>,
        max_count: Option<usize>,
    ) -> Outcome {
        let real = match self.load() {
            Ok(real) => real,
            Err(fault) => return Outcome::Errored(fault),
        };
        let span = match real.window(self.frame, self.start, self.end) {
            Ok(span) => span,
            Err(fault) => return Outcome::Errored(fault),
        };
        let hits = match real
            .measured(|wave| wave.crossings(&search, hysteresis, span, false))
            .map_err(|err| measurement_fault(self.frame, real.name(), err))
        {
            Ok(found) => found,
            Err(fault) => return Outcome::Errored(fault),
        };
        let count = hits.len();
        let counted = |reason: Violation, bound: usize, at: Option<f64>| {
            let mut failure = self.failure(&real, reason);
            failure.expected = Some(Sample::Count(bound as u64));
            failure.actual = Some(Sample::Count(count as u64));
            if let Some(at) = at {
                self.point_evidence(&mut failure, &real, span, at);
            } else {
                failure.window = Some(Window {
                    start: Time::Real(span.0),
                    end: Time::Real(span.1),
                });
                let (samples, truncated) = real.slice(span, self.frame.limits.events);
                failure.samples = samples;
                failure.truncated = truncated;
            }
            failure
        };
        let mut failures = self.frame.failures();
        if let Some(min) = min_count.filter(|&min| count < min) {
            failures.record(|| counted(Violation::TooFewCrossings, min, None));
        }
        if let Some(max) = max_count.filter(|&max| count > max) {
            // The first crossing beyond the bound.
            failures.record(|| counted(Violation::TooManyCrossings, max, Some(hits[max].0)));
        }
        failures.finish()
    }

    fn delay(
        &self,
        from: Search,
        to: Subject<'_>,
        to_search: Search,
        min: Option<f64>,
        max: Option<f64>,
    ) -> Outcome {
        let trigger = match self.load() {
            Ok(real) => real,
            Err(fault) => return Outcome::Errored(fault),
        };
        let response = match Real::load(self.frame, self.plot, to) {
            Ok(real) => real,
            Err(fault) => return Outcome::Errored(fault),
        };
        let span = match trigger.window(self.frame, self.start, self.end) {
            Ok(span) => span,
            Err(fault) => return Outcome::Errored(fault),
        };
        // With a pair on either side, events are matched and timed unrounded.
        let paired = trigger.combine.is_some() || response.combine.is_some();
        let found = |real: &Real<'_>, search: &Search| {
            real.measured(|wave| wave.crossings(search, 0.0, span, paired))
                .map_err(|err| measurement_fault(self.frame, real.name(), err))
        };
        let triggers = match found(&trigger, &from) {
            Ok(found) => found,
            Err(fault) => return Outcome::Errored(fault),
        };
        let responses = match found(&response, &to_search) {
            Ok(found) => found,
            Err(fault) => return Outcome::Errored(fault),
        };
        // A record of a pair names the response as well as the trigger.
        let delayed = |reason: Violation| {
            let mut failure = self.failure(&trigger, reason);
            if paired {
                failure.response = Some(Box::new(Response {
                    to_signal: response.name().to_owned(),
                    to_with: response.operands.get(1).map(|(with, _)| with.clone()),
                    to_combine: response.combine,
                }));
            }
            failure
        };
        let mut failures = self.frame.failures();
        let mut responses = responses.into_iter();
        for trigger_at in &triggers {
            let start = trigger_at.0;
            // Take the first unused response at or after this trigger.
            // Even an unsuccessful search consumes expired responses,
            // which cannot match any later trigger.
            let Some(response_at) = responses.find(|t| t >= trigger_at) else {
                failures.record(|| {
                    let mut failure = delayed(Violation::NoResponse);
                    self.point_evidence(&mut failure, &trigger, span, start);
                    failure
                });
                continue;
            };
            let end = response_at.0;
            let unrounded = trigger_at
                .1
                .as_ref()
                .zip(response_at.1.as_ref())
                .map(|(from, to)| to - from);
            let measured = unrounded.as_ref().map_or(end - start, nearest);
            let violated = |bound: Option<f64>, low: bool| {
                bound.filter(|&bound| {
                    let side = if low {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    };
                    let order = match &unrounded {
                        Some(delay) => Some(delay.cmp(&exact(bound))),
                        None => measured.partial_cmp(&bound),
                    };
                    order == Some(side)
                })
            };
            for (bound, reason) in [
                (violated(min, true), Violation::BelowMin),
                (violated(max, false), Violation::AboveMax),
            ] {
                let Some(bound) = bound else {
                    continue;
                };
                failures.record(|| {
                    let mut failure = delayed(reason);
                    failure.at = Some(Time::Real(start));
                    failure.expected = Some(Sample::Real(bound));
                    failure.actual = Some(Sample::Real(measured));
                    failure.window = Some(Window {
                        start: Time::Real(start),
                        end: Time::Real(end),
                    });
                    let (samples, truncated) =
                        pair_slice(&trigger, &response, (start, end), self.frame.limits.events);
                    failure.samples = samples;
                    failure.truncated = truncated;
                    failure
                });
            }
        }
        failures.finish()
    }
}

/// Keep the trigger and response crossings before filling the remaining
/// capacity with samples between them. At one time, the operands of the
/// trigger come before those of the response.
fn pair_slice(
    first: &Real<'_>,
    second: &Real<'_>,
    (start, end): Span,
    max_events: usize,
) -> (Vec<Event>, bool) {
    // The same signal, alone or as the same pair, has its samples once.
    let same = first.operands.len() == second.operands.len()
        && first
            .operands
            .iter()
            .zip(&second.operands)
            .all(|(a, b)| a.0 == b.0);
    let offset = first.operands.len();
    // Each event carries the rank that orders the events of one time.
    let mut events: Vec<(f64, usize, Event)> = first
        .events_at(start)
        .into_iter()
        .enumerate()
        .map(|(rank, event)| (start, rank, event))
        .collect();
    if !same || start != end {
        events.extend(
            second
                .events_at(end)
                .into_iter()
                .enumerate()
                .map(|(rank, event)| (end, offset + rank, event)),
        );
    }
    // Both signals belong to the same plot and share its sample coordinates.
    let low = first.time.partition_point(|&at| at < start);
    let high = first.time.partition_point(|&at| at <= end);
    let first_only = [(first, 0usize)];
    let both = [(first, 0usize), (second, 1usize)];
    let subjects: &[(&Real<'_>, usize)] = if same { &first_only } else { &both };
    // The samples at `start` and `end` give way to the events written above.
    let context = (low..high).flat_map(|index| {
        let at = first.time[index];
        subjects
            .iter()
            .copied()
            .filter(move |&(_, which)| {
                !(at == start && (which == 0 || same) || at == end && (which == 1 || same))
            })
            .flat_map(move |(real, which)| {
                real.operands
                    .iter()
                    .enumerate()
                    .map(move |(rank, (name, value))| {
                        (at, which * offset + rank, name, value[index])
                    })
            })
    });
    let mut context = context.peekable();
    events.extend(
        context
            .by_ref()
            .take(max_events.saturating_sub(events.len()))
            .map(|(at, rank, name, value)| {
                (
                    at,
                    rank,
                    Event {
                        at: Time::Real(at),
                        signal: name.clone(),
                        value: Sample::Real(value),
                    },
                )
            }),
    );
    let truncated = events.len() > max_events || context.peek().is_some();
    events.truncate(max_events);
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let events = events.into_iter().map(|(_, _, event)| event).collect();
    (events, truncated)
}

#[derive(Clone, Copy, PartialEq)]
enum Statistic {
    Bounds,
    Mean,
    Rms,
}

fn analog(frame: &Frame, plot: &Plot, check: &Check) -> Outcome {
    let Some((subject, start, end)) = check.analog_subject() else {
        return misrouted(frame);
    };
    let analog = Analog::new(frame, plot, subject, start, end);
    let rising = |edge: &Option<Edge>| edge.unwrap_or(Edge::Rising);
    let either = |edge: &Option<Edge>| edge.unwrap_or(Edge::Either);
    match check {
        Check::Bounds { min, max, .. } => analog.statistic(Statistic::Bounds, *min, *max),
        Check::Mean { min, max, .. } => analog.statistic(Statistic::Mean, *min, *max),
        Check::Rms { min, max, .. } => analog.statistic(Statistic::Rms, *min, *max),
        Check::Overshoot {
            target,
            tolerance,
            max,
            ..
        } => analog.overshoot(*target, *tolerance, *max),
        Check::Settling {
            target,
            tolerance,
            max_settle_time,
            ..
        } => analog.settling(*target, *tolerance, *max_settle_time),
        Check::Crossings {
            threshold,
            edge,
            hysteresis,
            min_count,
            max_count,
            ..
        } => analog.crossing_count(
            Search {
                threshold: *threshold,
                edge: either(edge),
            },
            *hysteresis,
            *min_count,
            *max_count,
        ),
        Check::Delay {
            from_threshold,
            from_edge,
            to_threshold,
            to_edge,
            min,
            max,
            ..
        } => analog.delay(
            Search {
                threshold: *from_threshold,
                edge: rising(from_edge),
            },
            check
                .analog_response()
                .expect("a `delay` check names a response"),
            Search {
                threshold: *to_threshold,
                edge: rising(to_edge),
            },
            *min,
            *max,
        ),
        _ => misrouted(frame),
    }
}

/// The frequency scale and the samples of two variables of an AC plot: the
/// signal and, when named, the reference it is divided by.
type Swept = (Vec<f64>, Vec<Complex>, Option<Vec<Complex>>);

/// The frequency scale and the samples of two variables of an AC plot: the
/// signal and, when named, the reference it is divided by. The imaginary
/// part of the scale is ignored.
fn swept(
    frame: &Frame,
    plot: &Plot,
    signal: &str,
    reference: Option<&str>,
) -> Result<Swept, Fault> {
    let lookup = |name: &str| {
        plot.unique_signal(name).map_err(|err| match err {
            SignalLookupError::Unknown => frame.fault(
                Some(name),
                Problem::UnknownSignal,
                format!("no variable named `{name}` in {}", frame.place()),
            ),
            SignalLookupError::Ambiguous => frame.fault(
                Some(name),
                Problem::AmbiguousSignal,
                format!("several variables are named `{name}` in {}", frame.place()),
            ),
        })
    };
    let output = lookup(signal)?;
    let by = match reference {
        Some(name) => Some(lookup(name)?),
        None => None,
    };
    let count = plot.num_points();
    if count == 0 {
        return Err(frame.fault(
            Some(signal),
            Problem::NoSamples,
            format!("`{signal}` has no samples in {}", frame.place()),
        ));
    }
    let samples = |signal: Signal<'_>| -> Vec<Complex> {
        (0..count)
            .map(|index| {
                signal
                    .get(index)
                    .unwrap_or_else(|| Complex::new(f64::NAN, f64::NAN))
            })
            .collect()
    };
    let frequency: Vec<f64> = (0..count)
        .map(|index| plot.scale().get(index).map_or(f64::NAN, |sample| sample.re))
        .collect();
    Ok((frequency, samples(output), by.map(samples)))
}

/// The segment of a sweep of at least one sample that holds `at`: the lower
/// of the two samples around it. Of the two segments that meet on a sample,
/// the lower one.
fn segment_of(frequency: &[f64], at: f64) -> usize {
    frequency
        .partition_point(|&f| f < at)
        .min(frequency.len() - 1)
        .saturating_sub(1)
}

/// The samples of the response and its reference at the two ends of
/// `segment`, with the window they span; cut at `max_events`. A sweep of one
/// sample gives that sample alone.
fn around(
    frequency: &[f64],
    output: &[Complex],
    by: Option<(&str, &[Complex])>,
    signal: &str,
    segment: usize,
    max_events: usize,
) -> (Window, Vec<Event>, bool) {
    let (low, high) = (segment, (segment + 1).min(frequency.len() - 1));
    let mut events = Vec::new();
    for index in low..=high {
        for (name, samples) in once(signal, output).chain(by) {
            let sample = samples[index];
            events.push(Event {
                at: Time::Real(frequency[index]),
                signal: name.to_owned(),
                value: Sample::Complex(sample.re, sample.im),
            });
        }
    }
    events.sort_by(|a, b| {
        a.at.real()
            .total_cmp(&b.at.real())
            .then_with(|| (a.signal != signal).cmp(&(b.signal != signal)))
    });
    let truncated = events.len() > max_events;
    events.truncate(max_events);
    (
        Window {
            start: Time::Real(frequency[low]),
            end: Time::Real(frequency[high]),
        },
        events,
        truncated,
    )
}

/// The one pair `name` and `samples` name, as a list of at most one.
fn once<'a>(
    name: &'a str,
    samples: &'a [Complex],
) -> impl Iterator<Item = (&'a str, &'a [Complex])> {
    Some((name, samples)).into_iter()
}

/// Why a frequency-response check could not measure what it needs.
fn unavailable(
    name: &str,
    reason: Reason,
    signal: &str,
    at: Option<f64>,
    response: &ac::Response<'_>,
) -> String {
    let (first, last) = (
        response.frequency()[0],
        response.frequency()[response.len() - 1],
    );
    let sweep = format!("the sweep of `{signal}`, [{first}, {last}] Hz");
    match (name, reason) {
        ("gain", Reason::OutsideSweep) => format!("`gain` at {} Hz is outside {sweep}", at.unwrap_or(first)),
        ("bandwidth", Reason::BelowSweep) => format!("`bandwidth` needs a half-power edge below the peak of `{signal}`, but {sweep} starts above the level"),
        ("bandwidth", Reason::AboveSweep) => format!("`bandwidth` needs a half-power edge above the peak of `{signal}`, but {sweep} ends above the level"),
        ("phase_margin", Reason::NoUnityCrossing) => format!("`phase_margin` needs a crossing of 0 dB, but `{signal}` has none in {sweep}"),
        ("gain_margin", Reason::NoPhaseCrossover) => format!("`gain_margin` needs a crossing of the critical phase, but `{signal}` has none in {sweep}"),
        ("unity_frequency", Reason::NoUnityCrossing) => format!("`unity_frequency` needs a crossing of 0 dB, but `{signal}` has none in {sweep}"),
        (_, reason) => format!("`{name}` cannot measure `{signal}`: {}", reason.name()),
    }
}

/// A frequency-response check on one AC plot.
fn frequency(frame: &Frame, plot: &Plot, check: &Check) -> Outcome {
    let (signal, reference, requested, min, max) = match check {
        Check::Gain {
            signal,
            reference,
            at,
            min,
            max,
            ..
        } => (signal, reference.as_deref(), *at, *min, *max),
        Check::Bandwidth {
            signal,
            reference,
            min,
            max,
            ..
        }
        | Check::PhaseMargin {
            signal,
            reference,
            min,
            max,
            ..
        }
        | Check::GainMargin {
            signal,
            reference,
            min,
            max,
            ..
        }
        | Check::UnityFrequency {
            signal,
            reference,
            min,
            max,
            ..
        } => (signal, reference.as_deref(), None, *min, *max),
        _ => return misrouted(frame),
    };
    let name = check.name();
    let scale = plot.variables().first();
    if scale.is_none_or(|scale| scale.kind() != "frequency") {
        return Outcome::Errored(frame.fault(
            Some(signal),
            Problem::Unsupported,
            format!(
                "`{name}` needs a plot with a frequency scale; {} scales by `{}`",
                frame.place(),
                scale.map_or("", |scale| scale.name())
            ),
        ));
    }
    let (frequency, output, by) = match swept(frame, plot, signal, reference) {
        Ok(swept) => swept,
        Err(fault) => return Outcome::Errored(fault),
    };
    let response = match ac::Response::new(&frequency, &output, by.as_deref()) {
        Ok(response) => response,
        Err(error) => {
            return Outcome::Errored(frame.fault(
                Some(signal),
                Problem::InvalidWaveform,
                format!("`{signal}` in {}: {error}", frame.place()),
            ));
        }
    };
    let first = response.frequency()[0];
    // The value, where it was measured and the segment that shows it. A
    // crossing keeps its own segment: on a sample, two segments meet.
    let measured = match check {
        Check::Gain { at, .. } => {
            let at = at.unwrap_or(first);
            response
                .gain(Some(at))
                .map(|point| (point.db, at, segment_of(&frequency, at)))
        }
        Check::Bandwidth { .. } => {
            let band = response.bandwidth();
            band.hz
                .and_then(|hz| band.upper.map(|edge| (hz, edge.at, edge.segment)))
        }
        Check::PhaseMargin { loop_gain, .. } => response
            .unity_crossings(loop_gain.unwrap_or_default())
            .next()
            .map(|crossing| (crossing.phase_margin_deg, crossing.at, crossing.segment))
            .ok_or(Reason::NoUnityCrossing),
        Check::GainMargin { loop_gain, .. } => response
            .phase_crossover(loop_gain.unwrap_or_default())
            .map(|crossover| (crossover.gain_margin_db, crossover.at, crossover.segment)),
        Check::UnityFrequency { loop_gain, .. } => response
            .unity_crossings(loop_gain.unwrap_or_default())
            .next()
            .map(|crossing| (crossing.at, crossing.at, crossing.segment))
            .ok_or(Reason::NoUnityCrossing),
        _ => unreachable!("a frequency check"),
    };
    let (value, at, segment) = match measured {
        Ok(measured) => measured,
        Err(reason) => {
            return Outcome::Errored(frame.fault(
                Some(signal),
                Problem::Unavailable,
                unavailable(name, reason, signal, requested, &response),
            ));
        }
    };
    // A NaN compares false with both bounds and would pass them.
    if !value.is_finite() {
        return Outcome::Errored(frame.fault(
            Some(signal),
            Problem::InvalidWaveform,
            format!("`{name}` of `{signal}` in {} is not finite", frame.place()),
        ));
    }
    let mut failures = frame.failures();
    for (reason, bound, low) in [
        (Violation::BelowMin, min, true),
        (Violation::AboveMax, max, false),
    ] {
        let violated = bound.filter(|&bound| if low { value < bound } else { value > bound });
        let Some(bound) = violated else {
            continue;
        };
        failures.record(|| {
            let mut failure = frame.failure(signal, reason);
            failure.at = Some(Time::Real(at));
            failure.expected = Some(Sample::Real(bound));
            failure.actual = Some(Sample::Real(value));
            let (window, samples, truncated) = around(
                &frequency,
                &output,
                by.as_deref()
                    .map(|samples| (reference.unwrap_or_default(), samples)),
                signal,
                segment,
                frame.limits.events,
            );
            failure.window = Some(window);
            failure.samples = samples;
            failure.truncated = truncated;
            failure
        });
    }
    failures.finish()
}

/// A reference file and the tolerances a trace is held to.
struct Diff<'a> {
    reference: &'a Path,
    signals: Option<&'a [String]>,
    time_tol_fs: Option<u64>,
    abs_tol: f64,
    rel_tol: f64,
}

impl<'a> Diff<'a> {
    fn of(check: &'a Check) -> Option<Self> {
        let Check::Diff {
            reference,
            signals,
            time_tol_fs,
            abs_tol,
            rel_tol,
        } = check
        else {
            return None;
        };
        Some(Self {
            reference,
            signals: signals.as_deref(),
            time_tol_fs: *time_tol_fs,
            abs_tol: *abs_tol,
            rel_tol: *rel_tol,
        })
    }
}

fn reference_diff(
    frame: &Frame,
    check: &Check,
    unit: Unit<'_>,
    references: &References,
) -> Outcome {
    let Some(diff) = Diff::of(check) else {
        return misrouted(frame);
    };
    let reference = match references.get(diff.reference) {
        Some(Ok(reference)) => reference,
        Some(Err((reason, message))) => {
            return Outcome::Errored(frame.fault(None, *reason, message))
        }
        None => {
            return Outcome::Errored(frame.fault(
                None,
                Problem::CannotRead,
                format!("cannot read the reference `{}`", diff.reference.display()),
            ));
        }
    };
    let kind = |unit: &Unit<'_>| match unit {
        Unit::Vcd { .. } => "VCD trace",
        Unit::Raw { .. } => "rawfile plot",
    };
    match (reference, unit) {
        (Loaded::Vcd(reference), Unit::Vcd { trace, .. }) => {
            diff_vcd_traces(frame, &diff, reference, trace)
        }
        (Loaded::Raw(reference), Unit::Raw { index, plot, .. }) => {
            diff_raw(frame, &diff, reference, index, plot)
        }
        (reference, _) => Outcome::Errored(frame.fault(
            None,
            Problem::Unsupported,
            format!(
                "the reference `{}` is a {}, and {} is a {}",
                diff.reference.display(),
                match reference {
                    Loaded::Vcd(_) => "VCD trace",
                    Loaded::Raw(_) => "rawfile",
                },
                frame.place(),
                kind(&unit)
            ),
        )),
    }
}

fn diff_vcd_traces(
    frame: &Frame,
    diff: &Diff,
    reference: &model::Trace,
    candidate: &model::Trace,
) -> Outcome {
    let options = VcdDiffOptions {
        time_tol_fs: diff.time_tol_fs.unwrap_or(0),
        real_abs_tol: diff.abs_tol,
        real_rel_tol: diff.rel_tol,
        max_mismatches: frame.limits.counterexamples,
        signals: diff.signals.map(|signals| signals.to_vec()),
    };
    let report = match diff_vcd(reference, candidate, &options) {
        Ok(report) => report,
        Err(err) => return Outcome::Errored(diff_fault(frame, err)),
    };
    // diff_vcd validated both scales and clipped the comparison to both traces.
    let reference_tick = tick(reference);
    let candidate_tick = tick(candidate);
    let coordinate = |fs: u128| {
        if reference_tick == candidate_tick {
            Time::Tick((fs / candidate_tick) as u64)
        } else {
            Time::Femtoseconds(fs)
        }
    };
    let failures = report
        .mismatches
        .iter()
        .map(|mismatch| {
            let mut failure = frame.failure(&mismatch.signal, Violation::ReferenceMismatch);
            if let VcdMismatchKind::Width { expected, actual } = mismatch.kind {
                failure.expected = Some(Sample::Count(expected as u64));
                failure.actual = Some(Sample::Count(actual as u64));
            }
            if let Some(interval) = mismatch.window {
                failure.at = Some(coordinate(interval.start));
                failure.window = Some(Window {
                    start: coordinate(interval.start),
                    end: coordinate(interval.end),
                });
                let value = |trace: &model::Trace, at| {
                    find_declaration(trace, &mismatch.signal)
                        .ok()
                        .and_then(|declaration| trace.value_at(declaration.signal, at))
                        .map(logic_text)
                };
                failure.expected = value(reference, (interval.start / reference_tick) as u64);
                failure.actual = value(candidate, (interval.start / candidate_tick) as u64);
                if let Ok(declaration) = find_declaration(candidate, &mismatch.signal) {
                    let (samples, truncated) = vcd_slice(
                        candidate,
                        declaration.signal,
                        &mismatch.signal,
                        interval.start.div_ceil(candidate_tick) as u64,
                        (interval.end / candidate_tick) as u64,
                        frame.limits.events,
                        |tick| coordinate(u128::from(tick) * candidate_tick),
                    );
                    failure.samples = samples;
                    failure.truncated = truncated;
                }
            }
            failure
        })
        .collect();
    Outcome::from_failures(report.total_mismatches, failures)
}

/// One tick of a VCD trace, in femtoseconds.
fn tick(trace: &model::Trace) -> u128 {
    diff::tick_fs(trace).unwrap_or(1)
}

fn diff_raw(frame: &Frame, diff: &Diff, reference: &RawFile, index: usize, plot: &Plot) -> Outcome {
    if diff.time_tol_fs.is_some() {
        return Outcome::Errored(frame.fault(
            None,
            Problem::Unsupported,
            format!(
                "`time_tol_fs` applies to VCD traces; {} is compared on its shared scale",
                frame.place()
            ),
        ));
    }
    let Some(reference_plot) = reference.plot(index) else {
        return Outcome::Errored(frame.fault(
            None,
            Problem::UnknownPlot,
            format!(
                "the reference `{}` holds {}, so none pairs with {}",
                diff.reference.display(),
                plural(reference.plots().len(), "plot"),
                frame.place()
            ),
        ));
    };
    let names: Vec<&str> = match diff.signals {
        Some(signals) => {
            let mut seen = BTreeSet::new();
            signals
                .iter()
                .map(String::as_str)
                .filter(|&name| seen.insert(name))
                .collect()
        }
        None => {
            fn dependent_names(plot: &Plot) -> Result<BTreeSet<&str>, DiffError> {
                let scale = plot.variables()[0].name();
                let mut names = BTreeSet::from([scale]);
                for variable in &plot.variables()[1..] {
                    if !names.insert(variable.name()) {
                        return Err(DiffError::AmbiguousSignal(variable.name().to_owned()));
                    }
                }
                names.remove(scale);
                Ok(names)
            }
            let (candidate_names, reference_names) =
                match (dependent_names(plot), dependent_names(reference_plot)) {
                    (Ok(candidate), Ok(reference)) => (candidate, reference),
                    (Err(err), _) | (_, Err(err)) => {
                        return Outcome::Errored(diff_fault(frame, err))
                    }
                };
            if let Some(missing) = reference_names
                .symmetric_difference(&candidate_names)
                .next()
            {
                return Outcome::Errored(diff_fault(
                    frame,
                    DiffError::UnknownSignal((*missing).to_owned()),
                ));
            }
            plot.variables()[1..].iter().map(|v| v.name()).collect()
        }
    };
    if names.is_empty() {
        return Outcome::Errored(frame.fault(
            None,
            Problem::Unsupported,
            format!(
                "{} holds no variable beyond its scale to compare",
                frame.place()
            ),
        ));
    }
    let mut options = AnalogDiffOptions {
        abs_tol: diff.abs_tol,
        rel_tol: diff.rel_tol,
        start: None,
        end: None,
        max_mismatches: frame.limits.counterexamples,
    };
    let mut total = 0;
    let mut failures = Vec::new();
    for name in names {
        options.max_mismatches = frame.limits.counterexamples - failures.len();
        let report = diff_raw_plots_with_values(
            reference_plot,
            plot,
            name,
            &options,
            |interval, expected, actual| {
                let sample = |z: crate::spice_raw::Complex| {
                    if plot.is_complex() {
                        Sample::Complex(z.re, z.im)
                    } else {
                        Sample::Real(z.re)
                    }
                };
                let mut failure = frame.failure(name, Violation::ReferenceMismatch);
                failure.at = Some(Time::Real(interval.start));
                failure.window = Some(Window {
                    start: Time::Real(interval.start),
                    end: Time::Real(interval.end),
                });
                failure.expected = Some(sample(expected));
                failure.actual = Some(sample(actual));
                (failure.samples, failure.truncated) = raw_slice(
                    plot,
                    name,
                    (interval.start, interval.end),
                    frame.limits.events,
                );
                failures.push(failure);
            },
        );
        match report {
            Ok(report) => total += report.total_mismatches,
            Err(err) => return Outcome::Errored(diff_fault(frame, err)),
        }
    }
    Outcome::from_failures(total, failures)
}

/// The samples of a real or complex rawfile variable inside a window, on the
/// real part of the plot's scale.
fn raw_slice(plot: &Plot, name: &str, span: Span, max_events: usize) -> (Vec<Event>, bool) {
    let Some(signal) = plot.signal(name) else {
        return (Vec::new(), false);
    };
    match (plot.scale(), signal) {
        (Signal::Real(time), Signal::Real(value)) => {
            sample_slice(time, name, span.0, span.1, max_events, |index| {
                Sample::Real(value[index])
            })
        }
        (Signal::Complex(frequency), Signal::Complex(value)) => {
            let time: Vec<f64> = frequency.iter().map(|sample| sample.re).collect();
            sample_slice(&time, name, span.0, span.1, max_events, |index| {
                Sample::Complex(value[index].re, value[index].im)
            })
        }
        _ => (Vec::new(), false),
    }
}

fn diff_fault(frame: &Frame, err: DiffError) -> Fault {
    let (signal, reason) = match &err {
        DiffError::UnknownSignal(name) => (Some(name.clone()), Problem::UnknownSignal),
        DiffError::AmbiguousSignal(name) => (Some(name.clone()), Problem::AmbiguousSignal),
        DiffError::SkippedSignal { path, .. } | DiffError::StringSignal(path) => {
            (Some(path.clone()), Problem::Unsupported)
        }
        DiffError::MissingTimescale => (None, Problem::Unsupported),
        DiffError::InvalidTolerance => (None, Problem::InvalidMeasurement),
        DiffError::InvalidCaptureOptions(_) | DiffError::InvalidMarker(_) => {
            (None, Problem::DiffError)
        }
        DiffError::InvalidSamples(_) => (None, Problem::InvalidWaveform),
        DiffError::NoOverlap | DiffError::KindMismatch | DiffError::InvalidWindow => {
            (None, Problem::DiffError)
        }
    };
    frame.fault(signal.as_deref(), reason, err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retained_failures_build_evidence() {
        for limit in [0, 1] {
            let frame = Frame {
                path: "trace.vcd",
                plot: None,
                assertion: "reset",
                limits: Limits {
                    events: 1,
                    counterexamples: limit,
                },
            };
            let mut failures = frame.failures();
            let mut built = 0;
            for tick in 0..100 {
                failures.record(|| {
                    built += 1;
                    let mut failure = frame.failure("q", Violation::ValueMismatch);
                    failure.at = Some(Time::Tick(tick));
                    failure
                });
            }
            let Outcome::Failed { kept, omitted } = failures.finish() else {
                panic!("all ticks failed");
            };
            assert_eq!((built, kept.len(), omitted), (limit, limit, 100 - limit));
            if limit == 1 {
                assert_eq!(kept[0].at, Some(Time::Tick(0)));
            }
        }
    }

    #[test]
    fn a_number_json_cannot_write_is_its_name() {
        assert_eq!(
            serde_json::to_string(&Number(f64::NAN)).unwrap(),
            r#""NaN""#
        );
        assert_eq!(
            serde_json::to_string(&Number(f64::INFINITY)).unwrap(),
            r#""Infinity""#
        );
        assert_eq!(
            serde_json::to_string(&Number(f64::NEG_INFINITY)).unwrap(),
            r#""-Infinity""#
        );
        assert_eq!(serde_json::to_string(&Number(-0.5)).unwrap(), "-0.5");
        assert_eq!(
            serde_json::to_string(&Sample::Complex(f64::INFINITY, 0.0)).unwrap(),
            r#"{"re":"Infinity","im":0.0}"#
        );
    }

    #[test]
    fn a_short_literal_stands_for_the_extended_value() {
        let short = expected_value("1xz", 8).unwrap();
        assert_eq!(short, expected_value("000001xz", 8).unwrap());
        assert_eq!(logic_text(&short), Sample::Logic("000001xz".into()));
        let unknown = expected_value("x1xz", 8).unwrap();
        assert_eq!(logic_text(&unknown), Sample::Logic("xxxxx1xz".into()));
        assert_eq!(
            logic_text(&expected_value("1", 1).unwrap()),
            Sample::Logic("1".into())
        );
        for (literal, width) in [("01", 1), ("01010", 4), ("", 4)] {
            assert_eq!(expected_value(literal, width), None, "{literal:?}");
        }
    }

    #[test]
    fn a_window_shows_the_sample_either_side_of_a_violation() {
        let time = [0.0, 1.0, 3.0, 4.0];
        let value = [0.0, 5.0, -5.0, 0.0];
        let real = Real {
            time: &time,
            operands: vec![("v(out)".to_owned(), &value[..])],
            waves: vec![Waveform::new(&time, &value).unwrap()],
            samples: Samples::One(Waveform::new(&time, &value).unwrap()),
            combine: None,
        };
        let span = (0.0, 4.0);
        let extrema = |(start, end): Span| {
            real.measured(|wave| {
                wave.exact_extrema(TimeBound::Binary(start), TimeBound::Binary(end))
            })
        };
        let full = extrema(span);
        assert_eq!(full.max, (1.0, exact(5.0)));
        assert_eq!(full.min, (3.0, exact(-5.0)));
        assert_eq!(
            real.around(1.0, span),
            Window {
                start: Time::Real(0.0),
                end: Time::Real(3.0)
            }
        );
        assert_eq!(
            real.around(4.0, span),
            Window {
                start: Time::Real(3.0),
                end: Time::Real(4.0)
            }
        );
        let clipped = (1.5, 3.5);
        assert_eq!(extrema(clipped).max, (1.5, exact(2.5)));
        assert_eq!(
            real.around(1.5, clipped),
            Window {
                start: Time::Real(1.5),
                end: Time::Real(3.0)
            }
        );
    }

    #[test]
    fn extensions_match_without_case_or_dot_and_subdirectories_are_left_alone() {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "wavequery-assert-sweep-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("d.raw")).unwrap();
        for name in ["B.RAW", "a.raw", "c.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let found = sweep(&dir, Some(&[".RaW".to_owned()])).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        // Upper case sorts before lower case in byte order.
        assert_eq!(names, ["B.RAW", "a.raw"]);
    }
}
