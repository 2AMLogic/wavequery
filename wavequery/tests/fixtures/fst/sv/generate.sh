#!/usr/bin/env bash
# Regenerates the SystemVerilog fixtures next to this script from design.sv,
# running two simulators as external programs:
#
#   verilator_sv.vcd, verilator_sv.fst   Verilator, built with --trace then --trace-fst
#   icarus_sv.vcd, icarus_sv.fst         Icarus Verilog, one vvp file run as `vvp` then `vvp -fst`
#
# Run from anywhere inside the repository. Verilator's FST build needs the lz4
# header and library when it compiles the model: LZ4_INC and LZ4_LIB point at
# an unpacked `liblz4-dev` package (`apt-get download liblz4-dev` and
# `dpkg-deb -x`), so nothing is installed on the host.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here"

: "${LZ4_INC:=/tmp/liblz4-dev/root/usr/include}"
: "${LZ4_LIB:=/tmp/liblz4-dev/root/usr/lib/x86_64-linux-gnu}"

build() {
  local trace="$1" out="$2"
  shift 2
  rm -rf "obj_$out"
  verilator --cc --exe --build -j 2 --top-module top "$trace" --trace-structs \
    --Mdir "obj_$out" "$@" design.sv tb_main.cpp
  "obj_$out/Vtop"
  rm -rf "obj_$out"
}

verilator --version
build --trace vcd
build --trace-fst fst -CFLAGS "-I$LZ4_INC" -LDFLAGS "-L$LZ4_LIB -llz4 -lz"

iverilog -V 2>&1 | sed -n 1p
iverilog -g2012 -o sim.vvp design.sv tb.sv
vvp sim.vvp
vvp sim.vvp -fst
rm -f sim.vvp
ls -la verilator_sv.* icarus_sv.*
