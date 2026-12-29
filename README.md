# wavequery

An agent-first, MIT-licensed Rust CLI and library for querying digital and
analog simulation waveforms — IEEE 1364 VCD, FST, SPICE `.raw` files, and logic
analyzer exports — with structured JSON output and zero GUI required.

**Status:** The Rust library reads VCD, FST, and ASCII and binary SPICE rawfiles.
The `wq` CLI answers bounded JSON queries, compares traces, reports propagation
delay and setup and hold margins, and runs declarative batch assertion manifests
([CLI guide](wavequery/README.md)).

The browser workbench (`wavequery-wasm` and `site/`) queries and diffs VCD, FST
and SPICE rawfiles. For an FST file its JSON also names each signal's `enum`
table (`aliasEnums` for its differently declared aliases) and says where values were mapped (`nine_value`) or not read (`skipped`).
It returns at most `MAX_EVENTS` enum labels across all tables, and marks a table
that lost any with `truncated: true`.

## Why build this

AI hardware agents and automated CI benches cannot squint at a waveform viewer,
and dumping gigabyte VCD or SPICE raw traces into context wastes tokens and
misses subtle glitches. Today digital benches
([iapyx](https://github.com/2AMLogic/iapyx), Icarus, Verilator), analog sweeps
([capsaicin](https://github.com/2AMLogic/capsaicin), ngspice), and bench
captures ([saleae-tools](https://github.com/2AMLogic/saleae-tools)) each parse
traces ad hoc. `wavequery` provides one fast, deterministic inspection and
measurement surface:

1. **Token-efficient JSON queries.** List signal hierarchies, sample at clock
   edges, slice compact `[t_start, t_end]` windows, and summarize bus
   transitions or analog crossings in bounded JSON envelopes.
2. **Unified digital + analog measurements.** Compute propagation delay,
   rise/fall slew, setup/hold margin, frequency/duty/jitter, overshoot, RMS,
   DC average, and settling time from one CLI.
3. **Batch waveform assertions.** Evaluate declarative checks across regression
   sweeps and exit nonzero with minimal counterexample windows.

## The plan

1. **Streaming IEEE 1364 VCD reader and data model.** Hierarchy tree, four-state
   scalar/vector timelines, and differential round-trip corpus.
2. **SPICE rawfile (`.raw`) reader.** ASCII and binary real/complex transient,
   DC, and AC sweep datasets produced by ngspice and `capsaicin`, including
   multi-plot Monte Carlo/corner files.
3. **Clean-room FST reader.** Implemented from a behavioural format
   specification (or permissively licensed reference) and differentially tested
   against `fst2vcd` / `vcd2fst` run as external black-box tools.
4. **CLI (`wq`) and JSON query verbs.** `wq info`, `wq signals`, `wq slice`,
   `wq transitions`, `wq sample`, `wq crossings`, and `wq measure` with strict `--max-events`
   pagination so agent context never explodes.
5. **Waveform diff and batch assertion runner.** Compare two traces within time/
   voltage tolerances (for simulator vs oracle differential gates) and evaluate
   assertion manifests across corner directories.

## Correctness

Every reader and measurement primitive is tested against synthetic analytical
waveforms with exact known crossings/delays and differentially checked against
ngspice / external VCD-FST tools.

## Licence

MIT. See [`LICENSE`](LICENSE) and [`CONTRIBUTING.md`](CONTRIBUTING.md).
