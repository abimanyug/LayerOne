//! KDE Plasma 6 desktop integration:
//! - Reads Breeze Dark/Light and Plasma accent color from ~/.config/kdeglobals
//! - Sends native D-Bus desktop notifications via notify-rust
//! - Exposes a native KDE StatusNotifierItem tray icon via ksni

use ksni::TrayService;
use std::fs;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdeThemeInfo {
    pub is_dark: bool,
    pub accent_rgb: [u8; 3],
}

impl Default for KdeThemeInfo {
    fn default() -> Self {
        Self {
            is_dark: true,
            // Default KDE Breeze Plasma Blue (#3daee9)
            accent_rgb: [61, 174, 233],
        }
    }
}

/// Inspects `~/.config/kdeglobals` to detect the active KDE Plasma color scheme & accent color.
pub fn detect_kde_theme() -> KdeThemeInfo {
    let mut info = KdeThemeInfo::default();
    let Some(config_dir) = dirs::config_dir() else {
        return info;
    };
    let path = config_dir.join("kdeglobals");
    let Ok(content) = fs::read_to_string(path) else {
        return info;
    };

    let mut section = String::new();
    let mut has_explicit_accent = false;
    let mut has_window_bg = false;
    let mut color_scheme_name = String::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();

        if section == "General" && key == "AccentColor" {
            if let Some(c) = parse_rgb_triplet(val) {
                info.accent_rgb = c;
                has_explicit_accent = true;
            }
        } else if section == "General" && key == "ColorScheme" {
            color_scheme_name = val.to_string();
        } else if section == "Colors:Selection" && key == "BackgroundNormal" {
            if !has_explicit_accent {
                if let Some(c) = parse_rgb_triplet(val) {
                    info.accent_rgb = c;
                }
            }
        } else if section == "Colors:Window" && key == "BackgroundNormal" {
            if let Some([r, g, b]) = parse_rgb_triplet(val) {
                let lum = 0.2126 * (r as f32 / 255.0)
                    + 0.7152 * (g as f32 / 255.0)
                    + 0.0722 * (b as f32 / 255.0);
                info.is_dark = lum < 0.5;
                has_window_bg = true;
            }
        }
    }
    if !has_window_bg && !color_scheme_name.is_empty() {
        let lower = color_scheme_name.to_lowercase();
        if lower.contains("light") {
            info.is_dark = false;
        } else if lower.contains("dark") {
            info.is_dark = true;
        }
    }

    info
}

fn parse_rgb_triplet(s: &str) -> Option<[u8; 3]> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() < 3 {
        return None;
    }
    let r: u8 = parts[0].trim().parse().ok()?;
    let g: u8 = parts[1].trim().parse().ok()?;
    let b: u8 = parts[2].trim().parse().ok()?;
    Some([r, g, b])
}

/// Sends a native KDE Plasma notification over org.freedesktop.Notifications
/// using a single bounded worker thread so rapid alerts never spawn unbounded OS threads.
pub fn send_notification(title: &str, body: &str, icon: &str, critical: bool) {
    static TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<(String, String, String, bool)>> =
        std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(String, String, String, bool)>(16);
        std::thread::spawn(move || {
            while let Ok((title, body, icon, critical)) = rx.recv() {
                let mut n = notify_rust::Notification::new();
                n.appname("LayerOne")
                    .summary(&title)
                    .body(&body)
                    .icon(&icon)
                    .hint(notify_rust::Hint::DesktopEntry("org.kde.layerone".into()));
                if critical {
                    n.urgency(notify_rust::Urgency::Critical);
                }
                let _ = n.show();
            }
        });
        tx
    });
    let _ = tx.try_send((title.to_string(), body.to_string(), icon.to_string(), critical));
}

#[derive(Debug, Clone)]
pub struct TrayStatus {
    pub title: String,
    pub subtitle: String,
}

impl Default for TrayStatus {
    fn default() -> Self {
        Self {
            title: "LayerOne".to_string(),
            subtitle: "Connecting…".to_string(),
        }
    }
}

const TRAY_ICON_PNG: &[u8] = include_bytes!("../assets/tray-icon.png");

fn load_tray_icon_pixmap() -> Vec<ksni::Icon> {
    let Ok(img) = image::load_from_memory(TRAY_ICON_PNG) else {
        return Vec::new();
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    // StatusNotifierItem expects ARGB32 in network (big-endian) byte order
    let mut argb = Vec::with_capacity((w * h * 4) as usize);
    for px in rgba.pixels() {
        argb.push(px[3]); // A
        argb.push(px[0]); // R
        argb.push(px[1]); // G
        argb.push(px[2]); // B
    }
    vec![ksni::Icon {
        width: w as i32,
        height: h as i32,
        data: argb,
    }]
}

struct KlipperTray {
    status: Arc<Mutex<TrayStatus>>,
    icon_pixmap: Vec<ksni::Icon>,
}

impl ksni::Tray for KlipperTray {
    fn id(&self) -> String {
        "org.kde.layerone".into()
    }

    fn icon_name(&self) -> String {
        if self.icon_pixmap.is_empty() {
            "printer".into()
        } else {
            String::new()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon_pixmap.clone()
    }

    fn title(&self) -> String {
        self.status
            .lock()
            .map(|s| s.title.clone())
            .unwrap_or_else(|_| "LayerOne".into())
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let (title, description) = self
            .status
            .lock()
            .map(|s| (s.title.clone(), s.subtitle.clone()))
            .unwrap_or_else(|_| ("LayerOne".into(), String::new()));
        ksni::ToolTip {
            icon_name: if self.icon_pixmap.is_empty() {
                "printer".into()
            } else {
                String::new()
            },
            icon_pixmap: self.icon_pixmap.clone(),
            title,
            description,
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let subtitle = self
            .status
            .lock()
            .map(|s| s.subtitle.clone())
            .unwrap_or_default();
        vec![
            StandardItem {
                label: subtitle,
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit LayerOne".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_| {
                    let _ = slint::quit_event_loop();
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct TrayHandle {
    status: Arc<Mutex<TrayStatus>>,
    handle: Option<ksni::Handle<KlipperTray>>,
}

impl TrayHandle {
    pub fn spawn() -> Self {
        let status = Arc::new(Mutex::new(TrayStatus::default()));
        let service = TrayService::new(KlipperTray {
            status: Arc::clone(&status),
            icon_pixmap: load_tray_icon_pixmap(),
        });
        let handle = service.handle();
        service.spawn();
        Self {
            status,
            handle: Some(handle),
        }
    }

    pub fn update(&self, title: String, subtitle: String) {
        if let Ok(mut guard) = self.status.lock() {
            if guard.title == title && guard.subtitle == subtitle {
                return;
            }
            guard.title = title;
            guard.subtitle = subtitle;
        }
        if let Some(h) = &self.handle {
            h.update(|_| {});
        }
    }
}
