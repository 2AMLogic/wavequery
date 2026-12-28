#!/usr/bin/env bash
# Regenerates the VHDL fixtures next to this script from nine.vhd with GHDL,
# run as an external program from its Docker image so nothing is installed on
# the host, as the current user so the files stay writable:
#
#   nine.fst   `--fst`, the file the tests read
#   nine.vcd   `--vcd`, for reference only: `wq` rejects the nine-value digits it holds
#
# Run from anywhere inside the repository.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

docker run --rm --user "$(id -u):$(id -g)" -v "$here:/work" -w /work ghdl/ghdl:6.0.0-mcode-ubuntu-24.04 bash -c '
  set -euo pipefail
  ghdl --version | head -1
  ghdl -a nine.vhd
  ghdl -r nine --fst=nine.fst --stop-time=20ns
  ghdl -r nine --vcd=nine.vcd --stop-time=20ns
  rm -f work-obj93.cf
  ls -la nine.fst nine.vcd
'
