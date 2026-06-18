# FleetPeek

FleetPeek is a lightweight Linux desktop app for EVE Online multiboxing. It is intended as a Linux Mint/X11-first alternative to the client switching parts of EVE-O Preview.

FleetPeek detects running EVE Online client windows, shows each character in a GTK4 main window, creates movable floating client cards, and lets you focus or cycle clients in a saved order. It does not broadcast input, mirror input, automate gameplay, or send commands to multiple clients at once.

FleetPeek includes experimental, opt-in X11 live previews. They are disabled by default so the current low-overhead card-only mode remains available for larger fleets and performance-sensitive systems.

## Current Features

- Detects EVE client windows with titles like `EVE - Character Name`.
- Ignores launcher/helper/generic EVE windows until a real character window appears.
- Shows detected clients in the main window.
- Lets users reorder clients for future hotkey cycling.
- Focuses and raises a selected EVE client.
- Shows floating, borderless, draggable client cards.
- Optionally shows experimental live X11 client previews inside cards.
- Saves card positions between runs.
- Supports active-client border color, card size, opacity, compact/detailed mode, and always-on-top controls.
- Supports global hotkeys for cycle next, cycle previous, and toggle cards.
- Restricts global hotkey actions to FleetPeek/EVE context so hotkeys do not fire while unrelated applications are active.
- Provides Diagnostics with detected clients, ignored windows, config/log paths, and hotkey grab status.
- Optional file logging with retention controls.

## Target Platform

The first target is Linux Mint running an X11/Xorg session. Wayland support may be added later, but X11 is the initial path because EVE under Wine/Proton/Lutris commonly exposes windows through X11-compatible tooling.

## Dependencies

Install Rust and GTK4 development libraries. On Linux Mint or Ubuntu-based systems:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

The app uses:

- Rust
- GTK4
- `x11rb` for X11 window discovery, focusing, movement, and hotkey grabs
- `serde`/`serde_json` for config
- `tracing` for diagnostics

## Build And Run

```sh
cargo build
cargo run
```

To run tests:

```sh
cargo test
```

To run the standard local verification pass:

```sh
scripts/check.sh
```

## Local Install

For local desktop testing, use the install helper:

```sh
scripts/install-local.sh
```

This builds a release binary and installs FleetPeek under the current user's home directory:

```text
~/.local/bin/fleetpeek
~/.local/share/applications/com.github.fleetpeek.desktop
~/.local/share/metainfo/com.github.fleetpeek.metainfo.xml
~/.local/share/icons/hicolor/scalable/apps/com.github.fleetpeek.svg
```

After install, FleetPeek should appear in your desktop environment's app launcher. If it does not appear immediately, log out and back in, restart your launcher/menu, or run:

```sh
update-desktop-database ~/.local/share/applications
gtk-update-icon-cache ~/.local/share/icons/hicolor
```

The local install script writes the installed desktop launcher with an absolute `Exec` path to `~/.local/bin/fleetpeek`, so it does not require `~/.local/bin` to be present in your desktop environment's `PATH`.

To remove the local install files:

```sh
scripts/uninstall-local.sh
```

The uninstall script removes the installed binary and desktop metadata only. It leaves user config and logs in place:

```text
~/.config/fleetpeek/config.json
~/.local/state/fleetpeek/logs/
```

Config is stored at:

```text
~/.config/fleetpeek/config.json
```

The `~` prefix means `$HOME`, so the full path depends on the Linux username running FleetPeek.

## License

FleetPeek is open source under the MIT license. See `LICENSE`.

Default config:

```json
{
  "always_on_top": true,
  "show_cards": true,
  "show_character_names": true,
  "card_width": 260,
  "card_height": 80,
  "card_opacity": 1.0,
  "card_display_mode": "detailed",
  "active_border_color": "#39ff14",
  "scan_interval_ms": 2000,
  "logging_enabled": false,
  "log_retention_days": 7,
  "minimize_inactive_clients": false,
  "preview": {
    "enabled": false,
    "inactive_fps": 2,
    "hover_fps": 5,
    "active_fps_when_hide_active": 0,
    "pause_minimized_clients": true,
    "pause_active_client": true,
    "stagger_updates": true
  },
  "hotkeys": {
    "cycle_next": "",
    "cycle_previous": "",
    "toggle_cards": ""
  },
  "client_order": [],
  "layout_positions": {}
}
```

## Settings

Use the `Settings` button in the main window to configure:

- Floating card visibility.
- Whether cards stay on top.
- Active client border color.
- Card width, height, opacity, and compact/detailed display mode.
- Whether live previews are preferred when a capture backend is available.
- Preview FPS, minimized/active-client pausing, and staggered updates.
- Cycle next, cycle previous, and toggle cards hotkeys.
- Logging enabled/disabled.
- Log retention.
- Scan interval.
- Whether inactive EVE clients should be minimized when focusing another client.
- Reset client order.
- Reset card positions.

## Hotkeys

Use `Settings > Hotkeys` to configure keybindings. Click a hotkey field, press the desired key combination, and FleetPeek saves it immediately.

Supported examples:

```text
.
Ctrl+.
Alt+F1
Shift+F2
Super+Space
Ctrl+Alt+N
```

Supported modifiers:

- `Ctrl` or `Control`
- `Alt`
- `Shift`
- `Super`, `Meta`, `Win`, or `Windows`

To clear a hotkey, use the `Clear` button beside that hotkey. You can also focus the hotkey field and press Backspace, Delete, or Escape.

Global hotkeys only run when an EVE client or FleetPeek card is active. This helps prevent FleetPeek from cycling clients while you are typing or using another application. FleetPeek also replays grabbed keys back to the desktop, so a hotkey such as `.` can still type a period in other applications.

Use the app's `Help` button for an in-app hotkey reference.

## Diagnostics

Use the `Diagnostics` button to view:

- Last scan status.
- X11 availability.
- Config path.
- Log path.
- Hotkey grab status.
- Duplicate hotkey warnings.
- Saved client order.
- Detected EVE clients.
- Ignored EVE-ish windows and rejection reasons.

Use `Copy diagnostics` when reporting bugs. Review the copied text before sharing it publicly because it may include character names.

## Log Files

When the `Write log files` setting is enabled, FleetPeek writes logs under the current user's home directory:

```text
~/.local/state/fleetpeek/logs/
```

The retention control supports 1, 7, 15, and 30 days. Old logs are cleaned according to the selected retention setting.

## Privacy Considerations

FleetPeek is a local desktop application. It does not intentionally send logs, diagnostics, character names, window titles, or configuration data to any remote server.

Logs and diagnostics can include:

- EVE character names from window titles.
- Window titles for detected or ignored EVE-ish windows.
- X11 window IDs.
- Process IDs when available.
- Config and log paths.
- Hotkey settings and hotkey grab status.
- Scan and window-management errors.

This matters because EVE character names can identify your accounts, corporations, activities, or play habits. If you share logs or diagnostics publicly, redact any character names or paths you want to keep private.

You can reduce stored diagnostic data by leaving file logging disabled. Logging is disabled by default.

## Troubleshooting

- Run FleetPeek under an X11/Xorg session first.
- EVE windows may not appear until character selection/login has completed and the title resolves to `EVE - Character Name`.
- Launcher windows are ignored, including `EVE Launcher`, `launcher.exe`, and `QtWebEngine` windows.
- Generic titles such as `EVE` or `EVE Online` are ignored until the actual character window title appears.
- If a hotkey does not work, open Diagnostics and check hotkey grab status.
- If no clients appear, enable logs in Settings and use Diagnostics to check ignored EVE-ish windows.

For extra terminal output while developing:

```sh
RUST_LOG=fleetpeek=debug cargo run
```

Debug logs include likely EVE-related windows that were ignored during scanning, with rejection reasons such as launcher/helper window, generic title, or missing `EVE - ` prefix.

## Bug Reports

Open an issue with enough context for someone else to reproduce or diagnose the problem.

Forgejo-friendly issue templates are available under `.forgejo/issue_template/`.

Helpful details include:

- What you were doing when the bug occurred.
- What you expected to happen.
- What actually happened.
- Your Linux distribution and version.
- Your desktop environment, such as KDE, GNOME, Xfce, Cinnamon, or another environment.
- Whether you are using X11/Xorg or Wayland.
- How you installed or ran FleetPeek, such as `cargo run`, AppImage, or Flatpak.
- How EVE is running, such as Steam, Proton, Lutris, Wine, or another setup.
- Relevant log output.
- Copied diagnostics from the app.
- Screenshots if the issue is visual.

Logs and diagnostics may contain character names. Redact any names you want to keep private before posting publicly.

## Contributing

Contributions are welcome. Good contributions for this project include bug fixes, desktop-environment compatibility notes, packaging work, documentation improvements, diagnostics improvements, and focused UI polish.

Before opening a larger change, consider opening an issue or discussion so the approach can be agreed on first.

For code changes:

- Keep changes focused.
- Preserve the X11-first behavior unless the change is explicitly about another display environment.
- Avoid adding gameplay automation, input broadcasting, or multi-client command mirroring.
- Run formatting and tests before submitting:

```sh
cargo fmt --check
cargo test
```

If your change improves the project, please share it back so the wider EVE Linux community can benefit.

## Packaging Roadmap

FleetPeek currently runs from source with `cargo run`.

Basic Linux desktop integration files are available under `data/`:

- `data/com.github.fleetpeek.desktop`
- `data/metainfo/com.github.fleetpeek.metainfo.xml`
- `data/icons/hicolor/scalable/apps/com.github.fleetpeek.svg`

Manual local install notes are in `packaging/README.md`.

Helper scripts are available for local packaging checks:

```sh
scripts/build-release.sh
scripts/install-local.sh
scripts/uninstall-local.sh
```

Planned packaging work:

- AppImage build.
- Flatpak manifest.
- System tray integration with a right-click menu for show/hide, settings, card visibility, and quit.

AppImage will likely be the simpler first portable package. Flatpak may need additional care for X11 access, window control, and sandbox permissions.

## Preview Roadmap

Live previews are opt-in and disabled by default, preserving FleetPeek's low-overhead card-only mode. The current experimental backend performs X11 capture on a worker thread, scales frames before they reach GTK, pauses minimized or active clients when configured, and applies fleet-size global FPS budgets.

The capability probe reports MIT-SHM, Composite, and DAMAGE support. Moving the experimental core capture path to that preferred lower-copy path is the next preview performance milestone.
