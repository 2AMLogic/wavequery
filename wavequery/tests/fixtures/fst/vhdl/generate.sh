#!/usr/bin/env bash
# Regenerates the VHDL fixtures next to this script with GHDL,
# run as an external program from its Docker image so nothing is installed on
# the host, as the current user so the files stay writable:
#
#   nine.fst   `--fst`, the file the tests read
#   nine.vcd   `--vcd`, for reference only: `wq` rejects the nine-value digits it holds
#   ext.fst    `--fst`, enumerations named and labelled with extended identifiers
#   latin.fst  `--fst`, an enumeration with a Latin-1 type name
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
  ghdl -a ext.vhd
  ghdl -r ext --fst=ext.fst --stop-time=5ns
  iconv -f UTF-8 -t ISO-8859-1 latin.vhd > /tmp/latin.vhd
  ghdl -a --std=08 /tmp/latin.vhd
  ghdl -r --std=08 latin --fst=latin.fst
  rm -f work-obj93.cf work-obj08.cf
  ls -la nine.fst nine.vcd ext.fst latin.fst
'
