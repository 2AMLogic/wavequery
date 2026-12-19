//! The command line: one verb, one file, and the options each verb takes.

use crate::diagnostic::Diagnostic;
use crate::source::Format;
use wavequery::analog::Edge;

pub const USAGE: &str = r#"wq: query VCD and SPICE raw waveforms as bounded JSON

usage: wq [options] info <file> [--limit <n>]
       wq [options] signals <file> [--scope <prefix>] [--filter <text>] [--limit <n>]
       wq [options] slice <file> --signals <s1,s2,...> --start <t0> --end <t1> [--max-events <n>]
       wq [options] transitions <file> --signal <s> [--start <t0>] [--end <t1>] [--max-events <n>]
       wq [options] crossings <file> --signal <s> --threshold <v> [--edge rising|falling|either]
                    [--hysteresis <band>] [--start <t0>] [--end <t1>] [--limit <n>]
       wq [options] measure <file> --signal <s> [--start <t0>] [--end <t1>]
                    [--settling-target <v> --settling-tol <tol>]
       wq --help

options:
  --format auto|vcd|raw   which reader to use; auto, the default, tells from the file
  --plot <index|name>     plot of a SPICE rawfile, by index or by a name only
                          one plot has; the first plot by default

VCD times are whole ticks in the file's timescale. The times of a rawfile are
the scale of the selected plot. A signal is named as `wq signals` spells it,
or as `#<n>` for the signal at index <n> of that listing. Every list stops at
its limit, 1000 unless given, and says `"truncated":true` when more exists.
See wavequery/README.md for the JSON documents.

Exit status: 0 the query was answered, 1 it could not be, 2 the command line
or the file is at fault. A failure is one JSON diagnostic on stderr:
  {"error":{"code":"unknown_signal","message":"..."}}
"#;

/// Every list result stops here unless the user says otherwise.
pub const DEFAULT_LIMIT: usize = 1000;

const FLAGS: [&str; 15] = [
    "format",
    "plot",
    "limit",
    "max-events",
    "scope",
    "filter",
    "signals",
    "signal",
    "start",
    "end",
    "threshold",
    "edge",
    "hysteresis",
    "settling-target",
    "settling-tol",
];

const VERBS: [&str; 6] = [
    "info",
    "signals",
    "slice",
    "transitions",
    "crossings",
    "measure",
];

#[derive(Debug)]
pub struct Cli {
    pub format: Format,
    pub plot: Option<String>,
    /// The path as the command line spells it.
    pub file: String,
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
        start: f64,
        end: f64,
        max_events: usize,
    },
    Transitions {
        signal: String,
        start: Option<u64>,
        end: Option<u64>,
        max_events: usize,
    },
    Crossings {
        signal: String,
        threshold: f64,
        edge: Edge,
        hysteresis: f64,
        start: Option<f64>,
        end: Option<f64>,
        limit: usize,
    },
    Measure {
        signal: String,
        start: Option<f64>,
        end: Option<f64>,
        settling: Option<(f64, f64)>,
    },
}

/// The arguments after the program name. `--help` is the caller's.
pub fn parse(arguments: Vec<String>) -> Result<Cli, Diagnostic> {
    let (positionals, options) = split(arguments)?;
    let is_verb = |name: &str| VERBS.contains(&name);
    let (verb, file) = match positionals.as_slice() {
        [] => return Err(Diagnostic::usage("expected a verb and a file")),
        [verb, ..] if !is_verb(verb) => {
            return Err(Diagnostic::usage(format!("unknown verb `{verb}`")));
        }
        [verb] => return Err(Diagnostic::usage(format!("`{verb}` needs a file"))),
        [verb, file] => (verb.as_str(), file.as_str()),
        [_, _, extra, ..] => {
            return Err(Diagnostic::usage(format!("unexpected argument `{extra}`")));
        }
    };
    let (format, plot, own) = global(&options)?;
    let verb = match verb {
        "info" => info(&own),
        "signals" => signals(&own),
        "slice" => slice(&own),
        "transitions" => transitions(&own),
        "crossings" => crossings(&own),
        _ => measure(&own),
    }?;
    Ok(Cli {
        format,
        plot,
        file: file.to_owned(),
        verb,
    })
}

/// An option with its value.
type RawOption = (String, String);

/// Positional arguments and `--flag value` pairs, in order. An option takes
/// the next argument as its value whatever it looks like, so a negative
/// number is a value.
fn split(arguments: Vec<String>) -> Result<(Vec<String>, Vec<RawOption>), Diagnostic> {
    let mut positionals = Vec::new();
    let mut options = Vec::new();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        if let Some(option) = argument.strip_prefix("--") {
            let (flag, inline) = match option.split_once('=') {
                Some((flag, value)) => (flag, Some(value.to_owned())),
                None => (option, None),
            };
            if !FLAGS.contains(&flag) {
                return Err(Diagnostic::usage(format!("unrecognized option `--{flag}`")));
            }
            let value = match inline {
                Some(value) => value,
                None => arguments
                    .next()
                    .ok_or_else(|| Diagnostic::usage(format!("`--{flag}` needs a value")))?,
            };
            options.push((flag.to_owned(), value));
        } else if argument.starts_with('-') && argument != "-" {
            return Err(Diagnostic::usage(format!(
                "unrecognized option `{argument}`"
            )));
        } else {
            positionals.push(argument);
        }
    }
    Ok((positionals, options))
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
                        "`--format` expects auto, vcd or raw, got `{value}`"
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
            "start" => start = Some(finite(flag, value)?),
            "end" => end = Some(finite(flag, value)?),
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

fn crossings(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let mut threshold = None;
    let mut edge = Edge::Either;
    let mut hysteresis = 0.0;
    let mut start = None;
    let mut end = None;
    let mut limit = DEFAULT_LIMIT;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "threshold" => threshold = Some(finite(flag, value)?),
            "edge" => edge = edge_value(flag, value)?,
            "hysteresis" => hysteresis = non_negative(flag, value)?,
            "start" => start = Some(finite(flag, value)?),
            "end" => end = Some(finite(flag, value)?),
            "limit" => limit = whole(flag, value)?,
            _ => return Err(unexpected("crossings", flag)),
        }
    }
    Ok(Verb::Crossings {
        signal: required("crossings", "signal", signal)?,
        threshold: required("crossings", "threshold", threshold)?,
        edge,
        hysteresis,
        start,
        end,
        limit,
    })
}

fn measure(own: &[Flag<'_>]) -> Result<Verb, Diagnostic> {
    let mut signal = None;
    let mut start = None;
    let mut end = None;
    let mut target = None;
    let mut tolerance = None;
    for &(flag, value) in own {
        match flag {
            "signal" => signal = Some(name(flag, value)?),
            "start" => start = Some(finite(flag, value)?),
            "end" => end = Some(finite(flag, value)?),
            "settling-target" => target = Some(finite(flag, value)?),
            "settling-tol" => tolerance = Some(non_negative(flag, value)?),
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
    Ok(Verb::Measure {
        signal: required("measure", "signal", signal)?,
        start,
        end,
        settling,
    })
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

fn tick(flag: &str, value: &str) -> Result<u64, Diagnostic> {
    value.parse().map_err(|_| {
        Diagnostic::usage(format!(
            "`--{flag}` expects a non-negative whole tick, got `{value}`"
        ))
    })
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
