#!/usr/bin/env bash
set -euo pipefail

rm -f "$HOME/.local/bin/fleetpeek"
rm -f "$HOME/.local/share/applications/io.github.gortr.fleetpeek.desktop"
rm -f "$HOME/.local/share/metainfo/io.github.gortr.fleetpeek.metainfo.xml"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache "$HOME/.local/share/icons/hicolor" || true
fi

printf 'Removed FleetPeek local install files.\n'
printf 'User config and logs were left in place.\n'
