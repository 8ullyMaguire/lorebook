#!/usr/bin/env bash
# Measure whether the release binary is bit-reproducible.
#
# This is intentionally a measurement, not a guarantee. It builds the same
# source twice into distinct target roots with a fixed SOURCE_DATE_EPOCH and
# path remapping, then compares the SHA-256 of the resulting binary.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ -n "$(git status --porcelain)" ]]; then
  echo "refusing: working tree is dirty; commit the source first" >&2
  exit 2
fi

SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)"
export SOURCE_DATE_EPOCH
export CARGO_INCREMENTAL=0
export RUSTFLAGS="--remap-path-prefix=$ROOT=/src --remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$ROOT/target/repro-a=/target --remap-path-prefix=$ROOT/target/repro-b=/target"

(cd ui && node node_modules/vite/bin/vite.js build)

for variant in a b; do
  CARGO_TARGET_DIR="$ROOT/target/repro-$variant" \
    cargo build --release -p lorebook --locked
  sha256sum "$ROOT/target/repro-$variant/release/lorebook" \
    | tee "$ROOT/target/repro-$variant.sha256"
done

A="$(cut -d' ' -f1 "$ROOT/target/repro-a.sha256")"
B="$(cut -d' ' -f1 "$ROOT/target/repro-b.sha256")"
printf 'a=%s\nb=%s\n' "$A" "$B"
if [[ "$A" != "$B" ]]; then
  echo "release binary is not bit-reproducible" >&2
  exit 1
fi
echo "release binary is bit-reproducible"
