#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

cargo build --release

install -Dm755 target/release/fleetpeek "$HOME/.local/bin/fleetpeek"
install -Dm644 data/com.github.fleetpeek.desktop \
    "$HOME/.local/share/applications/com.github.fleetpeek.desktop"
sed -i "s|^Exec=.*|Exec=$HOME/.local/bin/fleetpeek|" \
    "$HOME/.local/share/applications/com.github.fleetpeek.desktop"
install -Dm644 data/metainfo/com.github.fleetpeek.metainfo.xml \
    "$HOME/.local/share/metainfo/com.github.fleetpeek.metainfo.xml"
install -Dm644 data/icons/hicolor/scalable/apps/com.github.fleetpeek.svg \
    "$HOME/.local/share/icons/hicolor/scalable/apps/com.github.fleetpeek.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache "$HOME/.local/share/icons/hicolor" || true
fi

printf 'Installed FleetPeek locally.\n'
printf 'Binary: %s\n' "$HOME/.local/bin/fleetpeek"
