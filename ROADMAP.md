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

Status as of 2026-12-21, `main` @ `80405e5`. This file orders the work. It is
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
| 3 | Clean-room FST reader | Not started: no issue, no specification under [`docs/specs/`](docs/specs/README.md), no `docs/sources.md` |
| 4 | `wq` CLI and JSON query verbs | Not on `main`; approved in PR #22 (#18), not yet merged |
| 5 | Waveform diff and batch assertion runner | Diff done (#19): [`diff.rs`](wavequery/src/diff.rs). Assertion runner not on `main`; PR #27 (#26) is open with changes requested |

Also on `main`:

- Analog measurement primitives (#4, #12): interpolated crossings with edge
  and hysteresis selection, time-weighted statistics, and settling time, in
  [`analog.rs`](wavequery/src/analog.rs).
- Rise and fall transition time (#49): `Waveform::transition` in
  [`analog.rs`](wavequery/src/analog.rs) and `wq slew`.
- The licence boundary as a CI gate (#1): `cargo deny` and
  [`scripts/check-licence-boundary.sh`](scripts/check-licence-boundary.sh).

Not on `main`, and not yet tracked by any issue:

- The digital and mixed measurements [`README.md`](README.md) §Why build this
  item 2 lists beyond what `analog.rs` provides: propagation delay, setup/hold
  margin, frequency/duty/jitter, and overshoot. (#26 covers
  overshoot and propagation-delay bounds only as assertion checks.)
- Sampling at clock edges and bus-transition summaries as query verbs
  ([`README.md`](README.md) §Why build this item 1); #18 scopes `info`,
  `signals`, `slice`, `transitions`, `crossings` and `measure`.
- Logic analyzer exports, which the README's opening sentence names as an
  input but §The plan does not.

The crate is at version `0.0.0` ([`Cargo.toml`](Cargo.toml)) and its
description still reads as a placeholder (#25). The README's status line
predates the diff engine.

## Now

- **Land the `wq` CLI** (#18, PR #22; the tracker marks it very important).
  It is the first surface that exposes the readers and measurements to agents
  and CI, under the bounded-output rule in [`CLAUDE.md`](CLAUDE.md).
- **Land the batch assertion runner** (#26, PR #27): the `wavequery::assert`
  library module with declarative manifests over VCD and `.raw` sweeps and
  bounded counterexample windows. It completes plan item 5.

## Next

These follow directly from the two items above and are already filed.

- Stop `wq crossings` scanning past the end of its window, with boundary
  regressions (#24).
- Correct the placeholder crate description and make the crate README's
  `wq info` example reproducible from a checked-in fixture (#25).
- Wire the assertion runner into a `wq assert` subcommand once both #18 and
  #26 are on `main`. #26 names this as the intended follow-on; no issue exists
  for it yet.

## Later

Named in [`README.md`](README.md) but with no issue and no agreed order.

- **Clean-room FST reader** (plan item 3). The route is fixed by
  [`CONTRIBUTING.md`](CONTRIBUTING.md) §The spec route for copyleft sources: a
  `Spec:` issue names the source, a reading session writes only `docs/specs/`
  and `docs/sources.md`, a separate session reviews it, and implementing
  sessions read only the specification. Differential tests run `fst2vcd` and
  `vcd2fst` as external black-box programs. The README also allows a
  permissively licensed reference instead.
- **The remaining measurements** listed under Where it stands, each tested
  against an analytical waveform with a known answer.
- **Schema alignment with the sibling projects** the README names
  ([iapyx](https://github.com/2AMLogic/iapyx),
  [capsaicin](https://github.com/2AMLogic/capsaicin),
  [saleae-tools](https://github.com/2AMLogic/saleae-tools)), per the
  "Siblings first" rule in [`CLAUDE.md`](CLAUDE.md).

## Blocked and waiting

- **#24 and #25 (second half)** wait on PR #22: the code and the README
  example they correct exist only on that branch.
- **PR #27** carries `loom:changes-requested` and a hold for its `Cargo.toml`
  dependency additions (#16). It needs its review findings resolved and an
  operator decision on the hold.
- **`wq assert`** waits on both #18 and #26.
- **FST reader** waits on a `Spec:` issue and a reviewed specification; no
  Rust for it may be written before that exists
  ([`CONTRIBUTING.md`](CONTRIBUTING.md)).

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

1. FST is plan item 3 but has no issue and no specification. Should the next
   new work be the `Spec:` issue for FST, and if so which source does it name:
   the copyleft reference through the spec route, or a permissively licensed
   one such as `wellen`?
2. The README's opening sentence lists logic analyzer exports as an input, but
   §The plan has no item for them. Are they in scope, and which export formats?
3. Of the measurements the README promises but nothing tracks (propagation
   delay, setup/hold margin, frequency/duty/jitter, overshoot),
   which come first, and do they come before or after the FST reader?
4. The crate is at `0.0.0`. What has to be on `main` for a first tagged
   release, and is it to be published to crates.io?
5. "Siblings first" asks for trace schemas aligned with `iapyx`, `capsaicin`
   and `saleae-tools`. Is there a concrete first consumer that should drive the
   JSON schema, or does `wq` define it and the siblings adopt it?
