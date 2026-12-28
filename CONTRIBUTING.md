# Contributing

## The one hard rule: written from scratch, and MIT-clean

`wavequery` is released under MIT. Everything in it is written from scratch from
published standards, format specifications, and our own test generators.

| Source | Licence | Rule |
|---|---|---|
| IEEE 1364 (VCD grammar), ngspice manual (rawfile format), analytical test waveforms | n/a | Read freely; cite the clause in module docstrings |
| `wellen` (BSD-3-Clause), `fst-reader` (BSD-3-Clause), `fst-writer` (BSD-3-Clause), `vcd` crate (MIT/Apache-2.0) | BSD-3-Clause / MIT / Apache-2.0 | Permissive ecosystem references; do not copy verbatim; record the version read in `docs/sources.md` |
| GTKWave (`vcd2fst`, `fst2vcd`, `libfst`), Verilator, Icarus Verilog, GHDL | Copyleft (GPL or LGPL, per each project) | Run as external black-box programs for differential tests and fixtures only. Source strictly via the spec route below |

## The spec route for copyleft sources

1. **A spec issue names the source** (`Spec: ...`) with project, revision, and licence.
2. **The reading session writes only `docs/specs/` and `docs/sources.md`** — zero Rust code or test fixtures.
3. **The spec describes binary layout and behavioural semantics in prose/tables only**, reviewed by a separate session before merge.
4. **Implementing sessions read only `docs/specs/`, never copyleft source.**

## Standards

- Rust stable; `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` green.
- Permissive crates.io dependencies only (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0).
- Licence boundary green: `cargo deny check licenses sources` (`deny.toml`) and `scripts/check-licence-boundary.sh`, which fails a copyleft licence notice in any tracked file outside the documented mentions, and a pull request that touches `docs/specs/` together with anything but `docs/sources.md`. Run both locally; `scripts/test-check-licence-boundary.sh` is the gate's self-test.
