# SPICE rawfile fixtures

Output of ngspice-47 (`Command: ngspice-47, Build Fri Nov 13 23:19:32 UTC 2026`) for
the netlists in this directory. `tests/spice_raw.rs` reads them through the public
API, so the reader is checked against what the reference simulator really writes.

Each netlist runs twice: as written, which writes the default binary payload, and
with `.options filetype=ascii` inserted after the title line. `<name>_binary.raw` and
`<name>_ascii.raw` hold the two runs of `<name>.cir`.

| Netlist           | Plots in the file                      | Flags    | Points   | Variables                               |
| ----------------- | -------------------------------------- | -------- | -------- | --------------------------------------- |
| `dc.cir`          | `DC transfer characteristic`           | real     | 5        | `v(v-sweep)`, `v(in)`, `i(v1)`          |
| `ac.cir`          | `AC Analysis`                          | complex  | 3        | `frequency`, `v(in)`, `v(out)`, `i(v1)` |
| `tran.cir`        | `Transient Analysis`                   | real     | 63       | `time`, `v(in)`, `v(out)`, `i(v1)`      |
| `multi.cir`       | the three plots above, consecutively   | mixed    | 2, 3, 69 | as `ac.cir` and `tran.cir`              |
| `ac_corner.cir`    | `AC Analysis`                          | complex  | 151      | as `ac.cir`                            |
| `tran_interp.cir` | `Transient Analysis`                   | real     | 3        | as `tran.cir`                           |
| `spectrum.cir`    | `Transient Analysis`                   | real     | 2008     | `time`, `v(in)`, `v(out)`, `i(v1)`      |

`ac.cir` is an RC low-pass with the corner at 159 Hz, so `v(out)` is `1 / (1 + j·2πf·RC)`.
`ac_corner.cir` is the same circuit swept at 50 points per decade from 1 Hz to 1 kHz, so
adjacent samples at 158.489 and 165.959 Hz straddle the half-power corner. `tests/ac.rs` reads
`ac_corner_ascii.raw` and `ac_corner_binary.raw` through the public API and `wq ac`, and finds the
corner as the upper half-power edge within `h²/8` in `ln f` of `1 / (2πRC)`, where `h = ln 10 / 50`
is the sample spacing: 0.04 Hz, 0.027 %. Run it with `cargo test --test ac`; the ngspice build that
wrote these two files is dated `Mon Dec 7 11:16:27 UTC 2026` in their `Command:` line, a later
ngspice-47 build than the other fixtures'.
`dc.cir` sweeps the source from 0 V to 1 V in four steps, so `v(in)` equals the sweep
and `i(v1)` is `-v(in) / 1 kΩ`. `tran.cir` drives the same RC with a 1 µs rise-time
pulse.

`spectrum.cir` drives a 1 V 100 kHz sine through a 1N914 diode into 1 kΩ for 20 µs with
`.tran 0.01u 20u 0 0.01u`: the solver's steps are uneven, about a thousand a period,
and the rectified `v(out)` is rich in harmonics. `spectrum.fourier` is the log of
`ngspice -b -o spectrum.fourier spectrum_fourier.cir`, run in this directory: that
netlist loads `spectrum_ascii.raw` and runs `fourier 100k v(out)`, ngspice's own
analysis of the last period, which it resamples onto its grid and prints as peak
magnitudes with sine phases in degrees. `tests/spectrum.rs` compares `wq spectrum` of
the last period against it, harmonic by harmonic, and runs the same command where
ngspice is on `PATH`. ngspice exits 1 for the control-only netlist, having done the
work; the log keeps that message.

`assert.json` is not simulator output: it is an assertion manifest over `tran_ascii.raw`,
the example `wavequery/README.md` §Checking traces against assertions shows.
`tests/cli_assert.rs` runs it and compares the report with the README byte for byte.
At 3 µs the bounds check interpolates between two recorded samples and rounds
the result once. Keep statistics such as RMS in tests with a numeric tolerance.

## Regenerating

    ./generate.sh

It needs `ngspice` on `PATH` and rewrites every `.raw` file here. `Date:` and
`Command:` record the run and the build, and the imaginary part of `frequency` (below)
changes from run to run, so regenerated files differ in those places only.

## What the fixtures show about ngspice-47

- A run writes its plots in a fixed order — `ac`, `dc`, `tran` — not in the order of
  the netlist, and it lowercases the title line.
- `No. Points:` carries trailing spaces, and a `Command:` line follows `Date:`.
- The `frequency` variable carries an extra `grid=` field, and ngspice never sets its
  imaginary part: the value is uninitialised memory, different in every run.
- Nothing separates two plots: the `Title:` of the next plot follows the last payload
  byte directly.
- With `.options interp`, the ASCII file is rewritten with the interpolated points, but
  the binary file keeps the raw solver points while its header names the interpolated
  count (the log says `Warning: Interpolated raw file data!`). `tran_interp_binary.raw`
  is such a file: 3 points declared, 62 present. It is the malformed case that
  `tests/spice_raw.rs` expects the reader to reject.

## FST fixtures (`fst/`)

Output of `vcd2fst` 3.3.127 (Debian package `gtkwave`), run as an external
black-box program, for the VCD corpus the tests share
(`wavequery/tests/common/mod.rs`, `vcd_corpus`). `<name>.vcd` is the corpus
entry as the converter read it, one directive and one change a line;
`<name>.fst` is its conversion. `counter_zlib.fst`, `counter_gzip.fst` and
`counter_fastlz.fst` are the counter trace under `-Z`, `-c` and `-F`.

`wavequery/tests/fst.rs` converts the corpus itself where `vcd2fst` is on
`PATH` (or named by `VCD2FST`) and reads these files where it is not, so a
checkout without the converter compares the same cases.

### Regenerating

    VCD2FST=/path/to/vcd2fst wavequery/tests/fixtures/fst/generate.sh

It rewrites every file here. The converter stamps its own date and version
where the VCD has none, so regenerated files differ in those header strings
and in the gzip wrapper's timestamp.
