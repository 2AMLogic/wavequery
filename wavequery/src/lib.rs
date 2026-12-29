//! `wavequery` — agent-first mit rust cli and json query engine over vcd, fst, and spice raw waveforms.
//! Readers land one format at a time, following the workspace plan.

pub mod ac;
pub mod activity;
pub mod analog;
pub mod assert;
pub mod diff;
pub mod eye;
mod fastlz;
pub mod fst;
pub mod model;
pub mod period;
pub mod sample;
pub mod spectrum;
pub mod spice_raw;
pub mod vcd;

pub use fst::parse_fst;
pub use model::Trace;
pub use vcd::parse_vcd;
