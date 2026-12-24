#!/usr/bin/env bash
# Build wavequery-wasm (wasm32-wasip1) and stage site/dist/.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
DIST_DIR="$REPO_ROOT/site/dist"

echo "[build-site] Compiling wavequery-wasm (wasm32-wasip1, release)..."
RUSTFLAGS="${RUSTFLAGS:-} -C strip=symbols" \
  cargo build -p wavequery-wasm --target wasm32-wasip1 --release

WASM_SRC="$TARGET_DIR/wasm32-wasip1/release/wavequery-wasm.wasm"
if [[ ! -f "$WASM_SRC" ]]; then
  echo "[build-site] ERROR: expected WASM artifact at $WASM_SRC" >&2
  exit 1
fi

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR/assets/wasm" "$DIST_DIR/assets/brand"

cp "$REPO_ROOT/site/index.html" "$DIST_DIR/index.html"
cp "$REPO_ROOT/site/404.html" "$DIST_DIR/404.html"
cp "$REPO_ROOT/site/assets/styles.css" "$DIST_DIR/assets/styles.css"
cp "$REPO_ROOT/site/assets/workbench.js" "$DIST_DIR/assets/workbench.js"
cp "$REPO_ROOT/site/assets/workbench-worker.js" "$DIST_DIR/assets/workbench-worker.js"
cp "$REPO_ROOT/site/assets/brand/"*.webp "$DIST_DIR/assets/brand/"
cp "$WASM_SRC" "$DIST_DIR/assets/wasm/wavequery_wasm.wasm"

WASM_BYTES="$(wc -c < "$DIST_DIR/assets/wasm/wavequery_wasm.wasm" | tr -d ' ')"
echo "[build-site] Staged site/dist/ (wavequery_wasm.wasm: ${WASM_BYTES} bytes)"
