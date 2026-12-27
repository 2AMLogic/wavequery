# Sources

What each part of the engine was written from, with the licence of each
source checked at the version read. A pull request that adds a source adds a
row here.

## FST reader (`wavequery/src/fst.rs`)

| Source | Version read | Licence | How it was used |
|---|---|---|---|
| [`fst-reader`](https://crates.io/crates/fst-reader) (Kevin Laeufer, Cornell; formerly `fst-native`) | 0.17.1, crates.io | BSD-3-Clause (the `LICENSE` file in the crate: the Regents of the University of California, three clauses, no other licence text) | Behavioural reference for the file layout. Not a dependency. |
| [`wellen`](https://crates.io/crates/wellen) | none | BSD-3-Clause, per `CONTRIBUTING.md` | Not read for this reader. |
| `vcd2fst`, `fst2vcd` (GTKWave) | 3.3.116 (Ubuntu package) and 3.3.127 (Debian package) | Copyleft; run only as external black-box programs, never opened | Differential tests: `wavequery/tests/fst.rs` and the fixtures under `wavequery/tests/fixtures/fst/`. |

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

Differences from the reference, found with `vcd2fst` output:

- The chain of a file ends at the end of the file, or at a lone skip byte;
  `vcd2fst` writes no terminator after the hierarchy block.
- Offsets in an offset chain count from the compression method byte.
- A one-bit `x` or `z` change shifts its time delta by four, a `0` or `1`
  change by two.
- The first block's frame holds the values in effect when the block starts,
  and is recorded only where no change falls on that time.
- FastLZ, bzip2 and zstd blocks, and any block type not listed in the
  reader, are a typed `Unsupported` error rather than an attempt.

What `vcd2fst` does that shapes the tests: it reads only the last change on
a line and drops declarations that share a line, so the tests give it the
corpus one directive and one change a line (`one_change_per_line`); it
drops an uppercase `B` vector change; it stamps its own `date`, `version`
and `1 ns` timescale where the VCD has none; and it keeps `$dumpall` and
`$dumpoff` changes that the VCD reader skips. The differential tests say which of those they
normalise and which they list.
