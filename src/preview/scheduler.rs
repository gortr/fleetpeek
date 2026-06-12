#![allow(dead_code)]

#[derive(Clone, Debug)]
pub struct PreviewSchedulerConfig {
    pub inactive_fps: u8,
    pub hover_fps: u8,
    pub active_fps_when_hide_active: u8,
    pub pause_minimized_clients: bool,
    pub stagger_updates: bool,
}

impl Default for PreviewSchedulerConfig {
    fn default() -> Self {
        Self {
            inactive_fps: 2,
            hover_fps: 5,
            active_fps_when_hide_active: 0,
            pause_minimized_clients: true,
            stagger_updates: true,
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
}

// TODO: Add live preview capture later using an efficient X11 path such as shared
// memory or compositor-friendly capture. Avoid brute-force full-window polling.
// TODO: Stagger client updates so 6-10 clients do not refresh on the same frame.
// TODO: Pause minimized clients, hide or pause active-client previews when desired,
// and keep the GTK main thread free of capture work.
