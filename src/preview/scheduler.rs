#![allow(dead_code)]

use crate::config::PreviewConfig;

#[derive(Clone, Debug)]
pub struct PreviewSchedulerConfig {
    pub enabled: bool,
    pub inactive_fps: u8,
    pub hover_fps: u8,
    pub active_fps_when_hide_active: u8,
    pub pause_minimized_clients: bool,
    pub pause_active_client: bool,
    pub stagger_updates: bool,
}

impl Default for PreviewSchedulerConfig {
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

impl From<&PreviewConfig> for PreviewSchedulerConfig {
    fn from(config: &PreviewConfig) -> Self {
        Self {
            enabled: config.enabled,
            inactive_fps: config.inactive_fps,
            hover_fps: config.hover_fps,
            active_fps_when_hide_active: config.active_fps_when_hide_active,
            pause_minimized_clients: config.pause_minimized_clients,
            pause_active_client: config.pause_active_client,
            stagger_updates: config.stagger_updates,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PreviewScheduler {
    pub config: PreviewSchedulerConfig,
}

impl PreviewScheduler {
    pub fn new(config: PreviewSchedulerConfig) -> Self {
        Self { config }
    }

    pub fn describe_future_policy(&self) -> &'static str {
        "preview capture is intentionally disabled for milestone 1"
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn frame_interval_ms(fps: u8) -> u64 {
        1_000 / u64::from(fps.max(1))
    }

    pub fn inactive_interval_ms(&self) -> u64 {
        Self::frame_interval_ms(self.config.inactive_fps)
    }

    pub fn hover_interval_ms(&self) -> u64 {
        Self::frame_interval_ms(self.config.hover_fps)
    }
}

// Preview architecture notes:
// - Capture work should run off the GTK main thread and publish lightweight frame
//   updates back to the UI.
// - Scheduling should be per client, staggered, and rate-limited so multibox fleets
//   do not refresh every preview in the same frame.
// - Minimized clients should stay paused by default, and the active client should be
//   pausable/hidden to avoid spending capture budget on the window already in focus.
// - Full-window brute-force polling is intentionally avoided; prefer an X11 shared
//   memory path or another compositor-friendly path that keeps CPU/GPU copy cost low.
//
// TODO: Add live preview capture later using an efficient X11 path such as shared
// memory or compositor-friendly capture. Avoid brute-force full-window polling.
// TODO: Stagger client updates so 6-10 clients do not refresh on the same frame.
// TODO: Pause minimized clients, hide or pause active-client previews when desired,
// and keep the GTK main thread free of capture work.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_preview_config_to_scheduler_config() {
        let config = PreviewConfig {
            enabled: true,
            inactive_fps: 3,
            hover_fps: 8,
            active_fps_when_hide_active: 1,
            pause_minimized_clients: false,
            pause_active_client: false,
            stagger_updates: false,
        };

        let scheduler = PreviewScheduler::new(PreviewSchedulerConfig::from(&config));

        assert!(scheduler.is_enabled());
        assert_eq!(scheduler.config.inactive_fps, 3);
        assert_eq!(scheduler.config.hover_fps, 8);
        assert!(!scheduler.config.pause_minimized_clients);
        assert!(!scheduler.config.pause_active_client);
        assert!(!scheduler.config.stagger_updates);
    }

    #[test]
    fn calculates_frame_intervals() {
        assert_eq!(PreviewScheduler::frame_interval_ms(0), 1_000);
        assert_eq!(PreviewScheduler::frame_interval_ms(2), 500);
        assert_eq!(PreviewScheduler::frame_interval_ms(5), 200);
    }
}
