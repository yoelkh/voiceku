//! Konfigurasi tersimpan di %APPDATA%\voice-changer\config.toml

use crate::params::Settings;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub settings: Settings,
    /// Nama perangkat (kosong = default / otomatis)
    pub mic: String,
    pub cable: String,
    pub monitor: String,
    pub monitor_on: bool,
    pub low_latency: bool,
    pub raw_capture: bool,
    pub safety_us: u32,
    /// Periode mic yang diminta (mikrodetik); 0 = minimum driver
    pub capture_period_us: u32,
    /// Mode eksklusif WASAPI (latensi terendah, tapi mengunci perangkat)
    pub exclusive_cable: bool,
    pub exclusive_monitor: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            mic: String::new(),
            cable: String::new(),
            monitor: String::new(),
            monitor_on: true,
            low_latency: true,
            raw_capture: true,
            safety_us: 2000,
            capture_period_us: 2000,
            exclusive_cable: true,
            exclusive_monitor: false,
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("voice-changer").join("config.toml"))
}

impl Config {
    pub fn load() -> Self {
        path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let (Some(p), Ok(s)) = (path(), toml::to_string_pretty(self)) {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, s);
        }
    }
}
