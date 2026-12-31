# Work Log

Chronological record of completed work in this repository, maintained by the Guide role.

Entries are grouped by date, newest first. Each entry references the merged PR or closed issue.

<!-- Maintained automatically by the Guide triage agent. Manual edits are fine but may be overwritten. -->

## Archives

## Entries

### 2026-12-31

- **PR #139**: Append bounded reads directly to the wq detection prefix
- **PR #138**: Share the fixture path and wq helpers across integration tests
- **PR #137**: Reuse validated VCD tick sizes in assertion counterexamples
- **PR #136**: refactor: share gzip member decoding in the FST reader
- **Issue #134** (closed): Reuse the shared wq runner and fixture path helper in integration tests
- **Issue #133** (closed): Use bounded standard-library reads for wq file detection
- **Issue #121** (closed): Reuse validated VCD tick sizes in assertion counterexamples
- **Issue #118** (closed): Share gzip header handling between FST wrappers and hierarchies

### 2026-12-30

- **Issue #108** (closed): Remove three unused FST test encoders and narrow dead-code suppression

### 2026-12-29

- **PR #130**: Measure serial eye height, width and crossing jitter
- **PR #132**: Read variable-length string values from FST traces
- **PR #131**: Measure energy, charge and average power with wq integrate
- **PR #126**: feat(assert): add gain_margin and unity_frequency checks
- **Issue #128** (closed): Add `wq eye`: eye height, width and crossing jitter of a serial signal
- **Issue #129** (closed): Read the values of variable-length strings in FST files
- **Issue #127** (closed): Measure power, energy and charge from a rawfile: integrals and products of signals
- **Issue #125** (closed): Add gain-margin and unity-gain-frequency checks to wq assert
- **PR #123**: feat(assert): add activity check for switching, glitch and dwell bounds
- **PR #122**: Add FST trace support to wavequery-wasm and the browser workbench
- **PR #117**: Add period, slew and margin check kinds to wq assert
- **PR #116**: Read FastLZ-compressed value changes in the clean-room FST reader
- **Issue #120** (closed): Support switching-activity, glitch, and toggle-density bounds in wavequery::assert
- **Issue #119** (closed): Add FST trace support to wavequery-wasm and the browser workbench
- **Issue #115** (closed): Add period (frequency, duty_cycle, jitter), slew and setup/hold margin check kinds to wq assert
- **Issue #114** (closed): Support FastLZ-compressed value changes in the clean-room FST reader

### 2026-12-28

- **PR #95**: Bump Repo Skills 0.29.29 -> 0.31.11
- **PR #113**: Fix clippy 1.101 failure at period.rs duty_cycle
- **PR #111**: wasm: take window min/max coordinates from Waveform::extrema_at
- **PR #110**: Validate CLI waveforms through one Wave method
- **PR #105**: wq: add the ac verb, gain, bandwidth and loop margins of a frequency response
- **PR #104**: Measure the difference or mean of two signals in the analog verbs
- **PR #103**: wq: borrow slice row signal names from the loaded source
- **PR #102**: fst: read SystemVerilog and VHDL scope and variable kinds
- **PR #101**: feat: align waveform captures and compare mapped edges
- **PR #93**: wq: add the activity verb, switching counts and dwell per signal and bit
- **PR #91**: analog: report overshoot and undershoot from wq measure
- **Issue #112** (closed): clippy 1.101: `cargo clippy -D warnings` fails on main at period.rs duty_cycle
- **Issue #109** (closed): Replace eight CLI waveform validation blocks with a single Wave method
- **Issue #107** (closed): wasm: take window min/max coordinates from the library instead of a second search
- **Issue #100** (closed): Read SystemVerilog and VHDL scopes and variables from FST files
- **Issue #99** (closed): Measure the difference of two signals in the analog verbs
- **Issue #98** (closed): Let `wq diff` line up two captures on an edge and match different signal names
- **Issue #96** (closed): Add `wq ac`: gain, bandwidth, unity-gain frequency and phase margin
- **Issue #92** (closed): Remove repeated signal-name copies from wq slice rows
- **Issue #89** (closed): Report overshoot, undershoot and their times in wq measure
- **Issue #88** (closed): Add a wq activity verb: toggle counts and time at 0, 1 and x for each signal in a window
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
