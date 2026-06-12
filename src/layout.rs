#![allow(dead_code)]

use anyhow::Result;

use crate::config::{AppConfig, SavedPosition};

#[derive(Clone, Debug)]
pub struct LayoutStore {
    config: AppConfig,
}

impl LayoutStore {
    pub fn new(config: AppConfig) -> Self {
        Self { config }
    }

    pub fn get_position(&self, key: &str) -> Option<(i32, i32)> {
        self.config
            .layout_positions
            .get(key)
            .map(|pos| (pos.x, pos.y))
    }

    pub fn set_position(&mut self, key: impl Into<String>, x: i32, y: i32) {
        self.config
            .layout_positions
            .insert(key.into(), SavedPosition { x, y });
    }

    pub fn save(&self) -> Result<()> {
        self.config.save()
    }
}
