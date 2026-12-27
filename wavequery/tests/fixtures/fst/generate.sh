#!/usr/bin/env bash
# Regenerates the FST fixtures next to this script from the VCD corpus the
# tests share (wavequery/tests/common/mod.rs), with the converter on PATH or
# named by VCD2FST:
#
#   VCD2FST=/path/to/vcd2fst wavequery/tests/fixtures/fst/generate.sh
#
# Run from anywhere inside the repository. The differential tests convert the
# corpus themselves where the converter is installed and read these files
# where it is not; commit the result when the corpus changes.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(git rev-parse --show-toplevel)"
cd "$root"

WQ_FST_FIXTURES="$here" cargo test -p wavequery --test fst regenerate_fixtures -- --nocapture
