# Packaging Notes

FleetPeek currently runs from source with `cargo run`. This directory captures
the desktop integration files needed for future AppImage and Flatpak work.

## App ID

The current application ID is:

```text
com.github.fleetpeek
```

The desktop file, metainfo file, and icon name all use this ID.

Before publishing a release, update the AppStream homepage URL in
`data/metainfo/com.github.fleetpeek.metainfo.xml` if the public project URL
differs from the current placeholder.

## Desktop Metadata

Files:

- `data/com.github.fleetpeek.desktop`
- `data/metainfo/com.github.fleetpeek.metainfo.xml`
- `data/icons/hicolor/scalable/apps/com.github.fleetpeek.svg`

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
install -Dm644 data/com.github.fleetpeek.desktop ~/.local/share/applications/com.github.fleetpeek.desktop
sed -i "s|^Exec=.*|Exec=$HOME/.local/bin/fleetpeek|" ~/.local/share/applications/com.github.fleetpeek.desktop
install -Dm644 data/metainfo/com.github.fleetpeek.metainfo.xml ~/.local/share/metainfo/com.github.fleetpeek.metainfo.xml
install -Dm644 data/icons/hicolor/scalable/apps/com.github.fleetpeek.svg ~/.local/share/icons/hicolor/scalable/apps/com.github.fleetpeek.svg
update-desktop-database ~/.local/share/applications || true
gtk-update-icon-cache ~/.local/share/icons/hicolor || true
```

## AppImage Roadmap

AppImage should be the first portable package target. The package will need:

- The `target/release/fleetpeek` binary.
- GTK4 runtime/library handling.
- The desktop file.
- The app icon.
- A small launch wrapper if environment setup is needed.

## Flatpak Roadmap

Flatpak support needs extra testing because FleetPeek depends on X11 window
enumeration, focus control, card movement, and global hotkeys.

Expected permissions to evaluate:

- X11 socket access.
- Filesystem access for config and logs.
- Desktop integration behavior for window focusing and hotkey grabs.

Wayland sessions may need a different design later because global hotkeys and
window control are intentionally restricted by many Wayland compositors.
