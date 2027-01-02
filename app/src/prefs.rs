//! Preferences, and the last known machines, in one JSON file.
use casper_core::agent::Provider;
use casper_core::machines::MachineStatus;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Compact,
    Comfortable,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: Theme,
    pub density: Density,
    /// The size of messages, in pixels.
    pub size: u8,
    /// Whether the sidebar is visible.
    pub sidebar: bool,
    /// Its width, in pixels.
    pub sidebar_width: f32,
    /// Threads whose linked ones are listed in the sidebar. They're hidden otherwise.
    pub expanded: Vec<i64>,
    /// The model new threads start with, or `None` for the last one used.
    pub start: Option<(Provider, String)>,
    /// The machine new threads start on, or `None` for this one.
    pub default_machine: Option<i64>,
    /// CLIs switched off in Settings.
    pub off: Vec<Provider>,
    /// The files the user chose for CLIs on this machine.
    pub programs: Vec<(Provider, PathBuf)>,
    /// Whether Live Preview opens when an agent starts a dev server.
    pub auto_preview: bool,
    /// Whether Claude and Antigravity threads run in their auto mode, asking only before what's risky.
    pub auto_mode: bool,
    /// How hard Claude thinks, such as `high`, or `None` for its default.
    pub effort: Option<String>,
    /// The width of Live Preview, in pixels.
    pub preview_width: f32,
    /// Whether the casper app on Android can follow and answer threads, over Tailscale.
    pub phone: bool,
    /// Asking the machines takes seconds, so their last answer shows until there's a new one.
    pub machines: Vec<MachineStatus>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            density: Density::default(),
            size: 14,
            sidebar: true,
            sidebar_width: 240.,
            expanded: vec![],
            start: None,
            default_machine: None,
            off: vec![],
            programs: vec![],
            auto_preview: true,
            auto_mode: false,
            effort: None,
            preview_width: 432.,
            phone: false,
            machines: vec![],
        }
    }
}

/// The message sizes that zooming steps through.
const SIZES: [u8; 8] = [11, 12, 13, 14, 16, 18, 20, 24];

impl Prefs {
    /// Makes messages a step bigger or smaller, or back to the default size with `0`.
    pub fn zoom(&mut self, by: i32) {
        let last = SIZES.len() as i32 - 1;
        self.size = match by {
            0 => Self::default().size,
            // A size from before goes to the nearest step.
            _ => SIZES[(SIZES.iter().position(|&s| s >= self.size).map_or(last, |i| i as i32) + by).clamp(0, last) as usize],
        };
    }

    pub fn load(file: &Path) -> Self {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Replaces the file in one step, so a crash can't leave half of it.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let new = file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        std::fs::rename(new, file)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn zoom_steps_and_stops() {
        let mut p = super::Prefs::default();
        let mut step = |by| (p.zoom(by), p.size).1;
        assert_eq!([step(1), step(1), step(-1), step(0)], [16, 18, 16, 14]);
        assert_eq!((0..9).map(|_| step(-1)).last(), Some(11));
        assert_eq!((0..9).map(|_| step(1)).last(), Some(24));
        p.size = 15;
        p.zoom(-1);
        assert_eq!(p.size, 14);
    }
}
