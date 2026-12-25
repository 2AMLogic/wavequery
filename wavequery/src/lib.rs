//! `wavequery` — agent-first mit rust cli and json query engine over vcd, fst, and spice raw waveforms.
//! Readers land one format at a time, following the workspace plan.

pub mod analog;
pub mod assert;
pub mod diff;
pub mod model;
pub mod period;
pub mod spice_raw;
pub mod vcd;

pub use model::Trace;
pub use vcd::parse_vcd;

#[cfg(test)]
mod tests {
    #[test]
    fn skeleton_builds() {
        assert_eq!(2 + 2, 4);
    }
}
