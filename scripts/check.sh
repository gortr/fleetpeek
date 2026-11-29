#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo fmt --check
cargo check
cargo test

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate data/io.github.gortr.fleetpeek.desktop
else
    printf 'Skipping desktop-file-validate; command not found.\n'
fi

if command -v appstreamcli >/dev/null 2>&1; then
    appstreamcli validate --no-net data/metainfo/io.github.gortr.fleetpeek.metainfo.xml
else
    printf 'Skipping appstreamcli validation; command not found.\n'
fi

git diff --check

printf 'All checks passed.\n'
