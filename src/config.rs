use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrinterProfile {
    pub id: String,
    pub name: String,
    pub url: String,
    pub api_key: String,
    pub webcam_url: String,
}

impl Default for PrinterProfile {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: "My 3D Printer".to_string(),
            url: "http://mainsailos.local".to_string(),
            api_key: String::new(),
            webcam_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ThemePreference {
    FollowKde,
    Dark,
    Light,
}

impl Default for ThemePreference {
    fn default() -> Self {
        Self::FollowKde
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_true")]
    pub setup_completed: bool,
    pub profiles: Vec<PrinterProfile>,
    pub active_profile_id: String,
    pub notify_complete: bool,
    pub notify_error: bool,
    pub notify_paused: bool,
    pub theme: ThemePreference,
    pub bed_size_x: f32,
    pub bed_size_y: f32,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        let default_profile = PrinterProfile::default();
        let active_id = default_profile.id.clone();
        Self {
            setup_completed: false,
            profiles: vec![default_profile],
            active_profile_id: active_id,
            notify_complete: true,
            notify_error: true,
            notify_paused: true,
            theme: ThemePreference::FollowKde,
            bed_size_x: 300.0,
            bed_size_y: 300.0,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("layerone")
            .join("config.json")
    }

    pub fn exists() -> bool {
        Self::config_path().exists()
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&content) {
                if cfg.profiles.is_empty() {
                    cfg.profiles.push(PrinterProfile::default());
                }
                if !cfg.profiles.iter().any(|p| p.id == cfg.active_profile_id) {
                    cfg.active_profile_id = cfg.profiles[0].id.clone();
                }
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn active_profile(&self) -> PrinterProfile {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .cloned()
            .unwrap_or_else(|| self.profiles[0].clone())
    }

    pub fn normalize_url(raw: &str) -> String {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return "http://mainsailos.local".to_string();
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        }
    }
}
