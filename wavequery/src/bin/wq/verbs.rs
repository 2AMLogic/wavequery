//! The single-file verbs: what each asks of a file and how the answer is shaped.

use crate::args::{Bound, Delay, Margin, Pair, Selection, Side, Verb};
use crate::diagnostic::{Code, Diagnostic};
use crate::json::{sample, Context, Coordinate, Number, Quantity, Sample};
use crate::source::{in_scope, Data, Raw, Source, Vcd, VcdSelection};
use num_rational::BigRational;
use num_traits::ToPrimitive;
use serde::ser::SerializeStruct;
use serde::Serialize;
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt::Display;
use wavequery::ac::{self, LoopGain, Reason};
use wavequery::activity::{summarize, Error as ActivityError};
use wavequery::analog::{
    self, Combine, CrossingsIter, Edge, EventTime, NoTransition, SettlingEntry, TimeBound,
    TransitionSpec, Waveform,
};
use wavequery::eye;
use wavequery::model::{BitRange, SignalId, SkipReason, Trace, Transition, VarKind};
use wavequery::period::{
    self as analysis, crossing_marks, digital_marks, frequency_hz, Accumulator, Spread, Statistics,
};
use wavequery::sample::{
    self, clock_edges, edge_margins, real_samples, sample as sample_edges, Reading, RealSampleError,
};
use wavequery::spectrum::{self, Origin, Spec, Taper};
use wavequery::spice_raw::{Complex, Plot, Signal};

pub fn run<'a>(source: &'a Source, verb: &Verb) -> Result<impl Serialize + 'a, Diagnostic> {
    match verb {
        Verb::Info { limit } => Ok(info(source, *limit)),
        Verb::Signals {
            scope,
            filter,
            limit,
        } => signals(source, scope.as_deref(), filter.as_deref(), *limit),
        Verb::Slice {
            signals,
            start,
            end,
            max_events,
        } => slice(source, signals, start, end, *max_events),
        Verb::Transitions {
            signal,
            start,
            end,
            max_events,
        } => transitions(source, signal, *start, *end, *max_events),
        Verb::Sample {
            clock,
            signals,
            edge,
            reading,
            start,
            end,
            max_events,
        } => sample_vcd(
            source,
            &Sampling {
                clock,
                signals,
                edge: *edge,
                reading: *reading,
                start: *start,
                end: *end,
                max_events: *max_events,
            },
        ),
        Verb::Crossings {
            signal,
            pair,
            threshold,
            edge,
            hysteresis,
            start,
            end,
            limit,
        } => crossings(
            source,
            &Crossing {
                signal,
                pair: pair.as_ref(),
                threshold: *threshold,
                edge: *edge,
                hysteresis: *hysteresis,
                start: start.as_ref(),
                end: end.as_ref(),
                limit: *limit,
            },
        ),
        Verb::Integrate {
            signal,
            times,
            negate,
            start,
            end,
        } => integrate(
            source,
            signal,
            times.as_deref(),
            *negate,
            start.as_ref(),
            end.as_ref(),
        ),
        Verb::Measure {
            signal,
            pair,
            start,
            end,
            settling,
            overshoot,
        } => measure(
            source,
            signal,
            pair.as_ref(),
            start.as_ref(),
            end.as_ref(),
            *settling,
            *overshoot,
        ),
        Verb::Slew {
            signal,
            pair,
            start,
            end,
            spec,
        } => slew(
            source,
            signal,
            pair.as_ref(),
            start.as_ref(),
            end.as_ref(),
            spec,
        ),
        Verb::Eye {
            signal,
            pair,
            ui,
            phase,
            clock,
        } => eye_report(source, signal, pair.as_ref(), *ui, *phase, clock.as_deref()),
        Verb::Period {
            signal,
            pair,
            threshold,
            hysteresis,
            edge,
            start,
            end,
        } => period(
            source,
            &PeriodQuery {
                signal,
                pair: pair.as_ref(),
                threshold: *threshold,
                hysteresis: *hysteresis,
                edge: *edge,
                start: start.as_ref(),
                end: end.as_ref(),
            },
        ),
        Verb::Delay(query) => delay(source, query),
        Verb::Margin(query) => margin(source, query),
        Verb::Spectrum(query) => spectrum(
            source,
            &SpectrumQuery {
                signal: &query.signal,
                clock: query.clock.as_deref(),
                edge: query.edge,
                reading: query.reading,
                signed: query.signed,
                fundamental: query.fundamental,
                taper: query.taper,
                start: query.start.as_ref(),
                end: query.end.as_ref(),
                limit: query.limit,
            },
        ),
        Verb::Ac {
            signal,
            reference,
            at,
            loop_gain,
            limit,
        } => ac(
            source,
            signal,
            reference.as_deref(),
            *at,
            *loop_gain,
            *limit,
        ),
        Verb::Activity {
            selection,
            start,
            end,
            limit,
            max_distinct,
        } => activity(source, selection, *start, *end, *limit, *max_distinct),
        Verb::Diff(_) | Verb::Assert(_) => {
            unreachable!(
                "`diff` reads two files and `assert` a manifest; see `compare` and `assert`"
            )
        }
    }
}

/// The answer to a query: one JSON document.
#[derive(Serialize)]
#[serde(untagged)]
enum Report<'a> {
    InfoVcd(InfoVcd<'a>),
    InfoRaw(InfoRaw<'a>),
    SignalsVcd(SignalsVcd<'a>),
    SignalsRaw(SignalsRaw<'a>),
    Slice(Slice<'a>),
    Transitions(Transitions<'a>),
    Sampled(Sampled<'a>),
    Crossings(Crossings<'a>),
    Measure(Measure<'a>),
    Integral(IntegralReport<'a>),
    Slew(Slew<'a>),
    Eye(Box<EyeReport<'a>>),
    Period(Box<Period<'a>>),
    Delay(DelayReport<'a>),
    Margin(MarginReport<'a>),
    Activity(Activity<'a>),
    Spectrum(Box<Spectrum<'a>>),
    Ac(Box<Ac<'a>>),
}

#[derive(Serialize)]
struct Spectrum<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    /// Present with `--clock`, as are `edge`, `reading` and `signed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    clock: Option<SliceSignal>,
    signal: SliceSignal,
    #[serde(skip_serializing_if = "Option::is_none")]
    edge: Option<Edge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reading: Option<Reading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signed: Option<bool>,
    start: Coordinate,
    end: Coordinate,
    limit: usize,
    taper: Taper,
    points: usize,
    /// In the units of `start` and `end`: ticks for a VCD, seconds for a
    /// rawfile.
    interval: Number,
    nyquist_hz: Number,
    fundamental_hz: Number,
    #[serde(rename = "fundamental_source")]
    origin: Origin,
    cycles: Number,
    /// `fractional_cycles` when the given fundamental does not fit the
    /// window a whole number of times.
    warning: Option<&'static str>,
    dc: Number,
    harmonics: Vec<Harmonic>,
    truncated: bool,
    harmonic_count: usize,
    signal_power: Number,
    harmonic_power: Number,
    noise_power: Number,
    spur: Option<Spur>,
    thd_db: Number,
    snr_db: Number,
    sinad_db: Number,
    sfdr_db: Number,
    enob: Number,
    resample: Resample,
}

#[derive(Serialize)]
struct Harmonic {
    /// 1 is the fundamental.
    n: usize,
    bin: usize,
    hz: Number,
    amplitude: Number,
    /// Of the cosine at `start`.
    phase_rad: Number,
}

#[derive(Serialize)]
struct Spur {
    bin: usize,
    hz: Number,
    amplitude: Number,
    /// The harmonic it is, or `null` for a tone that is no harmonic.
    harmonic: Option<usize>,
}

#[derive(Serialize)]
struct Resample {
    method: &'static str,
    interpolated: usize,
    estimated_error: Number,
}

#[derive(Serialize)]
struct InfoVcd<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    date: Option<&'a str>,
    version: Option<&'a str>,
    /// The last timestamp in the file, in ticks.
    end_time: u64,
    scopes: usize,
    /// The number of declarations, aliases included.
    signals: usize,
}

#[derive(Serialize)]
struct InfoRaw<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    limit: usize,
    plots: Vec<PlotInfo<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct PlotInfo<'a> {
    index: usize,
    plotname: &'a str,
    title: &'a str,
    date: Option<&'a str>,
    flags: &'a [String],
    points: usize,
    variables: usize,
    /// The first variable, with the first and the last sample of it.
    scale: ScaleBounds<'a>,
}

#[derive(Serialize)]
struct ScaleBounds<'a> {
    name: &'a str,
    kind: &'a str,
    start: Option<Sample<'a>>,
    end: Option<Sample<'a>>,
}

#[derive(Serialize)]
struct SignalsVcd<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    limit: usize,
    signals: Vec<DeclarationOut<'a>>,
    /// The enumeration tables the listed signals refer to, each once, in the
    /// order first referred to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    enums: Vec<EnumOut<'a>>,
    /// Whether `--limit` cut the signals or the labels of a table.
    truncated: bool,
}

#[derive(Serialize)]
struct DeclarationOut<'a> {
    /// The declaration's position in the file, which `#<n>` selects.
    index: usize,
    name: &'a str,
    kind: &'static str,
    width: usize,
    /// The declared bit range, `{"left":..,"right":..}` or `{"index":..}`.
    range: Option<BitRangeOut>,
    /// The enumeration the variable takes its values from, where the file
    /// says so: a position in the document's `enums`.
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    enumeration: Option<usize>,
    /// Present when a nine-value digit of this signal was read as a four-state one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    nine_value: bool,
    /// Why the signal holds no values, where the reader skipped them.
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<&'static str>,
}

#[derive(Serialize)]
struct EnumOut<'a> {
    name: &'a str,
    /// Each value with its label, in the file's order.
    labels: Vec<EnumLabelOut<'a>>,
    /// Present when `--limit` cut the labels.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

#[derive(Serialize)]
struct EnumLabelOut<'a> {
    value: &'a str,
    label: &'a str,
}

impl<'a> DeclarationOut<'a> {
    fn new(index: usize, name: &'a str, declaration: &'a wavequery::model::Declaration) -> Self {
        Self {
            index,
            name,
            kind: declaration.kind.name(),
            width: declaration.width,
            range: declaration.range.map(BitRangeOut::from),
            enumeration: declaration.enum_table,
            nine_value: declaration.nine_value,
            skipped: declaration.skipped.map(SkipReason::name),
        }
    }
}

/// The tables `signals` refer to, each once, with every reference rewritten
/// from a position in [`Trace::enums`] to one in the returned list. `limit`
/// bounds the labels of all of them together, so a large table, or many,
/// cannot make an unbounded document.
fn enum_tables<'a>(
    signals: &mut [DeclarationOut<'a>],
    trace: &'a Trace,
    limit: usize,
) -> Vec<EnumOut<'a>> {
    let mut positions = HashMap::new();
    let mut tables = Vec::new();
    let mut budget = limit;
    for signal in signals {
        let Some(at) = signal.enumeration else {
            continue;
        };
        let position = *positions.entry(at).or_insert_with(|| {
            let table = &trace.enums[at];
            let labels: Vec<EnumLabelOut> = table
                .labels
                .iter()
                .take(budget)
                .map(|label| EnumLabelOut {
                    value: &label.value,
                    label: &label.label,
                })
                .collect();
            budget -= labels.len();
            tables.push(EnumOut {
                name: &table.name,
                truncated: labels.len() < table.labels.len(),
                labels,
            });
            tables.len() - 1
        });
        signal.enumeration = Some(position);
    }
    tables
}

#[derive(Clone, Copy)]
enum BitRangeOut {
    Index(i64),
    Span(i64, i64),
}

impl From<BitRange> for BitRangeOut {
    fn from(range: BitRange) -> Self {
        match range {
            BitRange::Index(index) => Self::Index(index),
            BitRange::Range(left, right) => Self::Span(left, right),
        }
    }
}

impl Serialize for BitRangeOut {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Index(index) => {
                let mut range = serializer.serialize_struct("Index", 1)?;
                range.serialize_field("index", &index)?;
                range.end()
            }
            Self::Span(left, right) => {
                let mut range = serializer.serialize_struct("Span", 2)?;
                range.serialize_field("left", &left)?;
                range.serialize_field("right", &right)?;
                range.end()
            }
        }
    }
}

#[derive(Serialize)]
struct SignalsRaw<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    limit: usize,
    signals: Vec<VariableOut<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct VariableOut<'a> {
    index: usize,
    name: &'a str,
    kind: &'a str,
}

#[derive(Serialize)]
struct Slice<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    /// The selected signals, each once, in the order given.
    signals: Vec<SliceSignal>,
    start: Coordinate,
    end: Coordinate,
    max_events: usize,
    /// The value of each signal at `start`, in the order of `signals`.
    initial: Vec<Initial<'a>>,
    /// Ordered by coordinate, then by the order of `signals`.
    events: Vec<Event<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct SliceSignal {
    index: usize,
    name: String,
}

#[derive(Serialize)]
struct Initial<'a> {
    index: usize,
    signal: &'a str,
    /// `null` before the signal's first sample.
    value: Option<Sample<'a>>,
}

#[derive(Serialize)]
struct Event<'a> {
    at: Coordinate,
    index: usize,
    signal: &'a str,
    value: Sample<'a>,
}

#[derive(Serialize)]
struct Transitions<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    start: u64,
    end: u64,
    max_events: usize,
    events: Vec<Change<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct Change<'a> {
    at: u64,
    value: Sample<'a>,
}

#[derive(Serialize)]
struct Sampled<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    clock: SliceSignal,
    /// The selected signals, each once, in the order given.
    signals: Vec<SliceSignal>,
    edge: Edge,
    reading: Reading,
    start: u64,
    end: u64,
    max_events: usize,
    rows: Vec<EdgeRow<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct EdgeRow<'a> {
    at: u64,
    /// `rising` or `falling`.
    edge: Edge,
    /// `false` when the clock was `x` or `z` before the edge.
    clean: bool,
    /// In the order of `signals`; `null` before a signal's first value.
    values: Vec<Option<Sample<'a>>>,
}

#[derive(Serialize)]
struct Crossings<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    /// The second signal of a pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    /// How the pair is combined, `difference` or `mean`; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    threshold: Number,
    edge: Edge,
    hysteresis: Number,
    /// The ends of the sampled range unless given; `null` when the signal
    /// has no samples.
    start: Option<Coordinate>,
    end: Option<Coordinate>,
    limit: usize,
    /// Interpolated on the segment between two samples, in time order.
    crossings: Vec<Coordinate>,
    truncated: bool,
}

#[derive(Serialize)]
struct Measure<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    /// The second signal of a pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    /// How the pair is combined, `difference` or `mean`; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    start: Coordinate,
    end: Coordinate,
    min: Number,
    max: Number,
    peak_to_peak: Number,
    mean: Number,
    rms: Number,
    /// Present only when a target was given; `null` when the signal does
    /// not settle within the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    settling_time: Option<Option<Coordinate>>,
    /// Present only with `--overshoot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    overshoot: Option<Overshoot>,
}

/// How far a signal passes one level of its step.
#[derive(Serialize)]
struct Excursion {
    amount: Number,
    fraction: Number,
    /// The first coordinate of the window that holds the excursion; `null`
    /// when the excursion is zero.
    at: Option<Coordinate>,
}

#[derive(Serialize)]
struct Overshoot {
    initial_level: Number,
    final_level: Number,
    /// This and `undershoot` are `null` when `reason` is not.
    overshoot: Option<Excursion>,
    undershoot: Option<Excursion>,
    /// Why the window holds no step to measure against.
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct Slew<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    /// The second signal of a pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    /// How the pair is combined, `difference` or `mean`; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    start: Coordinate,
    end: Coordinate,
    low_level: Number,
    high_level: Number,
    low_fraction: Number,
    high_fraction: Number,
    /// This and the rest up to `average_slope` are `null` when `reason` is not.
    direction: Option<Edge>,
    from_level: Option<Number>,
    to_level: Option<Number>,
    from_time: Option<Coordinate>,
    to_time: Option<Coordinate>,
    transition_time: Option<Number>,
    average_slope: Option<Number>,
    /// Why the window holds no complete transition.
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct Period<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    /// The second signal of a pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    /// How the pair is combined, `difference` or `mean`; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    /// `null` for a one-bit signal, as `hysteresis` is.
    threshold: Option<Number>,
    hysteresis: Option<Number>,
    edge: Edge,
    start: Option<Coordinate>,
    end: Option<Coordinate>,
    periods: u64,
    unpaired_periods: u64,
    /// The `x` and `z` stretches of a one-bit signal that reach the window.
    unknown_intervals: u64,
    period: Option<SpreadOut>,
    high_time: Option<SpreadOut>,
    low_time: Option<SpreadOut>,
    /// `null` for a VCD without a timescale.
    frequency_hz: Option<Number>,
    duty_cycle: Option<Number>,
    period_population_stddev: Option<Number>,
    max_adjacent_period_change: Option<Number>,
    shortest_period_start: Option<Coordinate>,
    longest_period_start: Option<Coordinate>,
}

#[derive(Serialize)]
struct SpreadOut {
    min: Number,
    max: Number,
    mean: Number,
}

impl From<Spread> for SpreadOut {
    fn from(spread: Spread) -> Self {
        Self {
            min: Number(spread.min),
            max: Number(spread.max),
            mean: Number(spread.mean),
        }
    }
}

#[derive(Serialize)]
struct DelayReport<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    trigger: SideOut,
    response: SideOut,
    /// The window of the trigger edges: whole ticks for a one-bit trigger,
    /// else the sampled range unless given; `null` without samples.
    start: Option<Coordinate>,
    end: Option<Coordinate>,
    limit: usize,
    /// Every trigger edge without a response at or after it, listed or not.
    unmatched: u64,
    /// `null` when no trigger has a response.
    delay: Option<Summary>,
    /// Ordered by trigger time.
    delays: Vec<DelayRow>,
    /// Ordered by time.
    unmatched_triggers: Vec<Coordinate>,
    truncated: bool,
}

#[derive(Serialize)]
struct SideOut {
    index: usize,
    name: String,
    /// The second signal of a pair; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    /// How the pair is combined, `difference` or `mean`; absent for one signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    edge: Edge,
    /// `null` for a one-bit signal.
    threshold: Option<Number>,
}

#[derive(Serialize)]
struct DelayRow {
    trigger: Coordinate,
    response: Coordinate,
    delay: Quantity,
}

#[derive(Serialize)]
struct MarginReport<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    clock: SliceSignal,
    data: SliceSignal,
    edge: Edge,
    start: u64,
    end: u64,
    limit: usize,
    /// The selected clock edges, listed or not.
    edges: u64,
    /// `null` when the data is unknown or not yet written at every edge.
    setup: Option<Summary>,
    /// `null` when no edge has known data and a later data change.
    hold: Option<Summary>,
    /// One per selected clock edge, in time order.
    rows: Vec<MarginRow>,
    truncated: bool,
}

#[derive(Serialize)]
struct MarginRow {
    at: u64,
    /// `null` when the data is unknown at the edge or was not written before it.
    setup: Option<Quantity>,
    /// `null` when the data is unknown at the edge or never changes after it.
    hold: Option<Quantity>,
}

#[derive(Serialize)]
struct Activity<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    /// The closed window, in whole ticks.
    start: u64,
    end: u64,
    /// The duration of the window in seconds: `null` when it has none or the
    /// trace has no timescale, as is every `*_per_second` field then.
    seconds: Option<Number>,
    /// The most bits the report describes.
    limit: usize,
    max_distinct: usize,
    /// The selected signals that hold no logic value, a `real` or an `event`.
    skipped: usize,
    /// One per summarised signal, in selection order.
    signals: Vec<SignalActivity>,
    /// `true` when the limit left a selected signal out.
    truncated: bool,
}

#[derive(Serialize)]
struct SignalActivity {
    index: usize,
    name: String,
    width: usize,
    /// Every change of the value inside the window, zero-width ones included.
    changes: u64,
    /// The changes whose value another change at the same tick replaced.
    zero_width: u64,
    /// `null` without a change.
    first_change: Option<u64>,
    last_change: Option<u64>,
    changes_per_second: Option<Number>,
    zero_width_per_second: Option<Number>,
    /// Rising and falling edges over every bit.
    known_toggles: u64,
    toggles_per_second: Option<Number>,
    /// The distinct values held or written in the window; a lower bound once
    /// `distinct_values_lower_bound` is `true`.
    distinct_values: usize,
    distinct_values_lower_bound: bool,
    /// One per bit, least significant first.
    bits: Vec<BitActivity>,
}

#[derive(Serialize)]
struct BitActivity {
    bit: usize,
    rising: u64,
    falling: u64,
    rising_per_second: Option<Number>,
    falling_per_second: Option<Number>,
    /// Elapsed ticks at `0`, `1`, `x` and `z`; they sum to `end - start`.
    dwell_ticks: Dwell,
}

#[derive(Serialize)]
struct Dwell {
    #[serde(rename = "0")]
    zero: u64,
    #[serde(rename = "1")]
    one: u64,
    x: u64,
    z: u64,
}

/// The count, extremes and mean of some durations, and where each extreme
/// was measured.
#[derive(Serialize)]
struct Summary {
    count: u64,
    min: Quantity,
    max: Quantity,
    mean: Quantity,
    /// The first, in time order, of the edges with the least duration.
    min_at: Coordinate,
    max_at: Coordinate,
}

fn info<'a>(source: &'a Source, limit: usize) -> Report<'a> {
    match &source.data {
        Data::Vcd(vcd) => Report::InfoVcd(InfoVcd {
            context: source.context(),
            date: vcd.trace.date.as_deref(),
            version: vcd.trace.version.as_deref(),
            end_time: vcd.trace.end_time,
            scopes: vcd.trace.scopes().len(),
            signals: vcd.names.len(),
        }),
        Data::Raw(raw) => {
            let plots = raw.file.plots();
            let shown = plots.len().min(limit);
            Report::InfoRaw(InfoRaw {
                context: source.context(),
                limit,
                plots: plots[..shown]
                    .iter()
                    .enumerate()
                    .map(|(index, plot)| plot_info(index, plot))
                    .collect(),
                truncated: plots.len() > shown,
            })
        }
    }
}

fn plot_info<'a>(index: usize, plot: &'a Plot) -> PlotInfo<'a> {
    let scale = plot.scale();
    let first = plot.variables().first();
    let last = plot.num_points().checked_sub(1);
    PlotInfo {
        index,
        plotname: plot.plotname(),
        title: plot.title(),
        date: plot.date(),
        flags: plot.flags(),
        points: plot.num_points(),
        variables: plot.variables().len(),
        scale: ScaleBounds {
            name: first.map_or("", |variable| variable.name()),
            kind: first.map_or("", |variable| variable.kind()),
            start: sample(scale, 0),
            end: last.and_then(|last| sample(scale, last)),
        },
    }
}

fn signals<'a>(
    source: &'a Source,
    scope: Option<&str>,
    filter: Option<&str>,
    limit: usize,
) -> Result<Report<'a>, Diagnostic> {
    let matching = |name: &str| filter.is_none_or(|text| name.contains(text));
    Ok(match &source.data {
        Data::Vcd(vcd) => {
            let mut signals: Vec<DeclarationOut> = vcd
                .names
                .iter()
                .zip(vcd.trace.declarations())
                .enumerate()
                .filter(|(_, (name, declaration))| {
                    scope.is_none_or(|prefix| in_scope(&vcd.trace, declaration, prefix))
                        && matching(name)
                })
                .map(|(index, (name, declaration))| DeclarationOut::new(index, name, declaration))
                .take(limit.saturating_add(1))
                .collect();
            let cut = signals.len() > limit;
            signals.truncate(limit);
            let enums = enum_tables(&mut signals, &vcd.trace, limit);
            let truncated = cut || enums.iter().any(|table| table.truncated);
            Report::SignalsVcd(SignalsVcd {
                context: source.context(),
                limit,
                signals,
                enums,
                truncated,
            })
        }
        Data::Raw(raw) => {
            if scope.is_some() {
                return Err(Code::Unsupported.with(format!(
                    "`--scope` names a VCD scope; `{}` holds a SPICE rawfile",
                    source.file
                )));
            }
            let mut signals: Vec<VariableOut> = raw
                .plot()
                .variables()
                .iter()
                .enumerate()
                .filter(|(_, variable)| matching(variable.name()))
                .map(|(index, variable)| VariableOut {
                    index,
                    name: variable.name(),
                    kind: variable.kind(),
                })
                .take(limit.saturating_add(1))
                .collect();
            let truncated = signals.len() > limit;
            signals.truncate(limit);
            Report::SignalsRaw(SignalsRaw {
                context: source.context(),
                limit,
                signals,
                truncated,
            })
        }
    })
}

fn slice<'a>(
    source: &'a Source,
    names: &[String],
    start: &Bound,
    end: &Bound,
    max_events: usize,
) -> Result<Report<'a>, Diagnostic> {
    let slice = match &source.data {
        Data::Vcd(vcd) => vcd_slice(
            source,
            vcd,
            names,
            start.tick("start")?,
            end.tick("end")?,
            max_events,
        )?,
        Data::Raw(raw) => raw_slice(source, raw, names, start.real, end.real, max_events)?,
    };
    Ok(Report::Slice(slice))
}

/// Every named signal once. Aliases of one signal share its timeline, so the
/// first name that selects it stands for all of them.
fn select_unique<T>(
    names: &[String],
    select: impl Fn(&str) -> Result<T, Diagnostic>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Vec<T>, Diagnostic> {
    let mut selected = Vec::new();
    for name in names {
        let found = select(name)?;
        if !selected.iter().any(|earlier| same(earlier, &found)) {
            selected.push(found);
        }
    }
    Ok(selected)
}

/// A window that ends where it starts or later. Both ends are included.
fn window<T: PartialOrd + Display + Copy>(start: T, end: T) -> Result<(T, T), Diagnostic> {
    (start <= end).then_some((start, end)).ok_or_else(|| {
        Code::InvalidWindow.with(format!("`--start` {start} is after `--end` {end}"))
    })
}

fn vcd_slice<'a>(
    source: &'a Source,
    vcd: &'a Vcd,
    names: &[String],
    start: u64,
    end: u64,
    max_events: usize,
) -> Result<Slice<'a>, Diagnostic> {
    let (start, end) = window(start, end)?;
    let selected = select_unique(
        names,
        |name| vcd.select(&source.file, name),
        |a, b| a.signal == b.signal,
    )?;
    let trace = &vcd.trace;
    let initial = selected
        .iter()
        .map(|selection| Initial {
            index: selection.index,
            signal: vcd.names[selection.index].as_str(),
            value: trace.value_at(selection.signal, start).map(Sample::Logic),
        })
        .collect();
    let timelines: Vec<&[Transition]> = selected
        .iter()
        .map(|selection| trace.transitions(selection.signal).unwrap_or(&[]))
        .collect();
    let mut pending = BinaryHeap::new();
    for (order, changes) in timelines.iter().enumerate() {
        let index = changes.partition_point(|change| change.time < start);
        if let Some(change) = changes.get(index).filter(|change| change.time <= end) {
            pending.push(Reverse((change.time, order, index)));
        }
    }
    let mut events = Vec::new();
    let mut truncated = false;
    while let Some(Reverse((at, order, index))) = pending.pop() {
        if events.len() == max_events {
            truncated = true;
            break;
        }
        let changes = timelines[order];
        events.push(Event {
            at: Coordinate::Tick(at),
            index: selected[order].index,
            signal: vcd.names[selected[order].index].as_str(),
            value: Sample::Logic(&changes[index].value),
        });
        if let Some(next) = changes.get(index + 1).filter(|change| change.time <= end) {
            pending.push(Reverse((next.time, order, index + 1)));
        }
    }
    Ok(Slice {
        context: source.context(),
        signals: selected
            .into_iter()
            .map(|selection| SliceSignal {
                index: selection.index,
                name: selection.name,
            })
            .collect(),
        start: Coordinate::Tick(start),
        end: Coordinate::Tick(end),
        max_events,
        initial,
        events,
        truncated,
    })
}

/// A `sample` query as the command line asks it.
struct Sampling<'q> {
    clock: &'q str,
    signals: &'q [String],
    edge: Edge,
    reading: Reading,
    start: Option<u64>,
    end: Option<u64>,
    max_events: usize,
}

fn sample_vcd<'a>(source: &'a Source, query: &Sampling<'_>) -> Result<Report<'a>, Diagnostic> {
    let vcd = source.vcd("sample")?;
    let clock = vcd.select_numeric(&source.file, query.clock)?;
    let width = vcd.trace.declarations()[clock.index].width;
    if clock.real || width != 1 {
        let what = if clock.real {
            "a real signal".to_owned()
        } else {
            format!("{width} bits wide")
        };
        return Err(Code::Unsupported.with(format!(
            "`{}` is {what}; a clock is a one-bit signal",
            clock.name
        )));
    }
    let (start, end) = window(
        query.start.unwrap_or(0),
        query.end.unwrap_or(vcd.trace.end_time),
    )?;
    let selected = select_unique(
        query.signals,
        |name| vcd.select(&source.file, name),
        |a, b| a.signal == b.signal,
    )?;
    let ids: Vec<_> = selected.iter().map(|selection| selection.signal).collect();
    let table = sample_edges(
        &vcd.trace,
        clock.signal,
        &ids,
        query.edge,
        query.reading,
        start,
        end,
        query.max_events,
    );
    Ok(Report::Sampled(Sampled {
        context: source.context(),
        clock: SliceSignal {
            index: clock.index,
            name: clock.name,
        },
        signals: selected
            .into_iter()
            .map(|selection| SliceSignal {
                index: selection.index,
                name: selection.name,
            })
            .collect(),
        edge: query.edge,
        reading: query.reading,
        start,
        end,
        max_events: query.max_events,
        rows: table
            .rows
            .into_iter()
            .map(|row| EdgeRow {
                at: row.edge.time,
                edge: row.edge.direction,
                clean: row.edge.clean,
                values: row
                    .values
                    .into_iter()
                    .map(|value| value.map(Sample::Logic))
                    .collect(),
            })
            .collect(),
        truncated: table.truncated,
    }))
}

fn raw_slice<'a>(
    source: &'a Source,
    raw: &'a Raw,
    names: &[String],
    start: f64,
    end: f64,
    max_events: usize,
) -> Result<Slice<'a>, Diagnostic> {
    let (start, end) = window(start, end)?;
    let selected = select_unique(
        names,
        |name| raw.select(&source.file, name),
        |a, b| a.index == b.index,
    )?;
    let plot = raw.plot();
    let scale = plot.scale();
    let mut initial_point = None;
    let mut in_window = Vec::new();
    for point in 0..plot.num_points() {
        let Some(value) = sample(scale, point) else {
            continue;
        };
        let x = value.re();
        // Keep the first exact sample, or the last sample at the closest
        // lower coordinate. File order alone says nothing about the axis.
        if x <= start && initial_point.is_none_or(|(_, best)| x > best || (x == best && x < start))
        {
            initial_point = Some((point, x));
        }
        if (start..=end).contains(&x) {
            in_window.push((x, point, value));
        }
    }
    // In-window coordinates are finite. Stable sorting retains file order
    // for repeated coordinates, including signed zeros.
    in_window.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("finite coordinates"));
    let selected_samples: Vec<_> = selected
        .iter()
        .map(|selection| plot.signal_at(selection.index))
        .collect();
    let initial = selected
        .iter()
        .zip(&selected_samples)
        .map(|(selection, signal)| Initial {
            index: selection.index,
            signal: plot.variables()[selection.index].name(),
            value: initial_point.and_then(|(point, _)| sample((*signal)?, point)),
        })
        .collect();
    let mut events = Vec::new();
    let mut truncated = false;
    'coordinates: for group in in_window.chunk_by(|a, b| a.0 == b.0) {
        for (selection, &signal) in selected.iter().zip(&selected_samples) {
            let Some(signal) = signal else {
                continue;
            };
            for &(_, point, coordinate) in group {
                let (Some(at), Some(value)) = (coordinate.coordinate(), sample(signal, point))
                else {
                    continue;
                };
                if events.len() == max_events {
                    truncated = true;
                    break 'coordinates;
                }
                events.push(Event {
                    at,
                    index: selection.index,
                    signal: plot.variables()[selection.index].name(),
                    value,
                });
            }
        }
    }
    Ok(Slice {
        context: source.context(),
        signals: selected
            .into_iter()
            .map(|selection| SliceSignal {
                index: selection.index,
                name: selection.name,
            })
            .collect(),
        start: Coordinate::Real(start),
        end: Coordinate::Real(end),
        max_events,
        initial,
        events,
        truncated,
    })
}

fn transitions<'a>(
    source: &'a Source,
    name: &str,
    start: Option<u64>,
    end: Option<u64>,
    max_events: usize,
) -> Result<Report<'a>, Diagnostic> {
    let vcd = source.vcd("transitions")?;
    let selection = vcd.select(&source.file, name)?;
    let (start, end) = window(start.unwrap_or(0), end.unwrap_or(vcd.trace.end_time))?;
    let changes = vcd.trace.transitions(selection.signal).unwrap_or(&[]);
    let first = changes.partition_point(|change| change.time < start);
    let mut events: Vec<Change> = changes[first..]
        .iter()
        .filter(|change| change.time <= end)
        .take(max_events.saturating_add(1))
        .map(|change| Change {
            at: change.time,
            value: Sample::Logic(&change.value),
        })
        .collect();
    let truncated = events.len() > max_events;
    events.truncate(max_events);
    Ok(Report::Transitions(Transitions {
        context: source.context(),
        signal: selection.name,
        start,
        end,
        max_events,
        events,
        truncated,
    }))
}

/// The signals a report names: one, or one combined with another.
#[derive(Clone)]
struct Subject {
    /// The `--signal` the query names.
    signal: String,
    /// The second signal of a pair, which `combine` says how the first is
    /// combined with; both absent for one signal.
    with: Option<String>,
    combine: Option<Combine>,
}

/// The samples of `signal` for `verb`, with those of the second signal of
/// its `pair`: what the analog verbs measure.
enum Waves<'a> {
    One(Wave<'a>),
    Pair { first: Wave<'a>, second: Wave<'a> },
}

/// Resolves the signal a measurement runs on, alone or with the second
/// signal of `pair`. Both must be real, in the one selected plot.
fn resolve<'a>(
    source: &'a Source,
    verb: &str,
    signal: &str,
    pair: Option<&Pair>,
) -> Result<(Subject, Waves<'a>), Diagnostic> {
    let first = waveform(source, verb, signal)?;
    let Some(pair) = pair else {
        return Ok((
            Subject {
                signal: first.name,
                with: None,
                combine: None,
            },
            Waves::One(first.wave),
        ));
    };
    let second = waveform(source, verb, &pair.other)?;
    Ok((
        Subject {
            signal: first.name,
            with: Some(second.name),
            combine: Some(pair.combine),
        },
        Waves::Pair {
            first: first.wave,
            second: second.wave,
        },
    ))
}

/// `first` combined with `second` as `subject` says, over the overlap of
/// their sampled ranges.
fn paired(
    source: &Source,
    subject: &Subject,
    first: &Wave<'_>,
    second: &Wave<'_>,
) -> Result<analog::Pair, Diagnostic> {
    let combine = subject.combine.expect("a pair combines");
    let first = first.validated(&subject.signal, &source.file)?;
    let second_name = subject.with.as_deref().expect("a pair names two");
    let second = second.validated(second_name, &source.file)?;
    first.pair(&second, combine).map_err(|error| match error {
        error @ analog::Error::NoOverlap { .. } => Code::InvalidWindow.with(format!(
            "`{}` and `{second_name}` of `{}`: {error}",
            subject.signal, source.file
        )),
        error => analog_failure(&subject.signal, &source.file, error),
    })
}

/// A pair is defined on the overlap of its signals only, so a window of one,
/// which the event verbs do not otherwise hold to the samples, must lie in it.
fn pair_window(
    source: &Source,
    subject: &Subject,
    time: &[f64],
    (start, end): (Option<f64>, Option<f64>),
    (lower, upper): (&Option<AnalogBound>, &Option<AnalogBound>),
) -> Result<(), Diagnostic> {
    let (Some(&first), Some(&last), Some(start), Some(end)) =
        (time.first(), time.last(), start, end)
    else {
        return Ok(());
    };
    if TimeBound::Binary(first) <= measurement_bound(start, lower.as_ref())
        && measurement_bound(end, upper.as_ref()) <= TimeBound::Binary(last)
    {
        return Ok(());
    }
    let error = analog::Error::Window { start, end };
    Err(analog_failure(&subject.signal, &source.file, error))
}

/// What `crossings` searches for: the signal, the level and its band.
struct Crossing<'a> {
    signal: &'a str,
    pair: Option<&'a Pair>,
    threshold: f64,
    edge: Edge,
    hysteresis: f64,
    start: Option<&'a Bound>,
    end: Option<&'a Bound>,
    limit: usize,
}

fn crossings<'a>(source: &'a Source, crossing: &Crossing<'_>) -> Result<Report<'a>, Diagnostic> {
    let (subject, waves) = resolve(source, "crossings", crossing.signal, crossing.pair)?;
    match waves {
        Waves::One(wave) => {
            let waveform = wave.validated(&subject.signal, &source.file)?;
            crossings_on(source, &waveform, &subject, crossing)
        }
        Waves::Pair { first, second } => {
            let pair = paired(source, &subject, &first, &second)?;
            let samples = pair.samples();
            let waveform = pair
                .waveform(&samples)
                .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
            crossings_on(source, &waveform, &subject, crossing)
        }
    }
}

fn crossings_on<'a, S: analog::Sample>(
    source: &'a Source,
    waveform: &Waveform<'_, S>,
    subject: &Subject,
    crossing: &Crossing<'_>,
) -> Result<Report<'a>, Diagnostic> {
    let Crossing {
        threshold,
        edge,
        hysteresis,
        start,
        end,
        limit,
        ..
    } = *crossing;
    let time = waveform.time();
    let (lower, upper) = analog_bounds(source, start, end)?;
    let start = lower
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.first().copied());
    let end = upper
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.last().copied());
    if let (Some(start), Some(end)) = (start, end) {
        window(start, end)?;
    }
    if subject.with.is_some() {
        pair_window(source, subject, time, (start, end), (&lower, &upper))?;
    }
    let mut search = waveform
        .crossings(threshold)
        .edge(edge)
        .hysteresis(hysteresis)
        .iter()
        .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
    let vcd = matches!(source.data, Data::Vcd(_));
    let bounds = [lower.as_ref(), upper.as_ref()];
    let (hits, truncated) = hits_in_window(
        || search.next_crossing(),
        lower.as_ref(),
        upper.as_ref(),
        limit,
    );
    let crossings = hits
        .iter()
        .map(|&hit| event_coordinate(vcd, hit, "crossing", bounds))
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    Ok(Report::Crossings(Crossings {
        context: source.context(),
        signal: subject.signal.clone(),
        with: subject.with.clone(),
        combine: subject.combine,
        threshold: Number(threshold),
        edge,
        hysteresis: Number(hysteresis),
        start: start.map(|t| reported_bound(vcd, t, lower.as_ref())),
        end: end.map(|t| reported_bound(vcd, t, upper.as_ref())),
        limit,
        crossings,
        truncated,
    }))
}

/// The hits of `next` inside the closed window, and whether `limit` left an
/// unread one. `next` yields hits in nondecreasing time order, so
/// the first one past `upper` ends the search: none that follows can lie
/// inside the window. A hit equal to `upper` does not end it, because two
/// hits can share a timestamp. Hits before `lower` are still consumed, since
/// the hysteresis state of earlier samples is part of the search.
fn hits_in_window<S: analog::Sample>(
    mut next: impl FnMut() -> Option<EventTime<S>>,
    lower: Option<&AnalogBound>,
    upper: Option<&AnalogBound>,
    limit: usize,
) -> (Vec<EventTime<S>>, bool) {
    let mut hits = Vec::new();
    while let Some(hit) = next() {
        if upper.is_some_and(|b| b.compare_event(hit).is_gt()) {
            break;
        }
        if lower.is_none_or(|b| !b.compare_event(hit).is_lt()) {
            if hits.len() == limit {
                return (hits, true);
            }
            hits.push(hit);
        }
    }
    (hits, false)
}

#[derive(Serialize)]
struct IntegralReport<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    times: Option<String>,
    negate: bool,
    start: Coordinate,
    end: Coordinate,
    integral: Number,
    integral_unit: Option<String>,
    average: Number,
    average_unit: Option<String>,
}

fn integrate<'a>(
    source: &'a Source,
    signal: &str,
    times: Option<&str>,
    negate: bool,
    start: Option<&Bound>,
    end: Option<&Bound>,
) -> Result<Report<'a>, Diagnostic> {
    let first = waveform(source, "integrate", signal)?;
    let other = times
        .map(|name| waveform(source, "integrate", name))
        .transpose()?;
    let wave = first.wave.validated(&first.name, &source.file)?;
    let factor = other
        .as_ref()
        .map(|s| s.wave.validated(&s.name, &source.file))
        .transpose()?;
    let (lower, upper) = analog_bounds(source, start, end)?;
    for bound in [&lower, &upper].into_iter().flatten() {
        bound.check_measurement(&wave)?;
        if let Some(factor) = &factor {
            bound.check_measurement(factor)?;
        }
    }
    let result = wave
        .integrate(
            factor.as_ref(),
            lower.as_ref().map(AnalogBound::time),
            upper.as_ref().map(AnalogBound::time),
            negate,
        )
        .map_err(|error| analog_failure(&first.name, &source.file, error))?;
    let (integral_unit, average_unit) =
        integration_units(source, first.kind, other.as_ref()).unzip();
    let vcd = matches!(source.data, Data::Vcd(_));
    Ok(Report::Integral(IntegralReport {
        context: source.context(),
        signal: first.name,
        times: other.map(|s| s.name),
        negate,
        start: reported_bound(vcd, result.start, lower.as_ref()),
        end: reported_bound(vcd, result.end, upper.as_ref()),
        integral: Number(result.integral.to_f64().expect("rational converts")),
        integral_unit,
        average: Number(result.average.to_f64().expect("rational converts")),
        average_unit,
    }))
}

/// SI units from the rawfile's declared kinds on a time scale.
fn integration_units(
    source: &Source,
    kind: Option<&str>,
    other: Option<&RealSignal<'_>>,
) -> Option<(String, String)> {
    let Data::Raw(raw) = &source.data else {
        return None;
    };
    if !raw
        .plot()
        .variables()
        .first()?
        .kind()
        .eq_ignore_ascii_case("time")
    {
        return None;
    }
    fn symbol(kind: &str) -> Option<&'static str> {
        Some(match kind.to_ascii_lowercase().as_str() {
            "voltage" => "V",
            "current" => "A",
            "power" => "W",
            "time" => "s",
            "frequency" => "Hz",
            "charge" => "C",
            "capacitance" => "F",
            "resistance" | "impedance" => "ohm",
            "inductance" => "H",
            _ => return None,
        })
    }
    let first = symbol(kind?)?;
    let average = match other {
        None => first.to_owned(),
        Some(other) => match (first, symbol(other.kind?)?) {
            ("V", "A") | ("A", "V") => "W".to_owned(),
            (a, b) if a == b => format!("{a}^2"),
            (a, b) => format!("{a}*{b}"),
        },
    };
    let integral = match average.as_str() {
        "A" => "C".to_owned(),
        "W" => "J".to_owned(),
        _ => format!("{average}*s"),
    };
    Some((integral, average))
}

fn measure<'a>(
    source: &'a Source,
    name: &str,
    pair: Option<&Pair>,
    start: Option<&Bound>,
    end: Option<&Bound>,
    settling: Option<(f64, f64)>,
    overshoot: Option<Option<(f64, f64)>>,
) -> Result<Report<'a>, Diagnostic> {
    let (subject, waves) = resolve(source, "measure", name, pair)?;
    match waves {
        Waves::One(wave) => {
            let waveform = wave.validated(&subject.signal, &source.file)?;
            measure_on(source, &waveform, &subject, start, end, settling, overshoot)
        }
        Waves::Pair { first, second } => {
            let pair = paired(source, &subject, &first, &second)?;
            let samples = pair.samples();
            let waveform = pair
                .waveform(&samples)
                .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
            measure_on(source, &waveform, &subject, start, end, settling, overshoot)
        }
    }
}

fn measure_on<'a, S: analog::Sample>(
    source: &'a Source,
    waveform: &Waveform<'_, S>,
    subject: &Subject,
    start: Option<&Bound>,
    end: Option<&Bound>,
    settling: Option<(f64, f64)>,
    overshoot: Option<Option<(f64, f64)>>,
) -> Result<Report<'a>, Diagnostic> {
    let signal = &subject.signal;
    let (lower, upper) = analog_bounds(source, start, end)?;
    let time = waveform.time();
    let start = lower.as_ref().map(|b| b.real);
    let end = upper.as_ref().map(|b| b.real);
    if let (Some(start), Some(end)) = (start, end) {
        window(start, end)?;
    }
    let (Some(&first), Some(&last)) = (time.first(), time.last()) else {
        return Err(Code::InvalidWindow.with(format!(
            "`{signal}` of `{}` holds no samples to measure",
            source.file
        )));
    };
    let (start, end) = (start.unwrap_or(first), end.unwrap_or(last));
    for bound in [lower.as_ref(), upper.as_ref()].into_iter().flatten() {
        bound.check_measurement(waveform)?;
    }
    let from = measurement_bound(start, lower.as_ref());
    let to = measurement_bound(end, upper.as_ref());
    let stats = waveform
        .stats_in(from, to)
        .map_err(|error| analog_failure(signal, &source.file, error))?;
    let vcd = matches!(source.data, Data::Vcd(_));
    let bounds = [lower.as_ref(), upper.as_ref()];
    let reported_start = reported_bound(vcd, start, lower.as_ref());
    let reported_end = reported_bound(vcd, end, upper.as_ref());
    let settling_time = match settling {
        Some((target, tolerance)) => Some(
            waveform
                .settling_entry_in(from, to, target, tolerance)
                .map_err(|error| analog_failure(signal, &source.file, error))?
                .map(|entry| match entry {
                    SettlingEntry::WindowStart => Ok(reported_start),
                    SettlingEntry::BandEntry(event) => {
                        event_coordinate(vcd, event, "settling time", bounds)
                    }
                })
                .transpose()?,
        ),
        None => None,
    };
    let overshoot = match overshoot {
        Some(levels) => {
            let found = waveform
                .overshoot_in(from, to, levels)
                .map_err(|error| analog_failure(signal, &source.file, error))?;
            let (excursions, reason) = match found.excursions {
                Ok(excursions) => (Some(excursions), None),
                Err(reason) => (None, Some(reason_name(reason))),
            };
            let excursion = |excursion: analog::Excursion| Excursion {
                amount: Number(excursion.amount),
                fraction: Number(excursion.fraction),
                at: excursion
                    .at
                    .map(|at| peak_coordinate(vcd, at, (start, end), bounds)),
            };
            Some(Overshoot {
                initial_level: Number(found.initial_level),
                final_level: Number(found.final_level),
                overshoot: excursions.map(|e| excursion(e.overshoot)),
                undershoot: excursions.map(|e| excursion(e.undershoot)),
                reason,
            })
        }
        None => None,
    };
    Ok(Report::Measure(Measure {
        context: source.context(),
        signal: subject.signal.clone(),
        with: subject.with.clone(),
        combine: subject.combine,
        start: reported_start,
        end: reported_end,
        min: Number(stats.min),
        max: Number(stats.max),
        peak_to_peak: Number(stats.peak_to_peak),
        mean: Number(stats.mean),
        rms: Number(stats.rms),
        settling_time,
        overshoot,
    }))
}

fn slew<'a>(
    source: &'a Source,
    name: &str,
    pair: Option<&Pair>,
    start: Option<&Bound>,
    end: Option<&Bound>,
    spec: &TransitionSpec,
) -> Result<Report<'a>, Diagnostic> {
    let (subject, waves) = resolve(source, "slew", name, pair)?;
    match waves {
        Waves::One(wave) => {
            let waveform = wave.validated(&subject.signal, &source.file)?;
            slew_on(source, &waveform, &subject, start, end, spec)
        }
        Waves::Pair { first, second } => {
            let pair = paired(source, &subject, &first, &second)?;
            let samples = pair.samples();
            let waveform = pair
                .waveform(&samples)
                .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
            slew_on(source, &waveform, &subject, start, end, spec)
        }
    }
}

fn slew_on<'a, S: analog::Sample>(
    source: &'a Source,
    waveform: &Waveform<'_, S>,
    subject: &Subject,
    start: Option<&Bound>,
    end: Option<&Bound>,
    spec: &TransitionSpec,
) -> Result<Report<'a>, Diagnostic> {
    let signal = &subject.signal;
    let (lower, upper) = analog_bounds(source, start, end)?;
    let time = waveform.time();
    let start = lower.as_ref().map(|b| b.real);
    let end = upper.as_ref().map(|b| b.real);
    if let (Some(start), Some(end)) = (start, end) {
        window(start, end)?;
    }
    let (Some(&first), Some(&last)) = (time.first(), time.last()) else {
        return Err(Code::InvalidWindow.with(format!(
            "`{signal}` of `{}` holds no samples to measure",
            source.file
        )));
    };
    let (start, end) = (start.unwrap_or(first), end.unwrap_or(last));
    let bounds = [lower.as_ref(), upper.as_ref()];
    for bound in bounds.into_iter().flatten() {
        bound.check_measurement(waveform)?;
    }
    let found = waveform
        .transition_in(
            measurement_bound(start, lower.as_ref()),
            measurement_bound(end, upper.as_ref()),
            spec,
        )
        .map_err(|error| analog_failure(signal, &source.file, error))?;
    let vcd = matches!(source.data, Data::Vcd(_));
    let at = |event| event_coordinate(vcd, event, "transition crossing", bounds);
    let (edge, reason) = match found.edge {
        Ok(edge) => (Some(edge), None),
        Err(reason) => (None, Some(reason_name(reason))),
    };
    Ok(Report::Slew(Slew {
        context: source.context(),
        signal: subject.signal.clone(),
        with: subject.with.clone(),
        combine: subject.combine,
        start: reported_bound(vcd, start, lower.as_ref()),
        end: reported_bound(vcd, end, upper.as_ref()),
        low_level: Number(found.low_level),
        high_level: Number(found.high_level),
        low_fraction: Number(spec.fractions.0),
        high_fraction: Number(spec.fractions.1),
        direction: edge.map(|e| e.direction),
        from_level: edge.map(|e| Number(e.from_level)),
        to_level: edge.map(|e| Number(e.to_level)),
        from_time: edge.map(|e| at(e.from)).transpose()?,
        to_time: edge.map(|e| at(e.to)).transpose()?,
        transition_time: edge.map(|e| Number(e.transition_time)),
        average_slope: edge.map(|e| Number(e.average_slope)),
        reason,
    }))
}

fn ac<'a>(
    source: &'a Source,
    name: &str,
    reference: Option<&str>,
    at: Option<f64>,
    loop_gain: LoopGain,
    limit: usize,
) -> Result<Report<'a>, Diagnostic> {
    let Data::Raw(raw) = &source.data else {
        let kind = match &source.data {
            Data::Vcd(vcd) if vcd.format.name() == "fst" => "an FST file",
            _ => "a VCD file",
        };
        return Err(Code::Unsupported.with(format!(
            "`ac` reads a SPICE rawfile plot with a frequency scale; `{}` is {kind}",
            source.file
        )));
    };
    let plot = raw.plot();
    let scale = plot.variables().first();
    if scale.is_none_or(|scale| scale.kind() != "frequency") {
        return Err(Code::Unsupported.with(format!(
            "`ac` needs a plot with a frequency scale; plot {} of `{}` scales by `{}`",
            raw.index,
            source.file,
            scale.map_or("", |scale| scale.name())
        )));
    }
    let selection = raw.select(&source.file, name)?;
    let reference = match reference {
        Some(name) => Some(raw.select(&source.file, name)?),
        None => None,
    };
    if plot.num_points() == 0 {
        return Err(Code::InvalidWindow.with(format!(
            "`{}` of `{}` holds no samples to measure",
            selection.name, source.file
        )));
    }
    let count = plot.num_points();
    let frequency: Vec<f64> = (0..count)
        .map(|index| plot.scale().get(index).map_or(f64::NAN, |sample| sample.re))
        .collect();
    let samples = |index: usize| -> Vec<Complex> {
        let signal = plot.signal_at(index);
        (0..count)
            .map(|index| {
                signal
                    .and_then(|signal| signal.get(index))
                    .unwrap_or_else(|| Complex::new(f64::NAN, f64::NAN))
            })
            .collect()
    };
    let output = samples(selection.index);
    let by = reference.as_ref().map(|selection| samples(selection.index));
    let response = ac::Response::new(&frequency, &output, by.as_deref()).map_err(|error| {
        Code::InvalidWaveform.with(format!(
            "`{}` of `{}` plot {}: {error}",
            selection.name, source.file, raw.index
        ))
    })?;
    let first = response.frequency()[0];
    let last = response.frequency()[response.len() - 1];
    let gain = match response.gain(at) {
        Ok(point) => PointOut {
            at: Number(point.at),
            db: Some(Number(point.db)),
            phase_deg: Some(Number(point.phase_deg)),
            reason: None,
        },
        Err(reason) => PointOut {
            at: Number(at.unwrap_or(first)),
            db: None,
            phase_deg: None,
            reason: Some(reason.name()),
        },
    };
    let peak = response.peak();
    let crossing = |found: Result<ac::Crossing, Reason>| CrossingOut {
        at: found.ok().map(|crossing| Number(crossing.at)),
        edge: found.ok().map(|crossing| crossing.edge),
        reason: found.err().map(Reason::name),
    };
    let band = response.bandwidth();
    let bandwidth = BandwidthOut {
        level_db: Number(band.level_db),
        lower: crossing(band.lower),
        upper: crossing(band.upper),
        hz: band.hz.ok().map(Number),
        reason: band.hz.err().map(Reason::name),
    };
    let unity = response.unity_crossings(loop_gain).next();
    let crossover = response.phase_crossover(loop_gain);
    let (mut edges, mut unity_crossings, mut truncated) = (Vec::new(), Vec::new(), false);
    for edge in response.edges() {
        if edges.len() == limit {
            truncated = true;
            break;
        }
        edges.push(EdgeOut {
            at: Number(edge.at),
            edge: edge.edge,
        });
    }
    for crossing in response.unity_crossings(loop_gain) {
        if unity_crossings.len() == limit {
            truncated = true;
            break;
        }
        unity_crossings.push(UnityOut {
            at: Number(crossing.at),
            edge: crossing.edge,
            phase_deg: Number(crossing.phase_deg),
            phase_margin_deg: Number(crossing.phase_margin_deg),
        });
    }
    Ok(Report::Ac(Box::new(Ac {
        context: source.context(),
        signal: selection.name,
        reference: reference.map(|selection| selection.name),
        loop_gain,
        limit,
        points: response.len(),
        start: Number(first),
        end: Number(last),
        gain,
        peak: PointOut {
            at: Number(peak.at),
            db: Some(Number(peak.db)),
            phase_deg: Some(Number(peak.phase_deg)),
            reason: None,
        },
        bandwidth,
        phase_margin: PhaseMarginOut {
            unity_hz: unity.map(|crossing| Number(crossing.at)),
            deg: unity.map(|crossing| Number(crossing.phase_margin_deg)),
            reason: unity.is_none().then(|| Reason::NoUnityCrossing.name()),
        },
        gain_margin: GainMarginOut {
            phase_crossover_hz: crossover.ok().map(|crossover| Number(crossover.at)),
            db: crossover
                .ok()
                .map(|crossover| Number(crossover.gain_margin_db)),
            reason: crossover.err().map(Reason::name),
        },
        unwrap: UnwrapOut {
            max_step_deg: Number(response.max_phase_step_deg()),
            half_turns: response.half_turns(),
        },
        edges,
        unity_crossings,
        truncated,
    })))
}

fn reason_name(reason: NoTransition) -> &'static str {
    match reason {
        NoTransition::NoStep => "no_step",
        NoTransition::StepTooSmall => "step_too_small",
        NoTransition::NeitherThresholdCrossed => "neither_threshold_crossed",
        NoTransition::LowThresholdNotCrossed => "low_threshold_not_crossed",
        NoTransition::HighThresholdNotCrossed => "high_threshold_not_crossed",
    }
}

/// The frequency response `ac` measured, with its gain, peak, band and margins.
#[derive(Serialize)]
struct Ac<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    /// The signal `signal` was divided by; `null` when it was taken alone.
    reference: Option<String>,
    loop_gain: LoopGain,
    /// The most edges and unity-gain crossings listed.
    limit: usize,
    points: usize,
    /// The lowest and the highest sampled frequency, in Hz.
    start: Number,
    end: Number,
    gain: PointOut,
    peak: PointOut,
    bandwidth: BandwidthOut,
    phase_margin: PhaseMarginOut,
    gain_margin: GainMarginOut,
    unwrap: UnwrapOut,
    /// Every half-power edge around the sweep, in frequency order.
    edges: Vec<EdgeOut>,
    /// Every crossing of 0 dB, in frequency order; the first gives the phase margin.
    unity_crossings: Vec<UnityOut>,
    truncated: bool,
}

/// A gain in dB and an unwrapped phase in degrees at a frequency in Hz, or
/// why neither is available.
#[derive(Serialize)]
struct PointOut {
    at: Number,
    /// This and `phase_deg` are `null` when `reason` is not.
    db: Option<Number>,
    phase_deg: Option<Number>,
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct EdgeOut {
    at: Number,
    /// `rising` or `falling`.
    edge: Edge,
}

/// A half-power edge, or why the sweep does not hold it.
#[derive(Serialize)]
struct CrossingOut {
    /// This and `edge` are `null` when `reason` is not.
    at: Option<Number>,
    edge: Option<Edge>,
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct BandwidthOut {
    /// The level of the edges: the peak less 10·log10(2) dB.
    level_db: Number,
    lower: CrossingOut,
    upper: CrossingOut,
    /// `upper.at - lower.at`; `null` when `reason` is not.
    hz: Option<Number>,
    reason: Option<&'static str>,
}

/// The margin at the first crossing of 0 dB, or why the sweep holds none.
#[derive(Serialize)]
struct PhaseMarginOut {
    unity_hz: Option<Number>,
    deg: Option<Number>,
    reason: Option<&'static str>,
}

/// The margin at the first phase crossover, or why the sweep holds none.
#[derive(Serialize)]
struct GainMarginOut {
    phase_crossover_hz: Option<Number>,
    db: Option<Number>,
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct UnityOut {
    at: Number,
    edge: Edge,
    phase_deg: Number,
    phase_margin_deg: Number,
}

/// How the phase was unwrapped across the sweep.
#[derive(Serialize)]
struct UnwrapOut {
    /// The largest phase change between adjacent samples.
    max_step_deg: Number,
    /// The adjacent pairs exactly half a turn apart, with two valid unwraps.
    half_turns: usize,
}

fn require_time_scale(source: &Source, verb: &str) -> Result<(), Diagnostic> {
    if let Data::Raw(raw) = &source.data {
        let scale = raw.plot().variables().first();
        let kind = scale.map_or("", |variable| variable.kind());
        if !kind.eq_ignore_ascii_case("time") {
            return Err(Code::Unsupported.with(format!(
                "`{verb}` needs a time scale; the scale of `{}` plot {} is of kind `{kind}`",
                source.file, raw.index
            )));
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct EyeReport<'a> {
    #[serde(flatten)]
    context: Context<'a>,
    signal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    with: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    combine: Option<Combine>,
    clock: Option<String>,
    ui: f64,
    #[serde(flatten)]
    measurement: Option<eye::Eye>,
    reason: Option<eye::Reason>,
}

fn eye_clock(
    source: &Source,
    name: &str,
) -> Result<(String, Result<BigRational, eye::Reason>), Diagnostic> {
    if let Data::Vcd(vcd) = &source.data {
        let selection = vcd.select_numeric(&source.file, name)?;
        if !selection.real {
            if vcd.trace.declarations()[selection.index].width != 1
                || selection.kind == VarKind::Event
            {
                return Err(Code::Unsupported
                    .with(format!("`{name}`: an eye clock must be one bit or real")));
            }
            return Ok((
                selection.name,
                eye::digital_clock_origin(&vcd.trace, selection.signal),
            ));
        }
    }
    let RealSignal { name, wave, .. } = waveform(source, "eye", name)?;
    let origin = eye::real_clock_origin(&wave.validated(&name, &source.file)?);
    Ok((name, origin))
}

fn eye_report<'a>(
    source: &'a Source,
    signal: &str,
    pair: Option<&Pair>,
    ui: f64,
    phase: Option<f64>,
    clock: Option<&str>,
) -> Result<Report<'a>, Diagnostic> {
    require_time_scale(source, "eye")?;
    let (subject, waves) = resolve(source, "eye", signal, pair)?;
    let (clock, origin) = match clock {
        Some(clock) => {
            let (name, origin) = eye_clock(source, clock)?;
            (Some(name), origin.map(Some))
        }
        None => (None, Ok(None)),
    };
    let result = match waves {
        Waves::One(wave) => {
            let wave = wave.validated(&subject.signal, &source.file)?;
            origin.and_then(|r| eye::measure(&wave, ui, phase, r.as_ref()))
        }
        Waves::Pair { first, second } => {
            let pair = paired(source, &subject, &first, &second)?;
            let samples = pair.samples();
            let wave = pair
                .waveform(&samples)
                .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
            origin.and_then(|r| eye::measure(&wave, ui, phase, r.as_ref()))
        }
    };
    let (measurement, reason) = match result {
        Ok(eye) if matches!(source.data, Data::Vcd(_)) && !eye.has_reportable_tick_origins() => {
            return Err(Code::CoordinatePrecision
                .with("interpolated eye origin cannot be represented at this VCD tick"));
        }
        Ok(eye) => (Some(eye), None),
        Err(reason) => (None, Some(reason)),
    };
    Ok(Report::Eye(Box::new(EyeReport {
        context: source.context(),
        signal: subject.signal,
        with: subject.with,
        combine: subject.combine,
        clock,
        ui,
        measurement,
        reason,
    })))
}

/// What `period` was asked.
struct PeriodQuery<'a> {
    signal: &'a str,
    pair: Option<&'a Pair>,
    threshold: Option<f64>,
    hysteresis: Option<f64>,
    edge: Edge,
    start: Option<&'a Bound>,
    end: Option<&'a Bound>,
}

/// The statistics of one signal with the window and the settings they used.
struct Measured {
    subject: Subject,
    threshold: Option<f64>,
    hysteresis: Option<f64>,
    start: Option<Coordinate>,
    end: Option<Coordinate>,
    unknown_intervals: u64,
    statistics: Statistics<Coordinate>,
}

fn period<'a>(source: &'a Source, query: &PeriodQuery<'_>) -> Result<Report<'a>, Diagnostic> {
    // A pair needs two real signals, whatever the first one is on its own.
    let digital = match &source.data {
        Data::Vcd(vcd) if query.pair.is_none() => {
            let selection = vcd.select_numeric(&source.file, query.signal)?;
            (!selection.real).then_some((vcd, selection))
        }
        _ => None,
    };
    let measured = match digital {
        Some((vcd, selection)) => digital_period(source, vcd, selection, query)?,
        None => analog_period(source, query)?,
    };
    let statistics = measured.statistics;
    let frequency_hz = statistics.period.and_then(|period| {
        // A scale that is not time was refused, so a rawfile period is in
        // seconds. A VCD period is in ticks of the timescale, if it has one.
        let tick_fs = match &source.data {
            Data::Vcd(vcd) => Some(vcd.trace.timescale?.tick_fs() as f64),
            Data::Raw(_) => None,
        };
        let hertz = frequency_hz(period.mean, tick_fs);
        Some(Number(hertz))
    });
    Ok(Report::Period(Box::new(Period {
        context: source.context(),
        signal: measured.subject.signal,
        with: measured.subject.with,
        combine: measured.subject.combine,
        threshold: measured.threshold.map(Number),
        hysteresis: measured.hysteresis.map(Number),
        edge: query.edge,
        start: measured.start,
        end: measured.end,
        periods: statistics.periods,
        unpaired_periods: statistics.unpaired_periods,
        unknown_intervals: measured.unknown_intervals,
        period: statistics.period.map(SpreadOut::from),
        high_time: statistics.high_time.map(SpreadOut::from),
        low_time: statistics.low_time.map(SpreadOut::from),
        frequency_hz,
        duty_cycle: statistics.duty_cycle.map(Number),
        period_population_stddev: statistics.period_population_stddev.map(Number),
        max_adjacent_period_change: statistics.max_adjacent_period_change.map(Number),
        shortest_period_start: statistics.shortest_period_start,
        longest_period_start: statistics.longest_period_start,
    })))
}

fn accumulator<T: analysis::Instant>(edge: Edge) -> Result<Accumulator<T>, Diagnostic> {
    Accumulator::new(edge).map_err(|error| Diagnostic::usage(error.to_string()))
}

/// The edges of a one-bit VCD signal are the changes between the final values
/// of successive ticks.
fn digital_period(
    source: &Source,
    vcd: &Vcd,
    selection: VcdSelection,
    query: &PeriodQuery<'_>,
) -> Result<Measured, Diagnostic> {
    let width = vcd.trace.declarations()[selection.index].width;
    if width != 1 || selection.kind == VarKind::Event {
        return Err(Code::Unsupported.with(format!(
            "`{}` of `{}` is a {width}-bit {}; `period` needs a one-bit or a real signal",
            selection.name,
            source.file,
            selection.kind.name()
        )));
    }
    if query.threshold.is_some() || query.hysteresis.is_some() {
        return Err(Code::Unsupported.with(format!(
            "`--threshold` and `--hysteresis` apply to real signals; `{}` of `{}` is one bit",
            selection.name, source.file
        )));
    }
    let tick = |bound: Option<&Bound>, flag| bound.map(|b| b.tick(flag)).transpose();
    let start = tick(query.start, "start")?.unwrap_or(0);
    let end = tick(query.end, "end")?.unwrap_or(vcd.trace.end_time);
    let (start, end) = window(start, end)?;

    let mut periods = accumulator::<u64>(query.edge)?;
    let changes = vcd.trace.transitions(selection.signal).unwrap_or(&[]);
    let unknown_intervals =
        digital_marks(changes, start, end, |mark| periods.push(mark)).map_err(|at| {
            Code::InvalidWaveform.with(format!(
                "`{}` of `{}`: the value at tick {at} is not one bit",
                selection.name, source.file
            ))
        })?;

    let found = periods.finish();
    let starts = (
        found.shortest_period_start.map(Coordinate::Tick),
        found.longest_period_start.map(Coordinate::Tick),
    );
    Ok(Measured {
        subject: Subject {
            signal: selection.name,
            with: None,
            combine: None,
        },
        threshold: None,
        hysteresis: None,
        start: Some(Coordinate::Tick(start)),
        end: Some(Coordinate::Tick(end)),
        unknown_intervals,
        statistics: with_starts(found, starts),
    })
}

/// The edges of a real signal are its crossings, found as `crossings` finds
/// them: from the first sample, then limited to the window.
fn analog_period(source: &Source, query: &PeriodQuery<'_>) -> Result<Measured, Diagnostic> {
    let (subject, waves) = resolve(source, "period", query.signal, query.pair)?;
    require_time_scale(source, "period")?;
    let Some(threshold) = query.threshold else {
        return Err(Diagnostic::usage(format!(
            "`period` needs `--threshold` for the real signal `{}`",
            subject.signal
        )));
    };
    let hysteresis = query.hysteresis.unwrap_or(0.0);
    match waves {
        Waves::One(wave) => {
            let waveform = wave.validated(&subject.signal, &source.file)?;
            analog_period_on(source, &waveform, subject, query, threshold, hysteresis)
        }
        Waves::Pair { first, second } => {
            let pair = paired(source, &subject, &first, &second)?;
            let samples = pair.samples();
            let waveform = pair
                .waveform(&samples)
                .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
            analog_period_on(source, &waveform, subject, query, threshold, hysteresis)
        }
    }
}

fn analog_period_on<S: analog::Sample>(
    source: &Source,
    waveform: &Waveform<'_, S>,
    subject: Subject,
    query: &PeriodQuery<'_>,
    threshold: f64,
    hysteresis: f64,
) -> Result<Measured, Diagnostic> {
    let signal = &subject.signal;
    let time = waveform.time();
    let (lower, upper) = analog_bounds(source, query.start, query.end)?;
    let start = lower
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.first().copied());
    let end = upper
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.last().copied());
    if let (Some(start), Some(end)) = (start, end) {
        window(start, end)?;
    }
    if subject.with.is_some() {
        pair_window(source, &subject, time, (start, end), (&lower, &upper))?;
    }
    let search = waveform
        .crossings(threshold)
        .hysteresis(hysteresis)
        .iter()
        .map_err(|error| analog_failure(signal, &source.file, error))?;

    let vcd = matches!(source.data, Data::Vcd(_));
    let bounds = [lower.as_ref(), upper.as_ref()];
    let mut periods = accumulator::<EventTime<S>>(query.edge)?;
    let place = |event| {
        if upper
            .as_ref()
            .is_some_and(|b| b.compare_event(event).is_gt())
        {
            Ordering::Greater
        } else if lower
            .as_ref()
            .is_some_and(|b| b.compare_event(event).is_lt())
        {
            Ordering::Less
        } else {
            Ordering::Equal
        }
    };
    crossing_marks(search, place, |event, mark| {
        // Refuses a time that a VCD tick count cannot hold exactly.
        event_coordinate(vcd, event, "crossing", bounds)?;
        periods.push(mark);
        Ok::<(), Diagnostic>(())
    })?;
    let found = periods.finish();
    // A period start is written as `crossings` writes that crossing.
    let coordinate = |event: Option<EventTime<S>>| {
        event
            .map(|event| event_coordinate(vcd, event, "crossing", bounds))
            .transpose()
    };
    let starts = (
        coordinate(found.shortest_period_start)?,
        coordinate(found.longest_period_start)?,
    );
    let start = start.map(|t| reported_bound(vcd, t, lower.as_ref()));
    let end = end.map(|t| reported_bound(vcd, t, upper.as_ref()));
    Ok(Measured {
        subject,
        threshold: Some(threshold),
        hysteresis: Some(hysteresis),
        start,
        end,
        unknown_intervals: 0,
        statistics: with_starts(found, starts),
    })
}

/// `found` with its two period starts as the document writes them.
fn with_starts<T>(
    found: Statistics<T>,
    (shortest, longest): (Option<Coordinate>, Option<Coordinate>),
) -> Statistics<Coordinate> {
    Statistics {
        periods: found.periods,
        unpaired_periods: found.unpaired_periods,
        period: found.period,
        high_time: found.high_time,
        low_time: found.low_time,
        duty_cycle: found.duty_cycle,
        period_population_stddev: found.period_population_stddev,
        max_adjacent_period_change: found.max_adjacent_period_change,
        shortest_period_start: shortest,
        longest_period_start: longest,
    }
}

/// One edge that `delay` pairs: its time on the axis, and how the document
/// writes that time.
#[derive(Clone, Copy)]
struct Moment<T> {
    at: T,
    coordinate: Coordinate,
}

/// A floating-point event time, with its unrounded value when a side of the
/// query is a pair. Instants order by the first, then the second.
type Instant = (f64, Option<BigRational>);

fn instant<S: analog::Sample>(hit: EventTime<S>, exact: bool) -> Instant {
    (hit.time(), exact.then(|| hit.exact_time()))
}

/// The durations between two events of one axis: how they add up and how
/// the document writes them.
trait Span: Copy + PartialOrd {
    /// A running total of durations.
    type Total: Copy;
    /// The total of no durations.
    const NOTHING: Self::Total;
    /// This duration added to a total.
    fn added(self, total: Self::Total) -> Self::Total;
    /// The mean of `count` durations that total `total` and lie between
    /// `min` and `max`.
    fn mean(total: Self::Total, count: u64, min: Self, max: Self) -> Quantity;
    fn written(self) -> Quantity;
}

/// Whole ticks, subtracted exactly however large, with a total that cannot
/// overflow. A mean is whole ticks when it can be, and a number otherwise.
impl Span for u64 {
    type Total = u128;
    const NOTHING: Self::Total = 0;
    fn added(self, total: Self::Total) -> Self::Total {
        total + u128::from(self)
    }
    fn mean(total: Self::Total, count: u64, _min: Self, _max: Self) -> Quantity {
        let count = u128::from(count);
        match (total / count, total % count) {
            // A whole mean of tick counts is itself a tick count, at most the greatest.
            (whole, 0) => Quantity::Ticks(whole as u64),
            _ => Quantity::Real(total as f64 / count as f64),
        }
    }
    fn written(self) -> Quantity {
        Quantity::Ticks(self)
    }
}

/// Floating-point time: a duration is the difference of two event times.
impl Span for f64 {
    type Total = f64;
    const NOTHING: Self::Total = 0.0;
    fn added(self, total: Self::Total) -> Self::Total {
        total + self
    }
    fn mean(total: Self::Total, count: u64, min: Self, max: Self) -> Quantity {
        // Rounding of the total must not put the mean outside the extremes.
        Quantity::Real((total / count as f64).clamp(min, max))
    }
    fn written(self) -> Quantity {
        Quantity::Real(self)
    }
}

/// The durations measured so far: how many, their total and their extremes.
struct Tally<S: Span> {
    count: u64,
    total: S::Total,
    /// The least and the greatest duration, and where each was measured.
    min: Option<(S, Coordinate)>,
    max: Option<(S, Coordinate)>,
}

impl<S: Span> Tally<S> {
    fn new() -> Self {
        Self {
            count: 0,
            total: S::NOTHING,
            min: None,
            max: None,
        }
    }

    /// Adds a duration measured at `at`. Of equal extremes, the first
    /// measured is kept.
    fn push(&mut self, span: S, at: Coordinate) {
        self.count += 1;
        self.total = span.added(self.total);
        if self.min.is_none_or(|(least, _)| span < least) {
            self.min = Some((span, at));
        }
        if self.max.is_none_or(|(most, _)| span > most) {
            self.max = Some((span, at));
        }
    }

    /// `None` until a duration is measured.
    fn summary(self) -> Option<Summary> {
        let ((least, min_at), (most, max_at)) = (self.min?, self.max?);
        Some(Summary {
            count: self.count,
            min: least.written(),
            max: most.written(),
            mean: S::mean(self.total, self.count, least, most),
            min_at,
            max_at,
        })
    }
}

/// What pairing the triggers of a `delay` query with responses found.
struct Found<S: Span> {
    tally: Tally<S>,
    /// Every trigger without a response at or after it, listed or not.
    unmatched: u64,
    /// Whether the limit cut the delays or the unmatched triggers.
    truncated: bool,
}

impl<S: Span> Found<S> {
    /// This pairing as the document reports it, over every delay measured.
    fn report(
        self,
        rows: Vec<DelayRow>,
        unmatched_triggers: Vec<Coordinate>,
        start: Option<Coordinate>,
        end: Option<Coordinate>,
    ) -> Paired {
        Paired {
            summary: self.tally.summary(),
            unmatched: self.unmatched,
            truncated: self.truncated,
            rows,
            unmatched_triggers,
            start,
            end,
        }
    }
}

/// The result of pairing on either axis, with the trigger window as reported.
struct Paired {
    summary: Option<Summary>,
    unmatched: u64,
    truncated: bool,
    /// Ordered by trigger time, up to the limit.
    rows: Vec<DelayRow>,
    /// The unmatched triggers, in time order, up to the limit.
    unmatched_triggers: Vec<Coordinate>,
    start: Option<Coordinate>,
    end: Option<Coordinate>,
}

/// Pairs each trigger with the first response at or after it. A response is
/// the next one of every trigger it follows, so it pairs with each of them.
/// Both sequences are in nondecreasing time order; `between` gives the
/// duration from a trigger to its response.
fn pair_delays<T, S>(
    triggers: &mut dyn Iterator<Item = Moment<T>>,
    responses: &mut dyn Iterator<Item = Moment<T>>,
    between: impl Fn(&T, &T) -> S,
    limit: usize,
) -> (Found<S>, Vec<DelayRow>, Vec<Coordinate>)
where
    T: PartialOrd,
    S: Span,
{
    let mut found = Found {
        tally: Tally::new(),
        unmatched: 0,
        truncated: false,
    };
    let mut rows = Vec::new();
    let mut unmatched = Vec::new();
    let mut next = responses.next();
    for trigger in triggers {
        while next
            .as_ref()
            .is_some_and(|response| response.at < trigger.at)
        {
            next = responses.next();
        }
        let Some(response) = &next else {
            found.unmatched += 1;
            if unmatched.len() < limit {
                unmatched.push(trigger.coordinate);
            } else {
                found.truncated = true;
            }
            continue;
        };
        let delay = between(&trigger.at, &response.at);
        found.tally.push(delay, trigger.coordinate);
        if rows.len() < limit {
            rows.push(DelayRow {
                trigger: trigger.coordinate,
                response: response.coordinate,
                delay: delay.written(),
            });
        } else {
            found.truncated = true;
        }
    }
    (found, rows, unmatched)
}

/// One side of a `delay` query, resolved against the file.
enum SideSource<'a> {
    /// A one-bit signal: its clean edges are the events.
    Bit { subject: Subject, signal: SignalId },
    /// A real signal, or a pair of two: the crossings of a threshold are
    /// the events.
    Real {
        subject: Subject,
        waves: Waves<'a>,
        threshold: f64,
    },
}

impl SideSource<'_> {
    fn subject(&self) -> &Subject {
        match self {
            Self::Bit { subject, .. } | Self::Real { subject, .. } => subject,
        }
    }
}

/// The window of whole ticks that selects edges, defaulting to the whole file.
fn tick_window(
    source: &Source,
    start: Option<&Bound>,
    end: Option<&Bound>,
) -> Result<(u64, u64), Diagnostic> {
    let vcd = source.vcd("delay")?;
    let tick = |bound: Option<&Bound>, flag| bound.map(|b| b.tick(flag)).transpose();
    let start = tick(start, "start")?.unwrap_or(0);
    let end = tick(end, "end")?.unwrap_or(vcd.trace.end_time);
    window(start, end)
}

/// The clean edges of a one-bit signal in `[start, end]` as floating-point
/// events. A tick from 2^53 up is not a whole number as `f64`, so it is
/// refused rather than rounded.
fn tick_events(
    source: &Source,
    name: &str,
    signal: SignalId,
    edge: Edge,
    start: u64,
    end: u64,
    exact: bool,
) -> Result<Vec<Moment<Instant>>, Diagnostic> {
    clock_edges(&source.vcd("delay")?.trace, signal, edge, start, end)
        .filter(|edge| edge.clean)
        .map(|edge| {
            let at = edge.time as f64;
            if at as u128 != u128::from(edge.time) {
                return Err(Code::CoordinatePrecision.with(format!(
                    "`{name}` of `{}`: the edge at tick {} cannot be represented exactly for `delay`",
                    source.file, edge.time
                )));
            }
            Ok(Moment {
                at: (at, exact.then(|| BigRational::from_integer(edge.time.into()))),
                coordinate: Coordinate::Tick(edge.time),
            })
        })
        .collect()
}

/// The crossings of a real signal as floating-point events, in time order.
/// The first whose coordinate the file cannot carry ends the sequence and
/// leaves its diagnostic in `failure`.
fn floating_crossings<'a, S: analog::Sample>(
    mut search: CrossingsIter<'a, S>,
    vcd: bool,
    failure: &'a mut Option<Diagnostic>,
    exact: bool,
) -> impl Iterator<Item = Moment<Instant>> + 'a {
    std::iter::from_fn(move || {
        if failure.is_some() {
            return None;
        }
        let hit = search.next_crossing()?;
        match event_coordinate(vcd, hit, "crossing", [None, None]) {
            Ok(coordinate) => Some(Moment {
                at: instant(hit, exact),
                coordinate,
            }),
            Err(error) => {
                *failure = Some(error);
                None
            }
        }
    })
}

/// The signal of one side of a `delay` query, and what its edges are.
fn delay_side<'a>(
    source: &'a Source,
    side: &Side,
    label: &str,
) -> Result<(usize, SideSource<'a>), Diagnostic> {
    let (index, name, real) = match &source.data {
        Data::Vcd(vcd) => {
            let selection = vcd.select_numeric(&source.file, &side.signal)?;
            (selection.index, selection.name, selection.real)
        }
        Data::Raw(raw) => {
            let selection = raw.select(&source.file, &side.signal)?;
            (selection.index, selection.name, true)
        }
    };
    // A pair is two real signals, so a one-bit signal on either side of
    // one is refused before its missing threshold is asked for.
    if side.pair.is_some() && !real {
        return Err(Code::NotARealSignal.with(format!(
            "`{name}` of `{}` is one bit; a pair in `delay` needs two real signals",
            source.file
        )));
    }
    if real {
        let Some(threshold) = side.threshold else {
            return Err(Diagnostic::usage(format!(
                "`delay` needs `--{label}-threshold` for the real signal `{name}`"
            )));
        };
        let (subject, waves) = resolve(source, "delay", &side.signal, side.pair.as_ref())?;
        return Ok((
            index,
            SideSource::Real {
                subject,
                waves,
                threshold,
            },
        ));
    }
    let vcd = source.vcd("delay")?;
    let declaration = &vcd.trace.declarations()[index];
    let width = declaration.width;
    if width != 1 || declaration.kind == VarKind::Event {
        return Err(Code::Unsupported.with(format!(
            "`{name}` of `{}` is a {width}-bit {}; `delay` needs a one-bit or a real signal",
            source.file,
            declaration.kind.name()
        )));
    }
    if side.threshold.is_some() {
        return Err(Code::Unsupported.with(format!(
            "`--{label}-threshold` applies to a real signal; `{name}` of `{}` is one bit",
            source.file
        )));
    }
    Ok((
        index,
        SideSource::Bit {
            subject: Subject {
                signal: name,
                with: None,
                combine: None,
            },
            signal: declaration.signal,
        },
    ))
}

/// The crossings of a real side, or of its pair, over the whole file, as
/// `crossings` searches them from the first sample.
fn side_crossings<'w, S: analog::Sample>(
    source: &Source,
    subject: &Subject,
    waveform: &'w Waveform<'w, S>,
    threshold: f64,
    edge: Edge,
) -> Result<CrossingsIter<'w, S>, Diagnostic> {
    waveform
        .crossings(threshold)
        .edge(edge)
        .iter()
        .map_err(|error| analog_failure(&subject.signal, &source.file, error))
}

fn delay<'a>(source: &'a Source, query: &Delay) -> Result<Report<'a>, Diagnostic> {
    let (trigger_index, trigger) = delay_side(source, &query.trigger, "trigger")?;
    let (response_index, response) = delay_side(source, &query.response, "response")?;
    if let Data::Raw(raw) = &source.data {
        let kind = raw
            .plot()
            .variables()
            .first()
            .map_or("", |variable| variable.kind());
        if !kind.eq_ignore_ascii_case("time") {
            return Err(Code::Unsupported.with(format!(
                "`delay` needs a time scale; the scale of `{}` plot {} is of kind `{kind}`",
                source.file, raw.index
            )));
        }
    }
    let paired = match (&trigger, &response) {
        (SideSource::Bit { signal: from, .. }, SideSource::Bit { signal: to, .. }) => {
            tick_delays(source, query, *from, *to)?
        }
        _ => floating_delays(source, query, &trigger, &response)?,
    };
    fn side(index: usize, resolved: SideSource<'_>, side: &Side) -> SideOut {
        let subject = resolved.subject();
        SideOut {
            index,
            name: subject.signal.clone(),
            with: subject.with.clone(),
            combine: subject.combine,
            edge: side.edge,
            threshold: side.threshold.map(Number),
        }
    }
    let Paired {
        summary,
        unmatched,
        truncated,
        rows,
        unmatched_triggers,
        start,
        end,
    } = paired;
    Ok(Report::Delay(DelayReport {
        context: source.context(),
        trigger: side(trigger_index, trigger, &query.trigger),
        response: side(response_index, response, &query.response),
        start,
        end,
        limit: query.limit,
        unmatched,
        delay: summary,
        delays: rows,
        unmatched_triggers,
        truncated,
    }))
}

/// Two one-bit signals: whole ticks, subtracted exactly.
fn tick_delays(
    source: &Source,
    query: &Delay,
    from: SignalId,
    to: SignalId,
) -> Result<Paired, Diagnostic> {
    let (start, end) = tick_window(source, query.start.as_ref(), query.end.as_ref())?;
    let trace = &source.vcd("delay")?.trace;
    // The window selects triggers only: a response is the next edge of its
    // signal, wherever it falls.
    let edges = |signal, edge, start, end| {
        clock_edges(trace, signal, edge, start, end)
            .filter(|edge| edge.clean)
            .map(|edge| Moment {
                at: edge.time,
                coordinate: Coordinate::Tick(edge.time),
            })
    };
    let (found, rows, unmatched) = pair_delays(
        &mut edges(from, query.trigger.edge, start, end),
        &mut edges(to, query.response.edge, 0, trace.end_time),
        |from: &u64, to: &u64| to - from,
        query.limit,
    );
    Ok(found.report(
        rows,
        unmatched,
        Some(Coordinate::Tick(start)),
        Some(Coordinate::Tick(end)),
    ))
}

/// At least one real signal: the times are floating-point.
fn floating_delays(
    source: &Source,
    query: &Delay,
    from: &SideSource<'_>,
    to: &SideSource<'_>,
) -> Result<Paired, Diagnostic> {
    let vcd = matches!(source.data, Data::Vcd(_));
    let exact = query.trigger.pair.is_some() || query.response.pair.is_some();
    let (start, end, triggers): Triggers = match from {
        SideSource::Bit { subject, signal } => {
            let (start, end) = tick_window(source, query.start.as_ref(), query.end.as_ref())?;
            let triggers = tick_events(
                source,
                &subject.signal,
                *signal,
                query.trigger.edge,
                start,
                end,
                exact,
            )?;
            (
                Some(Coordinate::Tick(start)),
                Some(Coordinate::Tick(end)),
                triggers,
            )
        }
        SideSource::Real {
            subject,
            waves,
            threshold,
        } => match waves {
            Waves::One(wave) => {
                let waveform = wave.validated(&subject.signal, &source.file)?;
                let (start, end, triggers) =
                    trigger_moments(source, subject, &waveform, query, *threshold)?;
                (start, end, triggers)
            }
            Waves::Pair { first, second, .. } => {
                let pair = paired(source, subject, first, second)?;
                let samples = pair.samples();
                let waveform = pair
                    .waveform(&samples)
                    .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
                let (start, end, triggers) =
                    trigger_moments(source, subject, &waveform, query, *threshold)?;
                (start, end, triggers)
            }
        },
    };
    let mut triggers = triggers.into_iter();
    let between = |from: &Instant, to: &Instant| match (&from.1, &to.1) {
        (Some(from), Some(to)) => {
            num_traits::ToPrimitive::to_f64(&(to - from)).expect("finite delay")
        }
        _ => to.0 - from.0,
    };
    let mut pair = |responses: &mut dyn Iterator<Item = Moment<Instant>>| {
        pair_delays(&mut triggers, responses, between, query.limit)
    };
    // A response is the next edge of its signal, wherever it falls.
    let mut failure = None;
    let (found, rows, unmatched) = match to {
        SideSource::Bit { subject, signal } => {
            let end_time = source.vcd("delay")?.trace.end_time;
            let responses = tick_events(
                source,
                &subject.signal,
                *signal,
                query.response.edge,
                0,
                end_time,
                exact,
            )?;
            pair(&mut responses.into_iter())
        }
        SideSource::Real {
            subject,
            waves,
            threshold,
        } => match waves {
            Waves::One(wave) => {
                let waveform = wave.validated(&subject.signal, &source.file)?;
                let search =
                    side_crossings(source, subject, &waveform, *threshold, query.response.edge)?;
                let mut responses = floating_crossings(search, vcd, &mut failure, exact);
                pair(&mut responses)
            }
            Waves::Pair { first, second, .. } => {
                let combined = paired(source, subject, first, second)?;
                let samples = combined.samples();
                let waveform = combined
                    .waveform(&samples)
                    .map_err(|error| analog_failure(&subject.signal, &source.file, error))?;
                let search =
                    side_crossings(source, subject, &waveform, *threshold, query.response.edge)?;
                let mut responses = floating_crossings(search, vcd, &mut failure, exact);
                pair(&mut responses)
            }
        },
    };
    if let Some(diagnostic) = failure {
        return Err(diagnostic);
    }
    Ok(found.report(rows, unmatched, start, end))
}

/// The triggers of a `delay` query: its window as the document reports it,
/// and the trigger moments inside it.
type Triggers = (Option<Coordinate>, Option<Coordinate>, Vec<Moment<Instant>>);

/// The trigger crossings of a real side in the window, read as `crossings`
/// reads it, with the window as the document reports it.
fn trigger_moments<S: analog::Sample>(
    source: &Source,
    subject: &Subject,
    waveform: &Waveform<'_, S>,
    query: &Delay,
    threshold: f64,
) -> Result<Triggers, Diagnostic> {
    let vcd = matches!(source.data, Data::Vcd(_));
    let time = waveform.time();
    let (lower, upper) = analog_bounds(source, query.start.as_ref(), query.end.as_ref())?;
    let start = lower
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.first().copied());
    let end = upper
        .as_ref()
        .map(|b| b.real)
        .or_else(|| time.last().copied());
    if let (Some(start), Some(end)) = (start, end) {
        window(start, end)?;
    }
    if subject.with.is_some() {
        pair_window(source, subject, time, (start, end), (&lower, &upper))?;
    }
    let exact = query.trigger.pair.is_some() || query.response.pair.is_some();
    let bounds = [lower.as_ref(), upper.as_ref()];
    let mut search = side_crossings(source, subject, waveform, threshold, query.trigger.edge)?;
    let triggers = hits_in_window(
        || search.next_crossing(),
        lower.as_ref(),
        upper.as_ref(),
        usize::MAX,
    )
    .0
    .into_iter()
    .map(|hit| {
        Ok(Moment {
            at: instant(hit, exact),
            coordinate: event_coordinate(vcd, hit, "crossing", bounds)?,
        })
    })
    .collect::<Result<_, Diagnostic>>()?;
    Ok((
        start.map(|t| reported_bound(vcd, t, lower.as_ref())),
        end.map(|t| reported_bound(vcd, t, upper.as_ref())),
        triggers,
    ))
}

fn margin<'a>(source: &'a Source, query: &Margin) -> Result<Report<'a>, Diagnostic> {
    let vcd = source.vcd("margin")?;
    let clock = vcd.select_numeric(&source.file, &query.clock)?;
    let width = vcd.trace.declarations()[clock.index].width;
    if clock.real || width != 1 || clock.kind == VarKind::Event {
        let what = if clock.real {
            "a real signal".to_owned()
        } else if clock.kind == VarKind::Event {
            "an event".to_owned()
        } else {
            format!("{width} bits wide")
        };
        return Err(Code::Unsupported.with(format!(
            "`{}` is {what}; a clock is a one-bit signal",
            clock.name
        )));
    }
    let data = vcd.select_numeric(&source.file, &query.data)?;
    if data.real || data.kind == VarKind::Event {
        let what = if data.real {
            "a real signal"
        } else {
            "an event"
        };
        return Err(Code::Unsupported.with(format!(
            "`{}` of `{}` is {what}; the data of `margin` is a logic signal",
            data.name, source.file
        )));
    }
    let (start, end) = window(
        query.start.unwrap_or(0),
        query.end.unwrap_or(vcd.trace.end_time),
    )?;
    let mut setup = Tally::new();
    let mut hold = Tally::new();
    let mut rows = Vec::new();
    let mut edges = 0;
    let mut truncated = false;
    for edge in edge_margins(
        &vcd.trace,
        clock.signal,
        data.signal,
        query.edge,
        start,
        end,
    ) {
        edges += 1;
        let (setup_time, hold_time) = (edge.setup(), edge.hold());
        let at = Coordinate::Tick(edge.time);
        if let Some(setup_time) = setup_time {
            setup.push(setup_time, at);
        }
        if let Some(hold_time) = hold_time {
            hold.push(hold_time, at);
        }
        if rows.len() < query.limit {
            rows.push(MarginRow {
                at: edge.time,
                setup: setup_time.map(Quantity::Ticks),
                hold: hold_time.map(Quantity::Ticks),
            });
        } else {
            truncated = true;
        }
    }
    Ok(Report::Margin(MarginReport {
        context: source.context(),
        clock: SliceSignal {
            index: clock.index,
            name: clock.name,
        },
        data: SliceSignal {
            index: data.index,
            name: data.name,
        },
        edge: query.edge,
        start,
        end,
        limit: query.limit,
        edges,
        setup: setup.summary(),
        hold: hold.summary(),
        rows,
        truncated,
    }))
}

/// A `spectrum` query as the command line asks it.
struct SpectrumQuery<'q> {
    signal: &'q str,
    clock: Option<&'q str>,
    edge: Edge,
    reading: Reading,
    signed: bool,
    /// In hertz; `None` detects the fundamental.
    fundamental: Option<f64>,
    taper: Taper,
    start: Option<&'q Bound>,
    end: Option<&'q Bound>,
    limit: usize,
}

/// Hertz per unit of the time axis: a VCD tick is as long as its timescale
/// says, a rawfile's time scale is in seconds. `None`, with the diagnostic
/// of a file whose axis is not time.
fn hertz_per_unit(source: &Source) -> Result<f64, Diagnostic> {
    match &source.data {
        Data::Vcd(vcd) => vcd.trace.timescale.map_or_else(
            || {
                Err(Code::Unsupported.with(format!(
                    "`spectrum` needs a timescale; `{}` has none",
                    source.file
                )))
            },
            |scale| Ok(1e15 / scale.tick_fs() as f64),
        ),
        Data::Raw(raw) => {
            let scale = raw.plot().variables().first();
            let kind = scale.map_or("", |variable| variable.kind());
            if !kind.eq_ignore_ascii_case("time") {
                return Err(Code::Unsupported.with(format!(
                    "`spectrum` needs a time scale; the scale of `{}` plot {} is of kind `{kind}`",
                    source.file, raw.index
                )));
            }
            Ok(1.0)
        }
    }
}

/// One mean edge interval past the last sampled tick. Keep the integer and
/// fractional ticks separate for the reported end. Return the mean as well
/// so the grid never depends on rounding that absolute coordinate.
fn clocked_spectrum_end(first: u64, last: u64, count: usize) -> Result<(f64, f64), Diagnostic> {
    let gaps = (count - 1) as u64;
    let span = last - first;
    let whole = u128::from(last) + u128::from(span / gaps);
    let fraction = (span % gaps) as f64 / gaps as f64;
    let end = whole as f64 + fraction;
    // The fractional part must still identify the same remainder of
    // span / gaps when the reported end is rounded to 1/gaps of a tick.
    let error = (end.fract() - fraction).abs();
    if whole > u128::from(u64::MAX) || end as u128 != whole || error * gaps as f64 >= 0.5 {
        return Err(Code::CoordinatePrecision.with(format!(
            "the default spectrum end one mean clock interval past tick {last} loses precision"
        )));
    }
    Ok((end, span as f64 / gaps as f64))
}

fn spectrum<'a>(source: &'a Source, query: &SpectrumQuery<'_>) -> Result<Report<'a>, Diagnostic> {
    let hz_per_unit = hertz_per_unit(source)?;
    let spec = Spec {
        fundamental: query.fundamental.map(|hz| hz / hz_per_unit),
        taper: query.taper,
        limit: query.limit,
    };
    let vcd = matches!(source.data, Data::Vcd(_));
    let (signal, clock, start, end, found) = match query.clock {
        Some(clock_name) => {
            let vcd = source.vcd("spectrum")?;
            let clock = vcd.select_numeric(&source.file, clock_name)?;
            let width = vcd.trace.declarations()[clock.index].width;
            if clock.real || width != 1 {
                let what = if clock.real {
                    "a real signal".to_owned()
                } else {
                    format!("{width} bits wide")
                };
                return Err(Code::Unsupported.with(format!(
                    "`{}` is {what}; a clock is a one-bit signal",
                    clock.name
                )));
            }
            let start_tick = query
                .start
                .map(|bound| bound.tick("start"))
                .transpose()?
                .unwrap_or(0);
            let end_tick = query.end.map(|bound| bound.tick("end")).transpose()?;
            if let Some(end_tick) = end_tick {
                window(start_tick, end_tick)?;
            }
            let selection = vcd.select_numeric(&source.file, query.signal)?;
            let (mut time, mut value) = sample::clocked_samples(
                &vcd.trace,
                clock.signal,
                selection.signal,
                query.edge,
                query.reading,
                start_tick,
                end_tick,
                query.signed,
            )
            .map_err(|error| sample_failure(&selection.name, &source.file, error))?;
            let (Some(&first_edge), Some(&last_edge)) = (time.first(), time.last()) else {
                let edge = match query.edge {
                    Edge::Rising => "rising",
                    Edge::Falling => "falling",
                    Edge::Either => "rising or falling",
                };
                return Err(Code::InvalidWindow.with(format!(
                    "`{}` of `{}`: no {edge} edge of `{}` in the window to sample",
                    selection.name, source.file, clock.name
                )));
            };
            // The period is one record: from the first edge to one mean edge
            // interval past the last one, where the window is not given.
            let given = |tick: u64, flag: &str| {
                let at = tick as f64;
                if at as u128 != u128::from(tick) {
                    return Err(Code::CoordinatePrecision.with(format!(
                        "`--{flag}` tick {tick} cannot be represented exactly for `spectrum`"
                    )));
                }
                Ok(at)
            };
            let start = if query.start.is_some() {
                given(start_tick, "start")?
            } else {
                first_edge
            };
            let end = end_tick.map(|tick| given(tick, "end")).transpose()?;
            let failure =
                |error| spectrum_failure(&selection.name, &source.file, hz_per_unit, error);
            let points = time.len();
            if points < spectrum::MIN_POINTS {
                return Err(failure(spectrum::Error::InsufficientPoints {
                    points,
                    min: spectrum::MIN_POINTS,
                }));
            }
            let (end, duration) = match end {
                Some(end) => (end, end - start),
                None => {
                    let (end, mean) =
                        clocked_spectrum_end(first_edge as u64, last_edge as u64, points)?;
                    (end, (last_edge - start) + mean)
                }
            };
            // The edges either side of the window are not counted in it, but
            // the grid interpolates towards them.
            let [before, after] = sample::neighbouring_samples(
                &vcd.trace,
                clock.signal,
                selection.signal,
                query.edge,
                query.reading,
                start_tick,
                end_tick,
                query.signed,
            );
            // A window error identifies the missing side by whether the
            // first grid point is covered after adding readable neighbours.
            let left = before.transpose();
            let right = after.transpose();
            if let Ok(Some((tick, number))) = left {
                time.insert(0, tick);
                value.insert(0, number);
            }
            if let Ok(Some((tick, number))) = right {
                time.push(tick);
                value.push(number);
            }
            let missing = if time[0] > start { left } else { right }.err();
            for tick in &mut time {
                *tick -= start;
            }
            let found = Wave::Owned(time, value)
                .validated(&selection.name, &source.file)?
                .spectrum(0.0, duration, &spec)
                .map_err(|error| match error {
                    spectrum::Error::Window { .. } => missing.map_or_else(
                        || failure(spectrum::Error::Window { start, end }),
                        |unread| sample_failure(&selection.name, &source.file, unread),
                    ),
                    other => failure(other),
                })?;
            let coordinate = |at: f64| {
                if at >= 0.0 && at.fract() == 0.0 {
                    Coordinate::Tick(at as u64)
                } else {
                    Coordinate::Real(at)
                }
            };
            (
                SliceSignal {
                    index: selection.index,
                    name: selection.name,
                },
                Some(SliceSignal {
                    index: clock.index,
                    name: clock.name,
                }),
                coordinate(start),
                coordinate(end),
                found,
            )
        }
        None => {
            let RealSignal { name, wave, .. } = waveform(source, "spectrum", query.signal)?;
            // VCD bounds keep their decimal precision, as for `crossings`.
            let (lower, upper) = analog_bounds(source, query.start, query.end)?;
            let start = lower.as_ref().map(|bound| bound.real);
            let end = upper.as_ref().map(|bound| bound.real);
            if let (Some(start), Some(end)) = (start, end) {
                window(start, end)?;
            }
            let waveform = wave.validated(&name, &source.file)?;
            let time = waveform.time();
            let (Some(&first), Some(&last)) = (time.first(), time.last()) else {
                return Err(Code::InvalidWindow.with(format!(
                    "`{name}` of `{}` holds no samples to measure",
                    source.file
                )));
            };
            let (start, end) = (start.unwrap_or(first), end.unwrap_or(last));
            for bound in [&lower, &upper].into_iter().flatten() {
                bound.check_measurement(&waveform)?;
            }
            let found = waveform
                .spectrum(start, end, &spec)
                .map_err(|error| spectrum_failure(&name, &source.file, hz_per_unit, error))?;
            let index = match &source.data {
                Data::Vcd(vcd) => vcd.select(&source.file, query.signal)?.index,
                Data::Raw(raw) => raw.select(&source.file, query.signal)?.index,
            };
            (
                SliceSignal { index, name },
                None,
                reported_bound(vcd, start, lower.as_ref()),
                reported_bound(vcd, end, upper.as_ref()),
                found,
            )
        }
    };
    let hz = |frequency: f64| Number(frequency * hz_per_unit);
    let harmonics = found
        .harmonics
        .iter()
        .map(|tone| Harmonic {
            n: tone.harmonic,
            bin: tone.bin,
            hz: hz(tone.frequency),
            amplitude: Number(tone.amplitude),
            phase_rad: Number(tone.phase),
        })
        .collect();
    Ok(Report::Spectrum(Box::new(Spectrum {
        context: source.context(),
        clock,
        signal,
        edge: query.clock.map(|_| query.edge),
        reading: query.clock.map(|_| query.reading),
        signed: query.clock.map(|_| query.signed),
        start,
        end,
        limit: query.limit,
        taper: query.taper,
        points: found.points,
        interval: Number(found.interval),
        nyquist_hz: hz(found.nyquist),
        fundamental_hz: hz(found.fundamental),
        origin: found.origin,
        cycles: Number(found.cycles),
        warning: if found.unresolved_fundamental {
            Some("unresolved_fundamental")
        } else {
            found.fractional_cycles.then_some("fractional_cycles")
        },
        dc: Number(found.dc),
        harmonics,
        truncated: found.harmonics_truncated,
        harmonic_count: found.harmonic_count,
        signal_power: Number(found.signal_power),
        harmonic_power: Number(found.harmonic_power),
        noise_power: Number(found.noise_power),
        spur: found.spur.map(|spur| Spur {
            bin: spur.bin,
            hz: hz(spur.frequency),
            amplitude: Number(spur.amplitude),
            harmonic: spur.harmonic,
        }),
        thd_db: Number(found.thd_db),
        snr_db: Number(found.snr_db),
        sinad_db: Number(found.sinad_db),
        sfdr_db: Number(found.sfdr_db),
        enob: Number(found.enob),
        resample: Resample {
            method: "linear",
            interpolated: found.resample.interpolated,
            estimated_error: Number(found.resample.estimated_error),
        },
    })))
}

fn sample_failure(signal: &str, file: &str, error: sample::SampleError) -> Diagnostic {
    let at = format!("`{signal}` of `{file}`: {error}");
    match error {
        sample::SampleError::InexactTick(_) => Code::CoordinatePrecision.with(at),
        sample::SampleError::Unknown(_) | sample::SampleError::InexactWord(_) => {
            Code::InvalidWaveform.with(at)
        }
        sample::SampleError::TooManySamples => Code::InvalidMeasurement.with(at),
    }
}

/// The failure of a spectrum with its frequencies in hertz, as the command
/// line gives them, where the library's are in inverse axis units.
fn spectrum_failure(
    signal: &str,
    file: &str,
    hz_per_unit: f64,
    error: spectrum::Error,
) -> Diagnostic {
    use spectrum::Error;
    let message = match error {
        Error::AboveNyquist {
            fundamental,
            nyquist,
        } => format!(
            "fundamental {} is at or above the Nyquist frequency {}",
            fundamental * hz_per_unit,
            nyquist * hz_per_unit
        ),
        Error::FundamentalTooHigh {
            fundamental,
            highest,
            taper,
        } => format!(
            "fundamental {} is too close to the Nyquist frequency; the {taper} taper measures up to {}",
            fundamental * hz_per_unit,
            highest * hz_per_unit
        ),
        Error::UnresolvedTone {
            harmonic,
            frequency,
            nyquist,
        } => Error::UnresolvedTone {
            harmonic,
            frequency: frequency * hz_per_unit,
            nyquist: nyquist * hz_per_unit,
        }
        .to_string(),
        Error::FundamentalTooLow {
            fundamental,
            lowest,
            taper,
        } => format!(
            "fundamental {} is too low; the {taper} taper measures from {}",
            fundamental * hz_per_unit,
            lowest * hz_per_unit
        ),
        other => other.to_string(),
    };
    let at = format!("`{signal}` of `{file}`: {message}");
    match error {
        spectrum::Error::Window { .. } => Code::InvalidWindow.with(at),
        spectrum::Error::InsufficientPoints { .. }
        | spectrum::Error::TooManyPoints { .. }
        | spectrum::Error::ConstantInput
        | spectrum::Error::InvalidFundamental(_)
        | spectrum::Error::AboveNyquist { .. }
        | spectrum::Error::FundamentalTooHigh { .. }
        | spectrum::Error::FundamentalTooLow { .. }
        | spectrum::Error::UnresolvedTone { .. } => Code::InvalidMeasurement.with(at),
    }
}

/// The switching activity of the selected logic signals over a closed tick
/// window: what each signal and bit did, with rates per second when the
/// trace has a timescale and the window a duration.
fn activity<'a>(
    source: &'a Source,
    selection: &Selection,
    start: Option<u64>,
    end: Option<u64>,
    limit: usize,
    max_distinct: usize,
) -> Result<Report<'a>, Diagnostic> {
    let vcd = source.vcd("activity")?;
    let (start, end) = window(start.unwrap_or(0), end.unwrap_or(vcd.trace.end_time))?;
    let selected = match selection {
        Selection::Signals(names) => names
            .iter()
            .map(|name| vcd.select(&source.file, name))
            .collect::<Result<_, _>>()?,
        Selection::Scope(prefix) => vcd.scope(prefix),
    };
    let (selected, skipped) = one_per_timeline(&vcd.trace, selected);
    let duration = end - start;
    // The window in femtoseconds, once it has a duration and a timescale.
    let femtoseconds = vcd
        .trace
        .timescale
        .filter(|_| duration > 0)
        .map(|scale| duration as f64 * scale.tick_fs() as f64);
    let seconds = femtoseconds.map(|fs| Number(fs / 1e15));
    let rate = |count: u64| femtoseconds.map(|fs| Number(count as f64 * 1e15 / fs));
    let mut signals = Vec::new();
    let mut described = 0;
    let mut truncated = false;
    for selection in &selected {
        let width = vcd.trace.declarations()[selection.index].width;
        // A signal is summarised whole, or left to the limit.
        if width > limit - described {
            truncated = true;
            break;
        }
        let summary = summarize(
            vcd.trace.transitions(selection.signal).unwrap_or(&[]),
            width,
            start,
            end,
            max_distinct,
        )
        .map_err(|err| match err {
            ActivityError::ReversedWindow(_) => Code::InvalidWindow.with(err.to_string()),
            ActivityError::UnsupportedSignal => Code::Unsupported.with(err.to_string()),
        })?;
        described += width;
        signals.push(SignalActivity {
            index: selection.index,
            name: selection.name.clone(),
            width,
            changes: summary.changes,
            zero_width: summary.zero_width,
            first_change: summary.first_change,
            last_change: summary.last_change,
            changes_per_second: rate(summary.changes),
            zero_width_per_second: rate(summary.zero_width),
            known_toggles: summary.known_toggles,
            toggles_per_second: rate(summary.known_toggles),
            distinct_values: summary.distinct_values,
            distinct_values_lower_bound: summary.distinct_values_lower_bound,
            bits: summary
                .bits
                .into_iter()
                .enumerate()
                .map(|(bit, activity)| {
                    let [zero, one, x, z] = activity.dwell;
                    BitActivity {
                        bit,
                        rising: activity.rising,
                        falling: activity.falling,
                        rising_per_second: rate(activity.rising),
                        falling_per_second: rate(activity.falling),
                        dwell_ticks: Dwell { zero, one, x, z },
                    }
                })
                .collect(),
        });
    }
    Ok(Report::Activity(Activity {
        context: source.context(),
        start,
        end,
        seconds,
        limit,
        max_distinct,
        skipped,
        signals,
        truncated,
    }))
}

/// Keep the first readable logic declaration for each selected timeline.
/// Count timelines with no such declaration once, including their aliases.
fn one_per_timeline(trace: &Trace, selected: Vec<VcdSelection>) -> (Vec<VcdSelection>, usize) {
    let (mut digital, other): (Vec<_>, Vec<_>) = selected.into_iter().partition(|selection| {
        let decl = &trace.declarations()[selection.index];
        decl.skipped.is_none()
            && !decl.is_variable_length_string()
            && !decl.kind.is_real()
            && decl.kind != VarKind::Event
    });
    let mut seen = HashSet::new();
    digital.retain(|selection| seen.insert(selection.signal));
    let skipped = other
        .iter()
        .filter(|selection| seen.insert(selection.signal))
        .count();
    (digital, skipped)
}

// At 2^52 ticks adjacent f64 values first become a whole tick apart.
const UNIT_TICK_SPACING: f64 = (1u64 << 52) as f64;

/// An exactly representable large VCD tick still needs integer serialization:
/// the shortest round-trip decimal for an f64 can spell a different integer.
fn analog_coordinate(vcd: bool, at: f64) -> Coordinate {
    if vcd && (UNIT_TICK_SPACING..u64::MAX as f64).contains(&at) {
        Coordinate::Tick(at as u64)
    } else {
        Coordinate::Real(at)
    }
}

fn reported_bound(vcd: bool, at: f64, bound: Option<&AnalogBound>) -> Coordinate {
    match bound.and_then(|b| b.output_places) {
        Some(places) => Coordinate::Decimal { at, places },
        None => analog_coordinate(vcd, at),
    }
}

fn event_coordinate<S: analog::Sample>(
    vcd: bool,
    event: EventTime<S>,
    name: &str,
    bounds: [Option<&AnalogBound>; 2],
) -> Result<Coordinate, Diagnostic> {
    let at = event.time();
    if !vcd {
        return Ok(Coordinate::Real(at));
    }
    let exact = event.compare_time(at).is_eq();
    if at >= UNIT_TICK_SPACING && !exact {
        return Err(Code::CoordinatePrecision.with(format!(
            "interpolated {name} near tick {at} cannot be represented exactly"
        )));
    }
    if !exact {
        // Membership was checked on the exact segment. If the event rounds
        // to a decimal bound, use that spelling so the reported coordinate
        // stays in the reported window.
        for bound in bounds.into_iter().flatten() {
            if bound.real == at {
                return Ok(reported_bound(vcd, at, Some(bound)));
            }
        }
    }
    if at.fract() != 0.0 && exact {
        // A reduced binary fraction with denominator 2^k needs k decimal
        // places to spell its exact value, independent of its integer part.
        let binary = BigRational::from_float(at).expect("finite event time");
        let places = (binary.denom().bits() - 1) as usize;
        return Ok(Coordinate::Decimal { at, places });
    }
    Ok(analog_coordinate(vcd, at))
}

/// The coordinate of an extremum of a window: a window bound it falls on,
/// spelled as that bound is, or else a sample.
fn peak_coordinate(
    vcd: bool,
    at: f64,
    (start, end): (f64, f64),
    bounds: [Option<&AnalogBound>; 2],
) -> Coordinate {
    if at == start {
        reported_bound(vcd, start, bounds[0])
    } else if at == end {
        reported_bound(vcd, end, bounds[1])
    } else {
        analog_coordinate(vcd, at)
    }
}

/// A native coordinate and, when binary conversion rounded it, the requested
/// VCD decimal. RAW coordinates already use the same representation as the scale.
struct AnalogBound {
    real: f64,
    decimal: Option<BigRational>,
    output_places: Option<usize>,
}

impl AnalogBound {
    fn new(bound: &Bound, flag: &str, vcd: bool) -> Result<Self, Diagnostic> {
        let real = bound.real;
        let decimal = if vcd {
            let requested = bound.analog_tick(flag)?;
            let binary = BigRational::from_float(real).expect("finite bound");
            (requested != binary).then_some(requested)
        } else {
            None
        };
        Ok(Self {
            real,
            decimal,
            output_places: if vcd { bound.output_places() } else { None },
        })
    }

    fn time(&self) -> TimeBound<'_> {
        self.decimal
            .as_ref()
            .map_or(TimeBound::Binary(self.real), TimeBound::Exact)
    }

    fn compare_event<S: analog::Sample>(&self, event: EventTime<S>) -> Ordering {
        match &self.decimal {
            Some(exact) => event.compare_rational_time(exact),
            None => event.compare_time(self.real),
        }
    }

    /// An absolute coordinate can round-trip in decimal yet move partway
    /// across the segment. Keep the precision diagnostic when the echoed
    /// coordinate, read as a float, would select a different signal value.
    fn check_measurement<S: analog::Sample>(
        &self,
        waveform: &Waveform<'_, S>,
    ) -> Result<(), Diagnostic> {
        if let Some(requested) = &self.decimal {
            if waveform.value_at_rational(requested) != waveform.value_at(self.real) {
                return Err(Code::CoordinatePrecision.with(format!(
                    "rounding window bound {} changes its interpolated value",
                    self.real
                )));
            }
        }
        Ok(())
    }
}

fn measurement_bound(real: f64, bound: Option<&AnalogBound>) -> TimeBound<'_> {
    bound.map_or(TimeBound::Binary(real), AnalogBound::time)
}

fn analog_bounds(
    source: &Source,
    start: Option<&Bound>,
    end: Option<&Bound>,
) -> Result<(Option<AnalogBound>, Option<AnalogBound>), Diagnostic> {
    let vcd = matches!(source.data, Data::Vcd(_));
    if vcd {
        if let (Some(start), Some(end)) = (start, end) {
            if let (Some(a), Some(b)) = (start.exact_tick(), end.exact_tick()) {
                window(a, b)?;
            }
            if start.collapses_with(end) {
                return Err(Code::CoordinatePrecision
                    .with("distinct VCD window bounds round to the same analog coordinate"));
            }
        }
    }
    Ok((
        start
            .map(|b| AnalogBound::new(b, "start", vcd))
            .transpose()?,
        end.map(|b| AnalogBound::new(b, "end", vcd)).transpose()?,
    ))
}

/// The samples of a real signal against its axis: a VCD real variable at the
/// ticks of its transitions, a rawfile variable against the plot's scale.
enum Wave<'a> {
    Borrowed(&'a [f64], &'a [f64]),
    Owned(Vec<f64>, Vec<f64>),
}

impl Wave<'_> {
    /// The samples as a waveform, a bad one reported against `signal` of `file`.
    fn validated(&self, signal: &str, file: &str) -> Result<Waveform<'_>, Diagnostic> {
        let (time, value): (&[f64], &[f64]) = match self {
            Self::Borrowed(time, value) => (time, value),
            Self::Owned(time, value) => (time, value),
        };
        Waveform::new(time, value).map_err(|error| analog_failure(signal, file, error))
    }
}

struct RealSignal<'a> {
    name: String,
    kind: Option<&'a str>,
    wave: Wave<'a>,
}

fn waveform<'a>(source: &'a Source, verb: &str, name: &str) -> Result<RealSignal<'a>, Diagnostic> {
    match &source.data {
        Data::Vcd(vcd) => {
            let selection = vcd.select_numeric(&source.file, name)?;
            if !selection.real {
                return Err(Code::NotARealSignal.with(format!(
                    "`{}` of `{}` is a {}; `{verb}` needs a real signal",
                    selection.name,
                    source.file,
                    selection.kind.name()
                )));
            }
            let changes = vcd.trace.transitions(selection.signal).unwrap_or(&[]);
            let (time, value) = real_samples(changes).map_err(|error| match error {
                RealSampleError::Precision { index, tick } => {
                    Code::CoordinatePrecision.with(format!(
                        "`{}` of `{}`: sample {index} at tick {tick} cannot be represented exactly for `{verb}`",
                        selection.name, source.file
                    ))
                }
                RealSampleError::NotReal { index } => Code::InvalidWaveform.with(format!(
                    "`{}` of `{}`: sample {index} is not a real number",
                    selection.name, source.file
                )),
            })?;
            Ok(RealSignal {
                name: selection.name,
                kind: None,
                wave: Wave::Owned(time, value),
            })
        }
        Data::Raw(raw) => {
            let selection = raw.select(&source.file, name)?;
            let real = match (raw.plot().scale(), raw.plot().signal_at(selection.index)) {
                (Signal::Real(scale), Some(Signal::Real(values))) => {
                    Some(Wave::Borrowed(scale, values))
                }
                _ => None,
            };
            match real {
                Some(wave) => Ok(RealSignal {
                    name: selection.name,
                    kind: Some(raw.plot().variables()[selection.index].kind()),
                    wave,
                }),
                None => Err(Code::ComplexSignal.with(format!(
                    "`{}` of `{}` plot {} is complex; `{verb}` needs a real signal",
                    selection.name, source.file, raw.index
                ))),
            }
        }
    }
}

fn analog_failure(signal: &str, file: &str, error: analog::Error) -> Diagnostic {
    let at = format!("`{signal}` of `{file}`: {error}");
    match error {
        analog::Error::Window { .. } | analog::Error::NoOverlap { .. } => {
            Code::InvalidWindow.with(at)
        }
        analog::Error::NonFiniteSample(_)
        | analog::Error::NonIncreasingTime(_)
        | analog::Error::LengthMismatch { .. } => Code::InvalidWaveform.with(at),
        analog::Error::NegativeWidth(_)
        | analog::Error::NonFiniteLevel(_)
        | analog::Error::LevelOrder { .. }
        | analog::Error::Fractions { .. } => Code::InvalidMeasurement.with(at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hits of one search, as `crossings` requests them.
    fn hits(time: &[f64], value: &[f64], threshold: f64) -> Vec<analog::EventTime> {
        let mut search = Waveform::new(time, value)
            .expect("valid samples")
            .crossings(threshold)
            .iter()
            .expect("valid search");
        std::iter::from_fn(|| search.next_crossing()).collect()
    }

    fn times(hits: &[analog::EventTime]) -> Vec<f64> {
        hits.iter().map(|hit| hit.time()).collect()
    }

    #[test]
    fn default_clocked_end_keeps_fractional_intervals_and_checks_the_tick_range() {
        // Fifteen gaps spanning 31 ticks. The mean has a repeating fraction.
        assert_eq!(
            clocked_spectrum_end(1, 32, 16).unwrap(),
            (32.0 + 31.0 / 15.0, 31.0 / 15.0)
        );
        let offset = 1 << 50;
        assert_eq!(
            clocked_spectrum_end(offset + 1, offset + 32, 16)
                .unwrap_err()
                .code,
            Code::CoordinatePrecision
        );
        // The samples and the next edge all fit in f64, but the next edge
        // (2^64) would saturate when serialized as a VCD tick.
        let last = u64::MAX - 2047;
        assert_eq!(
            clocked_spectrum_end(last - 15 * 2048, last, 16)
                .unwrap_err()
                .code,
            Code::CoordinatePrecision
        );
    }

    fn native(real: f64) -> AnalogBound {
        AnalogBound {
            real,
            decimal: None,
            output_places: None,
        }
    }

    /// Passes `hits` through `hits_in_window`, counting the hits it requests.
    fn select(
        hits: &[analog::EventTime],
        lower: Option<AnalogBound>,
        upper: Option<AnalogBound>,
        limit: usize,
    ) -> (Vec<f64>, bool, usize) {
        let (lower, upper) = (lower.as_ref(), upper.as_ref());
        let mut hits = hits.iter().copied();
        let mut requested = 0;
        let (kept, truncated) = hits_in_window(
            || {
                requested += 1;
                hits.next()
            },
            lower,
            upper,
            limit,
        );
        (times(&kept), truncated, requested)
    }

    #[test]
    fn a_tally_keeps_the_first_of_equal_extremes_and_exact_tick_means() {
        let at = |tick| Coordinate::Tick(tick);
        assert!(Tally::<u64>::new().summary().is_none());
        let mut tally: Tally<u64> = Tally::new();
        for (span, tick) in [(4, 10), (2, 20), (4, 30), (2, 40)] {
            tally.push(span, at(tick));
        }
        assert_eq!(
            serde_json::to_value(tally.summary()).unwrap(),
            serde_json::json!({"count": 4, "min": 2, "max": 4, "mean": 3, "min_at": 20, "max_at": 10})
        );
        // A mean that is not whole ticks keeps its fraction, exactly where
        // floating point can, and the extremes stay whole ticks.
        let big = 1u64 << 53;
        let mut tally = Tally::new();
        tally.push(big + 1, at(1));
        tally.push(big + 2, at(2));
        let summary = tally.summary();
        assert_eq!(
            summary.as_ref().map(|s| s.min),
            Some(Quantity::Ticks(big + 1))
        );
        assert_eq!(
            summary.as_ref().map(|s| s.max),
            Some(Quantity::Ticks(big + 2))
        );
        assert_eq!(
            summary.map(|s| s.mean),
            Some(Quantity::Real(big as f64 + 1.5))
        );
    }

    #[test]
    fn hits_in_window_ends_at_the_first_hit_past_the_upper_bound() {
        let hits = hits(
            &[0.0, 1.0, 2.0, 4.0, 6.0, 8.0],
            &[0.0, 1.0, 0.0, 1.0, 0.0, 1.0],
            0.5,
        );
        let all = [0.5, 1.5, 3.0, 5.0, 7.0];
        assert_eq!(times(&hits), all);
        // The window and the limit, then the hits kept, whether one was left
        // unread, and how many were requested.
        for (lower, upper, limit, kept, truncated, requested) in [
            // Without an upper bound every hit is requested, then the end.
            (None, None, usize::MAX, &all[..], false, 6),
            // Hits before the lower bound are consumed for their hysteresis state.
            (Some(2.0), None, usize::MAX, &all[2..], false, 6),
            // The first hit past the upper bound is the last one requested.
            (None, Some(4.0), usize::MAX, &all[..3], false, 4),
            (None, Some(0.25), usize::MAX, &[], false, 1),
            // A window between two hits requests both of its neighbours.
            (Some(0.6), Some(0.75), usize::MAX, &[], false, 2),
            // A hit equal to the upper bound is inside the window and does
            // not end the search.
            (None, Some(3.0), usize::MAX, &all[..3], false, 4),
            // The limit stops at the first in-window hit it cannot return.
            (None, Some(4.0), 2, &all[..2], true, 3),
            (None, Some(4.0), 3, &all[..3], false, 4),
            (Some(2.0), Some(4.0), 0, &[], true, 3),
        ] {
            assert_eq!(
                select(&hits, lower.map(native), upper.map(native), limit),
                (kept.to_vec(), truncated, requested),
                "lower {lower:?}, upper {upper:?}, limit {limit}"
            );
        }
    }

    #[test]
    fn hits_in_window_keeps_every_hit_equal_to_the_upper_bound() {
        // A peak on the threshold gives a rising and a falling hit at one
        // timestamp.
        let hits = hits(&[0.0, 1.0, 2.0, 4.0], &[0.0, 1.0, 0.0, 1.0], 1.0);
        assert_eq!(times(&hits), [1.0, 1.0, 4.0]);
        for (limit, kept, truncated, requested) in [
            // Both hits at the upper bound are kept; the one past it ends the search.
            (usize::MAX, &[1.0, 1.0][..], false, 3),
            (2, &[1.0, 1.0][..], false, 3),
            (1, &[1.0][..], true, 2),
        ] {
            assert_eq!(
                select(&hits, None, Some(native(1.0)), limit),
                (kept.to_vec(), truncated, requested),
                "limit {limit}"
            );
        }
        assert_eq!(
            select(&hits, None, Some(native(0.5)), usize::MAX),
            ([].to_vec(), false, 1)
        );
    }

    #[test]
    fn hits_in_window_ends_at_the_exact_value_of_a_decimal_bound() {
        // The first hit sits exactly at 3/10, which the nearest f64 misses.
        let hits = hits(&[0.0, 1.0, 2.0], &[0.0, 10.0, 0.0], 3.0);
        assert_eq!(times(&hits)[0], 0.3);
        // As a native bound, 0.3 lies below the hit, which ends the search.
        assert_eq!(
            select(&hits, None, Some(native(0.3)), usize::MAX),
            ([].to_vec(), false, 1)
        );
        // The decimal a VCD bound keeps is exact, so the hit is inside the window.
        let decimal = AnalogBound {
            real: 0.3,
            decimal: Some(BigRational::new(3.into(), 10.into())),
            output_places: None,
        };
        assert_eq!(
            select(&hits, None, Some(decimal), usize::MAX),
            ([0.3].to_vec(), false, 2)
        );
    }
}
