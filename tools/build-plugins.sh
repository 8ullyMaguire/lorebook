#!/usr/bin/env bash
# Build the ten first-party WASM plugins and refresh plugins/bundled.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}/lorebook-plugins"
BUNDLED="$ROOT/plugins/bundled"
MANIFESTS="$ROOT/plugins/manifests"
IDS=(duplicate-audit count-pages quality-check extract-isbn reading-list \
  clean-metadata author-book-count manage-series import-list reading-goal)

# Keep the source path out of the wasm. Without this, the same source built in
# a different checkout produces different bytes and the artifact check cannot
# distinguish a real source change from a path change.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$ROOT=/src --remap-path-prefix=$TARGET=/target --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"

mkdir -p "$BUNDLED"
CARGO_TARGET_DIR="$TARGET" cargo build --locked \
  --manifest-path "$ROOT/Cargo.toml" \
  -p lorebook-first-party-plugins \
  --features wasm \
  --target wasm32-unknown-unknown \
  --release

for id in "${IDS[@]}"; do
  test -f "$MANIFESTS/$id.toml" || { echo "missing manifest $id" >&2; exit 1; }
  test -f "$TARGET/wasm32-unknown-unknown/release/$id.wasm" || {
    echo "missing wasm $id" >&2
    exit 1
  }
  cp "$MANIFESTS/$id.toml" "$BUNDLED/$id.toml"
  cp "$TARGET/wasm32-unknown-unknown/release/$id.wasm" "$BUNDLED/$id.wasm"
done

echo "built ${#IDS[@]} plugins into $BUNDLED"
