# Packaging Notes

FleetPeek is released as an AppImage and can be run from source with `cargo run`.
This directory captures the desktop integration files used for the AppImage and
future Flatpak work.

## App ID

The current application ID is:

```text
io.github.gortr.fleetpeek
```

The desktop file, metainfo file, and icon name all use this ID.

The ID follows the reverse-DNS form of the public repository,
https://github.com/gortr/fleetpeek, as Flathub expects.

## Desktop Metadata

Files:

- `data/io.github.gortr.fleetpeek.desktop`
- `data/metainfo/io.github.gortr.fleetpeek.metainfo.xml`
- `data/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg`

For local development, prefer the helper scripts:

```sh
scripts/build-release.sh
scripts/install-local.sh
scripts/uninstall-local.sh
scripts/check.sh
```

For a manual install after building a release binary:

```sh
cargo build --release
install -Dm755 target/release/fleetpeek ~/.local/bin/fleetpeek
install -Dm644 data/io.github.gortr.fleetpeek.desktop ~/.local/share/applications/io.github.gortr.fleetpeek.desktop
sed -i "s|^Exec=.*|Exec=$HOME/.local/bin/fleetpeek|" ~/.local/share/applications/io.github.gortr.fleetpeek.desktop
install -Dm644 data/metainfo/io.github.gortr.fleetpeek.metainfo.xml ~/.local/share/metainfo/io.github.gortr.fleetpeek.metainfo.xml
install -Dm644 data/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg ~/.local/share/icons/hicolor/scalable/apps/io.github.gortr.fleetpeek.svg
update-desktop-database ~/.local/share/applications || true
gtk-update-icon-cache ~/.local/share/icons/hicolor || true
```

## AppImage

Build a test AppImage with:

```sh
scripts/build-appimage.sh
```

The script builds the release binary, creates an AppDir, downloads and caches
`linuxdeploy` under `target/appimage-tools` when needed, bundles linked runtime
libraries, and writes the artifact under `dist/`.

To use an existing linuxdeploy binary instead of downloading one:

```sh
LINUXDEPLOY=/path/to/linuxdeploy scripts/build-appimage.sh
```

## Flatpak Roadmap

Flatpak support needs extra testing because FleetPeek depends on X11 window
enumeration, focus control, card movement, and global hotkeys.

Expected permissions to evaluate:

- X11 socket access.
- Filesystem access for config and logs.
- Desktop integration behavior for window focusing and hotkey grabs.

Wayland sessions may need a different design later because global hotkeys and
window control are intentionally restricted by many Wayland compositors.
