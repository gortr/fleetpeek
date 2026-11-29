#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# Rewrite the builder's home directory to ~ in source paths embedded in the
# binary (std and dependency panic locations), so builds do not reveal it.
# Keep identical across build scripts to avoid full rebuilds when switching.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=~"

cargo build --release

printf 'Built %s\n' "$(pwd)/target/release/fleetpeek"
