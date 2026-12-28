# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-28

- **PR #90**: Serialize analog::Edge directly in the wq reports and the WASM harness
- **Issue #86** (closed): Serialize analog::Edge directly instead of hand-writing its names in wq and the WASM harness

### 2026-12-27

- **PR #87**: Share bit-select parsing and span width between the VCD and FST readers
- **PR #85**: wq: add the delay and margin verbs
- **PR #84**: Add a `wq assert` verb that runs an assertion manifest
- **PR #79**: Read FST files
- **Issue #83** (closed): Share bit-range parsing and span calculation between VCD and FST
- **Issue #81** (closed): Add propagation delay and setup and hold margin to `wq`
- **Issue #82** (closed): Add a `wq assert` verb that runs an assertion manifest
- **Issue #78** (closed): Read FST files

### 2026-12-26

- **PR #75**: Remove Trace::window and count harness window events from per-signal totals
- **Issue #58** (closed): Remove Trace::window and count windowEvents from per-signal totals in the WASM harness

### 2026-12-25

- **PR #72**: analog: report the 10-90 % transition time from the library and wq slew
- **Issue #49** (closed): Move the 10-90 % transition time from the WASM harness into the library and report it from wq
- **PR #65**: Add wq sample: signal values at each clock edge of a VCD
- **PR #70**: refactor: spell four-state logic digits once, as Logic::name
- **PR #69**: Measure period, frequency, duty cycle and jitter (wq period)
- **PR #68**: Remove test-only library methods and the placeholder test
- **Issue #47** (closed): Add a wq sample verb that lists signal values at each clock edge of a VCD
- **Issue #53** (closed): Spell four-state logic digits once, as Logic::name, instead of four copies
- **Issue #48** (closed): Measure period, frequency, duty cycle and jitter of a digital or analog signal in the library and wq
- **Issue #62** (closed): Remove three test-only library methods (Crossings::nth, RawFile::plots_named, RawFile::into_plots) and the placeholder test
- **PR #67**: refactor: write non-finite numbers with one library Number type
- **PR #60**: wasm: replace hand-written merge_crossings with a stable sort
- **PR #63**: wq: add the diff verb
- **Issue #64** (closed): Write non-finite numbers with one library type instead of separate copies in assert and wq
- **Issue #56** (closed): Replace the hand-written merge_crossings in the WASM harness with a stable sort
- **Issue #46** (closed): Add a wq diff verb that compares two VCD files or two rawfiles within tolerances
- **PR #61**: wasm: remove the request paths the workbench never sends
- **PR #59**: wasm: build TransitionOut from ValueOut instead of repeating its variants
- **PR #55**: analog: use analog::Edge in assertion manifests and delete assert::Edge
- **Issue #38** (closed): Remove the WASM request paths the workbench never sends
- **Issue #54** (closed): Build wavequery-wasm TransitionOut from ValueOut instead of repeating its three variants
- **Issue #51** (closed): Use analog::Edge in assertion manifests and delete the duplicate assert::Edge enum
- **PR #52**: model: share the VCD diff path and tick rules with assert and the WASM harness
- **Issue #35** (closed): Share VCD signal-path and timescale rules between diff_vcd and the WASM harness instead of copying them
- **PR #27**: feat: evaluate declarative waveform assertion manifests over sweeps
- **Issue #26** (closed): Add declarative batch waveform assertion manifest runner over VCD and SPICE raw sweeps

### 2026-12-24

- **PR #45**: analog: remove the superseded Waveform::settling_entry wrapper
- **PR #44**: wasm: write the responses with serde_json instead of a hand-rolled writer
- **PR #42**: model: share VCD signal names and kind/unit labels between wq and the WASM harness
- **PR #41**: docs: describe the crate as it is and make the wq info example reproducible
- **PR #39**: wq: stop the crossings search at the first hit past --end
- **Issue #43** (closed): Remove the superseded Waveform::settling_entry wrapper
- **Issue #36** (closed): Replace the hand-rolled JSON writer in wavequery-wasm with serde_json
- **Issue #40** (closed): Share VCD signal names and kind/unit labels between wq and the WASM harness
- **Issue #25** (closed): Stale crate description and an unreproducible README example
- **Issue #24** (closed): wq crossings scans every crossing past the end of its window
- **PR #22**: feat: add wq CLI with bounded JSON queries over VCD and SPICE raw files
- **PR #34**: wasm: drop placeholder mean/rms from complex-plot stats
- **Issue #18** (closed): Add wq CLI binary with bounded JSON query verbs over VCD and SPICE raw waveforms
- **Issue #33** (closed): Drop placeholder mean/rms stats from complex-plot signals in wavequery-wasm

### 2026-12-22

- **PR #28**: Bump Repo Skills 0.29.23 -> 0.29.29

### 2026-12-21

- **PR #30**: docs: write the roadmap

### 2026-12-19

- **PR #21**: feat: compare VCD and SPICE waveforms within tolerance
- **Issue #19** (closed): Add tolerance-aware digital VCD and analog SPICE raw waveform diff engine
- **PR #15**: Bump Repo Skills 0.29.15 -> 0.29.23

### 2026-12-17

- **PR #13**: perf: scan settling time corners with their segment index
- **PR #11**: feat: add analog crossings, windowed statistics and settling time
- **PR #10**: feat: index streaming VCD changes for bounded time queries
- **Issue #12** (closed): Scan settling_time corners in linear time instead of a binary search per corner
- **Issue #4** (closed): Analog measurement primitives: interpolated crossings, time-weighted mean/rms, settling time
- **Issue #2** (closed): Streaming IEEE 1364 VCD reader, four-state timeline model, and queryable hierarchy

### 2026-12-15

- **PR #8**: feat: add SPICE rawfile reader for ASCII and binary plots
- **Issue #3** (closed): SPICE rawfile (.raw) ASCII and binary reader for transient, DC, AC, and multi-plot sweeps
- **PR #6**: chore: gate the licence boundary in CI
- **Issue #1** (closed): Licence gate: cargo-deny, copyleft-notice scan, and spec-route PR path check
