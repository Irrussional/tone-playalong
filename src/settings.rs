//! Settings remembered between runs (audio setup + mixer), stored as JSON in the user's
//! config folder: Windows %APPDATA%\ToneplayAlong, macOS ~/Library/Application Support/ToneplayAlong,
//! Linux ~/.config/toneplayalong.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Audio driver type, e.g. "Wasapi", "Asio", "CoreAudio", "Alsa". None = system default.
    pub host: Option<String>,
    pub input_device: Option<String>,
    /// 0-based input channel the guitar is plugged into.
    pub input_channel: usize,
    pub output_device: Option<String>,
    /// None = device default.
    pub sample_rate: Option<u32>,
    /// None = driver default.
    pub buffer: Option<u32>,
    /// Play the guitar (with tone) through the app. Turn off if the interface's direct monitor is on.
    pub monitor: bool,
    pub click_vol: f32,
    pub guitar_vol: f32,
    pub input_gain_db: f32,
    pub latency_comp_ms: f32,
    pub setup_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            host: None,
            input_device: None,
            input_channel: 0,
            output_device: None,
            sample_rate: None,
            buffer: Some(128),
            monitor: true,
            click_vol: 0.5,
            guitar_vol: 0.8,
            input_gain_db: 0.0,
            latency_comp_ms: 0.0,
            setup_done: false,
        }
    }
}

pub fn default_path() -> Option<PathBuf> {
    if let Some(a) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(a).join("ToneplayAlong").join("settings.json"));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Application Support/ToneplayAlong/settings.json"))
    } else {
        Some(home.join(".config/toneplayalong/settings.json"))
    }
}

impl Settings {
    /// Missing or unreadable file gives defaults (never fails: a broken file must not stop the app).
    pub fn load(path: &std::path::Path) -> Settings {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}
