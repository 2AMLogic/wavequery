//! `wq`: query a VCD or a SPICE rawfile as one bounded JSON document.

mod args;
mod diagnostic;
mod json;
mod source;
mod verbs;

use std::io::{self, Write};
use std::process::ExitCode;

use diagnostic::{Code, Diagnostic};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        print!("{}", args::USAGE);
        return ExitCode::SUCCESS;
    }
    let cli = match args::parse(arguments) {
        Ok(cli) => cli,
        Err(diagnostic) => return fail(diagnostic),
    };
    let source = match source::load(&cli.file, cli.format, cli.plot.as_deref()) {
        Ok(source) => source,
        Err(diagnostic) => return fail(diagnostic),
    };
    let report = match verbs::run(&source, &cli.verb) {
        Ok(report) => report,
        Err(diagnostic) => return fail(diagnostic),
    };
    let mut stdout = io::stdout().lock();
    let written = serde_json::to_writer(&mut stdout, &report).and_then(|()| finish(&mut stdout));
    match written {
        Ok(()) => ExitCode::SUCCESS,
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
