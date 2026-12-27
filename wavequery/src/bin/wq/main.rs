//! `wq`: query or compare VCD files, FST files and SPICE rawfiles, or check
//! an assertion manifest against them, answering with one bounded JSON
//! document.

mod args;
mod assert;
mod compare;
mod diagnostic;
mod json;
mod source;
mod verbs;

use std::io::{self, Write};
use std::process::ExitCode;

use diagnostic::{Code, Diagnostic};

/// The exit status of a completed `diff` that found differences.
const DIFFERENT: u8 = 3;

fn main() -> ExitCode {
    let cli = match args::parse(std::env::args_os().skip(1)) {
        Ok(Some(cli)) => cli,
        Ok(None) => {
            print!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(diagnostic) => return fail(diagnostic),
    };
    if let args::Verb::Assert(request) = &cli.verb {
        return match assert::run(&cli.file, request) {
            Ok(report) => print(&report, ExitCode::from(assert::exit(&report))),
            Err(diagnostic) => fail(diagnostic),
        };
    }
    let source = match source::load(&cli.file, cli.format, cli.plot.as_deref()) {
        Ok(source) => source,
        Err(diagnostic) => return fail(diagnostic),
    };
    if let args::Verb::Diff(request) = &cli.verb {
        let candidate = source::load(&request.candidate, cli.format, cli.plot.as_deref());
        let candidate = match candidate {
            Ok(candidate) => candidate,
            Err(diagnostic) => return fail(diagnostic),
        };
        return match compare::run(&source, &candidate, request) {
            Ok(report) if report.pass() => print(&report, ExitCode::SUCCESS),
            Ok(report) => print(&report, ExitCode::from(DIFFERENT)),
            Err(diagnostic) => fail(diagnostic),
        };
    }
    let report = match verbs::run(&source, &cli.verb) {
        Ok(report) => report,
        Err(diagnostic) => return fail(diagnostic),
    };
    print(&report, ExitCode::SUCCESS)
}

/// The document on stdout and `status`, unless it cannot be written.
fn print(report: &impl serde::Serialize, status: ExitCode) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let written = serde_json::to_writer(&mut stdout, report).and_then(|()| finish(&mut stdout));
    match written {
        Ok(()) => status,
        Err(error) => {
            fail(Code::CannotWriteOutput.with(format!("cannot write the result: {error}")))
        }
    }
}

/// Ends the document with a newline and flushes it.
fn finish(stream: &mut impl Write) -> serde_json::Result<()> {
    stream
        .write_all(b"\n")
        .and_then(|()| stream.flush())
        .map_err(io_error)
}

fn io_error(error: io::Error) -> serde_json::Error {
    serde_json::Error::io(error)
}

/// The diagnostic on stderr and the exit status its code calls for. Nothing
/// can be reported if stderr is lost too.
fn fail(diagnostic: Diagnostic) -> ExitCode {
    let mut stderr = io::stderr().lock();
    let _ = serde_json::to_writer(&mut stderr, &diagnostic).and_then(|()| finish(&mut stderr));
    ExitCode::from(diagnostic.code.exit())
}
