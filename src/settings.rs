use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SETTINGS_FILE: &str = "EasyConverterSettings.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub out_dir: String,
    pub format: String,
    pub adv_format: String,
    pub auto_vol: i32,
    pub font_size: f32,
    pub max_workers: usize,
    pub dark_mode: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let default_workers = ((cpus as f64) * 0.75).floor().max(1.0) as usize;
        Self {
            out_dir: String::new(),
            format: ".mp3".to_string(),
            adv_format: ".aac".to_string(),
            auto_vol: 0,
            font_size: 14.0,
            max_workers: default_workers,
            dark_mode: false,
        }
    }
}

impl AppSettings {
    fn settings_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join(SETTINGS_FILE);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
        let cwd_path = PathBuf::from(SETTINGS_FILE);
        if cwd_path.exists() {
            return cwd_path;
        }
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(SETTINGS_FILE)))
            .unwrap_or(cwd_path)
    }

    pub fn load() -> Self {
        let path = Self::settings_path();
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&content) {
                parsed.font_size = parsed.font_size.clamp(10.0, 30.0);
                if parsed.max_workers == 0 {
                    parsed.max_workers = Self::default().max_workers;
                }
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::settings_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}
