#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
command -v ngspice >/dev/null || {
  echo "ngspice is not on PATH" >&2
  exit 1
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

for circuit in dc ac ac_corner tran multi tran_interp; do
  ngspice -b -o "$work/${circuit}_binary.log" -r "${circuit}_binary.raw" "$circuit.cir"
  {
    head -n 1 "$circuit.cir"
    echo '.options filetype=ascii'
    tail -n +2 "$circuit.cir"
  } >"$work/${circuit}_ascii.cir"
  ngspice -b -o "$work/${circuit}_ascii.log" -r "${circuit}_ascii.raw" "$work/${circuit}_ascii.cir"
done
