#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

# Rewrite the builder's home directory to ~ in source paths embedded in the
# binary (std and dependency panic locations), so builds do not reveal it.
# Keep identical across build scripts to avoid full rebuilds when switching.
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=~"

case "$(uname -m)" in
    x86_64)
        appimage_arch="x86_64"
        ;;
    aarch64|arm64)
        appimage_arch="aarch64"
        ;;
    *)
        printf 'Unsupported AppImage architecture: %s\n' "$(uname -m)" >&2
        exit 1
        ;;
esac

version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
appdir="$(pwd)/target/appimage/FleetPeek.AppDir"
tool_dir="$(pwd)/target/appimage-tools"
dist_dir="$(pwd)/dist"
linuxdeploy="${LINUXDEPLOY:-$tool_dir/linuxdeploy-$appimage_arch.AppImage}"

mkdir -p "$tool_dir" "$dist_dir"

if [[ ! -x "$linuxdeploy" ]]; then
    if ! command -v curl >/dev/null 2>&1; then
        printf 'curl is required to download linuxdeploy.\n' >&2
        exit 1
    fi

    url="https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-$appimage_arch.AppImage"
    printf 'Downloading linuxdeploy from %s\n' "$url"
    curl --fail --location --output "$linuxdeploy" "$url"
    chmod +x "$linuxdeploy"
fi

cargo build --release

rm -rf "$appdir"
mkdir -p "$appdir/usr/bin"

install -Dm755 target/release/fleetpeek "$appdir/usr/bin/fleetpeek"
install -Dm644 data/io.github.gortr.fleetpeek.desktop \
    "$appdir/usr/share/applications/io.github.gortr.fleetpeek.desktop"
install -Dm644 data/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg \
    "$appdir/usr/share/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg"
install -Dm644 data/metainfo/io.github.gortr.fleetpeek.metainfo.xml \
    "$appdir/usr/share/metainfo/io.github.gortr.fleetpeek.metainfo.xml"

rm -f "$dist_dir"/FleetPeek-*.AppImage

(
    cd "$dist_dir"
    APPIMAGE_EXTRACT_AND_RUN=1 \
    ARCH="$appimage_arch" \
    LINUXDEPLOY_OUTPUT_VERSION="$version" \
    "$linuxdeploy" \
        --appdir "$appdir" \
        --executable "$appdir/usr/bin/fleetpeek" \
        --desktop-file "$appdir/usr/share/applications/io.github.gortr.fleetpeek.desktop" \
        --icon-file "$appdir/usr/share/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg" \
        --output appimage
)

artifact="$(find "$dist_dir" -maxdepth 1 -type f -name '*.AppImage' -print -quit)"
if [[ -z "$artifact" ]]; then
    printf 'linuxdeploy completed without producing an AppImage.\n' >&2
    exit 1
fi

chmod +x "$artifact"
printf 'Built AppImage: %s\n' "$artifact"
