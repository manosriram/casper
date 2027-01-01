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
    /// The width of Live Preview, in pixels.
    pub preview_width: f32,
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
            preview_width: 432.,
            machines: vec![],
        }
    }
}

impl Prefs {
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
