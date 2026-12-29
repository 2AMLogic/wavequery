# Sources

What each part of the engine was written from, with the licence of each
source checked at the version read. A pull request that adds a source adds a
row here.

## FST reader (`wavequery/src/fst.rs`)

| Source | Version read | Licence | How it was used |
|---|---|---|---|
| [`fst-reader`](https://crates.io/crates/fst-reader) (Kevin Laeufer, Cornell; formerly `fst-native`) | 0.17.1, crates.io | BSD-3-Clause (the `LICENSE` file in the crate: the Regents of the University of California, three clauses, no other licence text) | Behavioural reference for the file layout. Not a dependency. For #100 also its scope and variable types (`src/types.rs`), the attribute layouts, the enumeration table string and the variable-length string record (`src/io.rs`, `src/reader.rs`). |
| [`fst-writer`](https://crates.io/crates/fst-writer) (Kevin Laeufer, Cornell) | 0.3.2, crates.io | BSD-3-Clause (the `LICENSE` file in the crate: Cornell University, three clauses) | Read for the two lengths the reader had no file to check against: a `port` variable carries `3 * bits + 2` in its length field, and a variable-length string is the geometry value `u32::MAX` with the length 0. Not a dependency. |
| [FastLZ](https://github.com/ariya/FastLZ) (Ariya Hidayat and others) | commit `b1342da` | MIT (`LICENSE.MIT` in the repository) | For #114, the block format of the `F` pack type: the level 1 description and examples in `README.md`, and for level 2, which the description leaves unwritten, the behaviour of `fastlz2_decompress` in `fastlz.c`. `wavequery/src/fastlz.rs` is our own code, not a translation; its format-example tests use the four byte sequences of the `README.md`. Not a dependency. |
| [`wellen`](https://crates.io/crates/wellen) | none | BSD-3-Clause, per `CONTRIBUTING.md` | Not read for this reader. |
| `vcd2fst`, `fst2vcd` (GTKWave) | 3.3.116 (Ubuntu package), 3.3.121 and 3.3.127 (Debian packages) | Copyleft; run only as external black-box programs, never opened | Differential tests: `wavequery/tests/fst.rs` and the fixtures under `wavequery/tests/fixtures/fst/`. |
| Verilator | 5.050 | `LGPL-3.0-only OR Artistic-2.0` (the notice in its headers); run only as an external black-box program, never opened | Wrote `wavequery/tests/fixtures/fst/sv/verilator_sv.{vcd,fst}`: `wavequery/tests/fst_hdl.rs`. |
| Icarus Verilog (`iverilog`, `vvp`) | 13.0 | Copyleft (GPL version 2, per its manual); run only as an external black-box program, never opened | Wrote `wavequery/tests/fixtures/fst/sv/icarus_sv.{vcd,fst}`: `wavequery/tests/fst_hdl.rs`. |
| GHDL | 6.0.0, mcode for Ubuntu 24.04 (Docker image and release archive) | Copyleft (the notice in its binary names the GNU General Public License); run only as an external black-box program, never opened | Wrote `wavequery/tests/fixtures/fst/vhdl/nine.{vcd,fst}`, `ext.fst` and `latin.fst`: `wavequery/tests/fst_hdl.rs`. |

`fst-reader` was preferred as a dependency first, as the issue asked. Its
tree passes `deny.toml` (`lz4_flex`, `miniz_oxide`, `num_enum`, `thiserror`),
but it is not panic-free or allocation-bounded on hostile input: `src/io.rs`
and `src/reader.rs` hold `assert!`, `unwrap()` and `panic!`, and size buffers
from file-declared values (`Vec::with_capacity(len)` in `read_bytes`,
`vec![0u32; max_handle]` in the data-block reader). `catch_unwind` cannot
contain an allocation abort, so a dependency would not meet the robustness
criteria on its own. It is used as the reference instead, and
`wavequery/src/fst.rs` is written from scratch: the block chain, header,
geometry, hierarchy entry and value change layouts were read there, then
checked byte by byte against files `vcd2fst` writes. No `fst-reader` code is
copied or translated. The two dependencies it suggested are kept:
`lz4_flex` 0.14 (MIT) and `miniz_oxide` 0.8 (MIT, Apache-2.0, Zlib).

Two of its unit tests in `src/io.rs` carry the comment "solution from
gtkwave" over example byte sequences for the signed varint decoder. Those
are test vectors, not reader code: the decoder there is its own, and ours is
written and tested separately (`tests/common/fst_writer.rs` builds files
by hand, with no vector taken from anywhere). The judgement is that this
does not taint the reader as a reference; a reviewer who disagrees should
say so before the next FST work builds on it.

What #100 added, each laid out in the reference and checked against the
files the three simulators wrote (no simulator among them writes a
variable-length string; that record is built by hand in the tests from the
reference's layout):

- Every scope type the hierarchy defines (0 to 22) and every variable type
  (0 to 29) is read under its own name; none is renamed to a VCD kind.
- An enumeration table attribute is kept for the variable that follows its
  reference, as the bits the file holds plus the label of each value.
- The nine `std_logic` digits are mapped to four states by the `to_X01Z`
  rule of IEEE 1164 (`u`, `w`, `-` to `x`; `l` to `0`; `h` to `1`) and the
  output says so, rather than widening the value type.
- #100 listed a variable-length string at width 0. For #129,
  `fst-reader` 0.17.1's `src/reader.rs` supplied the string record layout.
  Its `read_signals` callback independently confirmed the ticks and full byte
  payloads of `tests/fixtures/fst/strings.fst`, including the zero-length
  write. The wavequery reader retains up to 256 bytes per assignment.

Differences from the reference, found with `vcd2fst` output:

- The chain of a file ends at the end of the file, or at a lone skip byte;
  `vcd2fst` writes no terminator after the hierarchy block.
- Offsets in an offset chain count from the compression method byte.
- A one-bit `x` or `z` change shifts its time delta by four, a `0` or `1`
  change by two.
- The first block's frame holds the values in effect when the block starts,
  and is recorded only where no change falls on that time.
- bzip2 and zstd blocks, and any block type not listed in the
  reader, are a typed `Unsupported` error rather than an attempt, as are a
  scope, variable or attribute type the reference does not define and a
  one-bit value with no nine-value form.

From `vcd2fst` 3.3.121 output (`fixtures/fst/port/port.fst`): a port's
encoded length `3 * bits + 2` is also its geometry value, and its frame
holds that many bytes. From GHDL 6.0.0 output (`fixtures/fst/vhdl/ext.fst`):
an enumeration table's name is written as it is, spaces included, and its
labels are escaped (`\\` for a backslash, `\040` for a space). In `latin.fst`,
GHDL writes the first letter of the type name `état` as the Latin-1 byte `0xe9`.

What `vcd2fst` does that shapes the tests: it reads only the last change on
a line and drops declarations that share a line, so the tests give it the
corpus one directive and one change a line (`one_change_per_line`); it
drops an uppercase `B` vector change; it stamps its own `date`, `version`
and `1 ns` timescale where the VCD has none; and it keeps `$dumpall` and
`$dumpoff` changes that the VCD reader skips. The differential tests say which of those they
normalise and which they list.
