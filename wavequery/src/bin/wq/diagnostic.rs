//! Why a query did not answer.

use serde::ser::{SerializeStruct, Serializer};
use serde::Serialize;

/// The class of a failure. A script branches on the code, never on the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// The command line is not a valid request.
    InvalidArguments,
    /// The file could not be opened or read.
    CannotReadFile,
    /// No format starts the way the file does.
    UndetectableFormat,
    /// The VCD reader rejected the file.
    InvalidVcd,
    /// The FST reader rejected the file.
    InvalidFst,
    /// The rawfile reader rejected the file.
    InvalidRaw,
    /// The assertion manifest is not well-formed JSON or does not validate.
    InvalidManifest,
    /// The result could not be written.
    CannotWriteOutput,
    /// No plot has that index or name.
    UnknownPlot,
    /// More than one plot has that name.
    AmbiguousPlot,
    /// No signal has that name or number.
    UnknownSignal,
    /// More than one signal has that name.
    AmbiguousSignal,
    /// The verb or option does not apply to this file.
    Unsupported,
    /// The signal holds logic values, not real numbers.
    NotARealSignal,
    /// The signal holds complex samples.
    ComplexSignal,
    /// The window ends before it starts or leaves the sampled range.
    InvalidWindow,
    /// The samples are not a function of time.
    InvalidWaveform,
    /// A VCD tick cannot be represented exactly in an analog calculation.
    CoordinatePrecision,
    /// A level or width of a measurement is unusable.
    InvalidMeasurement,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArguments => "invalid_arguments",
            Self::CannotReadFile => "cannot_read_file",
            Self::UndetectableFormat => "undetectable_format",
            Self::InvalidVcd => "invalid_vcd",
            Self::InvalidFst => "invalid_fst",
            Self::InvalidRaw => "invalid_raw",
            Self::InvalidManifest => "invalid_manifest",
            Self::CannotWriteOutput => "cannot_write_output",
            Self::UnknownPlot => "unknown_plot",
            Self::AmbiguousPlot => "ambiguous_plot",
            Self::UnknownSignal => "unknown_signal",
            Self::AmbiguousSignal => "ambiguous_signal",
            Self::Unsupported => "unsupported",
            Self::NotARealSignal => "not_a_real_signal",
            Self::ComplexSignal => "complex_signal",
            Self::InvalidWindow => "invalid_window",
            Self::InvalidWaveform => "invalid_waveform",
            Self::CoordinatePrecision => "coordinate_precision",
            Self::InvalidMeasurement => "invalid_measurement",
        }
    }

    /// 1 when the request is well formed but cannot be answered, 2 when the
    /// command line or the file is at fault.
    pub fn exit(self) -> u8 {
        match self {
            Self::UnknownPlot
            | Self::AmbiguousPlot
            | Self::UnknownSignal
            | Self::AmbiguousSignal
            | Self::Unsupported
            | Self::NotARealSignal
            | Self::ComplexSignal
            | Self::InvalidWindow
            | Self::InvalidWaveform
            | Self::CoordinatePrecision
            | Self::InvalidMeasurement => 1,
            Self::InvalidArguments
            | Self::CannotReadFile
            | Self::UndetectableFormat
            | Self::InvalidVcd
            | Self::InvalidFst
            | Self::InvalidRaw
            | Self::InvalidManifest
            | Self::CannotWriteOutput => 2,
        }
    }

    pub fn with(self, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            code: self,
            message: message.into(),
        }
    }
}

/// A failure as the command reports it: a [`Code`] and a sentence.
#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    pub message: String,
}

impl Diagnostic {
    /// A command-line error.
    pub fn usage(message: impl Into<String>) -> Self {
        Code::InvalidArguments.with(message)
    }
}

impl Serialize for Diagnostic {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        let mut envelope = serializer.serialize_struct("Diagnostic", 1)?;
        envelope.serialize_field(
            "error",
            &Detail {
                code: self.code.as_str(),
                message: &self.message,
            },
        )?;
        envelope.end()
    }
}
