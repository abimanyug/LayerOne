//! Cross-platform desktop integration (Linux, Windows, macOS):
//! - System Dark/Light theme & accent color detection:
//!   - Linux: KDE Plasma (`kdeglobals`), GTK/GNOME (`gtk-3.0/settings.ini` & `gsettings`), fallback
//!   - Windows: Registry `AppsUseLightTheme` & `DWM\AccentColor`
//!   - macOS: `AppleInterfaceStyle`
//! - Native desktop notifications via `notify-rust`
//! - Native StatusNotifierItem system tray on Linux via `ksni` (clean stub on Windows/macOS)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemThemeInfo {
    pub is_dark: bool,
    pub accent_rgb: [u8; 3],
}

impl Default for SystemThemeInfo {
    fn default() -> Self {
        Self {
            is_dark: true,
            // Default Plasma Blue (#3daee9)
            accent_rgb: [61, 174, 233],
        }
    }
}

/// Detects the active OS Dark/Light mode and system accent color across Linux, Windows, and macOS.
pub fn detect_system_theme() -> SystemThemeInfo {
    #[cfg(target_os = "linux")]
    {
        detect_linux_theme()
    }
    #[cfg(target_os = "windows")]
    {
        detect_windows_theme()
    }
    #[cfg(target_os = "macos")]
    {
        detect_macos_theme()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        SystemThemeInfo::default()
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_theme() -> SystemThemeInfo {
    let mut info = SystemThemeInfo::default();
    let Some(config_dir) = dirs::config_dir() else {
        return info;
    };

    // 1. KDE Plasma (~/.config/kdeglobals)
    if let Ok(content) = std::fs::read_to_string(config_dir.join("kdeglobals")) {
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
        return info;
    }

    // 2. GNOME / freedesktop color-scheme via gsettings
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
            if s.contains("prefer-light") {
                info.is_dark = false;
                return info;
            } else if s.contains("prefer-dark") {
                info.is_dark = true;
                return info;
            }
        }
    }

    // 3. GTK 3/4 settings.ini fallback (Hyprland, Sway, XFCE, Cinnamon, etc.)
    for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(content) = std::fs::read_to_string(config_dir.join(rel)) {
            for raw_line in content.lines() {
                if let Some((k, v)) = raw_line.split_once('=') {
                    let k = k.trim();
                    let v = v.trim().to_lowercase();
                    if k == "gtk-application-prefer-dark-theme" {
                        info.is_dark = v == "1" || v == "true";
                        return info;
                    } else if k == "gtk-theme-name" {
                        if v.contains("dark") {
                            info.is_dark = true;
                        } else if v.contains("light") {
                            info.is_dark = false;
                        }
                    }
                }
            }
        }
    }

    info
}

#[cfg(target_os = "windows")]
fn detect_windows_theme() -> SystemThemeInfo {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut info = SystemThemeInfo::default();

    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if s.contains("0x1") {
                info.is_dark = false;
            } else if s.contains("0x0") {
                info.is_dark = true;
            }
        }
    }

    // DWM AccentColor is stored as ABGR DWORD (e.g. 0xffd77800 -> R=0x00, G=0x78, B=0xd7)
    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\DWM",
            "/v",
            "AccentColor",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(hex) = s.split_whitespace().find(|tok| tok.starts_with("0x")) {
                if let Ok(abgr) = u32::from_str_radix(hex.trim_start_matches("0x"), 16) {
                    let r = (abgr & 0xff) as u8;
                    let g = ((abgr >> 8) & 0xff) as u8;
                    let b = ((abgr >> 16) & 0xff) as u8;
                    if r > 0 || g > 0 || b > 0 {
                        info.accent_rgb = [r, g, b];
                    }
                }
            }
        }
    }

    info
}

#[cfg(target_os = "macos")]
fn detect_macos_theme() -> SystemThemeInfo {
    let mut info = SystemThemeInfo::default();
    if let Ok(out) = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output()
    {
        let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
        info.is_dark = out.status.success() && s.contains("dark");
    } else {
        info.is_dark = false;
    }
    info
}

#[cfg(target_os = "linux")]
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

/// Sends a native desktop notification (Linux D-Bus, Windows Toast, macOS Notification Center)
/// using a single bounded worker thread so rapid alerts never spawn unbounded OS threads.
#[cfg(not(target_os = "android"))]
pub fn send_notification(title: &str, body: &str, icon: &str, critical: bool) {
    static TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<(String, String, String, bool)>> =
        std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(String, String, String, bool)>(16);
        std::thread::spawn(move || {
            while let Ok((title, body, icon, critical)) = rx.recv() {
                let mut n = notify_rust::Notification::new();
                n.appname("LayerOne").summary(&title).body(&body);
                #[cfg(target_os = "linux")]
                {
                    n.icon(&icon)
                        .hint(notify_rust::Hint::DesktopEntry("org.kde.layerone".into()));
                    if critical {
                        n.urgency(notify_rust::Urgency::Critical);
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = (icon, critical);
                let _ = n.show();
            }
        });
        tx
    });
    let _ = tx.try_send((title.to_string(), body.to_string(), icon.to_string(), critical));
}

#[cfg(target_os = "android")]
pub fn send_notification(_title: &str, _body: &str, _icon: &str, _critical: bool) {}

/// Cross-platform native file picker helpers (rfd on desktop, graceful None on Android).
pub fn pick_file_dialog(
    title: &str,
    filters: &[(&str, &[&str])],
) -> Option<std::path::PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        let mut dlg = rfd::FileDialog::new().set_title(title);
        for (name, exts) in filters {
            dlg = dlg.add_filter(*name, exts);
        }
        dlg.pick_file()
    }
    #[cfg(target_os = "android")]
    {
        let _ = (title, filters);
        None
    }
}

pub fn pick_folder_dialog(title: &str) -> Option<std::path::PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }
    #[cfg(target_os = "android")]
    {
        let _ = title;
        None
    }
}

pub fn save_file_dialog(
    title: &str,
    default_name: &str,
    filter: Option<(&str, &[&str])>,
) -> Option<std::path::PathBuf> {
    #[cfg(not(target_os = "android"))]
    {
        let mut dlg = rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(default_name);
        if let Some((name, exts)) = filter {
            dlg = dlg.add_filter(name, exts);
        }
        dlg.save_file()
    }
    #[cfg(target_os = "android")]
    {
        let _ = (title, default_name, filter);
        None
    }
}

// =========================================================================
// System Tray (Linux StatusNotifierItem via ksni; lightweight stub elsewhere)
// =========================================================================

#[cfg(target_os = "linux")]
mod tray_impl {
    use ksni::TrayService;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone)]
    struct TrayStatus {
        title: String,
        subtitle: String,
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
            let changed = if let Ok(mut st) = self.status.lock() {
                if st.title != title || st.subtitle != subtitle {
                    st.title = title;
                    st.subtitle = subtitle;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if changed {
                if let Some(h) = &self.handle {
                    h.update(|_| {});
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod tray_impl {
    pub struct TrayHandle;

    impl TrayHandle {
        pub fn spawn() -> Self {
            Self
        }

        pub fn update(&self, _title: String, _subtitle: String) {}
    }
}

pub use tray_impl::TrayHandle;

/// Returns `true` if the active desktop environment / OS locale uses 24-hour time,
/// or `false` if it uses 12-hour (AM/PM) time. Cached once per process.
pub fn uses_24h_clock() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(detect_system_24h_clock)
}

fn detect_system_24h_clock() -> bool {
    #[cfg(target_os = "linux")]
    {
        detect_linux_24h_clock()
    }
    #[cfg(target_os = "windows")]
    {
        detect_windows_24h_clock()
    }
    #[cfg(target_os = "macos")]
    {
        detect_macos_24h_clock()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        true
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn parse_posix_t_fmt_is_24h(t_fmt: &str) -> Option<bool> {
    let trimmed = t_fmt.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    // 12-hour specifiers: %r (locale 12h), %I / %l (12h hour), %p / %P (AM/PM)
    if trimmed.contains("%r")
        || trimmed.contains("%I")
        || trimmed.contains("%l")
        || trimmed.contains("%p")
        || trimmed.contains("%P")
    {
        return Some(false);
    }
    // 24-hour specifiers: %H / %k (24h hour), %R (HH:MM), %T (HH:MM:SS)
    if trimmed.contains("%H")
        || trimmed.contains("%k")
        || trimmed.contains("%R")
        || trimmed.contains("%T")
    {
        return Some(true);
    }
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn detect_posix_locale_24h() -> Option<bool> {
    if let Ok(out) = std::process::Command::new("locale")
        .args(["-k", "LC_TIME"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(val) = line.trim().strip_prefix("t_fmt=") {
                    if let Some(is_24) = parse_posix_t_fmt_is_24h(val) {
                        return Some(is_24);
                    }
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn detect_linux_24h_clock() -> bool {
    // 1. KDE Plasma digital clock explicit override (0 = 12h, 1 = locale default, 2 = 24h)
    if let Some(config_dir) = dirs::config_dir() {
        if let Ok(content) =
            std::fs::read_to_string(config_dir.join("plasma-org.kde.plasma.desktop-appletsrc"))
        {
            for raw in content.lines() {
                let line = raw.trim();
                if let Some(val) = line.strip_prefix("use24hFormat=") {
                    match val.trim() {
                        "0" => return false,
                        "2" => return true,
                        _ => {}
                    }
                }
            }
        }
    }

    // 2. GNOME / GTK clock-format setting
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "clock-format"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
            if s.contains("12h") {
                return false;
            } else if s.contains("24h") {
                return true;
            }
        }
    }

    // 3. POSIX LC_TIME locale (works on KDE Plasma, Sway, Hyprland, XFCE, etc.)
    if let Some(is_24) = detect_posix_locale_24h() {
        return is_24;
    }

    // 4. Env fallback
    let loc = std::env::var("LC_TIME")
        .or_else(|_| std::env::var("LC_ALL"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default();
    let lower = loc.to_lowercase();
    !(lower.starts_with("en_us")
        || lower.starts_with("en_in")
        || lower.starts_with("en_ph")
        || lower.starts_with("en_au")
        || lower.starts_with("en_ca"))
}

#[cfg(target_os = "windows")]
fn detect_windows_24h_clock() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Control Panel\International",
            "/v",
            "sShortTime",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            for line in s.lines() {
                if line.contains("sShortTime") {
                    if let Some(fmt) = line.split_whitespace().last() {
                        if fmt.contains('H') {
                            return true;
                        }
                        if fmt.contains('h') || fmt.contains("tt") {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}

#[cfg(target_os = "macos")]
fn detect_macos_24h_clock() -> bool {
    if let Ok(out) = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleICUForce24HourTime"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s == "1" {
                return true;
            } else if s == "0" {
                return false;
            }
        }
    }
    if let Ok(out) = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleICUForce12HourTime"])
        .output()
    {
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "1" {
            return false;
        }
    }
    detect_posix_locale_24h().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_posix_time_formats() {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(parse_posix_t_fmt_is_24h("\"%r\""), Some(false));
            assert_eq!(parse_posix_t_fmt_is_24h("\"%I:%M:%S %p\""), Some(false));
            assert_eq!(parse_posix_t_fmt_is_24h("\"%H:%M:%S\""), Some(true));
            assert_eq!(parse_posix_t_fmt_is_24h("\"%T\""), Some(true));
        }
        let s12 = crate::state::format_eta_with_clock(600.0, false);
        assert!(s12.ends_with("AM") || s12.ends_with("PM"));
        let s24 = crate::state::format_eta_with_clock(600.0, true);
        assert_eq!(s24.len(), 5);
        assert!(s24.contains(':'));
    }
}
