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
    #[serde(default)]
    pub console_cleared_at: f64,
}

impl Default for PrinterProfile {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: "My 3D Printer".to_string(),
            url: "http://mainsailos.local".to_string(),
            api_key: String::new(),
            webcam_url: String::new(),
            console_cleared_at: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ThemePreference {
    #[serde(alias = "FollowSystem")]
    FollowKde,
    Dark,
    Light,
}

impl Default for ThemePreference {
    fn default() -> Self {
        Self::FollowKde
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ColorScheme {
    Plasma,
    Voron,
    Nord,
    Amber,
    Emerald,
    Dracula,
    TokyoNight,
    Sunset,
    Catppuccin,
    Slate,
}

impl Default for ColorScheme {
    fn default() -> Self {
        Self::Plasma
    }
}

impl ColorScheme {
    pub fn to_index(self) -> i32 {
        match self {
            Self::Plasma => 0,
            Self::Voron => 1,
            Self::Nord => 2,
            Self::Amber => 3,
            Self::Emerald => 4,
            Self::Dracula => 5,
            Self::TokyoNight => 6,
            Self::Sunset => 7,
            Self::Catppuccin => 8,
            Self::Slate => 9,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Voron,
            2 => Self::Nord,
            3 => Self::Amber,
            4 => Self::Emerald,
            5 => Self::Dracula,
            6 => Self::TokyoNight,
            7 => Self::Sunset,
            8 => Self::Catppuccin,
            9 => Self::Slate,
            _ => Self::Plasma,
        }
    }

    /// Signature accent RGB for non-KDE schemes (Plasma uses KDE's live accent).
    /// Returns WCAG-friendly darkened accents when `is_dark` is false.
    pub fn accent_rgb(self, kde_accent: [u8; 3], is_dark: bool) -> [u8; 3] {
        if is_dark {
            match self {
                Self::Plasma => kde_accent,
                Self::Voron => [239, 68, 68],      // Voron Stealth Crimson
                Self::Nord => [136, 192, 208],     // Nord Frost Cyan
                Self::Amber => [245, 158, 11],     // CNC Phosphor Amber
                Self::Emerald => [16, 185, 129],   // Cyber Lab Emerald
                Self::Dracula => [189, 147, 249],  // Dracula Violet
                Self::TokyoNight => [122, 162, 247], // Tokyo Night Indigo
                Self::Sunset => [251, 113, 133],   // Warm Sunset Coral
                Self::Catppuccin => [203, 166, 247], // Catppuccin Mocha Mauve
                Self::Slate => [148, 163, 184],    // Monochrome Graphite Slate
            }
        } else {
            match self {
                Self::Plasma => {
                    let [r, g, b] = kde_accent;
                    let lum = 0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32);
                    if lum > 135.0 {
                        [
                            ((r as f32) * 0.65).round() as u8,
                            ((g as f32) * 0.65).round() as u8,
                            ((b as f32) * 0.65).round() as u8,
                        ]
                    } else {
                        kde_accent
                    }
                }
                Self::Voron => [220, 38, 38],
                Self::Nord => [46, 111, 133],
                Self::Amber => [180, 83, 9],
                Self::Emerald => [5, 150, 105],
                Self::Dracula => [124, 58, 237],
                Self::TokyoNight => [59, 91, 219],
                Self::Sunset => [225, 29, 72],
                Self::Catppuccin => [136, 57, 239],
                Self::Slate => [71, 85, 105],
            }
        }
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
    #[serde(default)]
    pub color_scheme: ColorScheme,
    pub bed_size_x: f32,
    pub bed_size_y: f32,
    #[serde(default)]
    pub slicer_watch_dir: String,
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
            color_scheme: ColorScheme::Plasma,
            bed_size_x: 300.0,
            bed_size_y: 300.0,
            slicer_watch_dir: String::new(),
        }
    }
}

static DATA_DIR_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR_OVERRIDE.set(dir);
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        if let Some(dir) = DATA_DIR_OVERRIDE.get() {
            return dir.join("config.json");
        }
        #[cfg(not(target_os = "android"))]
        {
            dirs::config_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("layerone")
                .join("config.json")
        }
        #[cfg(target_os = "android")]
        {
            PathBuf::from("/data/local/tmp/layerone/config.json")
        }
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
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            if write_private_file(&tmp, json.as_bytes()) {
                if fs::rename(&tmp, &path).is_err() {
                    let _ = write_private_file(&path, json.as_bytes());
                    let _ = fs::remove_file(&tmp);
                }
            }
        }
    }

    pub fn active_profile(&self) -> PrinterProfile {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .cloned()
            .or_else(|| self.profiles.first().cloned())
            .unwrap_or_default()
    }

    pub fn normalize_url(raw: &str) -> String {
        let trimmed = raw.trim().trim_end_matches('/');
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() || lower == "http:" || lower == "https:" {
            return "http://mainsailos.local".to_string();
        }
        if lower.starts_with("http://") || lower.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        }
    }
}

fn write_private_file(path: &std::path::Path, data: &[u8]) -> bool {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
        else {
            return false;
        };
        if f.write_all(data).is_err() {
            return false;
        }
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        true
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data).is_ok()
    }
}
