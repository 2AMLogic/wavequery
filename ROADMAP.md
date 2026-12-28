# Roadmap

`wavequery` is an agent-first, MIT-licensed Rust library and CLI (`wq`) that
answers questions about simulation waveforms (IEEE 1364 VCD, FST and SPICE
`.raw`) in bounded, deterministic JSON, so an agent or a CI bench never has to
open a waveform viewer or read a whole trace
([`README.md`](README.md) §Why build this). It is driving toward the five
items of [`README.md`](README.md) §The plan: a VCD reader, a SPICE rawfile
reader, a clean-room FST reader, the `wq` query verbs, and a waveform diff plus
batch assertion runner that exits nonzero with a minimal counterexample
window. Every reader and measurement is to be tested against analytical
waveforms with exactly known answers and checked differentially against
external tools ([`README.md`](README.md) §Correctness).

Status as of 2026-12-27, `main` @ `818ad8a`. This file orders the work. It is
not the evidence: what exists is the code and tests under
[`wavequery/`](wavequery/), the rules are in [`CLAUDE.md`](CLAUDE.md) and
[`CONTRIBUTING.md`](CONTRIBUTING.md), and `WORK_PLAN.md` is a generated
snapshot of the tracker, not direction.

## Where it stands

Numbered as in [`README.md`](README.md) §The plan.

| # | Plan item | State on `main` |
|---|---|---|
| 1 | Streaming VCD reader and data model | Done (#2): [`vcd.rs`](wavequery/src/vcd.rs), [`model.rs`](wavequery/src/model.rs), corpus test [`vcd_corpus.rs`](wavequery/tests/vcd_corpus.rs) |
| 2 | SPICE rawfile reader | Done (#3): [`spice_raw.rs`](wavequery/src/spice_raw.rs), ASCII and binary transient, DC, AC and multi-plot [fixtures](wavequery/tests/fixtures/README.md) |
| 3 | Clean-room FST reader | Done (#78): [`fst.rs`](wavequery/src/fst.rs), written from the permissive reference recorded in [`docs/sources.md`](docs/sources.md), differential tests [`fst.rs`](wavequery/tests/fst.rs) against `vcd2fst` output and committed [fixtures](wavequery/tests/fixtures/fst/) |
| 4 | `wq` CLI and JSON query verbs | Done (#18): [`wq`](wavequery/src/bin/wq/main.rs), its verbs documented in [`wavequery/README.md`](wavequery/README.md) and tested end to end in [`cli.rs`](wavequery/tests/cli.rs) |
| 5 | Waveform diff and batch assertion runner | Done (#19, #26, #46, #82): [`diff.rs`](wavequery/src/diff.rs) behind `wq diff`, and [`assert.rs`](wavequery/src/assert.rs) behind `wq assert` |

Also on `main`:

- Analog measurement primitives (#4, #12): interpolated crossings with edge
  and hysteresis selection, time-weighted statistics, and settling time, in
  [`analog.rs`](wavequery/src/analog.rs).
- Rise and fall transition time (#49): `Waveform::transition` in
  [`analog.rs`](wavequery/src/analog.rs) and `wq slew`.
- Overshoot and undershoot (#89): `Waveform::overshoot` in
  [`analog.rs`](wavequery/src/analog.rs) and `wq measure --overshoot`, which
  share the exact excursion the `overshoot` assertion check is decided on.
- The verbs that followed the CLI: `wq sample` (#47), `wq period` (#48),
  `wq slew` (#49), `wq diff` (#46) and `wq assert` (#82), which runs an
  assertion manifest with paths taken from the manifest's own directory and
  the exit statuses 0 passed, 1 could not be checked and 3 failed.
- Switching activity per signal and bit (#88): `wq activity`, over
  [`activity.rs`](wavequery/src/activity.rs), a summary that holds a fixed
  amount of state whatever the number of changes.
- Gain, bandwidth and stability margins of a frequency response (#96):
  `wq ac` over [`ac.rs`](wavequery/src/ac.rs), with the `gain`, `bandwidth`
  and `phase_margin` checks of `wq assert`, and a corner-spanning RC
  fixture.
- Spectrum of a record (#97): `Waveform::spectrum` over
  [`spectrum.rs`](wavequery/src/spectrum.rs) and `wq spectrum`, the
  harmonics of a supplied or detected fundamental with THD, SNR, SINAD, SFDR
  and effective bits, of a real signal or of a clocked word, checked against
  analytical tones and ngspice's `fourier`.
- SystemVerilog and VHDL constructs in the FST reader (#100): the scope and
  variable kinds an FST hierarchy adds, read under their own names in
  [`model.rs`](wavequery/src/model.rs); enumeration tables shown by `wq
  signals`; the nine `std_logic` values read into four states by a
  documented rule the output names; a variable-length string listed with
  the reason its changes are skipped. Checked in
  [`fst_hdl.rs`](wavequery/tests/fst_hdl.rs) against [fixtures](
  wavequery/tests/fixtures/README.md) Verilator, Icarus Verilog and GHDL
  wrote.
- The licence boundary as a CI gate (#1): `cargo deny` and
  [`scripts/check-licence-boundary.sh`](scripts/check-licence-boundary.sh).

Not on `main`, and not yet tracked by any issue:

- Logic analyzer exports, which the README's opening sentence names as an
  input but §The plan does not.

The crate is at version `0.0.0` ([`Cargo.toml`](Cargo.toml)) and its
description still reads as a placeholder (#25). The README's status line
predates the diff engine.

## Now

Nothing of the five plan items is in flight: the `wq` CLI (#18) and the batch
assertion runner (#26) are on `main`, and `wq assert` (#82) runs a manifest
from the command line.

## Next

What follows from the CLI and the runner being on `main`.

- Nothing approved is waiting. Overshoot and undershoot (#89) joined
  propagation delay and setup and hold margin (#81, closed by #85) on `main`.
  `wq measure --overshoot` and `wq delay` report a number beside the matching
  assertion check; `wq margin` is a CLI measurement with no assertion check.

## Later

Named in [`README.md`](README.md) but with no issue and no agreed order.

- **FST reader coverage** (plan item 3 is done through #78, its
  SystemVerilog and VHDL kinds through #100). The reader takes the
  permissively licensed route the README allows, with the sources and their
  licences recorded in [`docs/sources.md`](docs/sources.md), and is checked
  against `vcd2fst`, Verilator, Icarus Verilog and GHDL run as external
  black-box programs. Not yet read: FastLZ, bzip2 and zstd blocks, each a
  typed `unsupported` error, and the values of a variable-length string,
  which is listed and skipped. Taking the spec route in
  [`CONTRIBUTING.md`](CONTRIBUTING.md) for a construct with no permissive
  reference is the next step.
- **The remaining measurements** listed under Where it stands, each tested
  against an analytical waveform with a known answer.
- **Schema alignment with the sibling projects** the README names
  ([iapyx](https://github.com/2AMLogic/iapyx),
  [capsaicin](https://github.com/2AMLogic/capsaicin),
  [saleae-tools](https://github.com/2AMLogic/saleae-tools)), per the
  "Siblings first" rule in [`CLAUDE.md`](CLAUDE.md).

## Blocked and waiting

- Nothing in this file waits on another item: `wq assert` (#82) followed #18
  and #26 onto `main`.
- Nothing waits for the FST reader: #78 landed it through the permissive
  reference route ([`CONTRIBUTING.md`](CONTRIBUTING.md)), and #100 widened
  it the same way.

## Not planned

Only what the repository already rules out.

- Copying or translating code from GTKWave or any other copyleft waveform
  tool ([`CLAUDE.md`](CLAUDE.md) §Licence boundary).
- Dependencies outside the permissive set listed in
  [`CONTRIBUTING.md`](CONTRIBUTING.md) §Standards.
- A query verb with unbounded or nondeterministic output
  ([`CLAUDE.md`](CLAUDE.md)).
- Throughput or memory claims without the trace shape, size, hardware and
  reproducing command ([`CLAUDE.md`](CLAUDE.md)).
- A GUI: the README describes the tool as needing none.

## Open direction questions

1. The FST reader reads the SystemVerilog and VHDL scope and variable kinds
   (#100) but maps `std_logic` to four states and skips the values of a
   variable-length string. Should the trace model carry nine values and
   strings without loss, and should the remaining block compressions be
   read, before or after the measurements listed under Where it stands?
2. The README's opening sentence lists logic analyzer exports as an input, but
   §The plan has no item for them. Are they in scope, and which export formats?
3. The crate is at `0.0.0`. What has to be on `main` for a first tagged
   release, and is it to be published to crates.io?
4. "Siblings first" asks for trace schemas aligned with `iapyx`, `capsaicin`
   and `saleae-tools`. Is there a concrete first consumer that should drive the
   JSON schema, or does `wq` define it and the siblings adopt it?
