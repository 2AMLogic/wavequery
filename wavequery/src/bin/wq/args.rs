//! The command line: one verb, its file or files, and the options it takes.

use crate::diagnostic::{Code, Diagnostic};
use crate::source::Format;
use num_rational::BigRational;
use std::ffi::OsString;
use std::path::PathBuf;
use wavequery::ac::LoopGain;
use wavequery::activity::DEFAULT_MAX_DISTINCT;
use wavequery::analog::{Combine, Edge, TransitionSpec};
use wavequery::diff::EdgeMarker;
use wavequery::sample::Reading;
use wavequery::spectrum::Taper;

/// The second signal of a pair, and how it is combined with the first.
#[derive(Debug, PartialEq, Eq)]
pub struct Pair {
    pub other: String,
    pub combine: Combine,
}

pub const USAGE: &str = r#"wq: query VCD, FST and SPICE raw waveforms as bounded JSON

usage: wq [options] info <file> [--limit <n>]
       wq [options] signals <file> [--scope <prefix>] [--filter <text>] [--limit <n>]
       wq [options] slice <file> --signals <s1,s2,...> --start <t0> --end <t1> [--max-events <n>]
       wq [options] transitions <file> --signal <s> [--start <t0>] [--end <t1>] [--max-events <n>]
       wq [options] sample <file> --clock <s> --signals <s1,s2,...> [--edge rising|falling|either]
                    [--reading before|after] [--start <t0>] [--end <t1>] [--max-events <n>]
       wq [options] crossings <file> --signal <s> --threshold <v> [--minus <s> | --mean <s>]
                    [--edge rising|falling|either] [--hysteresis <band>] [--start <t0>] [--end <t1>] [--limit <n>]
       wq [options] measure <file> --signal <s> [--minus <s> | --mean <s>] [--start <t0>] [--end <t1>]
                    [--settling-target <v> --settling-tol <tol>] [--overshoot [--initial <v> --final <v>]]
       wq [options] integrate <file> --signal <s> [--times <s>] [--negate] [--start <t0>] [--end <t1>]
       wq [options] slew <file> --signal <s> [--minus <s> | --mean <s>] [--start <t0>] [--end <t1>]
                    [--low <v> --high <v>] [--low-fraction <f>] [--high-fraction <f>]
       wq [options] eye <file> --signal <s> --ui <time> [--phase <time>] [--clock <s>] [--minus <s> | --mean <s>]
       wq [options] period <file> --signal <s> [--minus <s> | --mean <s>] [--threshold <v>] [--hysteresis <band>]
                    [--edge rising|falling] [--start <t0>] [--end <t1>]
       wq [options] spectrum <file> --signal <s> [--clock <c>] [--signed] [--edge rising|falling|either]
                    [--reading before|after] [--fundamental <hz>] [--taper rectangular|hann]
                    [--start <t0>] [--end <t1>] [--limit <n>]
       wq [options] delay <file> --trigger <s> --response <s> [--trigger-edge rising|falling|either]
                    [--response-edge rising|falling|either] [--trigger-threshold <v>]
                    [--response-threshold <v>] [--trigger-minus <s> | --trigger-mean <s>]
                    [--response-minus <s> | --response-mean <s>] [--start <t0>] [--end <t1>] [--limit <n>]
       wq [options] margin <file> --clock <s> --data <s> [--edge rising|falling|either]
                    [--start <t0>] [--end <t1>] [--limit <n>]
       wq [options] activity <file> (--signals <s1,s2,...> | --scope <prefix>) [--start <t0>] [--end <t1>]
                    [--limit <n>] [--max-distinct <n>]
       wq [options] ac <file> --signal <s> [--reference <s>] [--at <hz>] [--loop-gain inverted|direct]
                    [--limit <n>]
       wq [options] diff <reference> <candidate> [--signals <s1,s2,...> | --map <ref,cand>... | --map-file <json>]
                    [--align-ref <name,edge,n> --align-cand <name,edge,n>] [--time-tol <fs> | --edge-tol <fs>]
                    [--abs-tol <v>] [--rel-tol <r>] [--start <t0>] [--end <t1>] [--limit <n>]
       wq assert <manifest> [--limit <n>] [--max-events <n>]
       wq --help

options:
  --format auto|vcd|fst|raw  which reader to use; auto, the default, tells from the file
  --plot <index|name>     plot of a SPICE rawfile, by index or by a name only
                          one plot has; the first plot by default

VCD and FST times are whole ticks in the file's timescale. The times of a rawfile are
the scale of the selected plot. A signal is named as `wq signals` spells it,
or as `#<n>` for the signal at index <n> of that listing. Every list stops at
its limit, 1000 unless given, and says `"truncated":true` when more exists.
See wavequery/README.md for the JSON documents.

`slew` times one edge between the thresholds at `--low-fraction` (0.1) and
`--high-fraction` (0.9) of the way from `--low` to `--high`, which are the
values at the window ends unless given.

`spectrum` measures the harmonics of a fundamental over one period,
`[--start, --end]`: the window is resampled at equal intervals from
`--start` inclusive to `--end` exclusive, and its spectrum gives the
harmonics, THD, SNR, SINAD, SFDR and effective bits. `--signal` names a real
signal; with `--clock` it names a VCD or FST word read at each clock edge, as
`sample` reads it, as an unsigned number unless `--signed`. `--fundamental`
gives the fundamental in hertz; without it the greatest tone besides DC is
taken. `--taper` selects the spectral window. `--limit` bounds the harmonic
list, never the figures.

`eye` folds real serial data on a fixed --ui (ticks or rawfile seconds).
bits_used counts complete UIs from phase_origin, with at least two required.
A clock anchors boundaries at its first clean 0-to-1 edge or first rising
real midrange crossing, then every UI. Without a clock, --phase uses the
first data sample as origin. With neither option, the first data midrange
crossing sets the boundary phase. UI must be at least the mean sample gap
(last minus first time divided by the number of gaps).
low_level and high_level are extrema over the complete bits. width is the
longest common interval within a UI where zeros are at or below 20% and ones
at or above 80% of that swing (width_low_threshold and width_high_threshold).
best_phase is its midpoint (earliest tie, null for zero width). sample_phase
is --phase in [0,ui), else best_phase, else half a UI. height is the lowest
one minus the highest zero sampled there. Quarter- and three-quarter-UI
probes on the same outer rail identify that symbol. Otherwise rising values
identify a one, falling a zero, and a tie uses midrange. closed means height
<= 0 or width = 0. At crossing_threshold (midrange), jitter_peak_to_peak
is the range of signed offsets to the nearest boundary from jitter_origin,
in [-ui/2,ui/2). jitter_origin is the first clock rise with --clock, the
first data sample with --phase alone, or the recovered phase_origin with
neither. jitter_rms is the population RMS of those offsets about their mean.
An unavailable eye reports a reason.

`delay` measures, for each edge of `--trigger` in the window, the time to the
next edge of `--response`. Each side takes its own `--trigger-edge` or
`--response-edge` (rising unless given). A real signal also needs its
`--trigger-threshold` or `--response-threshold`, read as `crossings` reads
`--threshold`; a one-bit signal refuses one. `--limit` bounds the lists, not
the summary.

`crossings`, `measure`, `slew`, `period` and `eye` measure a pair when `--minus <s>`
or `--mean <s>` names a second real signal next to `--signal`: the first
minus the second, or the mean of the two. `delay` takes a pair on either side
with `--trigger-minus`, `--trigger-mean`, `--response-minus` or
`--response-mean`. A pair is defined where both signals have samples and
changes wherever either does; every decision is made on the exact value.

`integrate` reports the integral and time average. `--times` multiplies
two real signals and `--negate` changes the sign of the first signal.

`measure --overshoot` also reports how far the signal rings past the two
levels of its step: `--initial` and `--final`, or else the values at the
window ends. `overshoot` passes the final level in the direction of the step
and `undershoot` the initial level against it, each as an `amount`, a
`fraction` of the step and the `at` of its first peak. Both are `null` and
`reason` says why when the window ends give no step, as for `slew`.

`margin` measures, at each edge of the one-bit `--clock` in the window, how
long `--data` (one bit or a vector) had been stable before it and stays
stable after it. It reads VCD and FST files.

`activity` summarises the switching of logic signals over the closed tick
window `[--start, --end]`, 0 to the end of the trace unless given: per
signal its value changes with the first and last of them, per bit the
rising and falling edges and the ticks spent at 0, 1, x and z, with rates
per second when the window has a duration and the file a timescale. Select
the signals by name (`--signals`) or by scope (`--scope`). `--limit` (1000)
bounds the bits the report describes; signals are summarised whole while it
lasts. `--max-distinct` (1024) bounds the distinct values counted for one
signal. It reads VCD and FST files.

`ac` measures a frequency response of a rawfile plot with a frequency
scale: `--signal` divided by `--reference`, or the signal alone. It reports
the gain in dB and the phase in degrees at `--at` Hz (the lowest sampled
frequency) and at the sweep peak, the half-power edges around the peak, and
for a loop gain the unity-gain frequency, the phase margin and the gain
margin. `--loop-gain` names the convention: `inverted` (the default) for a
response measured around a loop break, which comes back inverted, `direct`
for one with the inversion removed. `--limit` (1000) bounds the lists of
edges and of unity-gain crossings, not the scalars.

`diff` compares any pair of VCD and FST files, or two rawfiles. `--format` and
`--plot` apply to both. `--time-tol` is in femtoseconds, whatever the
timescales, and is for VCD and FST only: a disagreement that lasts no longer
is ignored. `--edge-tol` pairs changes to equal values within that many
femtoseconds. A pulse seen on only one side still differs. Alignment uses
the nth rising, falling or either edge on each named one-bit marker (n >= 1).
A map selects only its reference,candidate pairs. `--start` and `--end`
are for rawfiles only. `--abs-tol` and `--rel-tol` bound real and complex
samples; every tolerance is 0 unless given. `--signals` takes names as `diff`
prints them, which escapes a comma in a name as `\,` (and, in a VCD name, a
literal dot, bracket or backslash with a backslash); `#<n>` is not accepted.

`assert` runs an assertion manifest, a JSON file that names the traces to
check and the checks to run on each. A relative path in the manifest is taken
from the manifest's own directory. The report counts the checks that passed,
failed and could not be evaluated, then lists each failure with its
counterexample window and each error: at most `--limit` records (the
manifest's `max_records`, 1000 by default) with at most `--max-events`
samples each (its `max_events`, 16 by default). `--format` and `--plot` do
not apply.

Exit status: 0 the query was answered (for `diff`: and the traces match; for
`assert`: and every check passed), 1 it could not be (for `assert`: a check
could not be evaluated, a trace could not be read or the targets name no
trace, even when another check failed; the report is on stdout), 2 the
command line or a file is at fault, 3 `diff` found differences or `assert`
has a failed check, printed on stdout. A failure is one JSON diagnostic on
stderr:
  {"error":{"code":"unknown_signal","message":"..."}}
"#;

/// Every list result stops here unless the user says otherwise.
pub const DEFAULT_LIMIT: usize = 1000;

const FLAGS: &[&str] = &[
    "format",
    "plot",
    "limit",
    "max-events",
    "max-distinct",
    "scope",
    "filter",
    "signals",
    "signal",
    "reference",
    "at",
    "loop-gain",
    "clock",
    "data",
    "reading",
    "start",
    "end",
    "threshold",
    "edge",
    "hysteresis",
    "settling-target",
    "settling-tol",
    "overshoot",
    "times",
    "negate",
    "initial",
    "final",
    "ui",
    "phase",
    "time-tol",
    "edge-tol",
    "align-ref",
    "align-cand",
    "map",
    "map-file",
    "abs-tol",
    "rel-tol",
    "low",
    "high",
    "low-fraction",
    "high-fraction",
    "trigger",
    "response",
    "trigger-edge",
    "response-edge",
    "trigger-threshold",
    "response-threshold",
    "fundamental",
    "taper",
    "signed",
    "minus",
    "mean",
    "trigger-minus",
    "trigger-mean",
    "response-minus",
    "response-mean",
];

/// The flags that stand alone and take no value.
const SWITCHES: &[&str] = &["overshoot", "negate", "signed"];

const VERBS: &[&str] = &[
    "info",
    "signals",
    "slice",
    "transitions",
    "sample",
    "crossings",
    "measure",
    "integrate",
    "eye",
    "period",
    "slew",
    "delay",
    "margin",
    "activity",
    "spectrum",
    "ac",
    "diff",
    "assert",
];

#[derive(Debug)]
pub struct Cli {
    pub format: Format,
    pub plot: Option<String>,
    /// The path as the command line spells it.
    pub file: PathBuf,
    pub verb: Verb,
}

#[derive(Debug)]
pub enum Verb {
    Info {
        limit: usize,
    },
    Signals {
        scope: Option<String>,
        filter: Option<String>,
        limit: usize,
    },
    Slice {
        signals: Vec<String>,
        start: Bound,
        end: Bound,
        max_events: usize,
    },
    Transitions {
        signal: String,
        start: Option<u64>,
        end: Option<u64>,
        max_events: usize,
    },
    Sample {
        clock: String,
        signals: Vec<String>,
        edge: Edge,
        reading: Reading,
        start: Option<u64>,
        end: Option<u64>,
        max_events: usize,
    },
    Crossings {
        signal: String,
        pair: Option<Pair>,
        threshold: f64,
        edge: Edge,
        hysteresis: f64,
        start: Option<Bound>,
        end: Option<Bound>,
        limit: usize,
    },
    Integrate {
        signal: String,
        times: Option<String>,
        negate: bool,
        start: Option<Bound>,
        end: Option<Bound>,
    },
    Measure {
        signal: String,
        pair: Option<Pair>,
        start: Option<Bound>,
        end: Option<Bound>,
        settling: Option<(f64, f64)>,
        /// `None` without `--overshoot`; inside, the `--initial` and
        /// `--final` levels, or `None` for the values at the window ends.
        overshoot: Option<Option<(f64, f64)>>,
    },
    Slew {
        signal: String,
        pair: Option<Pair>,
        start: Option<Bound>,
        end: Option<Bound>,
        /// The library judges the numbers, so any `f64` gets this far.
        spec: TransitionSpec,
    },
    Eye {
        signal: String,
        pair: Option<Pair>,
        ui: f64,
        phase: Option<f64>,
        clock: Option<String>,
    },
    Period {
        signal: String,
        /// Needs real signals, so refused for a one-bit one.
        pair: Option<Pair>,
        /// Required for a real signal, refused for a one-bit one.
        threshold: Option<f64>,
        hysteresis: Option<f64>,
        /// The direction that delimits periods: rising or falling.
        edge: Edge,
        start: Option<Bound>,
        end: Option<Bound>,
    },
    Activity {
        selection: Selection,
        start: Option<u64>,
        end: Option<u64>,
        /// The most bits the report describes.
        limit: usize,
        /// The most distinct values counted for one signal.
        max_distinct: usize,
    },
    Spectrum(Spectrum),
    Ac {
        signal: String,
        /// The signal the output is divided by; the output alone without it.
        reference: Option<String>,
        /// The frequency of the gain in Hz; the lowest sampled one without it.
        at: Option<f64>,
        /// The sign convention of the loop gain the margins follow.
        loop_gain: LoopGain,
        /// The most edges and unity-gain crossings listed.
        limit: usize,
    },
    /// The file of [`Cli`] is the reference.
    Diff(Diff),
    Delay(Delay),
    Margin(Margin),
    /// The file of [`Cli`] is the manifest.
    Assert(Assert),
}

/// A `spectrum` query: the signal, the clock it is read on if any, the
/// fundamental and the window of one period.
#[derive(Debug)]
pub struct Spectrum {
    pub signal: String,
    /// The one-bit clock whose edges sample `signal`; `None` for a real
    /// signal, sampled against the axis.
    pub clock: Option<String>,
    /// The clock edges that count: rising unless given.
    pub edge: Edge,
    pub reading: Reading,
    /// Whether a sampled word is read as a two's complement number.
    pub signed: bool,
    /// The fundamental in hertz; `None` detects it.
    pub fundamental: Option<f64>,
    pub taper: Taper,
    pub start: Option<Bound>,
    pub end: Option<Bound>,
    /// The most harmonics listed.
    pub limit: usize,
}

/// The signals an `activity` query summarises.
#[derive(Debug)]
pub enum Selection {
    /// The named ones, in the order given.
    Signals(Vec<String>),
    /// Every one in the scope `prefix` or inside it, in file order.
    Scope(String),
}

#[derive(Debug)]
pub struct Diff {
    pub candidate: PathBuf,
    /// Names with their escapes, which the format of the files gives meaning.
    pub signals: Option<Vec<String>>,
    pub time_tol_fs: Option<u64>,
    pub edge_tol_fs: Option<u64>,
    pub alignment: Option<[EdgeMarker; 2]>,
    pub map: Vec<(String, String)>,
    pub map_file: Option<PathBuf>,
    pub abs_tol: f64,
    pub rel_tol: f64,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub limit: usize,
}

/// A `delay` query: the edges that start a measurement, those that end one,
/// and the window the starting edges lie in.
#[derive(Debug)]
pub struct Delay {
    pub trigger: Side,
    pub response: Side,
    pub start: Option<Bound>,
    pub end: Option<Bound>,
    pub limit: usize,
}

/// One end of a [`Delay`].
#[derive(Debug)]
pub struct Side {
    pub signal: String,
    /// The second real signal of a pair, and how the two are combined.
    pub pair: Option<Pair>,
    /// The edges that count: rising unless given.
    pub edge: Edge,
    /// The level a real signal crosses: one it needs and a one-bit signal refuses.
    pub threshold: Option<f64>,
}

/// A `margin` query: the clock, the data and the window its edges lie in.
#[derive(Debug)]
pub struct Margin {
    pub clock: String,
    pub data: String,
    /// The clock edges that count: rising unless given.
    pub edge: Edge,
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub limit: usize,
}

#[derive(Debug)]
pub struct Assert {
    /// Replaces the manifest's `max_records`.
    pub limit: Option<usize>,
    /// Replaces the manifest's `max_events`.
    pub max_events: Option<usize>,
}

/// The arguments after the program name, or `None` when help was requested.
pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Option<Cli>, Diagnostic> {
    let Some(Arguments {
        positionals,
        options,
    }) = split(arguments)?
    else {
        return Ok(None);
    };
    let (verb, file, candidate) = match positionals.as_slice() {
        [] => return Err(Diagnostic::usage("expected a verb and a file")),
        [verb, ..] if !verb.to_str().is_some_and(|verb| VERBS.contains(&verb)) => {
            return Err(Diagnostic::usage(format!(
                "unknown verb `{}`",
                verb.to_string_lossy()
            )));
        }
        [verb] => {
            return Err(Diagnostic::usage(format!(
                "`{}` needs a file",
                verb.to_string_lossy()
            )))
        }
        [verb, file] if verb != "diff" => (verb.to_str().expect("a known verb"), file, None),
        [verb, _] if verb == "diff" => {
            return Err(Diagnostic::usage(
                "`diff` needs a reference file and a candidate file",
            ));
        }
        [verb, file, candidate] if verb == "diff" => ("diff", file, Some(candidate)),
        [_, _, extra, ..] if positionals[0] != "diff" => {
            return Err(Diagnostic::usage(format!(
                "unexpected argument `{}`",
                extra.to_string_lossy()
            )));
        }
        [.., extra] => {
            return Err(Diagnostic::usage(format!(
                "unexpected argument `{}`",
                extra.to_string_lossy()
            )));
        }
    };
    if verb == "assert" {
        return Ok(Some(Cli {
            format: Format::Auto,
            plot: None,
            file: PathBuf::from(file),
            verb: Verb::Assert(assert(&options)?),
        }));
    }
    let (format, plot, own) = global(&options)?;
    let verb = match verb {
        "info" => info(&own),
        "signals" => signals(&own),
        "slice" => slice(&own),
        "transitions" => transitions(&own),
        "sample" => sample(&own),
        "crossings" => crossings(&own),
        "eye" => eye(&own),
        "period" => period(&own),
        "slew" => slew(&own),
        "integrate" => integrate(&own),
        "delay" => delay(&own),
        "margin" => margin(&own),
        "activity" => activity(&own),
        "spectrum" => spectrum(&own),
        "ac" => ac(&own),
        "diff" => diff(
            &own,
            PathBuf::from(candidate.expect("`diff` has two files")),
        ),
        _ => measure(&own),
    }?;
    Ok(Some(Cli {
        format,
        plot,
        file: PathBuf::from(file),
        verb,
    }))
}

/// An option with its value.
type RawOption = (String, String);

#[derive(Default)]
struct Arguments {
    positionals: Vec<OsString>,
    options: Vec<RawOption>,
}

/// An option takes the next argument as its value whatever it looks like,
/// including negative numbers and strings that spell a help flag. A switch of
/// `SWITCHES` stands alone.
fn split(arguments: impl IntoIterator<Item = OsString>) -> Result<Option<Arguments>, Diagnostic> {
    let mut parsed = Arguments::default();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        if argument == "-" || !argument.as_encoded_bytes().starts_with(b"-") {
            parsed.positionals.push(argument);
            continue;
        }
        let option = argument
            .to_str()
            .ok_or_else(|| Diagnostic::usage("option names and values must be valid UTF-8"))?;
        if matches!(option, "--help" | "-h") {
            return Ok(None);
        }
        let Some(option) = option.strip_prefix("--") else {
            return Err(Diagnostic::usage(format!("unrecognized option `{option}`")));
        };
        let (flag, inline) = match option.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_owned())),
            None => (option, None),
        };
        if !FLAGS.contains(&flag) {
            return Err(Diagnostic::usage(format!("unrecognized option `--{flag}`")));
        }
        if SWITCHES.contains(&flag) {
            if inline.is_some() {
                return Err(Diagnostic::usage(format!("`--{flag}` takes no value")));
            }
            parsed.options.push((flag.to_owned(), String::new()));
            continue;
        }
        let value = match inline {
            Some(value) => value,
            None => arguments
                .next()
                .ok_or_else(|| Diagnostic::usage(format!("`--{flag}` needs a value")))?
                .into_string()
                .map_err(|_| {
                    Diagnostic::usage(format!("the value for `--{flag}` must be valid UTF-8"))
                })?,
        };
        parsed.options.push((flag.to_owned(), value));
    }
    Ok(Some(parsed))
}

/// The options every verb takes, and the ones left for the verb itself.
fn global(options: &[RawOption]) -> Result<(Format, Option<String>, Vec<Flag<'_>>), Diagnostic> {
    let mut format = Format::Auto;
    let mut plot = None;
    let mut own = Vec::new();
    for (flag, value) in options {
        match flag.as_str() {
            "format" => {
                format = Format::parse(value).ok_or_else(|| {
                    Diagnostic::usage(format!(
                        "`--format` expects auto, vcd, fst or raw, got `{value}`"
                    ))
                })?;
            }
            "plot" => {
                if value.is_empty() {
                    return Err(Diagnostic::usage("`--plot` needs a plot index or name"));
                }
                plot = Some(value.clone());
            }
            _ => own.push((flag.as_str(), value.as_str())),
        }
    }
    Ok((format, plot, own))
}

type Flag<'a> = (&'a str, &'a str);

fn unexpected(verb: &str, flag: &str) -> Diagnostic {
    Diagnostic::usage(format!("`{verb}` takes no `--{flag}`"))
}

fn info(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("info", flag)),
        }
    }
    Ok(Verb::Info { limit })
}

fn signals(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut scope = None;
    let mut filter = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "scope" => scope = Some(value.to_owned()),
            "filter" => filter = Some(value.to_owned()),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("signals", flag)),
        }
    }
    Ok(Verb::Signals {
        scope,
        filter,
        limit,
    })
}

fn slice(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signals = None;
    let mut start = None;
    let mut end = None;
    let mut max_events = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signals" => signals = Some(list(flag, value)?),
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "max-events" => max_events = whole(flag, value)?,
            _ => return Err(unexpected("slice", flag)),
        }
    }
    Ok(Verb::Slice {
        signals: required("slice", "signals", signals)?,
        start: required("slice", "start", start)?,
        end: required("slice", "end", end)?,
        max_events,
    })
}

/// Keep the original decimal spelling for VCD and the rounded value for RAW.
#[derive(Debug)]
pub struct Bound {
    text: String,
    pub real: f64,
}

impl Bound {
    fn parse(flag: &str, text: &str) -> Result<Self, Diagnostic> {
        Ok(Self {
            text: text.to_owned(),
            real: finite(flag, text)?,
        })
    }

    pub fn tick(&self, flag: &str) -> Result<u64, Diagnostic> {
        self.exact_tick().ok_or_else(|| {
            Diagnostic::usage(format!(
                "`--{flag}` expects whole ticks for a VCD file, got `{}`",
                self.text
            ))
        })
    }

    pub fn exact_tick(&self) -> Option<u64> {
        if let Ok(tick) = self.text.parse() {
            return Some(tick);
        }
        let (digits, exponent) = decimal_parts(&self.text)?;
        let factor = 10u64.checked_pow(exponent.try_into().ok()?)?;
        digits.parse::<u64>().ok()?.checked_mul(factor)
    }

    pub fn collapses_with(&self, other: &Self) -> bool {
        self.real == other.real && decimal_parts(&self.text) != decimal_parts(&other.text)
    }

    /// Decimal places needed when the shortest binary round-trip string
    /// would echo a different VCD coordinate (e.g. 2^50 + 0.25).
    pub fn output_places(&self) -> Option<usize> {
        let requested = decimal_parts(&self.text)?;
        let shortest = serde_json::to_string(&self.real).expect("finite number");
        if Some(&requested) == decimal_parts(&shortest).as_ref() {
            None
        } else {
            Some(requested.1.saturating_neg().clamp(0, 1074) as usize)
        }
    }

    /// Keep the decimal bound for segment comparisons. The reported coordinate
    /// must still round-trip to the requested precision.
    pub fn analog_tick(&self, flag: &str) -> Result<BigRational, Diagnostic> {
        let requested = decimal_parts(&self.text);
        if let Some((digits, exponent)) = &requested {
            // 1074 places suffice for the exact expansion of any finite f64.
            let places = exponent.saturating_neg().clamp(0, 1074) as usize;
            let represented = format!("{:.*}", places, self.real);
            if decimal_parts(&represented) == requested {
                let coefficient =
                    BigRational::from_integer(digits.parse().expect("decimal digits"));
                // A surviving nonzero decimal has an exponent in -1074..=308.
                let scale = BigRational::from_integer(10.into()).pow(*exponent as i32);
                return Ok(coefficient * scale);
            }
        }
        Err(Code::CoordinatePrecision.with(format!(
            "`--{flag}` tick {} loses precision in an analog query",
            self.text
        )))
    }
}

/// A finite decimal as its signed significant digits times a power of ten.
/// Equivalent spellings (including exponents and signed zero) compare equal.
fn decimal_parts(text: &str) -> Option<(String, i64)> {
    let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
    let unsigned = mantissa.trim_start_matches(['+', '-']);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return Some(("0".to_owned(), 0));
    }
    let coefficient = significant.trim_end_matches('0');
    let trailing = i64::try_from(significant.len() - coefficient.len()).ok()?;
    let fractional = i64::try_from(fraction.len()).ok()?;
    let exponent = exponent
        .parse::<i64>()
        .ok()?
        .checked_add(trailing - fractional)?;
    let sign = if mantissa.starts_with('-') { "-" } else { "" };
    Some((format!("{sign}{coefficient}"), exponent))
}

fn transitions(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let mut start = None;
    let mut end = None;
    let mut max_events = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "start" => start = Some(tick(flag, value)?),
            "end" => end = Some(tick(flag, value)?),
            "max-events" => max_events = whole(flag, value)?,
            _ => return Err(unexpected("transitions", flag)),
        }
    }
    Ok(Verb::Transitions {
        signal: required("transitions", "signal", signal)?,
        start,
        end,
        max_events,
    })
}

fn sample(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut clock = None;
    let mut signals = None;
    let mut edge = Edge::Rising;
    let mut reading = Reading::Before;
    let mut start = None;
    let mut end = None;
    let mut max_events = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "clock" => clock = Some(name(flag, value)?),
            "signals" => signals = Some(list(flag, value)?),
            "edge" => edge = edge_value(flag, value)?,
            "reading" => reading = reading_value(flag, value)?,
            "start" => start = Some(tick(flag, value)?),
            "end" => end = Some(tick(flag, value)?),
            "max-events" => max_events = whole(flag, value)?,
            _ => return Err(unexpected("sample", flag)),
        }
    }
    Ok(Verb::Sample {
        clock: required("sample", "clock", clock)?,
        signals: required("sample", "signals", signals)?,
        edge,
        reading,
        start,
        end,
        max_events,
    })
}

fn crossings(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let (mut minus, mut mean) = (None, None);
    let mut threshold = None;
    let mut edge = Edge::Either;
    let mut hysteresis = 0.0;
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "minus" => minus = Some(name(flag, value)?),
            "mean" => mean = Some(name(flag, value)?),
            "threshold" => threshold = Some(finite(flag, value)?),
            "edge" => edge = edge_value(flag, value)?,
            "hysteresis" => hysteresis = non_negative(flag, value)?,
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("crossings", flag)),
        }
    }
    Ok(Verb::Crossings {
        signal: required("crossings", "signal", signal)?,
        pair: pair("crossings", "", minus, mean)?,
        threshold: required("crossings", "threshold", threshold)?,
        edge,
        hysteresis,
        start,
        end,
        limit,
    })
}

fn integrate(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let (mut signal, mut times) = (None, None);
    let (mut start, mut end) = (None, None);
    let mut negate = false;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "times" => times = Some(name(flag, value)?),
            "negate" => negate = true,
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            _ => return Err(unexpected("integrate", flag)),
        }
    }
    Ok(Verb::Integrate {
        signal: required("integrate", "signal", signal)?,
        times,
        negate,
        start,
        end,
    })
}

fn measure(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let (mut minus, mut mean) = (None, None);
    let mut start = None;
    let mut end = None;
    let mut target = None;
    let mut tolerance = None;
    let mut overshoot = false;
    let mut initial = None;
    let mut final_level = None;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "minus" => minus = Some(name(flag, value)?),
            "mean" => mean = Some(name(flag, value)?),
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "settling-target" => target = Some(finite(flag, value)?),
            "settling-tol" => tolerance = Some(non_negative(flag, value)?),
            "overshoot" => overshoot = true,
            "initial" => initial = Some(number(flag, value)?),
            "final" => final_level = Some(number(flag, value)?),
            _ => return Err(unexpected("measure", flag)),
        }
    }
    let settling = match (target, tolerance) {
        (Some(target), Some(tolerance)) => Some((target, tolerance)),
        (None, None) => None,
        _ => {
            return Err(Diagnostic::usage(
                "`--settling-target` and `--settling-tol` go together",
            ))
        }
    };
    let levels = match (initial, final_level) {
        (Some(initial), Some(final_level)) => Some((initial, final_level)),
        (None, None) => None,
        _ => return Err(Diagnostic::usage("`--initial` and `--final` go together")),
    };
    if levels.is_some() && !overshoot {
        return Err(Diagnostic::usage(
            "`--initial` and `--final` go with `--overshoot`",
        ));
    }
    Ok(Verb::Measure {
        signal: required("measure", "signal", signal)?,
        pair: pair("measure", "", minus, mean)?,
        start,
        end,
        settling,
        overshoot: overshoot.then_some(levels),
    })
}

fn slew(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let (mut minus, mut mean) = (None, None);
    let mut start = None;
    let mut end = None;
    let mut low = None;
    let mut high = None;
    let mut spec = TransitionSpec::default();
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "minus" => minus = Some(name(flag, value)?),
            "mean" => mean = Some(name(flag, value)?),
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "low" => low = Some(number(flag, value)?),
            "high" => high = Some(number(flag, value)?),
            "low-fraction" => spec.fractions.0 = number(flag, value)?,
            "high-fraction" => spec.fractions.1 = number(flag, value)?,
            _ => return Err(unexpected("slew", flag)),
        }
    }
    spec.levels = match (low, high) {
        (Some(low), Some(high)) => Some((low, high)),
        (None, None) => None,
        _ => return Err(Diagnostic::usage("`--low` and `--high` go together")),
    };
    Ok(Verb::Slew {
        signal: required("slew", "signal", signal)?,
        pair: pair("slew", "", minus, mean)?,
        start,
        end,
        spec,
    })
}

fn eye(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let (mut signal, mut minus, mut mean, mut clock) = (None, None, None, None);
    let (mut ui, mut phase) = (None, None);
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "minus" => minus = Some(name(flag, value)?),
            "mean" => mean = Some(name(flag, value)?),
            "clock" => clock = Some(name(flag, value)?),
            "ui" => ui = Some(above_zero(flag, value)?),
            "phase" => phase = Some(non_negative(flag, value)?),
            _ => return Err(unexpected("eye", flag)),
        }
    }
    let ui = required("eye", "ui", ui)?;
    if phase.is_some_and(|p| p >= ui) {
        return Err(Diagnostic::usage("`--phase` must be smaller than `--ui`"));
    }
    Ok(Verb::Eye {
        signal: required("eye", "signal", signal)?,
        pair: pair("eye", "", minus, mean)?,
        ui,
        phase,
        clock,
    })
}

fn period(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let (mut minus, mut mean) = (None, None);
    let mut threshold = None;
    let mut hysteresis = None;
    let mut edge = Edge::Rising;
    let mut start = None;
    let mut end = None;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "minus" => minus = Some(name(flag, value)?),
            "mean" => mean = Some(name(flag, value)?),
            "threshold" => threshold = Some(finite(flag, value)?),
            "hysteresis" => hysteresis = Some(non_negative(flag, value)?),
            "edge" => {
                edge = match edge_value(flag, value) {
                    Ok(edge @ (Edge::Rising | Edge::Falling)) => edge,
                    _ => {
                        return Err(Diagnostic::usage(format!(
                            "`--{flag}` of `period` expects rising or falling, got `{value}`"
                        )))
                    }
                }
            }
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            _ => return Err(unexpected("period", flag)),
        }
    }
    Ok(Verb::Period {
        signal: required("period", "signal", signal)?,
        pair: pair("period", "", minus, mean)?,
        threshold,
        hysteresis,
        edge,
        start,
        end,
    })
}

fn delay(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut trigger = None;
    let mut response = None;
    let mut trigger_edge = Edge::Rising;
    let mut response_edge = Edge::Rising;
    let mut trigger_threshold = None;
    let mut response_threshold = None;
    let (mut trigger_minus, mut trigger_mean) = (None, None);
    let (mut response_minus, mut response_mean) = (None, None);
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "trigger" => trigger = Some(name(flag, value)?),
            "trigger-edge" => trigger_edge = edge_value(flag, value)?,
            "trigger-threshold" => trigger_threshold = Some(finite(flag, value)?),
            "trigger-minus" => trigger_minus = Some(name(flag, value)?),
            "trigger-mean" => trigger_mean = Some(name(flag, value)?),
            "response" => response = Some(name(flag, value)?),
            "response-edge" => response_edge = edge_value(flag, value)?,
            "response-threshold" => response_threshold = Some(finite(flag, value)?),
            "response-minus" => response_minus = Some(name(flag, value)?),
            "response-mean" => response_mean = Some(name(flag, value)?),
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("delay", flag)),
        }
    }
    Ok(Verb::Delay(Delay {
        trigger: Side {
            signal: required("delay", "trigger", trigger)?,
            pair: pair("delay", "trigger-", trigger_minus, trigger_mean)?,
            edge: trigger_edge,
            threshold: trigger_threshold,
        },
        response: Side {
            signal: required("delay", "response", response)?,
            pair: pair("delay", "response-", response_minus, response_mean)?,
            edge: response_edge,
            threshold: response_threshold,
        },
        start,
        end,
        limit,
    }))
}

fn margin(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut clock = None;
    let mut data = None;
    let mut edge = Edge::Rising;
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "clock" => clock = Some(name(flag, value)?),
            "data" => data = Some(name(flag, value)?),
            "edge" => edge = edge_value(flag, value)?,
            "start" => start = Some(tick(flag, value)?),
            "end" => end = Some(tick(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("margin", flag)),
        }
    }
    Ok(Verb::Margin(Margin {
        clock: required("margin", "clock", clock)?,
        data: required("margin", "data", data)?,
        edge,
        start,
        end,
        limit,
    }))
}

fn activity(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signals = None;
    let mut scope = None;
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    let mut max_distinct = DEFAULT_MAX_DISTINCT;
    for &(flag, value) in own {
        match flag {
            "signals" => signals = Some(list(flag, value)?),
            "scope" => scope = Some(value.to_owned()),
            "start" => start = Some(tick(flag, value)?),
            "end" => end = Some(tick(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            "max-distinct" => max_distinct = whole(flag, value)?,
            _ => return Err(unexpected("activity", flag)),
        }
    }
    let selection = match (signals, scope) {
        (Some(signals), None) => Selection::Signals(signals),
        (None, Some(prefix)) => Selection::Scope(prefix),
        (Some(_), Some(_)) => {
            return Err(Diagnostic::usage(
                "`activity` takes `--signals` or `--scope`, not both",
            ))
        }
        (None, None) => {
            return Err(Diagnostic::usage(
                "`activity` needs `--signals` or `--scope`",
            ))
        }
    };
    Ok(Verb::Activity {
        selection,
        start,
        end,
        limit,
        max_distinct,
    })
}

fn spectrum(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let mut clock = None;
    let mut edge = Edge::Rising;
    let mut reading = Reading::Before;
    let (mut edge_given, mut reading_given, mut signed) = (false, false, false);
    let mut fundamental = None;
    let mut taper = Taper::Rectangular;
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "clock" => clock = Some(name(flag, value)?),
            "edge" => {
                edge = edge_value(flag, value)?;
                edge_given = true;
            }
            "reading" => {
                reading = reading_value(flag, value)?;
                reading_given = true;
            }
            "signed" => signed = true,
            "fundamental" => fundamental = Some(above_zero(flag, value)?),
            "taper" => taper = taper_value(flag, value)?,
            "start" => start = Some(Bound::parse(flag, value)?),
            "end" => end = Some(Bound::parse(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("spectrum", flag)),
        }
    }
    if clock.is_none() {
        for (flag, given) in [
            ("edge", edge_given),
            ("reading", reading_given),
            ("signed", signed),
        ] {
            if given {
                return Err(Diagnostic::usage(format!(
                    "`--{flag}` of `spectrum` goes with `--clock`"
                )));
            }
        }
    }
    Ok(Verb::Spectrum(Spectrum {
        signal: required("spectrum", "signal", signal)?,
        clock,
        edge,
        reading,
        signed,
        fundamental,
        taper,
        start,
        end,
        limit,
    }))
}

fn ac(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let mut reference = None;
    let mut at = None;
    let mut loop_gain = LoopGain::default();
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "reference" => reference = Some(name(flag, value)?),
            "at" => at = Some(above_zero(flag, value)?),
            "loop-gain" => loop_gain = loop_gain_value(flag, value)?,
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("ac", flag)),
        }
    }
    Ok(Verb::Ac {
        signal: required("ac", "signal", signal)?,
        reference,
        at,
        loop_gain,
        limit,
    })
}

fn diff(own: &[Flag<'_>], candidate: PathBuf) -> Result<Verb, Diagnostic> {
    let (mut align_ref, mut align_cand) = (None, None);
    let mut request = Diff {
        candidate,
        signals: None,
        time_tol_fs: None,
        edge_tol_fs: None,
        alignment: None,
        map: Vec::new(),
        map_file: None,
        abs_tol: 0.0,
        rel_tol: 0.0,
        start: None,
        end: None,
        limit: DEFAULT_LIMIT,
    };
    for &(flag, value) in own {
        match flag {
            "signals" => request.signals = Some(escaped_list(flag, value)?),
            "time-tol" | "edge-tol" => {
                let tolerance = Some(value.parse().map_err(|_| {
                    Diagnostic::usage(format!(
                        "`--{flag}` expects a non-negative whole number of femtoseconds, got `{value}`"
                    ))
                })?);
                if flag == "edge-tol" {
                    request.edge_tol_fs = tolerance;
                } else {
                    request.time_tol_fs = tolerance;
                }
            }
            "align-ref" => align_ref = Some(marker(flag, value)?),
            "align-cand" => align_cand = Some(marker(flag, value)?),
            "map" => {
                let fields = escaped_fields(value);
                let [a, b] = fields.as_slice() else {
                    return Err(Diagnostic::usage("`--map` needs reference,candidate"));
                };
                request.map.push((name(flag, a)?, name(flag, b)?));
            }
            "map-file" => {
                if request.map_file.replace(PathBuf::from(value)).is_some() {
                    return Err(Diagnostic::usage("supply a single `--map-file`"));
                }
            }
            "abs-tol" => request.abs_tol = non_negative(flag, value)?,
            "rel-tol" => request.rel_tol = non_negative(flag, value)?,
            "start" => request.start = Some(finite(flag, value)?),
            "end" => request.end = Some(finite(flag, value)?),
            "limit" => request.limit = whole(flag, value)?,
            _ => return Err(unexpected("diff", flag)),
        }
    }
    request.alignment = match (align_ref, align_cand) {
        (Some(a), Some(b)) => Some([a, b]),
        (None, None) => None,
        _ => {
            return Err(Diagnostic::usage(
                "alignment needs both `--align-ref` and `--align-cand`",
            ))
        }
    };
    if request.time_tol_fs.is_some() && request.edge_tol_fs.is_some() {
        return Err(Diagnostic::usage(
            "choose either `--edge-tol` or `--time-tol`",
        ));
    }
    if usize::from(request.signals.is_some())
        + usize::from(!request.map.is_empty())
        + usize::from(request.map_file.is_some())
        > 1
    {
        return Err(Diagnostic::usage(
            "choose one of `--signals`, repeated `--map`, or `--map-file`",
        ));
    }
    Ok(Verb::Diff(request))
}

fn marker(flag: &str, value: &str) -> Result<EdgeMarker, Diagnostic> {
    let fields = escaped_fields(value);
    let [signal, edge, count] = fields.as_slice() else {
        return Err(Diagnostic::usage(format!(
            "`--{flag}` needs name,edge,count"
        )));
    };
    Ok(EdgeMarker {
        signal: read_path(&name(flag, signal)?),
        edge: edge_value(flag, edge.trim())?,
        count: count.trim().parse().map_err(|_| {
            Diagnostic::usage(format!("`--{flag}` needs an edge count of at least 1"))
        })?,
    })
}

/// Undo the additional comma escape used when printing diff paths in the CLI.
pub(super) fn read_path(item: &str) -> String {
    item.replace("\\,", ",")
}

/// `assert` reads a manifest, not a waveform, so it takes none of the global
/// options: `--format` and `--plot` are refused like any other.
fn assert(options: &[RawOption]) -> Result<Assert, Diagnostic> {
    let mut limit = None;
    let mut max_events = None;
    for (flag, value) in options {
        match flag.as_str() {
            "limit" => limit = Some(positive(flag, value)?),
            "max-events" => max_events = Some(positive(flag, value)?),
            _ => return Err(unexpected("assert", flag)),
        }
    }
    Ok(Assert { limit, max_events })
}

/// Splits at every comma that no backslash escapes. The escapes are kept.
fn escaped_fields(value: &str) -> Vec<String> {
    let mut names = vec![String::new()];
    let mut escaped = false;
    for c in value.chars() {
        if c == ',' && !escaped {
            names.push(String::new());
        } else {
            names.last_mut().expect("never empty").push(c);
        }
        escaped = c == '\\' && !escaped;
    }
    names
}

fn escaped_list(flag: &str, value: &str) -> Result<Vec<String>, Diagnostic> {
    let names: Vec<String> = escaped_fields(value)
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        Err(Diagnostic::usage(format!(
            "`--{flag}` needs at least one name"
        )))
    } else {
        Ok(names)
    }
}

/// The pair `--<prefix>minus` or `--<prefix>mean` names: at most one of the two.
fn pair(
    verb: &str,
    prefix: &str,
    minus: Option<String>,
    mean: Option<String>,
) -> Result<Option<Pair>, Diagnostic> {
    match (minus, mean) {
        (None, None) => Ok(None),
        (Some(other), None) => Ok(Some(Pair {
            other,
            combine: Combine::Difference,
        })),
        (None, Some(other)) => Ok(Some(Pair {
            other,
            combine: Combine::Mean,
        })),
        (Some(_), Some(_)) => Err(Diagnostic::usage(format!(
            "`{verb}` takes `--{prefix}minus` or `--{prefix}mean`, not both"
        ))),
    }
}

fn required<T>(verb: &str, flag: &str, value: Option<T>) -> Result<T, Diagnostic> {
    value.ok_or_else(|| Diagnostic::usage(format!("`{verb}` needs `--{flag}`")))
}

fn whole(flag: &str, value: &str) -> Result<usize, Diagnostic> {
    value.parse().map_err(|_| {
        Diagnostic::usage(format!(
            "`--{flag}` expects a non-negative whole number, got `{value}`"
        ))
    })
}

/// A count that replaces a manifest limit, which is at least 1.
fn positive(flag: &str, value: &str) -> Result<usize, Diagnostic> {
    value
        .parse()
        .ok()
        .filter(|count| *count >= 1)
        .ok_or_else(|| {
            Diagnostic::usage(format!(
                "`--{flag}` expects a whole number of at least 1, got `{value}`"
            ))
        })
}

fn tick(flag: &str, value: &str) -> Result<u64, Diagnostic> {
    value.parse().map_err(|_| {
        Diagnostic::usage(format!(
            "`--{flag}` expects a non-negative whole tick, got `{value}`"
        ))
    })
}

/// Any `f64`, for an option whose range the library checks.
fn number(flag: &str, value: &str) -> Result<f64, Diagnostic> {
    value
        .parse()
        .map_err(|_| Diagnostic::usage(format!("`--{flag}` expects a number, got `{value}`")))
}

fn finite(flag: &str, value: &str) -> Result<f64, Diagnostic> {
    value
        .parse()
        .ok()
        .filter(|number: &f64| number.is_finite())
        .ok_or_else(|| {
            Diagnostic::usage(format!("`--{flag}` expects a finite number, got `{value}`"))
        })
}

/// A finite number above zero, for a frequency.
fn above_zero(flag: &str, value: &str) -> Result<f64, Diagnostic> {
    value
        .parse()
        .ok()
        .filter(|number: &f64| number.is_finite() && *number > 0.0)
        .ok_or_else(|| {
            Diagnostic::usage(format!(
                "`--{flag}` expects a finite positive number, got `{value}`"
            ))
        })
}

fn taper_value(flag: &str, value: &str) -> Result<Taper, Diagnostic> {
    match value {
        "rectangular" => Ok(Taper::Rectangular),
        "hann" => Ok(Taper::Hann),
        _ => Err(Diagnostic::usage(format!(
            "`--{flag}` expects rectangular or hann, got `{value}`"
        ))),
    }
}

fn loop_gain_value(flag: &str, value: &str) -> Result<LoopGain, Diagnostic> {
    match value {
        "inverted" => Ok(LoopGain::Inverted),
        "direct" => Ok(LoopGain::Direct),
        _ => Err(Diagnostic::usage(format!(
            "`--{flag}` expects inverted or direct, got `{value}`"
        ))),
    }
}

fn non_negative(flag: &str, value: &str) -> Result<f64, Diagnostic> {
    value
        .parse()
        .ok()
        .filter(|number: &f64| number.is_finite() && *number >= 0.0)
        .ok_or_else(|| {
            Diagnostic::usage(format!(
                "`--{flag}` expects a finite non-negative number, got `{value}`"
            ))
        })
}

fn name(flag: &str, value: &str) -> Result<String, Diagnostic> {
    let value = value.trim();
    if value.is_empty() {
        Err(Diagnostic::usage(format!("`--{flag}` needs a name")))
    } else {
        Ok(value.to_owned())
    }
}

fn list(flag: &str, value: &str) -> Result<Vec<String>, Diagnostic> {
    let names: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        Err(Diagnostic::usage(format!(
            "`--{flag}` needs at least one name"
        )))
    } else {
        Ok(names)
    }
}

fn edge_value(flag: &str, value: &str) -> Result<Edge, Diagnostic> {
    match value {
        "rising" => Ok(Edge::Rising),
        "falling" => Ok(Edge::Falling),
        "either" => Ok(Edge::Either),
        _ => Err(Diagnostic::usage(format!(
            "`--{flag}` expects rising, falling or either, got `{value}`"
        ))),
    }
}

fn reading_value(flag: &str, value: &str) -> Result<Reading, Diagnostic> {
    match value {
        "before" => Ok(Reading::Before),
        "after" => Ok(Reading::After),
        _ => Err(Diagnostic::usage(format!(
            "`--{flag}` expects before or after, got `{value}`"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_analog_bounds_retain_the_requested_decimal_precision() {
        let bound = |text| Bound::parse("start", text).unwrap();
        assert_eq!(
            bound("1.20").analog_tick("start"),
            Ok(BigRational::new(6.into(), 5.into()))
        );
        let exact = bound("1125899906842624.25");
        assert_eq!(
            exact.analog_tick("start"),
            Ok(BigRational::from_float((1u64 << 50) as f64 + 0.25).unwrap())
        );
        assert!(!exact.collapses_with(&bound("112589990684262425e-2")));
        assert!(exact.collapses_with(&bound("1125899906842624.2")));
        assert!(bound("1e-1000").analog_tick("start").is_err());
    }

    #[test]
    fn slice_ticks_are_exact_whole_non_negative_counts_that_fit() {
        for (text, tick) in [
            ("0", 0),
            ("-0.0", 0),
            ("5.00", 5),
            ("1e3", 1000),
            ("1000e-3", 1),
            ("9.007199254740993e15", 9_007_199_254_740_993),
            ("18446744073709551615.0", u64::MAX),
        ] {
            assert_eq!(Bound::parse("start", text).unwrap().tick("start"), Ok(tick));
        }
        for text in [
            "-1",
            "1.5",
            "1.0000000000000000000001",
            "1e-1000",
            "NaN",
            "inf",
            "18446744073709551616",
        ] {
            assert!(
                Bound::parse("start", text)
                    .and_then(|bound| bound.tick("start"))
                    .is_err(),
                "{text}"
            );
        }
    }
}
