use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct AppConfig {
    pub always_on_top: bool,
    pub show_cards: bool,
    pub show_character_names: bool,
    pub card_width: i32,
    pub card_height: i32,
    pub card_opacity: f64,
    pub card_display_mode: String,
    pub active_border_color: String,
    pub scan_interval_ms: u64,
    pub logging_enabled: bool,
    pub log_retention_days: u64,
    pub minimize_inactive_clients: bool,
    pub preview: PreviewConfig,
    pub hotkeys: HotkeyConfig,
    pub client_order: Vec<String>,
    pub layout_positions: BTreeMap<String, SavedPosition>,

    #[serde(skip)]
    path: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct SavedPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct PreviewConfig {
    pub enabled: bool,
    pub inactive_fps: u8,
    pub hover_fps: u8,
    pub active_fps_when_hide_active: u8,
    pub pause_minimized_clients: bool,
    pub pause_active_client: bool,
    pub stagger_updates: bool,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            inactive_fps: 2,
            hover_fps: 5,
            active_fps_when_hide_active: 0,
            pause_minimized_clients: true,
            pause_active_client: true,
            stagger_updates: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub cycle_next: String,
    pub cycle_previous: String,
    pub toggle_cards: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            cycle_next: String::new(),
            cycle_previous: String::new(),
            toggle_cards: String::new(),
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            always_on_top: true,
            show_cards: true,
            show_character_names: true,
            card_width: 260,
            card_height: 80,
            card_opacity: 1.0,
            card_display_mode: "detailed".to_string(),
            active_border_color: "#39ff14".to_string(),
            scan_interval_ms: 2000,
            logging_enabled: false,
            log_retention_days: 7,
            minimize_inactive_clients: false,
            preview: PreviewConfig::default(),
            hotkeys: HotkeyConfig::default(),
            client_order: Vec::new(),
            layout_positions: BTreeMap::new(),
            path: config_path(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        let Ok(contents) = fs::read_to_string(&path) else {
            return Self::default();
        };

        match serde_json::from_str::<AppConfig>(&contents) {
            Ok(mut config) => {
                config.path = path;
                config.sanitize();
                config
            }
            Err(error) => {
                tracing::warn!(?error, "failed to parse config, using defaults");
                Self::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create config directory {}", parent.display())
            })?;
        }

        let contents = serde_json::to_string_pretty(self).context("failed to serialize config")?;
        fs::write(&self.path, contents)
            .with_context(|| format!("failed to write config {}", self.path.display()))
    }

    fn sanitize(&mut self) {
        if self.card_width < 160 {
            self.card_width = 160;
        }
        if self.card_height < 56 {
            self.card_height = 56;
        }
        self.card_opacity = self.card_opacity.clamp(0.35, 1.0);
        if !matches!(self.card_display_mode.as_str(), "compact" | "detailed") {
            self.card_display_mode = "detailed".to_string();
        }
        if self.scan_interval_ms < 500 {
            self.scan_interval_ms = 500;
        }
        if gtk::gdk::RGBA::parse(&self.active_border_color).is_err() {
            self.active_border_color = "#39ff14".to_string();
        }
        if !matches!(self.log_retention_days, 1 | 7 | 15 | 30) {
            self.log_retention_days = 7;
        }
        self.preview.inactive_fps = self.preview.inactive_fps.clamp(1, 10);
        self.preview.hover_fps = self.preview.hover_fps.clamp(1, 15);
        self.preview.active_fps_when_hide_active = self.preview.active_fps_when_hide_active.min(10);
        self.hotkeys.cycle_next = self.hotkeys.cycle_next.trim().to_string();
        self.hotkeys.cycle_previous = self.hotkeys.cycle_previous.trim().to_string();
        self.hotkeys.toggle_cards = self.hotkeys.toggle_cards.trim().to_string();

        let mut seen = BTreeSet::new();
        self.client_order
            .retain(|key| !key.trim().is_empty() && seen.insert(key.clone()));
    }
}

pub fn log_dir() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("fleetpeek")
        .join("logs")
}

pub fn config_file_path() -> PathBuf {
    config_path()
}

fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("fleetpeek")
        .join("config.json")
}

/// Formats a path for display with the home directory shown as `~`, so
/// diagnostics and screenshots do not reveal the Linux username.
pub fn display_path(path: &Path) -> String {
    display_path_with_home(path, dirs::home_dir().as_deref())
}

fn display_path_with_home(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(relative) if relative.as_os_str().is_empty() => "~".to_string(),
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_default_to_disabled_low_rate_policy() {
        let config = AppConfig::default();

        assert!(!config.preview.enabled);
        assert_eq!(config.preview.inactive_fps, 2);
        assert_eq!(config.preview.hover_fps, 5);
        assert!(config.preview.pause_minimized_clients);
        assert!(config.preview.pause_active_client);
        assert!(config.preview.stagger_updates);
    }

    #[test]
    fn sanitize_clamps_preview_frame_rates() {
        let mut config = AppConfig::default();
        config.preview.inactive_fps = 0;
        config.preview.hover_fps = u8::MAX;
        config.preview.active_fps_when_hide_active = u8::MAX;

        config.sanitize();

        assert_eq!(config.preview.inactive_fps, 1);
        assert_eq!(config.preview.hover_fps, 15);
        assert_eq!(config.preview.active_fps_when_hide_active, 10);
    }

    #[test]
    fn display_path_replaces_home_directory_with_tilde() {
        let home = Path::new("/home/pilot");

        assert_eq!(
            display_path_with_home(
                Path::new("/home/pilot/.config/fleetpeek/config.json"),
                Some(home)
            ),
            "~/.config/fleetpeek/config.json"
        );
        assert_eq!(display_path_with_home(home, Some(home)), "~");
    }

    #[test]
    fn display_path_leaves_paths_outside_home_unchanged() {
        let home = Path::new("/home/pilot");

        assert_eq!(
            display_path_with_home(Path::new("/home/pilot2/.config"), Some(home)),
            "/home/pilot2/.config"
        );
        assert_eq!(
            display_path_with_home(Path::new("/etc/fleetpeek"), Some(home)),
            "/etc/fleetpeek"
        );
        assert_eq!(
            display_path_with_home(Path::new("/home/pilot/.config"), None),
            "/home/pilot/.config"
        );
    }
}
