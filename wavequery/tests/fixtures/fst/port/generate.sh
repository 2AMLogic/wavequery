#!/usr/bin/env bash
# Regenerates port.fst next to this script from port.evcd with GTKWave's
# vcd2fst, run as an external program. Name one with VCD2FST:
#
#   VCD2FST=/path/to/vcd2fst wavequery/tests/fixtures/fst/port/generate.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# -4: LZ4 value changes; this build of vcd2fst otherwise writes FastLZ.
"${VCD2FST:-vcd2fst}" -4 "$here/port.evcd" "$here/port.fst"
