//! `wq assert`: run an assertion manifest. The checks and the report are
//! those of [`wavequery::assert`]; this module loads the manifest from its
//! own directory, applies the limits of the command line and turns a run
//! into an exit status.

use crate::args::Assert;
use crate::diagnostic::{Code, Diagnostic};
use std::path::Path;
use wavequery::assert::{Manifest, ManifestError, Report};

/// The exit status of a run that could not be checked.
pub const UNCHECKED: u8 = 1;
/// The exit status of a run with a failed check and no error, as `diff`
/// reports differences.
pub const FAILED: u8 = 3;

/// Reads, parses and validates the manifest at `path`, then evaluates it with
/// every relative path taken from the directory of the manifest.
pub fn run(path: &Path, request: &Assert) -> Result<Report, Diagnostic> {
    let mut manifest = Manifest::open(path).map_err(|error| unusable(path, &error))?;
    manifest.max_records = request.limit.unwrap_or(manifest.max_records);
    manifest.max_events = request.max_events.unwrap_or(manifest.max_events);
    Ok(manifest.run_in(path.parent().unwrap_or_else(|| Path::new(""))))
}

/// The status a script branches on: passed, could not be checked, or at
/// least one check failed. A run with both a failure and an error is one
/// that could not be checked.
pub fn exit(report: &Report) -> u8 {
    if report.pass {
        0
    } else if report.unchecked() {
        UNCHECKED
    } else {
        FAILED
    }
}

fn unusable(path: &Path, error: &ManifestError) -> Diagnostic {
    let path = path.to_string_lossy();
    match error {
        ManifestError::Io(error) => {
            Code::CannotReadFile.with(format!("`{path}`: cannot read file: {error}"))
        }
        error => Code::InvalidManifest.with(format!("`{path}`: {error}")),
    }
}
