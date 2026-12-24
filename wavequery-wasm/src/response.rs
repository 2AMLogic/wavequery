//! The members every response shares. `serde_json` writes them with the fields
//! in the order they are declared, and a number that is not finite (`NaN`,
//! `+-Infinity`) becomes `null` so the output is always valid JSON.

use serde::Serialize;
use serde_json::value::RawValue;
use wavequery::diff::DiffError;

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    error: &'a str,
}

pub fn error_envelope(message: &str) -> String {
    serde_json::to_string(&ErrorEnvelope {
        ok: false,
        error: message,
    })
    .unwrap_or_else(|_| {
        String::from(r#"{"ok":false,"error":"the error message cannot be encoded"}"#)
    })
}

pub fn to_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|err| error_envelope(&format!("cannot encode the response: {err}")))
}

pub fn embedded<T: Serialize>(value: &T) -> Result<Box<RawValue>, String> {
    serde_json::value::to_raw_value(value)
        .map_err(|err| format!("cannot encode the agent summary: {err}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenMetrics {
    raw_bytes: usize,
    summary_json_bytes: usize,
    estimated_raw_tokens: usize,
    estimated_summary_tokens: usize,
    compression_ratio: f64,
}

impl TokenMetrics {
    pub fn new(raw_bytes: usize, summary: &RawValue) -> Self {
        let summary_bytes = summary.get().len();
        let compression_ratio = if summary_bytes > 0 {
            raw_bytes as f64 / summary_bytes as f64
        } else {
            1.0
        };
        Self {
            raw_bytes,
            summary_json_bytes: summary_bytes,
            estimated_raw_tokens: raw_bytes.div_ceil(4),
            estimated_summary_tokens: summary_bytes.div_ceil(4),
            compression_ratio,
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum DiffOut<T> {
    Report(T),
    Failed { pass: bool, error: String },
}

impl<T> DiffOut<T> {
    pub fn compared<'r, R>(
        result: Option<&'r Result<R, DiffError>>,
        report: impl FnOnce(&'r R) -> T,
    ) -> Option<Self> {
        match result {
            Some(Ok(run)) => Some(Self::Report(report(run))),
            Some(Err(err)) => Some(Self::Failed {
                pass: false,
                error: err.to_string(),
            }),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_envelope_escapes_its_message() {
        assert_eq!(
            error_envelope("bad \"name\"\n\u{1}\u{1f}"),
            r#"{"ok":false,"error":"bad \"name\"\n\u0001\u001f"}"#
        );
    }
}
