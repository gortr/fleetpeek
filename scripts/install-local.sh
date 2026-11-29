#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# Rewrite the builder's home directory to ~ in source paths embedded in the
# binary (std and dependency panic locations), so builds do not reveal it.
# Keep identical across build scripts to avoid full rebuilds when switching.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=~"

cargo build --release

install -Dm755 target/release/fleetpeek "$HOME/.local/bin/fleetpeek"
install -Dm644 data/io.github.gortr.fleetpeek.desktop \
    "$HOME/.local/share/applications/io.github.gortr.fleetpeek.desktop"
sed -i "s|^Exec=.*|Exec=$HOME/.local/bin/fleetpeek|" \
    "$HOME/.local/share/applications/io.github.gortr.fleetpeek.desktop"
install -Dm644 data/metainfo/io.github.gortr.fleetpeek.metainfo.xml \
    "$HOME/.local/share/metainfo/io.github.gortr.fleetpeek.metainfo.xml"
install -Dm644 data/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg \
    "$HOME/.local/share/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache "$HOME/.local/share/icons/hicolor" || true
fi

printf 'Installed FleetPeek locally.\n'
printf 'Binary: %s\n' "$HOME/.local/bin/fleetpeek"
