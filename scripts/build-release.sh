#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo build --release

printf 'Built %s\n' "$(pwd)/target/release/fleetpeek"
