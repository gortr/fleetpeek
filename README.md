# FleetPeek

FleetPeek is a lightweight Linux desktop app for EVE Online multiboxing. It is intended as a Linux Mint/X11-first alternative to the client switching parts of EVE-O Preview.

Milestone 1 is deliberately static:

- Detect running EVE Online client windows.
- Show each detected client in a small GTK4 UI.
- Extract character names from titles like `EVE - Character Name`.
- Focus and raise a selected EVE client when a row or card is clicked.
- Create simple static card windows for each client.
- Keep the code ready for a future low-FPS preview engine.

FleetPeek does not implement live previews yet. Capture is intentionally deferred so the first version stays responsive and avoids adding load to game clients. FleetPeek also does not broadcast input, mirror input, or automate multiple clients at once.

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
- `x11rb` for X11 window discovery and focusing
- `serde`/`serde_json` for config
- `tracing` for diagnostics

## Build And Run

```sh
cargo build
cargo run
```

Config is stored at:

```text
~/.config/fleetpeek/config.json
```

Default config:

```json
{
  "always_on_top": true,
  "show_cards": true,
  "show_character_names": true,
  "card_width": 260,
  "card_height": 80,
  "active_border_color": "#39ff14",
  "scan_interval_ms": 2000,
  "logging_enabled": false,
  "log_retention_days": 7,
  "layout_positions": {}
}
```

The main window has a `Settings` button that opens controls for showing/hiding floating cards, keeping cards on top, changing the active client border color, changing card width/height, changing the scan interval, enabling/disabling log files, changing log retention, and resetting saved card positions.

## Log Files

When the `Log files` setting is enabled, FleetPeek writes logs under the current user's home directory:

```text
~/.local/state/fleetpeek/logs/
```

The `~` prefix means `$HOME`, so the full path depends on the Linux username running FleetPeek.

The retention control supports 1, 7, 15, and 30 days.

## Troubleshooting

- Run FleetPeek under an X11/Xorg session first.
- EVE windows may not appear until character selection/login has completed and the title resolves to `EVE - Character Name`.
- Launcher windows are ignored, including `EVE Launcher`, `launcher.exe`, and `QtWebEngine` windows.
- Generic titles such as `EVE` or `EVE Online` are ignored until the actual character window title appears.
- If no clients appear, run with logs enabled:

```sh
RUST_LOG=fleetpeek=debug cargo run
```

Debug logs include likely EVE-related windows that were ignored during scanning, with rejection reasons such as launcher/helper window, generic title, or missing `EVE - ` prefix.

## Preview Roadmap

The `preview` module currently contains only scheduler data and TODOs. Future live preview support should use an efficient X11 capture path, stagger updates across clients, pause minimized clients, and avoid tight polling loops.
