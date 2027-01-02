//! Slint application controller bridging Moonraker WebSocket/REST, Happy Hare v4 MMU,
//! MJPEG camera, First-Boot Setup, and KDE Plasma 6 theme/tray/notifications.

use crate::camera::{
    crop_optical_loupe, save_native_snapshot, spawn_camera_stream, CameraStatus, CameraTransform,
    FullResFrame,
};
use crate::toolpath::{
    compute_footprint_mesh_xray, parse_gcode_window, parse_local_gcode_preflight,
    render_nozzle_scope, ToolpathSegment,
};
use crate::chart::render_thermal_chart;
use crate::config::{AppConfig, ColorScheme, PrinterProfile, ThemePreference};
use crate::heightmap::{
    compute_mesh_delta, hit_test_exclude_object, map_2d_uv_to_bed_xy, render_colorbar,
    render_exclude_map, render_heightmap_interactive, HeightmapOptions, HeightmapView,
};
use crate::platform::{detect_system_theme, send_notification, SystemThemeInfo, TrayHandle};
use crate::moonraker::{probe_profile_status, spawn_worker, MoonrakerCommand, MoonrakerEvent};
use crate::state::{
    format_bytes, format_duration, format_eta, is_temp_spam_line, CanbusStat, ConnectionState,
    ConsoleKind, ExcludeObjectEntry, ExtraFan, ExtraSensor, FilamentSensor, MmuGate, MmuState,
    OutputPin, PrinterState, ScrewTiltEntry, SlicerToolInfo,
};
use chrono::{Local, TimeZone};
use serde_json::Value;
use slint::{Color, ComponentHandle, Image, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

slint::include_modules!();

#[derive(Debug, Clone)]
enum ConfirmAction {
    EmergencyStop,
    FirmwareRestart,
    CancelPrint,
    DeleteFile(String),
    ExcludeObject(String),
    RemoveMesh(String),
    DiscardConfigAndOpen(String),
    DiscardConfigAndSwitchProfile(String),
    DeleteConfigFile(String),
    RestoreBackupAsPrinterCfg(String),
    RunMacro(String),
    SaveConfig,
    PowerOffHot(String),
    HostReboot,
    HostShutdown,
}

struct Controller {
    config: AppConfig,
    kde_theme: SystemThemeInfo,
    tray: TrayHandle,
    state: PrinterState,
    url_override: Option<String>,
    active_base_url: String,
    cmd_tx: mpsc::UnboundedSender<MoonrakerCommand>,
    evt_rx: mpsc::UnboundedReceiver<MoonrakerEvent>,
    cam_task: Option<tokio::task::JoinHandle<()>>,
    cam_status: CameraStatus,
    cam_live: bool,
    last_cam_rgb: Arc<std::sync::Mutex<Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>>>>,
    cam_capture_fullres: Arc<AtomicBool>,
    last_cam_fullres: Arc<std::sync::Mutex<Option<Arc<FullResFrame>>>>,
    scope_stage_active: bool,
    scope_trail: VecDeque<(f32, f32, f32)>,
    scope_segments: Vec<ToolpathSegment>,
    scope_last_fetch_byte: u64,
    scope_last_filename: String,
    preflight_local_path: Option<std::path::PathBuf>,
    pending_watch_dir: Arc<std::sync::Mutex<Option<String>>>,
    pending_local_preflight: Arc<std::sync::Mutex<Option<std::path::PathBuf>>>,
    slicer_watch_known: std::collections::HashMap<std::path::PathBuf, std::time::SystemTime>,
    z_pending_delta: f32,
    z_pending_ticks: u8,
    soak_samples: VecDeque<(std::time::Instant, f32, f32)>,
    soak_notify_armed: bool,
    soak_notified: bool,
    editing_profile_id: Option<String>,
    files_search: String,
    files_sort_mode: i32,
    config_search: String,
    config_hide_backups: bool,
    config_expanded_dirs: std::collections::HashSet<String>,
    config_selected_dir: String,
    config_active_path: String,
    config_loading_path: Option<String>,
    config_saving_path: Option<String>,
    config_open_after_save: Option<String>,
    config_is_image: bool,
    config_active_bytes: Option<Vec<u8>>,
    config_original_content: String,
    config_line_count: usize,
    config_dirty: bool,
    config_nav_stack: Vec<String>,
    config_find_query: String,
    config_find_matches: Vec<usize>,
    config_find_idx: usize,
    config_pending_find_section: Option<String>,
    macro_search: String,
    console_history: Vec<String>,
    console_hist_idx: Option<usize>,
    console_filter: String,
    hide_temp_spam: bool,
    exclude_hovered_name: Option<String>,
    preflight_filename: String,
    preflight_extr_temp: Option<f32>,
    preflight_bed_temp: Option<f32>,
    macro_modal_name: String,
    macro_modal_params: Vec<(String, String)>,
    mesh_delta_baseline: Option<String>,
    pending_open_latest_shaketune: bool,
    history_filter_mode: i32,
    history_search: String,
    last_gcode_store_ts: f64,
    gcode_store_hydrated: bool,
    ttg_draft: Vec<i32>,
    mmu_pending_cmds: std::collections::VecDeque<(String, String)>, // (raw_cmd, display_label)
    mmu_feedback_text: String,
    mmu_feedback_kind: i32,
    probe_cal_active_action: Option<(String, String)>, // (action_id, sent_gcode)
    probe_cal_busy: bool,
    probe_cal_status: String,
    probe_cal_kind: i32,
    probe_drift_active: bool,
    probe_drive_done: bool,
    pending_modal: Option<ConfirmAction>,
    toast_ttl: u8,
    sample_counter: u8,
    ui_dirty: bool,
    chart_dirty: bool,
    mesh_dirty: bool,
    exclude_dirty: bool,
    thumb_dirty: bool,
    hm_opts: HeightmapOptions,
    colorbar_dark: Option<bool>,
}

impl Controller {
    fn compute_base_url(&self) -> String {
        if let Some(u) = &self.url_override {
            return AppConfig::normalize_url(u);
        }
        AppConfig::normalize_url(&self.config.active_profile().url)
    }

    fn is_dark(&self) -> bool {
        match self.config.theme {
            ThemePreference::FollowKde => self.kde_theme.is_dark,
            ThemePreference::Dark => true,
            ThemePreference::Light => false,
        }
    }

    fn apply_theme(&self, win: &AppWindow) {
        let dark = self.is_dark();
        let theme = win.global::<Theme>();
        theme.set_dark_mode(dark);
        theme.set_scheme(self.config.color_scheme.to_index());
        let [r, g, b] = self
            .config
            .color_scheme
            .accent_rgb(self.kde_theme.accent_rgb, dark);
        theme.set_accent(Color::from_rgb_u8(r, g, b));
    }

    fn render_heightmap_now(&mut self, win: &AppWindow) {
        if self.state.bed_mesh.matrix.is_empty() {
            return;
        }
        self.hm_opts.dark_mode = self.is_dark();
        self.hm_opts.bed_x = self.config.bed_size_x;
        self.hm_opts.bed_y = self.config.bed_size_y;
        let ha = self.state.homed_axes.to_lowercase();
        self.hm_opts.toolhead_xy = if ha.contains('x') && ha.contains('y') {
            Some([self.state.pos_x, self.state.pos_y])
        } else {
            None
        };
        let delta_mesh = self.mesh_delta_baseline.as_deref().and_then(|base| {
            compute_mesh_delta(
                &self.state.bed_mesh,
                base,
                self.config.bed_size_x,
                self.config.bed_size_y,
            )
            .ok()
        });
        let target_mesh = delta_mesh.as_ref().unwrap_or(&self.state.bed_mesh);
        if let Some(dm) = &delta_mesh {
            win.set_mesh_min(format!("{:+.3}", dm.min_z).into());
            win.set_mesh_max(format!("{:+.3}", dm.max_z).into());
            win.set_mesh_variance(format!("{:.3} mm", dm.variance).into());
            win.set_mesh_mean_str(format!("Δ {:+.3} mm", dm.mean_z).into());
            win.set_mesh_stddev_str(format!("σ {:.3} mm", dm.std_dev).into());
        }
        let (img, hover, labels) = render_heightmap_interactive(target_mesh, &self.hm_opts);
        win.set_heightmap_image(img);
        let lbl_items: Vec<AxisLabelItem> = labels
            .into_iter()
            .map(|l| AxisLabelItem {
                text: l.text.into(),
                x_frac: l.x_frac,
                y_frac: l.y_frac,
                is_title: l.is_title,
            })
            .collect();
        win.set_hm_axis_labels(ModelRc::new(VecModel::from(lbl_items)));
        if hover.active {
            win.set_mesh_hover_str(
                format!(
                    "X {:.1} mm  ·  Y {:.1} mm  ·  Z {:+.3} mm   (Δmean {:+.3} · pt [{},{}])",
                    hover.x_mm, hover.y_mm, hover.z_mm, hover.delta_mean, hover.col, hover.row
                )
                .into(),
            );
        } else {
            win.set_mesh_hover_str("".into());
        }
    }

    fn apply_active_profile(&mut self, win: &AppWindow) {
        self.stop_camera();
        self.state = PrinterState::default();
        self.cam_live = false;

        // Reset per-printer Config Editor & modal/draft state to prevent cross-printer overwrites
        self.config_active_path.clear();
        self.config_loading_path = None;
        self.config_saving_path = None;
        self.config_selected_dir.clear();
        self.config_expanded_dirs.clear();
        self.config_is_image = false;
        self.config_active_bytes = None;
        self.config_original_content.clear();
        self.config_line_count = 0;
        self.config_dirty = false;
        self.mesh_delta_baseline = None;
        self.pending_open_latest_shaketune = false;
        win.set_mesh_delta_baseline("".into());
        self.ttg_draft.clear();
        self.last_gcode_store_ts = 0.0;
        self.gcode_store_hydrated = false;
        self.mmu_pending_cmds.clear();
        self.mmu_feedback_text.clear();
        self.mmu_feedback_kind = 0;
        self.probe_cal_active_action = None;
        self.probe_cal_busy = false;
        self.probe_cal_status.clear();
        self.probe_cal_kind = 0;
        self.probe_drift_active = false;
        self.probe_drive_done = false;
        self.pending_modal = None;
        self.z_pending_delta = 0.0;
        self.z_pending_ticks = 0;
        self.scope_segments.clear();
        self.scope_trail.clear();
        self.scope_last_filename.clear();
        self.scope_last_fetch_byte = 0;
        self.soak_samples.clear();
        self.soak_notified = false;
        self.preflight_local_path = None;
        self.config_pending_find_section = None;
        if let Ok(mut g) = self.last_cam_rgb.lock() {
            *g = None;
        }
        if let Ok(mut g) = self.last_cam_fullres.lock() {
            *g = None;
        }

        win.set_modal_visible(false);
        win.set_gate_editor_visible(false);
        win.set_z_micrometer_visible(false);
        win.set_z_pending_delta(0.0);
        win.set_z_pending_str("".into());
        win.set_cam_has_ref(false);
        win.set_cam_ref_image(Image::default());
        win.set_cam_wiper_mode(0);
        win.set_has_nozzle_scope(false);
        win.set_nozzle_scope_image(Image::default());
        win.set_soak_visible(false);
        win.set_preflight_visible(false);
        win.set_preflight_is_local(false);
        win.set_preflight_has_mesh_xray(false);
        win.set_preflight_mesh_xray_summary("".into());
        win.set_config_active_path("".into());
        win.set_config_is_image(false);
        win.set_config_preview_image(Image::default());
        win.set_config_editor_text("".into());
        win.set_config_line_numbers("".into());
        win.set_config_highlighted_lines(ModelRc::new(VecModel::from(Vec::new())));
        win.set_config_files(ModelRc::new(VecModel::from(Vec::new())));
        win.set_config_dirty(false);
        win.set_config_busy(false);
        win.set_config_edit_mode(false);
        win.set_mmu_fix_modal_visible(false);
        win.set_mesh_hover_str("".into());
        self.hm_opts.hover_uv = None;
        win.set_config_status_str("".into());
        win.set_files(ModelRc::new(VecModel::from(Vec::new())));
        win.set_cam_live(false);
        win.set_cam_image(Image::default());
        win.set_heightmap_image(Image::default());
        win.set_exclude_map_image(Image::default());
        win.set_job_thumbnail(Image::default());
        win.set_has_job_thumbnail(false);

        let prof = self.config.active_profile();
        let base_url = self.compute_base_url();
        self.active_base_url = base_url.clone();

        let _ = self.cmd_tx.send(MoonrakerCommand::Configure {
            base_url,
            api_key: prof.api_key,
            custom_webcam_url: prof.webcam_url,
        });
        self.ui_dirty = true;
        self.chart_dirty = true;
        self.mesh_dirty = true;
        self.exclude_dirty = true;
        self.thumb_dirty = true;
    }

    fn start_camera(&mut self, win: &AppWindow) {
        self.stop_camera();
        if self.state.webcam_stream_url.is_empty() {
            return;
        }
        let w_frame = win.as_weak();
        let w_status = win.as_weak();
        let ui_busy = Arc::new(AtomicBool::new(false));
        let last_rgb = Arc::clone(&self.last_cam_rgb);
        let last_fullres = Arc::clone(&self.last_cam_fullres);
        let cap_fullres = Arc::clone(&self.cam_capture_fullres);
        let transform = CameraTransform {
            flip_h: self.state.webcam_flip_h,
            flip_v: self.state.webcam_flip_v,
            rotation: self.state.webcam_rotation,
        };
        let handle = spawn_camera_stream(
            self.state.webcam_stream_url.clone(),
            self.state.webcam_snapshot_url.clone(),
            transform,
            cap_fullres,
            move |buf, full, fps, mode| {
                if let Ok(mut guard) = last_rgb.try_lock() {
                    *guard = Some(buf.clone());
                }
                if let Some(fr) = full {
                    if let Ok(mut guard) = last_fullres.try_lock() {
                        *guard = Some(fr);
                    }
                }
                // Drop frame if UI thread hasn't consumed the previous one yet
                if ui_busy.swap(true, Ordering::AcqRel) {
                    return;
                }
                let w = w_frame.clone();
                let busy = Arc::clone(&ui_busy);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        win.set_cam_image(Image::from_rgb8(buf));
                        if !win.get_cam_live() {
                            win.set_cam_live(true);
                        }
                        if fps > 0 {
                            win.set_cam_fps_str(format!("{mode} · {fps} FPS").into());
                        } else {
                            win.set_cam_fps_str(mode.into());
                        }
                    }
                    busy.store(false, Ordering::Release);
                });
            },
            move |st| {
                let w = w_status.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        match st {
                            CameraStatus::Connecting => {
                                win.set_cam_live(false);
                                win.set_cam_status("Connecting to camera…".into());
                            }
                            CameraStatus::Streaming => {
                                win.set_cam_live(true);
                                win.set_cam_status("Live".into());
                            }
                            CameraStatus::Error(e) => {
                                win.set_cam_live(false);
                                win.set_cam_status(e.into());
                            }
                            CameraStatus::Idle => {
                                win.set_cam_live(false);
                                win.set_cam_status("Camera idle".into());
                            }
                        }
                    }
                });
            },
        );
        self.cam_task = Some(handle);
        self.cam_status = CameraStatus::Connecting;
        self.cam_live = false;
    }

    fn stop_camera(&mut self) {
        if let Some(h) = self.cam_task.take() {
            h.abort();
        }
        if let Ok(mut g) = self.last_cam_fullres.lock() {
            *g = None;
        }
        self.cam_status = CameraStatus::Idle;
    }

    fn toast(&mut self, win: &AppWindow, msg: impl Into<String>) {
        win.set_toast_text(SharedString::from(msg.into()));
        self.toast_ttl = 30;
    }

    /// Re-tokenizes the active config buffer with `[include ...]` link resolution,
    /// `[section]` jump list, and in-file Find match highlighting.
    fn rebuild_config_highlights(&mut self, win: &AppWindow, text: &str) {
        let q = self.config_find_query.trim().to_lowercase();
        let mut matches = Vec::new();
        if !q.is_empty() {
            for (idx, line) in text.split('\n').enumerate() {
                if line.to_lowercase().contains(&q) {
                    matches.push(idx);
                }
            }
        }
        self.config_find_matches = matches;
        if self.config_find_idx >= self.config_find_matches.len() {
            self.config_find_idx = 0;
        }
        let active_line = self
            .config_find_matches
            .get(self.config_find_idx)
            .copied();

        let existing_paths: Vec<&str> = self
            .state
            .config_files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        let (highlighted, sections) = tokenize_klipper_config(
            text,
            &self.config_active_path,
            &existing_paths,
            &q,
            active_line,
        );
        win.set_config_highlighted_lines(ModelRc::new(VecModel::from(highlighted)));
        win.set_config_sections(ModelRc::new(VecModel::from(sections)));
        win.set_config_find_has_matches(!self.config_find_matches.is_empty());
        let cnt_str = if q.is_empty() {
            String::new()
        } else if self.config_find_matches.is_empty() {
            "0/0".to_string()
        } else {
            format!(
                "{}/{}",
                self.config_find_idx + 1,
                self.config_find_matches.len()
            )
        };
        win.set_config_find_count_str(cnt_str.into());
        win.set_config_can_go_back(!self.config_nav_stack.is_empty());
        win.set_config_can_delete(
            !self.config_active_path.is_empty() && !is_protected_config(&self.config_active_path),
        );
        win.set_config_is_backup(is_klipper_backup(&self.config_active_path));
    }

    fn jump_config_to_line(&self, win: &AppWindow, line_idx: usize) {
        win.set_config_scroll_line(line_idx as i32);
        win.set_config_scroll_seq(win.get_config_scroll_seq().wrapping_add(1));
    }

    fn open_preflight_modal(&mut self, win: &AppWindow, filename: String, retries: u8) {
        self.preflight_filename = filename.clone();
        self.preflight_local_path = None;
        self.preflight_extr_temp = None;
        self.preflight_bed_temp = None;
        win.set_preflight_filename(filename.clone().into());
        win.set_preflight_loading(true);
        win.set_preflight_is_local(false);
        win.set_preflight_has_thumb(false);
        win.set_preflight_thumb(Image::default());
        win.set_preflight_duration("--".into());
        win.set_preflight_filament("--".into());
        win.set_preflight_material("--".into());
        win.set_preflight_nozzle("--".into());
        win.set_preflight_temps("--".into());
        win.set_preflight_has_mesh_xray(false);
        win.set_preflight_mesh_xray_summary("".into());
        win.set_preflight_warnings(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
        win.set_preflight_mmu_mismatch(false);
        win.set_preflight_can_preheat(false);
        win.set_preflight_visible(true);
        let _ = self.cmd_tx.send(MoonrakerCommand::FetchPreflightMetadata {
            filename,
            retries,
        });
    }

    fn open_local_preflight(&mut self, win: &AppWindow, path: std::path::PathBuf) {
        let xray = match parse_local_gcode_preflight(&path) {
            Ok(x) => x,
            Err(e) => {
                self.toast(win, format!("Could not read local G-code: {e}"));
                return;
            }
        };
        self.preflight_filename = xray.filename.clone();
        self.preflight_local_path = Some(path);
        self.preflight_extr_temp = xray.first_layer_extr_temp.filter(|&t| t > 1.0);
        self.preflight_bed_temp = xray.first_layer_bed_temp.filter(|&t| t > 1.0);
        win.set_preflight_filename(xray.filename.clone().into());
        win.set_preflight_loading(false);
        win.set_preflight_is_local(true);
        win.set_preflight_has_thumb(false);
        win.set_preflight_thumb(Image::default());
        win.set_preflight_duration(
            xray.estimated_time
                .filter(|&s| s > 1.0)
                .map(format_duration)
                .unwrap_or_else(|| "--".into())
                .into(),
        );
        let fil_str = match (xray.filament_total_mm, xray.filament_weight_g) {
            (Some(mm), Some(g)) if mm > 1.0 && g > 0.1 => format!("{:.1} m · {:.0} g", mm / 1000.0, g),
            (Some(mm), _) if mm > 1.0 => format!("{:.1} m", mm / 1000.0),
            (_, Some(g)) if g > 0.1 => format!("{:.0} g", g),
            _ => "--".into(),
        };
        win.set_preflight_filament(fil_str.into());
        win.set_preflight_material(
            if xray.filament_type.is_empty() { "--" } else { &xray.filament_type }.into(),
        );
        win.set_preflight_nozzle(
            xray.nozzle_diameter
                .filter(|&d| d > 0.05)
                .map(|d| format!("{d:.2} mm"))
                .unwrap_or_else(|| "--".into())
                .into(),
        );
        let temps_str = match (xray.first_layer_extr_temp, xray.first_layer_bed_temp) {
            (Some(e), Some(b)) => format!("Ext {e:.0}°C · Bed {b:.0}°C"),
            (Some(e), None) => format!("Ext {e:.0}°C"),
            (None, Some(b)) => format!("Bed {b:.0}°C"),
            (None, None) => "--".into(),
        };
        win.set_preflight_temps(temps_str.into());
        win.set_preflight_can_preheat(
            self.preflight_extr_temp.is_some() || self.preflight_bed_temp.is_some(),
        );

        let meta_for_checks = crate::state::PreflightMetadata {
            filename: xray.filename.clone(),
            filament_type: xray.filament_type.clone(),
            nozzle_diameter: xray.nozzle_diameter,
            first_layer_extr_temp: xray.first_layer_extr_temp,
            first_layer_bed_temp: xray.first_layer_bed_temp,
            ..Default::default()
        };
        let (warns, mmu_mis) = evaluate_preflight_warnings(&self.state, &meta_for_checks);
        win.set_preflight_warnings(ModelRc::new(VecModel::from(
            warns.into_iter().map(SharedString::from).collect::<Vec<_>>(),
        )));
        win.set_preflight_mmu_mismatch(mmu_mis);

        if let Some(mx) = compute_footprint_mesh_xray(
            &xray.layer0_footprint,
            &self.state.bed_mesh,
            self.is_dark(),
        ) {
            win.set_preflight_has_mesh_xray(true);
            win.set_preflight_mesh_xray_image(mx.image);
            win.set_preflight_mesh_xray_summary(mx.summary.into());
        } else {
            win.set_preflight_has_mesh_xray(false);
            win.set_preflight_mesh_xray_summary("".into());
        }
        win.set_preflight_visible(true);
    }

    fn seed_slicer_watch_dir(&mut self) {
        self.slicer_watch_known.clear();
        let dir = self.config.slicer_watch_dir.trim();
        if dir.is_empty() {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("gcode"))
                    .unwrap_or(false)
                {
                    if let Ok(m) = ent.metadata().and_then(|md| md.modified()) {
                        self.slicer_watch_known.insert(p, m);
                    }
                }
            }
        }
    }

    fn poll_slicer_watch_dir(&mut self, win: &AppWindow) {
        let dir = self.config.slicer_watch_dir.trim().to_string();
        if dir.is_empty() || win.get_preflight_visible() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut newest: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
        for ent in entries.flatten() {
            let p = ent.path();
            if !p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("gcode"))
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(md) = ent.metadata() else { continue };
            if md.len() < 128 {
                continue;
            }
            let Ok(mtime) = md.modified() else { continue };
            let is_new = match self.slicer_watch_known.get(&p) {
                Some(&prev) => mtime > prev,
                None => true,
            };
            if is_new {
                self.slicer_watch_known.insert(p.clone(), mtime);
                if newest.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
                    newest = Some((p, mtime));
                }
            }
        }
        if let Some((path, _)) = newest {
            self.open_local_preflight(win, path);
        }
    }

    fn update_nozzle_scope(&mut self, win: &AppWindow) {
        if !self.scope_stage_active {
            return;
        }
        let st = &self.state;
        let area_mm2 = std::f32::consts::PI * (st.filament_diameter.max(1.0) * 0.5).powi(2);
        let flow = (st.live_extruder_velocity.max(0.0) * area_mm2).max(0.0);
        let need_push = self
            .scope_trail
            .back()
            .map(|&(lx, ly, _)| (lx - st.pos_x).hypot(ly - st.pos_y) > 0.35)
            .unwrap_or(true);
        if need_push {
            self.scope_trail.push_back((st.pos_x, st.pos_y, flow));
            while self.scope_trail.len() > 48 {
                self.scope_trail.pop_front();
            }
        }

        // Byte-windowed ~128 KB HTTP Range fetch around virtual_sdcard.file_position when printing
        if st.print_state == "printing" && !st.filename.is_empty() && st.file_position > 0 {
            let file_changed = self.scope_last_filename != st.filename;
            let moved = st.file_position.abs_diff(self.scope_last_fetch_byte);
            if file_changed || moved >= 32_768 {
                self.scope_last_filename = st.filename.clone();
                self.scope_last_fetch_byte = st.file_position;
                let start = st.file_position.saturating_sub(96 * 1024);
                let end = st.file_position.saturating_add(32 * 1024);
                let _ = self.cmd_tx.send(MoonrakerCommand::FetchGcodeRange {
                    filename: st.filename.clone(),
                    start_byte: start,
                    end_byte: end,
                });
            }
        } else if st.print_state != "printing" && !self.scope_segments.is_empty() {
            self.scope_segments.clear();
            self.scope_last_filename.clear();
            self.scope_last_fetch_byte = 0;
        }

        let bed_min = if st.has_axis_bounds {
            [st.axis_min[0], st.axis_min[1]]
        } else {
            [0.0, 0.0]
        };
        let bed_max = if st.has_axis_bounds {
            [st.axis_max[0], st.axis_max[1]]
        } else {
            [self.config.bed_size_x.max(100.0), self.config.bed_size_y.max(100.0)]
        };
        let active_col = if st.mmu.present && st.mmu.active_gate >= 0 {
            st.mmu
                .gates
                .iter()
                .find(|g| g.index == st.mmu.active_gate as usize && g.has_color)
                .map(|g| {
                    [
                        (g.color_rgb[0] * 255.0) as u8,
                        (g.color_rgb[1] * 255.0) as u8,
                        (g.color_rgb[2] * 255.0) as u8,
                    ]
                })
                .unwrap_or([56, 189, 248])
        } else {
            [56, 189, 248]
        };

        let img = render_nozzle_scope(
            &self.scope_segments,
            &self.scope_trail,
            (st.pos_x, st.pos_y),
            bed_min,
            bed_max,
            &st.exclude_object.objects,
            &st.exclude_object.excluded_objects,
            active_col,
            self.is_dark(),
            260,
            260,
        );
        win.set_nozzle_scope_image(img);
        win.set_has_nozzle_scope(true);
    }

    fn update_heat_soak_radar(&mut self, win: &AppWindow) {
        let st = &self.state;
        let is_printing = matches!(st.print_state.as_str(), "printing" | "paused");
        if !st.connection.is_connected() || is_printing || st.bed_target < 60.0 {
            self.soak_samples.clear();
            self.soak_notified = false;
            win.set_soak_visible(false);
            return;
        }
        let now = std::time::Instant::now();
        // Prefer chamber sensor if present, else bed temp for thermal equilibrium tracking
        let chamber_temp = st
            .extra_sensors
            .iter()
            .find(|s| s.name.to_lowercase().contains("chamber"))
            .map(|s| s.temperature)
            .unwrap_or(st.bed_temp);
        self.soak_samples
            .push_back((now, chamber_temp, st.bed_power.clamp(0.0, 1.0)));
        while let Some(&(t0, _, _)) = self.soak_samples.front() {
            if now.duration_since(t0).as_secs() > 180 {
                self.soak_samples.pop_front();
            } else {
                break;
            }
        }
        let status = compute_heat_soak_status(&self.soak_samples, st.bed_temp, st.bed_target);
        win.set_soak_visible(true);
        win.set_soak_label(status.label.into());
        win.set_soak_ready(status.ready);
        win.set_soak_notify_armed(self.soak_notify_armed);
        if status.ready && self.soak_notify_armed && !self.soak_notified {
            self.soak_notified = true;
            send_notification(
                "LayerOne — Thermal Equilibrium",
                &format!(
                    "Bed ({:.0}°C) & chamber stabilized — ready to print.",
                    st.bed_temp
                ),
                "dialog-information",
                false,
            );
        }
    }

    fn switch_profile_clean(&mut self, win: &AppWindow, id_s: String, force: bool) {
        if self.config.active_profile_id == id_s {
            return;
        }
        if !force && self.config_dirty {
            self.pending_modal = Some(ConfirmAction::DiscardConfigAndSwitchProfile(id_s));
            win.set_modal_title("Unsaved Config Changes".into());
            win.set_modal_body(
                "Discard unsaved edits in the Config Editor and switch to the selected printer?"
                    .into(),
            );
            win.set_modal_confirm_label("Discard & Switch".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
            return;
        }
        // Dismiss all open modals/overlays and clear stale per-printer UI state
        self.pending_modal = None;
        self.config_dirty = false;
        self.exclude_hovered_name = None;
        self.preflight_filename.clear();
        self.macro_modal_name.clear();
        self.macro_modal_params.clear();
        self.mmu_pending_cmds.clear();
        win.set_modal_visible(false);
        win.set_preflight_visible(false);
        win.set_macro_modal_visible(false);
        win.set_exclude_modal_visible(false);
        win.set_gate_editor_visible(false);
        win.set_mmu_fix_modal_visible(false);
        win.set_profile_popover_visible(false);
        win.set_cam_fullscreen(false);
        win.set_config_dirty(false);
        win.set_console_input("".into());
        win.set_console_suggestions(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
        win.set_console_help_hint("".into());
        self.url_override = None;
        self.config.active_profile_id = id_s;
        self.config.save();
        self.sync_profiles_ui(win);
        self.apply_active_profile(win);
    }

    fn sync_profiles_ui(&self, win: &AppWindow) {
        let items: Vec<ProfileItem> = self
            .config
            .profiles
            .iter()
            .map(|p| ProfileItem {
                id: p.id.clone().into(),
                name: p.name.clone().into(),
                url: p.url.clone().into(),
                active: p.id == self.config.active_profile_id,
            })
            .collect();
        win.set_profiles(ModelRc::new(VecModel::from(items)));
        win.set_active_profile_name(self.config.active_profile().name.into());
    }

    fn sync_files_ui(&self, win: &AppWindow) {
        let q = self.files_search.trim().to_lowercase();
        let mut filtered: Vec<&crate::state::GcodeFile> = self
            .state
            .files
            .iter()
            .filter(|f| q.is_empty() || f.path.to_lowercase().contains(&q))
            .collect();
        match self.files_sort_mode {
            1 => filtered.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            2 => filtered.sort_by(|a, b| b.size.cmp(&a.size)),
            _ => filtered.sort_by(|a, b| {
                b.modified
                    .partial_cmp(&a.modified)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }
        let items: Vec<GcodeFileItem> = filtered
            .into_iter()
            .map(|f| {
                let date_str = if f.modified > 0.0 {
                    Local
                        .timestamp_opt(f.modified as i64, 0)
                        .single()
                        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                GcodeFileItem {
                    path: f.path.clone().into(),
                    name: f.name.clone().into(),
                    size_str: format_bytes(f.size).into(),
                    date_str: date_str.into(),
                }
            })
            .collect();
        win.set_files(ModelRc::new(VecModel::from(items)));
    }

    fn sync_config_files_ui(&self, win: &AppWindow) {
        let q = self.config_search.trim().to_lowercase();
        let filtered: Vec<&crate::state::ConfigFile> = self
            .state
            .config_files
            .iter()
            .filter(|f| {
                if self.config_hide_backups && is_klipper_backup(&f.path) {
                    return false;
                }
                q.is_empty() || f.path.to_lowercase().contains(&q)
            })
            .collect();
        let items = build_config_tree(
            &filtered,
            &self.config_expanded_dirs,
            &self.config_active_path,
            !q.is_empty(),
        );
        win.set_config_files(ModelRc::new(VecModel::from(items)));
    }

    fn sync_ui(&mut self, win: &AppWindow) {
        let dark = self.is_dark();
        let st = &self.state;
        let prof = self.config.active_profile();

        if st.print_state == "printing" {
            let pct = (st.effective_progress() * 100.0).round() as u32;
            win.set_window_title(format!("LayerOne — {} ({pct}%)", prof.name).into());
        } else {
            win.set_window_title(format!("LayerOne — {}", prof.name).into());
        }

        // Top bar status dot
        let dot_col = match &st.connection {
            ConnectionState::Connected => {
                if st.mmu.is_effectively_paused() {
                    Color::from_rgb_u8(244, 63, 94)
                } else if st.klippy_state == "ready" {
                    Color::from_rgb_u8(52, 211, 153)
                } else {
                    Color::from_rgb_u8(251, 191, 36)
                }
            }
            ConnectionState::Connecting => Color::from_rgb_u8(251, 191, 36),
            ConnectionState::Disconnected | ConnectionState::Error(_) => {
                Color::from_rgb_u8(244, 63, 94)
            }
        };
        win.set_status_dot_color(dot_col);
        win.set_connected(st.connection.is_connected());
        win.set_klippy_ready(st.klippy_state == "ready");
        let shutdown_cfg = if st.connection.is_connected() && st.klippy_state != "ready" {
            extract_cfg_from_klippy_message(&st.klippy_message, &st.config_files)
                .unwrap_or_default()
        } else {
            String::new()
        };
        win.set_shutdown_cfg_target(shutdown_cfg.into());
        win.set_mmu_active_gate(st.mmu.active_gate);

        // Connection & Klippy status banner (show whenever disconnected or Klipper != ready)
        let show_banner = !st.connection.is_connected() || st.klippy_state != "ready";
        win.set_show_connection_banner(show_banner);
        if show_banner {
            let msg = match &st.connection {
                ConnectionState::Connecting => {
                    format!("Connecting to Moonraker at {}…", self.active_base_url)
                }
                ConnectionState::Error(e) => {
                    let lower = e.to_lowercase();
                    let reason = if lower.contains("no route to host")
                        || lower.contains("host unreachable")
                        || lower.contains("os error 113")
                    {
                        "host unreachable"
                    } else if lower.contains("connection refused") || lower.contains("os error 111")
                    {
                        "connection refused"
                    } else if lower.contains("timed out") || lower.contains("timeout") {
                        "timed out"
                    } else if lower.contains("lookup")
                        || lower.contains("resolve")
                        || lower.contains("name or service")
                    {
                        "hostname not found"
                    } else {
                        "network error"
                    };
                    format!("Printer offline — cannot reach {} ({reason})", self.active_base_url)
                }
                ConnectionState::Disconnected => format!("Offline ({})", self.active_base_url),
                ConnectionState::Connected => {
                    if st.klippy_message.is_empty() {
                        format!("Klipper state: {}", st.klippy_state)
                    } else {
                        format!("Klipper {}: {}", st.klippy_state, st.klippy_message)
                    }
                }
            };
            let flat_msg: String = msg
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            win.set_connection_banner(flat_msg.into());
        }

        // Job strip
        let eff_prog = st.effective_progress();
        let (eff_cur_layer, eff_tot_layer) = st.effective_layers();
        let is_busy = st.print_state == "standby" && st.idle_timeout_state == "Printing";
        let title_str = if !st.filename.is_empty() {
            st.filename.as_str()
        } else if is_busy {
            "Busy — Executing Macro / Homing"
        } else if st.connection.is_connected() {
            "Idle — Ready to Print"
        } else {
            "Printer Offline"
        };
        win.set_job_title(title_str.into());
        win.set_display_message(st.display_message.clone().into());
        if self.thumb_dirty {
            if let Some(bytes) = &st.thumbnail_bytes {
                if let Ok(img) = image::load_from_memory(bytes) {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                        &rgba.into_raw(),
                        w,
                        h,
                    );
                    win.set_job_thumbnail(Image::from_rgba8(buf));
                    win.set_has_job_thumbnail(true);
                } else {
                    win.set_has_job_thumbnail(false);
                }
            } else {
                win.set_has_job_thumbnail(false);
            }
            self.thumb_dirty = false;
        }
        win.set_print_state(
            if !st.connection.is_connected() {
                "OFFLINE".into()
            } else if is_busy {
                "BUSY".into()
            } else {
                st.print_state.to_uppercase().into()
            },
        );
        let state_col = if !st.connection.is_connected() {
            Color::from_rgb_u8(248, 113, 113)
        } else if is_busy {
            Color::from_rgb_u8(251, 191, 36)
        } else {
            match st.print_state.as_str() {
                "printing" => {
                    let [r, g, b] = self
                        .config
                        .color_scheme
                        .accent_rgb(self.kde_theme.accent_rgb, dark);
                    Color::from_rgb_u8(r, g, b)
                }
                "paused" => Color::from_rgb_u8(251, 191, 36),
                "complete" => Color::from_rgb_u8(52, 211, 153),
                "error" => Color::from_rgb_u8(244, 63, 94),
                _ => Color::from_rgb_u8(139, 151, 168),
            }
        };
        win.set_state_color(state_col);
        win.set_progress(eff_prog);
        win.set_progress_pct(format!("{}%", (eff_prog * 100.0).round() as u32).into());
        win.set_layer_str(
            if eff_tot_layer > 0 {
                if eff_cur_layer > 0 {
                    format!("L {eff_cur_layer}/{eff_tot_layer}")
                } else {
                    format!("L --/{eff_tot_layer}")
                }
            } else {
                "L --".into()
            }
            .into(),
        );
        win.set_remaining_str(format_duration(st.remaining_seconds()).into());
        win.set_eta_str(format_eta(st.remaining_seconds()).into());
        win.set_filament_str(format!("{:.1}m", st.filament_used_mm / 1000.0).into());

        // Toolhead & Tuning (display gcode_position in Move-To inputs like Mainsail)
        win.set_pos_x_str(format!("{:.1}", st.gcode_pos[0]).into());
        win.set_pos_y_str(format!("{:.1}", st.gcode_pos[1]).into());
        win.set_pos_z_str(format!("{:.2}", st.gcode_pos[2]).into());
        let ha_lower = st.homed_axes.to_lowercase();
        win.set_homed_x(ha_lower.contains('x'));
        win.set_homed_y(ha_lower.contains('y'));
        win.set_homed_z(ha_lower.contains('z'));
        win.set_is_homed(!st.homed_axes.is_empty());
        win.set_steppers_enabled(st.steppers_enabled);
        win.set_can_extrude(st.can_extrude);
        let mmu_locked = st.mmu.is_effectively_locked();
        let mmu_paused_or_print_paused =
            st.print_state == "paused" || st.mmu.is_effectively_paused();
        let mmu_action_active =
            !st.mmu.action.is_empty() && !st.mmu.action.eq_ignore_ascii_case("idle");
        let mmu_busy_now = !self.mmu_pending_cmds.is_empty() || mmu_action_active;
        win.set_mmu_can_send(
            st.connection.is_connected()
                && st.klippy_state == "ready"
                && st.mmu.enabled
                && !mmu_locked
                && !mmu_busy_now
                && (mmu_paused_or_print_paused
                    || (st.print_state != "printing" && st.idle_timeout_state != "Printing")),
        );
        win.set_save_config_pending(st.save_config_pending);
        win.set_has_z_tilt(st.has_z_tilt);
        win.set_z_tilt_applied(st.z_tilt_applied);
        win.set_has_qgl(st.has_qgl);
        win.set_qgl_applied(st.qgl_applied);
        win.set_has_screws_tilt(st.has_screws_tilt);
        win.set_screws_tilt_error(st.screws_tilt_error);
        win.set_has_bed_screws(st.has_bed_screws);
        win.set_bed_screws_active(st.bed_screws_active);
        let bs_info = if st.bed_screws_active {
            if !st.bed_screws_current.is_empty() {
                format!(
                    "Current screw: {} ({}) — adjust with paper test, then Accept or Adjusted.",
                    st.bed_screws_current, st.bed_screws_state
                )
            } else {
                format!("Bed screws adjustment active ({}).", st.bed_screws_state)
            }
        } else {
            String::new()
        };
        win.set_bed_screws_info(bs_info.into());
        win.set_has_axis_twist(st.has_axis_twist);
        win.set_has_firmware_retraction(st.has_firmware_retraction);
        win.set_has_resonance_tester(st.has_resonance_tester);
        win.set_has_shaketune(st.has_shaketune);
        win.set_has_sb_leds(st.has_sb_leds);
        win.set_load_cell_calibrated(st.load_cell_calibrated);
        win.set_ext_max_temp(st.extruder_max_temp.max(200.0));
        win.set_bed_max_temp(st.bed_max_temp.max(80.0));
        win.set_cfg_max_velocity(st.cfg_max_velocity.max(st.max_velocity).max(300.0));
        win.set_cfg_max_accel(st.cfg_max_accel.max(st.max_accel).max(5000.0));
        win.set_minimum_cruise_ratio(st.minimum_cruise_ratio);
        win.set_homed_str(
            if st.homed_axes.is_empty() {
                "UNHOMED".into()
            } else {
                format!("HOMED {}", st.homed_axes.to_uppercase())
            }
            .into(),
        );
        win.set_z_offset_str(format!("{:+.3} mm", st.z_offset).into());
        win.set_z_offset_val(st.z_offset);
        win.set_z_offset_active(st.z_offset.abs() > 0.0005);
        win.set_can_reprint(
            !st.filename.is_empty()
                && matches!(st.print_state.as_str(), "complete" | "cancelled"),
        );
        win.set_fan_pct((st.fan_speed * 100.0).round());
        win.set_speed_pct((st.speed_factor * 100.0).round());
        win.set_flow_pct((st.extrude_factor * 100.0).round());

        // Live Print Motion Telemetry (Velocity, Accel, SCV, PA, Volumetric Flow)
        let vel_disp = if st.live_velocity > 0.5 {
            format!("{:.0} / {:.0}", st.live_velocity, st.max_velocity)
        } else {
            format!("{:.0}", st.max_velocity)
        };
        win.set_live_vel_str(format!("{vel_disp} mm/s").into());
        win.set_live_accel_str(format!("{:.0} mm/s²", st.max_accel).into());
        win.set_live_scv_str(format!("{:.1} mm/s", st.square_corner_velocity).into());
        win.set_live_pa_str(format!("{:.3}", st.pressure_advance).into());
        let area_mm2 = std::f32::consts::PI * (st.filament_diameter * 0.5).powi(2);
        let vol_flow = (st.live_extruder_velocity.max(0.0) * area_mm2).max(0.0);
        win.set_live_flow_str(format!("{vol_flow:.1} mm³/s").into());

        // Normalized gantry coordinates (using real Klipper axis_minimum/axis_maximum when available)
        if st.has_axis_bounds {
            let rx = (st.axis_max[0] - st.axis_min[0]).max(1.0);
            let ry = (st.axis_max[1] - st.axis_min[1]).max(1.0);
            let rz = (st.axis_max[2] - st.axis_min[2]).max(1.0);
            win.set_norm_x(((st.pos_x - st.axis_min[0]) / rx).clamp(0.0, 1.0));
            win.set_norm_y(((st.pos_y - st.axis_min[1]) / ry).clamp(0.0, 1.0));
            win.set_norm_z(((st.pos_z - st.axis_min[2]) / rz).clamp(0.0, 1.0));
        } else {
            win.set_norm_x((st.pos_x / self.config.bed_size_x.max(1.0)).clamp(0.0, 1.0));
            win.set_norm_y((st.pos_y / self.config.bed_size_y.max(1.0)).clamp(0.0, 1.0));
            win.set_norm_z((st.pos_z / 250.0).clamp(0.0, 1.0));
        }

        // Temperatures
        win.set_ext_temp(st.extruder_temp);
        win.set_ext_target(st.extruder_target);
        win.set_ext_temp_str(format!("{:.1}°", st.extruder_temp).into());
        win.set_ext_target_str(format!("/ {:.0}°C", st.extruder_target).into());
        win.set_ext_power(st.extruder_power.clamp(0.0, 1.0));
        win.set_ext_power_str(format!("{:.0}%", st.extruder_power * 100.0).into());

        win.set_bed_temp(st.bed_temp);
        win.set_bed_target(st.bed_target);
        win.set_bed_temp_str(format!("{:.1}°", st.bed_temp).into());
        win.set_bed_target_str(format!("/ {:.0}°C", st.bed_target).into());
        win.set_bed_power(st.bed_power.clamp(0.0, 1.0));
        win.set_bed_power_str(format!("{:.0}%", st.bed_power * 100.0).into());

        let extras: Vec<ExtraSensorItem> = st
            .extra_sensors
            .iter()
            .take(5)
            .map(|s| {
                let has_target = s.key.starts_with("heater_generic ")
                    || s.key.starts_with("temperature_fan ");
                let temp_str = if has_target && s.target > 0.0 {
                    format!("{:.1}° / {:.0}°", s.temperature, s.target)
                } else {
                    format!("{:.1}°", s.temperature)
                };
                ExtraSensorItem {
                    name: s.name.to_uppercase().into(),
                    temp: temp_str.into(),
                    temp_val: s.temperature,
                    has_target,
                }
            })
            .collect();
        set_model_if_changed(win.get_extra_sensors(), extras, |m| {
            win.set_extra_sensors(m)
        });

        if self.chart_dirty {
            let ext_vec: Vec<f32> = st.extruder_history.iter().copied().collect();
            let bed_vec: Vec<f32> = st.bed_history.iter().copied().collect();
            let chm_vec: Vec<f32> = if st.has_chamber_sensor {
                st.chamber_history.iter().copied().collect()
            } else {
                Vec::new()
            };
            let (img, y_max) = render_thermal_chart(
                &ext_vec,
                st.extruder_target,
                &bed_vec,
                st.bed_target,
                &chm_vec,
                st.chamber_target,
                dark,
            );
            win.set_chart_image(img);
            win.set_has_chamber_curve(st.has_chamber_sensor && chm_vec.len() >= 2);
            win.set_chart_max_str(format!("{y_max:.0}°").into());
            win.set_chart_mid_str(format!("{:.0}°", y_max * 0.5).into());
            self.chart_dirty = false;
        }

        // Console lines (last 60, optionally filtering Klipper temp-polling spam & keyword filter)
        let cfilter = self.console_filter.trim().to_lowercase();
        let lines: Vec<ConsoleLineItem> = st
            .console
            .iter()
            .filter(|l| {
                if self.hide_temp_spam && is_temp_spam_line(&l.text) {
                    return false;
                }
                if !cfilter.is_empty() && !l.text.to_lowercase().contains(&cfilter) {
                    return false;
                }
                true
            })
            .rev()
            .take(60)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|l| {
                let (has_custom, custom_col) = match l.custom_rgb {
                    Some([r, g, b]) => (
                        true,
                        legible_color([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0], dark),
                    ),
                    None => (false, Color::from_rgb_u8(255, 255, 255)),
                };
                ConsoleLineItem {
                    time: l.time.clone().into(),
                    text: l.text.clone().into(),
                    kind: match l.kind {
                        ConsoleKind::Recv => 0,
                        ConsoleKind::Send => 1,
                        ConsoleKind::Info => 2,
                        ConsoleKind::Error => 3,
                        ConsoleKind::Warning => 4,
                        ConsoleKind::Accent => 5,
                    },
                    bold: l.bold,
                    has_custom_color: has_custom,
                    custom_color: custom_col,
                }
            })
            .collect();
        let prev_console = win.get_console_lines();
        let console_changed = prev_console.row_count() != lines.len()
            || lines
                .last()
                .zip(prev_console.row_data(prev_console.row_count().saturating_sub(1)))
                .map(|(a, b)| a != &b)
                .unwrap_or(false);
        set_model_if_changed(prev_console, lines, |m| {
            win.set_console_lines(m)
        });
        if console_changed {
            win.set_console_scroll_seq(win.get_console_scroll_seq().wrapping_add(1));
        }

        // Camera name (live/status/image are pushed directly by the camera stream callback)
        win.set_webcam_name(st.webcam_name.to_uppercase().into());

        // Happy Hare v4 MMU
        let mmu = &st.mmu;
        win.set_mmu_present(mmu.present);
        if st.connection.is_connected()
            && st.klippy_state == "ready"
            && st.extruder_temp > 0.0
            && !mmu.present
            && win.get_active_page() == 1
        {
            win.set_active_page(0);
        }
        let mmu_locked = mmu.is_effectively_locked();
        let mmu_paused = mmu.is_effectively_paused();
        let mmu_action_active = !mmu.action.is_empty() && !mmu.action.eq_ignore_ascii_case("idle");
        let mmu_busy = !self.mmu_pending_cmds.is_empty() || mmu_action_active;
        let mmu_activity_str = if mmu.action.eq_ignore_ascii_case("heating") {
            format!(
                "Heating ({:.1}° / {:.0}°C)…",
                st.extruder_temp, st.extruder_target
            )
        } else if mmu_action_active {
            format!("{} · {}…", mmu.action, mmu.filament_pos_label())
        } else if let Some((_, lbl)) = self.mmu_pending_cmds.front() {
            lbl.clone()
        } else {
            String::new()
        };
        win.set_mmu_paused(mmu_paused);
        win.set_mmu_locked(mmu_locked);
        win.set_mmu_loaded(mmu.filament.eq_ignore_ascii_case("loaded"));
        win.set_mmu_sync_drive(mmu.sync_drive);
        win.set_mmu_busy(mmu_busy);
        win.set_mmu_activity_str(mmu_activity_str.into());
        win.set_mmu_pause_reason(mmu.reason_for_pause.clone().into());
        win.set_mmu_pause_hint(mmu.pause_hint.clone().into());

        // Live pause heater-off & idle-timeout countdowns (from Klipper eventtime)
        let now_et = match (st.klippy_eventtime, st.klippy_eventtime_at) {
            (Some(et), Some(at)) => Some(et + at.elapsed().as_secs_f64()),
            _ => None,
        };
        let mut cd_parts: Vec<String> = Vec::new();
        if mmu_paused {
            if let (Some(now), Some(off)) = (now_et, mmu.hotend_off_time) {
                let rem = off - now;
                if rem > 1.0 {
                    cd_parts.push(format!("Heater off in {}", format_duration(rem)));
                }
            }
            if let (Some(now), Some(idle)) = (now_et, mmu.idle_timeout_time) {
                let rem = idle - now;
                if rem > 1.0 {
                    cd_parts.push(format!("Idle timeout in {}", format_duration(rem)));
                }
            }
        }
        win.set_mmu_pause_countdown(cd_parts.join("  ·  ").into());

        win.set_mmu_feedback_str(self.mmu_feedback_text.clone().into());
        win.set_mmu_feedback_kind(self.mmu_feedback_kind);
        if !win.get_mmu_fix_modal_visible() && mmu.active_gate >= 0 {
            win.set_mmu_fix_gate(mmu.active_gate);
        }

        // Interactive Klipper action:prompt_* dialog
        win.set_prompt_visible(st.action_prompt.visible);
        win.set_prompt_title(st.action_prompt.title.clone().into());
        win.set_prompt_body(st.action_prompt.texts.join("\n").into());
        let p_btns: Vec<ActionPromptBtn> = st
            .action_prompt
            .buttons
            .iter()
            .map(|b| ActionPromptBtn {
                label: b.label.clone().into(),
                gcode: b.gcode.clone().into(),
                color: b.color.clone().into(),
            })
            .collect();
        set_model_if_changed(win.get_prompt_buttons(), p_btns, |m| {
            win.set_prompt_buttons(m)
        });
        let pf_btns: Vec<ActionPromptBtn> = st
            .action_prompt
            .footer_buttons
            .iter()
            .map(|b| ActionPromptBtn {
                label: b.label.clone().into(),
                gcode: b.gcode.clone().into(),
                color: b.color.clone().into(),
            })
            .collect();
        set_model_if_changed(win.get_prompt_footer_buttons(), pf_btns, |m| {
            win.set_prompt_footer_buttons(m)
        });
        win.set_mmu_has_blobifier(mmu.has_blobifier);
        win.set_mmu_has_cutter(mmu.has_cutter);
        win.set_mmu_has_bypass(mmu.has_bypass);
        win.set_mmu_bypass_active(mmu.active_gate == -2 || mmu.active_tool == -2);
        let unit_base = if mmu.current_unit.is_empty() {
            "Happy Hare v4 MMU".to_string()
        } else {
            mmu.current_unit.clone()
        };
        let unit_label = if mmu.happy_hare_version.is_empty() {
            unit_base
        } else {
            format!("{unit_base} · v{}", mmu.happy_hare_version)
        };
        win.set_mmu_unit_name(unit_label.into());
        let tool_badge = if mmu.active_tool >= 0 {
            if mmu.active_gate >= 0 && mmu.active_gate != mmu.active_tool {
                format!("T{} · G{}", mmu.active_tool, mmu.active_gate)
            } else {
                format!("T{}", mmu.active_tool)
            }
        } else if mmu.active_gate == -2 {
            "BYPASS".into()
        } else {
            "NONE".into()
        };
        win.set_mmu_tool_badge(tool_badge.into());
        let rgb = mmu.active_gate_color();
        let raw_col = Color::from_rgb_u8(
            (rgb[0] * 255.0) as u8,
            (rgb[1] * 255.0) as u8,
            (rgb[2] * 255.0) as u8,
        );
        let leg_col = legible_color(rgb, dark);
        win.set_mmu_swatch_color(raw_col);
        win.set_mmu_active_color(leg_col);
        win.set_mmu_status_sub(format!("{} · {}", mmu.action, mmu.filament_pos_label()).into());
        let mut enc_parts = vec![
            format!("Pos: {:.1} mm", mmu.effective_position_mm()),
            if let Some(tot) = mmu.slicer_total_toolchanges {
                format!("Swaps: {} / {tot}", mmu.num_toolchanges)
            } else {
                format!("Swaps: {}", mmu.num_toolchanges)
            },
        ];
        if !mmu.selector_grip.is_empty() {
            enc_parts.push(format!("Grip: {}", mmu.selector_grip));
        }
        if mmu.extruder_filament_remaining > 0.0 {
            enc_parts.push(format!("Extruder: {:.1} mm", mmu.extruder_filament_remaining));
        }
        if !mmu.last_toolchange.is_empty() {
            enc_parts.push(format!("Last: {}", mmu.last_toolchange));
        }
        win.set_mmu_encoder_str(enc_parts.join("  ·  ").into());
        win.set_mmu_filament_pos(mmu.filament_pos);
        win.set_mmu_bowden_progress(mmu.bowden_progress);
        win.set_mmu_endless_spool(mmu.endless_spool_enabled);

        let sensors: Vec<MmuSensorItem> = mmu
            .sensors
            .iter()
            .map(|(n, state)| MmuSensorItem {
                name: n.clone().into(),
                triggered: state.unwrap_or(false),
                enabled: state.is_some(),
            })
            .collect();
        set_model_if_changed(win.get_mmu_sensors(), sensors, |m| {
            win.set_mmu_sensors(m)
        });

        let gates: Vec<MmuGateItem> = mmu
            .gates
            .iter()
            .map(|g| {
                let tools = mmu.tools_for_gate(g.index);
                let tool_label = if tools.is_empty() {
                    "Unmapped".to_string()
                } else {
                    tools
                        .iter()
                        .map(|t| format!("T{t}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let first_tool = tools.first().map(|&t| t as i32).unwrap_or(-1);
                let (eff_has_color, eff_rgb, eff_material, eff_name, eff_temp) =
                    mmu.effective_gate_meta(g.index);
                let r_u8 = (eff_rgb[0] * 255.0).round() as u8;
                let g_u8 = (eff_rgb[1] * 255.0).round() as u8;
                let b_u8 = (eff_rgb[2] * 255.0).round() as u8;
                let gc = Color::from_rgb_u8(r_u8, g_u8, b_u8);
                let lgc = legible_color(eff_rgb, dark);
                let color_hex = if eff_has_color {
                    format!("#{r_u8:02X}{g_u8:02X}{b_u8:02X}")
                } else {
                    String::new()
                };
                let spool_label = if g.spool_id > 0 {
                    format!("Spool #{}", g.spool_id)
                } else {
                    "No Spool ID".into()
                };
                let primary_label = if tools.is_empty() {
                    format!("T{}", g.index)
                } else {
                    tool_label.clone()
                };
                MmuGateItem {
                    index: g.index as i32,
                    label: primary_label.into(),
                    material: eff_material.into(),
                    name: eff_name.into(),
                    status_label: g.status_label().into(),
                    status: g.status,
                    has_color: eff_has_color,
                    color_hex: color_hex.into(),
                    color: gc,
                    legible_color: lgc,
                    active: mmu.active_gate == g.index as i32,
                    tool_label: tool_label.into(),
                    spool_label: spool_label.into(),
                    temp: eff_temp,
                    endless_group: g.endless_spool_group,
                    first_tool,
                    espooler: mmu
                        .espooler
                        .get(g.index)
                        .cloned()
                        .unwrap_or_default()
                        .into(),
                }
            })
            .collect();
        set_model_if_changed(win.get_mmu_gates(), gates, |m| win.set_mmu_gates(m));

        // Macros (excluding Klipper rename_existing overrides + filtered by search query) & Power Devices
        let mq = self.macro_search.trim().to_lowercase();
        let macro_list: Vec<MacroItem> = st
            .macros
            .iter()
            .filter(|m| !st.rename_existing_macros.contains(&m.to_lowercase()))
            .filter(|m| mq.is_empty() || m.to_lowercase().contains(&mq))
            .map(|m| {
                let pcount = st
                    .macro_params
                    .get(&m.to_lowercase())
                    .map(|v| v.len() as i32)
                    .unwrap_or(0);
                MacroItem {
                    name: m.clone().into(),
                    param_count: pcount,
                }
            })
            .collect();
        set_model_if_changed(win.get_macros(), macro_list, |m| win.set_macros(m));

        let is_print_active = matches!(st.print_state.as_str(), "printing" | "paused");
        let pdevs: Vec<PowerDeviceItem> = st
            .power_devices
            .iter()
            .map(|d| PowerDeviceItem {
                name: d.device.clone().into(),
                on: d.status == "on",
                locked: d.locked_while_printing && is_print_active,
            })
            .collect();
        set_model_if_changed(win.get_power_devices(), pdevs, |m| win.set_power_devices(m));

        // Contextual Power On chips inside offline connection banner when Moonraker is up & Klippy is down
        let offline_pdevs: Vec<SharedString> =
            if st.connection.is_connected() && st.klippy_state != "ready" {
                st.power_devices
                    .iter()
                    .filter(|d| d.status != "on")
                    .take(3)
                    .map(|d| d.device.clone().into())
                    .collect()
            } else {
                Vec::new()
            };
        set_model_if_changed(win.get_offline_power_devices(), offline_pdevs, |m| {
            win.set_offline_power_devices(m)
        });
        win.set_webcam_count(st.webcams.len().max(1) as i32);

        // Output Pins, Extra Fans & Live Machine Limits
        let pins: Vec<OutputPinItem> = st
            .output_pins
            .iter()
            .map(|pin| OutputPinItem {
                key: pin.key.clone().into(),
                name: pin.name.clone().into(),
                value: (pin.value * 100.0).round(),
                is_pwm: pin.is_pwm,
            })
            .collect();
        set_model_if_changed(win.get_output_pins(), pins, |m| win.set_output_pins(m));

        let efans: Vec<ExtraFanItem> = st
            .extra_fans
            .iter()
            .map(|f| ExtraFanItem {
                key: f.key.clone().into(),
                name: f.name.clone().into(),
                speed: (f.speed * 100.0).round(),
                controllable: f.controllable,
            })
            .collect();
        set_model_if_changed(win.get_extra_fans(), efans, |m| win.set_extra_fans(m));

        let ctherms: Vec<ControlledThermalItem> = st
            .extra_sensors
            .iter()
            .filter_map(|s| {
                let (kind, raw_key) = if let Some(n) = s.key.strip_prefix("heater_generic ") {
                    ("heater_generic", n)
                } else if let Some(n) = s.key.strip_prefix("temperature_fan ") {
                    ("temperature_fan", n)
                } else {
                    return None;
                };
                Some(ControlledThermalItem {
                    kind: kind.into(),
                    key: raw_key.into(),
                    name: s.name.clone().into(),
                    temp_str: format!("{:.1}°C", s.temperature).into(),
                    target: s.target,
                    max_temp: s.max_temp,
                })
            })
            .collect();
        set_model_if_changed(win.get_controlled_thermals(), ctherms, |m| {
            win.set_controlled_thermals(m)
        });

        let fsens: Vec<FilamentSensorItem> = st
            .filament_sensors
            .iter()
            .map(|s| FilamentSensorItem {
                name: s.name.clone().into(),
                display_name: s.display_name.clone().into(),
                detected: s.detected,
                enabled: s.enabled,
            })
            .collect();
        set_model_if_changed(win.get_filament_sensors(), fsens, |m| win.set_filament_sensors(m));

        win.set_max_velocity(st.max_velocity);
        win.set_max_accel(st.max_accel);
        win.set_scv(st.square_corner_velocity);
        win.set_pressure_advance(st.pressure_advance);
        win.set_retract_length(st.retract_length);
        win.set_retract_speed(st.retract_speed);

        // TTG Map (keep draft synced if empty)
        let active_ttg = if self.ttg_draft.len() == st.mmu.ttg_map.len() && !self.ttg_draft.is_empty() {
            &self.ttg_draft
        } else {
            &st.mmu.ttg_map
        };
        let ttg_items: Vec<TtgMapItem> = active_ttg
            .iter()
            .enumerate()
            .map(|(tool, &gate)| {
                let rgb = if gate >= 0 {
                    let (has_col, c, _, _, _) = st.mmu.effective_gate_meta(gate as usize);
                    if has_col {
                        c
                    } else {
                        st.mmu
                            .gates
                            .get(gate as usize)
                            .map(|g| g.color_rgb)
                            .unwrap_or([0.24, 0.68, 0.91])
                    }
                } else {
                    [0.24, 0.68, 0.91]
                };
                TtgMapItem {
                    tool: tool as i32,
                    gate,
                    color: legible_color(rgb, dark),
                }
            })
            .collect();
        set_model_if_changed(win.get_mmu_ttg_map(), ttg_items, |m| win.set_mmu_ttg_map(m));

        // Bed Mesh / Heightmap & Probe Info
        win.set_probe_present(st.probe.present);
        win.set_probe_label(st.probe.label.clone().into());
        win.set_probe_kind(st.probe.kind.clone().into());
        win.set_probe_chip_name(st.probe.chip_name.clone().into());
        win.set_probe_has_temp_probe(st.probe.has_temp_probe);
        win.set_probe_temp_name(st.probe.temp_probe_name.clone().into());
        win.set_probe_supports_rapid_scan(st.probe.supports_rapid_scan);
        win.set_probe_supports_tap(st.probe.supports_tap);
        win.set_probe_tap_cmd(st.probe.tap_cmd.clone().into());
        win.set_probe_triggered(st.probe_triggered);
        win.set_probe_last_z_str(
            st.probe_last_z
                .map(|z| format!("{z:+.4} mm"))
                .unwrap_or_else(|| "--".into())
                .into(),
        );
        win.set_probe_coil_temp(st.probe_coil_temp.unwrap_or(0.0));
        win.set_probe_coil_temp_str(
            st.probe_coil_temp
                .map(|t| format!("{t:.1}°C"))
                .unwrap_or_default()
                .into(),
        );
        win.set_manual_probe_active(st.manual_probe_active);
        win.set_manual_probe_z(st.manual_probe_z);
        win.set_manual_probe_z_str(format!("{:+.3} mm", st.manual_probe_z).into());
        let bounds_str = match (st.manual_probe_lower, st.manual_probe_upper) {
            (Some(lo), Some(hi)) => format!("Bounds: [{lo:+.3}, {hi:+.3}]"),
            (Some(lo), None) => format!("Lower: {lo:+.3}"),
            (None, Some(hi)) => format!("Upper: {hi:+.3}"),
            (None, None) => String::new(),
        };
        win.set_manual_probe_bounds_str(bounds_str.into());

        // Live Probe Accuracy Sample Bars & Verdict
        let acc = &st.probe_accuracy;
        let sample_items: Vec<ProbeSampleItem> = if acc.samples.is_empty() {
            Vec::new()
        } else {
            let smin = acc.samples.iter().copied().fold(f32::INFINITY, f32::min);
            let smax = acc.samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let span = (smax - smin).max(0.002);
            let avg = acc.samples.iter().sum::<f32>() / acc.samples.len() as f32;
            acc.samples
                .iter()
                .enumerate()
                .map(|(i, &z)| {
                    let norm = ((z - smin) / span).clamp(0.12, 1.0);
                    let is_outlier = (z - avg).abs() > 0.015;
                    ProbeSampleItem {
                        idx: (i + 1).to_string().into(),
                        z_str: format!("{z:+.4}").into(),
                        norm_h: norm,
                        is_outlier,
                    }
                })
                .collect()
        };
        set_model_if_changed(win.get_accuracy_samples(), sample_items, |m| {
            win.set_accuracy_samples(m)
        });
        win.set_accuracy_has_result(acc.has_result);
        win.set_accuracy_range_str(
            if acc.has_result {
                format!("{:.4} mm", acc.range)
            } else {
                "--".into()
            }
            .into(),
        );
        win.set_accuracy_stddev_str(
            if acc.has_result {
                format!("{:.4} mm", acc.std_dev)
            } else {
                "--".into()
            }
            .into(),
        );
        win.set_accuracy_avg_str(
            if acc.has_result {
                format!("{:+.4} mm", acc.avg)
            } else {
                "--".into()
            }
            .into(),
        );
        let (verdict, tier) = if !acc.has_result {
            ("", 0)
        } else if acc.std_dev <= 0.005 {
            ("EXCELLENT", 0)
        } else if acc.std_dev <= 0.015 {
            ("GOOD", 1)
        } else {
            ("CHECK MECHANICS", 2)
        };
        win.set_accuracy_verdict(verdict.into());
        win.set_accuracy_tier(tier);

        let plog: Vec<SharedString> = st.probe_log.iter().map(|s| s.clone().into()).collect();
        set_model_if_changed(win.get_probe_log(), plog, |m| win.set_probe_log(m));
        win.set_probe_cal_busy(self.probe_cal_busy);
        let active_cal_id = self
            .probe_cal_active_action
            .as_ref()
            .map(|(id, _)| id.split(':').next().unwrap_or(id.as_str()))
            .unwrap_or("");
        win.set_probe_cal_active_id(active_cal_id.into());
        win.set_probe_cal_status(self.probe_cal_status.clone().into());
        win.set_probe_cal_kind(self.probe_cal_kind);
        win.set_probe_drift_active(self.probe_drift_active);
        win.set_probe_drive_done(self.probe_drive_done);

        // Calibration Status Strip (shows what's already calibrated vs pending)
        let mut cal_items: Vec<CalStatusItem> = Vec::new();
        let cs = &st.cal_status;
        if st.probe.kind == "eddy" || st.probe.kind == "eddy_ng" {
            cal_items.push(CalStatusItem {
                title: "DRIVE CURRENT".into(),
                value: cs
                    .eddy_drive_current
                    .map(|d| format!("Drive {d}"))
                    .unwrap_or_else(|| "Not Calibrated".into())
                    .into(),
                calibrated: cs.eddy_drive_current.is_some(),
                target_mode: 2,
                target_step: 0,
            });
            cal_items.push(CalStatusItem {
                title: "HEIGHT CURVE".into(),
                value: if cs.eddy_cal_points > 0 {
                    format!("{} pts", cs.eddy_cal_points).into()
                } else {
                    "Not Calibrated".into()
                },
                calibrated: cs.eddy_cal_points > 0,
                target_mode: 2,
                target_step: 1,
            });
            if st.probe.has_temp_probe {
                cal_items.push(CalStatusItem {
                    title: "THERMAL DRIFT".into(),
                    value: if cs.eddy_drift_curves > 0 {
                        if let Some(ct) = cs.eddy_cal_temp {
                            format!("{} curves · {:.1}°C", cs.eddy_drift_curves, ct).into()
                        } else {
                            format!("{} curves", cs.eddy_drift_curves).into()
                        }
                    } else {
                        "Not Calibrated".into()
                    },
                    calibrated: cs.eddy_drift_curves > 0,
                    target_mode: 2,
                    target_step: 2,
                });
            }
            if st.probe.supports_tap {
                cal_items.push(CalStatusItem {
                    title: "TAP CALIBRATION".into(),
                    value: cs
                        .tap_threshold
                        .map(|t| format!("Thresh {:.0}", t))
                        .unwrap_or_else(|| "Not Calibrated".into())
                        .into(),
                    calibrated: cs.tap_threshold.is_some(),
                    target_mode: 3,
                    target_step: 0,
                });
            }
        } else if st.probe.present {
            cal_items.push(CalStatusItem {
                title: "PROBE Z-OFFSET".into(),
                value: cs
                    .probe_z_offset
                    .map(|z| format!("{z:+.3} mm"))
                    .unwrap_or_else(|| "Not Calibrated".into())
                    .into(),
                calibrated: cs.probe_z_offset.is_some(),
                target_mode: 0,
                target_step: 0,
            });
            if st.probe.supports_tap {
                cal_items.push(CalStatusItem {
                    title: "TAP CALIBRATION".into(),
                    value: cs
                        .probe_z_offset
                        .map(|z| format!("{z:+.3} mm"))
                        .unwrap_or_else(|| "Ready to Run".into())
                        .into(),
                    calibrated: cs.probe_z_offset.is_some(),
                    target_mode: 3,
                    target_step: 0,
                });
            }
        }
        cal_items.push(CalStatusItem {
            title: "BED MESH".into(),
            value: if !st.bed_mesh.profiles.is_empty() {
                format!("{} profile(s)", st.bed_mesh.profiles.len()).into()
            } else {
                "No Profile".into()
            },
            calibrated: !st.bed_mesh.profiles.is_empty(),
            target_mode: -1,
            target_step: 0,
        });
        if !cs.shaper_x.is_empty() || !cs.shaper_y.is_empty() || st.has_shaketune {
            let calibrated = !cs.shaper_x.is_empty() && !cs.shaper_y.is_empty();
            cal_items.push(CalStatusItem {
                title: "INPUT SHAPER".into(),
                value: if calibrated {
                    format!("X:{} Y:{}", cs.shaper_x, cs.shaper_y).into()
                } else {
                    "Not Calibrated".into()
                },
                calibrated,
                target_mode: -1,
                target_step: 0,
            });
        }
        if st.has_skew_correction {
            let loaded = !st.skew_profile.is_empty();
            cal_items.push(CalStatusItem {
                title: "SKEW CORRECTION".into(),
                value: if loaded {
                    st.skew_profile.clone().into()
                } else {
                    "Not Loaded".into()
                },
                calibrated: loaded,
                target_mode: -1,
                target_step: 0,
            });
        }
        set_model_if_changed(win.get_cal_status_items(), cal_items, |m| {
            win.set_cal_status_items(m)
        });

        let has_mesh = !st.bed_mesh.matrix.is_empty();
        let has_interp = !st.bed_mesh.mesh_matrix.is_empty() && !st.bed_mesh.probed_matrix.is_empty();
        win.set_has_mesh(has_mesh);
        win.set_mesh_has_interpolated(has_interp);
        win.set_mesh_is_preview(st.bed_mesh.is_preview_only);
        win.set_mesh_profile(
            if st.bed_mesh.profile_name.is_empty() {
                "None".into()
            } else {
                st.bed_mesh.profile_name.clone()
            }
            .into(),
        );
        if self.mesh_delta_baseline.is_none() {
            win.set_mesh_min(format!("{:+.3}", st.bed_mesh.min_z).into());
            win.set_mesh_max(format!("{:+.3}", st.bed_mesh.max_z).into());
            win.set_mesh_variance(format!("{:.3} mm", st.bed_mesh.variance).into());
        }

        let (rating_lbl, rating_tier) = st.bed_mesh.flatness_rating();
        win.set_mesh_rating(rating_lbl.into());
        win.set_mesh_rating_tier(rating_tier as i32);

        if has_mesh {
            let (bmin, bmax) = st
                .bed_mesh
                .effective_bounds(self.config.bed_size_x, self.config.bed_size_y);
            let active_mat = if self.hm_opts.use_mesh_matrix && !st.bed_mesh.mesh_matrix.is_empty() {
                &st.bed_mesh.mesh_matrix
            } else if !self.hm_opts.use_mesh_matrix && !st.bed_mesh.probed_matrix.is_empty() {
                &st.bed_mesh.probed_matrix
            } else {
                &st.bed_mesh.matrix
            };
            let rows = active_mat.len();
            let cols = active_mat.first().map(|r| r.len()).unwrap_or(0);
            win.set_mesh_grid_info(
                format!(
                    "{cols}×{rows}  ·  [{:.0},{:.0}]→[{:.0},{:.0}] mm",
                    bmin[0], bmin[1], bmax[0], bmax[1]
                )
                .into(),
            );
            if self.mesh_delta_baseline.is_none() {
                win.set_mesh_mean_str(format!("{:+.3} mm", st.bed_mesh.mean_z).into());
                win.set_mesh_stddev_str(format!("σ {:.3} mm", st.bed_mesh.std_dev).into());
            }

            let tx = st.bed_mesh.tilt_x;
            win.set_mesh_tilt_x_str(format!("{:+.3} mm", tx).into());
            win.set_mesh_tilt_x_warn(tx.abs() > 0.08);
            win.set_mesh_tilt_x_hint(
                if tx > 0.035 {
                    "Right high"
                } else if tx < -0.035 {
                    "Left high"
                } else {
                    "Level"
                }
                .into(),
            );

            let ty = st.bed_mesh.tilt_y;
            win.set_mesh_tilt_y_str(format!("{:+.3} mm", ty).into());
            win.set_mesh_tilt_y_warn(ty.abs() > 0.08);
            win.set_mesh_tilt_y_hint(
                if ty > 0.035 {
                    "Rear high"
                } else if ty < -0.035 {
                    "Front high"
                } else {
                    "Level"
                }
                .into(),
            );

            win.set_mesh_peak_str(
                format!(
                    "▲ {:+.3} @ ({:.0},{:.0})",
                    st.bed_mesh.max_z, st.bed_mesh.max_pos[0], st.bed_mesh.max_pos[1]
                )
                .into(),
            );
            win.set_mesh_valley_str(
                format!(
                    "▼ {:+.3} @ ({:.0},{:.0})",
                    st.bed_mesh.min_z, st.bed_mesh.min_pos[0], st.bed_mesh.min_pos[1]
                )
                .into(),
            );

            let mut min_z = f32::INFINITY;
            let mut max_z = f32::NEG_INFINITY;
            let mut sum = 0.0f64;
            let mut cnt = 0usize;
            for row in active_mat {
                for &z in row {
                    if z.is_finite() {
                        min_z = min_z.min(z);
                        max_z = max_z.max(z);
                        sum += z as f64;
                        cnt += 1;
                    }
                }
            }
            if !min_z.is_finite() {
                min_z = -0.1;
                max_z = 0.1;
            }
            let active_var = (max_z - min_z).max(0.0);
            let active_mean = if cnt > 0 { (sum / cnt as f64) as f32 } else { 0.0 };
            let active_std = if cnt > 1 {
                let var_sum: f64 = active_mat
                    .iter()
                    .flat_map(|r| r.iter())
                    .filter(|z| z.is_finite())
                    .map(|&z| ((z - active_mean) as f64).powi(2))
                    .sum();
                (var_sum / cnt as f64).sqrt() as f32
            } else {
                0.0
            };
            win.set_mesh_min(format!("{:+.3}", min_z).into());
            win.set_mesh_max(format!("{:+.3}", max_z).into());
            win.set_mesh_variance(format!("{:.3} mm", active_var).into());
            win.set_mesh_mean_str(format!("{:+.3} mm", active_mean).into());
            win.set_mesh_stddev_str(format!("σ {:.3} mm", active_std).into());
            let mid_z = (min_z + max_z) * 0.5;
            win.set_mesh_scale_top(format!("{:+.3}", max_z).into());
            win.set_mesh_scale_hi_mid(format!("{:+.3}", (max_z + mid_z) * 0.5).into());
            win.set_mesh_scale_lo_mid(format!("{:+.3}", (min_z + mid_z) * 0.5).into());
            win.set_mesh_scale_bot(format!("{:+.3}", min_z).into());
        }

        let mprofs: Vec<SharedString> = st.bed_mesh.profiles.iter().map(|s| s.clone().into()).collect();
        set_model_if_changed(win.get_mesh_profiles(), mprofs, |m| win.set_mesh_profiles(m));
        if self.colorbar_dark != Some(dark) {
            win.set_heightmap_colorbar(render_colorbar(dark));
            self.colorbar_dark = Some(dark);
        }
        if self.mesh_dirty {
            if has_mesh {
                self.hm_opts.dark_mode = dark;
                self.hm_opts.bed_x = self.config.bed_size_x;
                self.hm_opts.bed_y = self.config.bed_size_y;
                let ha = st.homed_axes.to_lowercase();
                self.hm_opts.toolhead_xy = if ha.contains('x') && ha.contains('y') {
                    Some([st.pos_x, st.pos_y])
                } else {
                    None
                };
                let (img, _, labels) = render_heightmap_interactive(&st.bed_mesh, &self.hm_opts);
                win.set_heightmap_image(img);
                let lbl_items: Vec<AxisLabelItem> = labels
                    .into_iter()
                    .map(|l| AxisLabelItem {
                        text: l.text.into(),
                        x_frac: l.x_frac,
                        y_frac: l.y_frac,
                        is_title: l.is_title,
                    })
                    .collect();
                win.set_hm_axis_labels(ModelRc::new(VecModel::from(lbl_items)));
            } else {
                win.set_heightmap_image(Image::default());
                win.set_mesh_hover_str("".into());
                self.hm_opts.hover_uv = None;
            }
            self.mesh_dirty = false;
        }

        // Visual Screws Tilt + tolerance check for iterative retry loop
        let mut max_screw_mins: u32 = 0;
        let mut max_screw_str = String::new();
        let sc_items: Vec<ScrewTiltItem> = st
            .screws_tilt
            .iter()
            .map(|s| {
                let mins = parse_screw_minutes(&s.amount);
                let in_tol = s.is_base || mins <= 2;
                if !s.is_base && mins >= max_screw_mins {
                    max_screw_mins = mins;
                    max_screw_str = s.amount.clone();
                }
                ScrewTiltItem {
                    name: s.name.clone().into(),
                    is_base: s.is_base,
                    direction: s.direction.clone().into(),
                    amount: s.amount.clone().into(),
                    in_tolerance: in_tol,
                }
            })
            .collect();
        let leveled = !sc_items.is_empty() && max_screw_mins <= 2;
        let sc_summary = if sc_items.is_empty() {
            String::new()
        } else if leveled {
            "Bed level! All screws within 00:02 tolerance.".to_string()
        } else {
            format!("Adjust knobs above (max {max_screw_str}), then click Retry Calibration.")
        };
        win.set_screws_tilt_leveled(leveled);
        win.set_screws_tilt_summary(sc_summary.into());
        set_model_if_changed(win.get_screws_tilt_items(), sc_items, |m| win.set_screws_tilt_items(m));

        // Exclude Object
        let eo_items: Vec<ExcludeObjectItem> = st
            .exclude_object
            .objects
            .iter()
            .map(|o| ExcludeObjectItem {
                name: o.name.clone().into(),
                current: st.exclude_object.current_object.as_deref() == Some(o.name.as_str()),
                excluded: st.exclude_object.excluded_objects.iter().any(|e| e == &o.name),
            })
            .collect();
        set_model_if_changed(win.get_exclude_objects(), eo_items, |m| win.set_exclude_objects(m));
        if self.exclude_dirty {
            if st.exclude_object.objects.is_empty() {
                win.set_exclude_map_image(Image::default());
            } else {
                let (min_x, min_y, bx, by) = if st.has_axis_bounds {
                    (
                        st.axis_min[0],
                        st.axis_min[1],
                        (st.axis_max[0] - st.axis_min[0]).max(10.0),
                        (st.axis_max[1] - st.axis_min[1]).max(10.0),
                    )
                } else {
                    (0.0, 0.0, self.config.bed_size_x, self.config.bed_size_y)
                };
                win.set_exclude_map_image(render_exclude_map(
                    &st.exclude_object,
                    min_x,
                    min_y,
                    bx,
                    by,
                    self.exclude_hovered_name.as_deref(),
                    dark,
                ));
            }
            self.exclude_dirty = false;
        }

        let svcs: Vec<SharedString> = st
            .available_services
            .iter()
            .map(|s| s.clone().into())
            .collect();
        set_model_if_changed(win.get_available_services(), svcs, |m| win.set_available_services(m));

        // Host Telemetry, Updates & Print History
        win.set_cpu_pct(st.host_stats.cpu_usage);
        win.set_cpu_str(format!("{:.1}%", st.host_stats.cpu_usage).into());
        let mem_frac = if st.host_stats.mem_total_mb > 0 {
            st.host_stats.mem_used_mb as f32 / st.host_stats.mem_total_mb as f32
        } else {
            0.0
        };
        win.set_mem_frac(mem_frac.clamp(0.0, 1.0));
        win.set_mem_str(
            format!(
                "{} / {} MB",
                st.host_stats.mem_used_mb, st.host_stats.mem_total_mb
            )
            .into(),
        );
        win.set_host_temp_str(format!("{:.1} °C", st.host_stats.host_temp).into());

        let upd_items: Vec<UpdateItem> = st
            .updates
            .iter()
            .map(|u| UpdateItem {
                name: u.name.clone().into(),
                current: u.current_version.clone().into(),
                remote: u.remote_version.clone().into(),
                needs_update: u.needs_update,
            })
            .collect();
        set_model_if_changed(win.get_updates(), upd_items, |m| win.set_updates(m));

        let warns: Vec<SharedString> = st
            .server_warnings
            .iter()
            .map(|w| w.clone().into())
            .collect();
        set_model_if_changed(win.get_server_warnings(), warns, |m| win.set_server_warnings(m));

        let cwarns: Vec<SharedString> = st
            .config_warnings
            .iter()
            .map(|w| w.clone().into())
            .collect();
        set_model_if_changed(win.get_config_warnings(), cwarns, |m| win.set_config_warnings(m));

        let ann_items: Vec<AnnouncementItem> = st
            .announcements
            .iter()
            .map(|a| AnnouncementItem {
                entry_id: a.entry_id.clone().into(),
                title: a.title.clone().into(),
                description: a.description.clone().into(),
                url: a.url.clone().into(),
                source: a.source.clone().into(),
            })
            .collect();
        set_model_if_changed(win.get_announcements(), ann_items, |m| win.set_announcements(m));

        let first_ver = st
            .mcu_health
            .first()
            .map(|m| m.mcu_version.as_str())
            .unwrap_or("");
        let version_skew = st.mcu_health.len() > 1
            && !first_ver.is_empty()
            && st
                .mcu_health
                .iter()
                .any(|m| !m.mcu_version.is_empty() && m.mcu_version != first_ver);
        let mcu_items: Vec<McuHealthItem> = st
            .mcu_health
            .iter()
            .map(|m| {
                let rising_retr = m
                    .prev_retransmit
                    .map(|p| m.bytes_retransmit > p)
                    .unwrap_or(false);
                let tier = if m.bytes_invalid > 0 {
                    2
                } else if m.awake_pct > 50.0 || rising_retr || version_skew {
                    1
                } else {
                    0
                };
                let retr_str = if m.bytes_invalid > 0 {
                    format!("Retr: {} · Inv: {}", m.bytes_retransmit, m.bytes_invalid)
                } else {
                    format!("Retr: {}", m.bytes_retransmit)
                };
                let ver_str = if version_skew && !m.mcu_version.is_empty() {
                    format!("⚠ {}", m.mcu_version)
                } else {
                    m.mcu_version.clone()
                };
                McuHealthItem {
                    name: m.name.clone().into(),
                    version: ver_str.into(),
                    awake_str: format!("{:.1}% awake", m.awake_pct).into(),
                    retransmit_str: retr_str.into(),
                    tier,
                }
            })
            .collect();
        set_model_if_changed(win.get_mcu_health(), mcu_items, |m| win.set_mcu_health(m));

        let can_items: Vec<CanbusStatItem> = st
            .canbus_stats
            .iter()
            .map(|c| {
                let tier = match c.bus_state.to_lowercase().as_str() {
                    "active" => 0,
                    "warn" => 1,
                    _ => 2,
                };
                CanbusStatItem {
                    name: c.name.clone().into(),
                    rx_error: c.rx_error as i32,
                    tx_error: c.tx_error as i32,
                    tx_retries: c.tx_retries as i32,
                    bus_state: c.bus_state.to_uppercase().into(),
                    tier,
                }
            })
            .collect();
        set_model_if_changed(win.get_canbus_stats(), can_items, |m| win.set_canbus_stats(m));

        let jq_items: Vec<QueuedJobItem> = st
            .job_queue
            .iter()
            .map(|j| QueuedJobItem {
                job_id: j.job_id.clone().into(),
                filename: j.filename.clone().into(),
            })
            .collect();
        set_model_if_changed(win.get_job_queue(), jq_items, |m| win.set_job_queue(m));
        win.set_queue_state(st.job_queue_state.clone().into());

        win.set_total_jobs_str(st.history_totals.total_jobs.to_string().into());
        win.set_total_hours_str(format!("{:.1}h", st.history_totals.total_print_time / 3600.0).into());
        let total_m = st.history_totals.total_filament_mm / 1000.0;
        win.set_total_filament_str(format!("{total_m:.0} m").into());
        // Approx 1.75mm PLA/PETG ~2.98 g/m
        let est_kg = (total_m * 2.98) / 1000.0;
        win.set_hist_filament_kg_str(if est_kg >= 0.05 {
            format!("≈ {est_kg:.2} kg (1.75 mm)")
        } else {
            String::new()
        }
        .into());
        let (ok_cnt, cancel_cnt, err_cnt, success_str) = if st.history_jobs.is_empty() {
            (0usize, 0usize, 0usize, "--".to_string())
        } else {
            let mut ok = 0usize;
            let mut cancel = 0usize;
            let mut err = 0usize;
            for j in &st.history_jobs {
                let s = j.status.to_lowercase();
                if s == "completed" {
                    ok += 1;
                } else if s == "cancelled" || s == "canceled" {
                    cancel += 1;
                } else {
                    err += 1;
                }
            }
            let pct = ((ok as f64 / st.history_jobs.len() as f64) * 100.0).round() as u32;
            (ok, cancel, err, format!("{pct}%"))
        };
        let total_recent = st.history_jobs.len().max(1) as f32;
        win.set_success_rate_str(success_str.into());
        win.set_hist_completed_cnt(ok_cnt as i32);
        win.set_hist_cancelled_cnt(cancel_cnt as i32);
        win.set_hist_error_cnt(err_cnt as i32);
        win.set_hist_completed_frac(if st.history_jobs.is_empty() { 0.0 } else { ok_cnt as f32 / total_recent });
        win.set_hist_cancelled_frac(if st.history_jobs.is_empty() { 0.0 } else { cancel_cnt as f32 / total_recent });
        win.set_hist_error_frac(if st.history_jobs.is_empty() { 0.0 } else { err_cnt as f32 / total_recent });

        let avg_secs = if st.history_totals.total_jobs > 0 {
            st.history_totals.total_print_time / st.history_totals.total_jobs as f64
        } else if !st.history_jobs.is_empty() {
            st.history_jobs.iter().map(|j| j.print_duration).sum::<f64>() / st.history_jobs.len() as f64
        } else {
            0.0
        };
        let longest_secs = st
            .history_jobs
            .iter()
            .map(|j| j.print_duration)
            .fold(0.0f64, f64::max);
        win.set_hist_avg_time_str(if avg_secs > 1.0 { format_duration(avg_secs) } else { "--".into() }.into());
        win.set_hist_longest_str(if longest_secs > 1.0 { format_duration(longest_secs) } else { "--".into() }.into());

        // Recent 12 jobs chronological bar chart (oldest -> newest)
        let recent_slice: Vec<&crate::state::HistoryJob> = st.history_jobs.iter().take(12).rev().collect();
        let max_bar_dur = recent_slice
            .iter()
            .map(|j| j.print_duration)
            .fold(60.0f64, f64::max);
        let bars: Vec<HistoryChartBar> = recent_slice
            .iter()
            .enumerate()
            .map(|(idx, j)| {
                let s = j.status.to_lowercase();
                let status_code = if s == "completed" {
                    0
                } else if s == "cancelled" || s == "canceled" {
                    1
                } else {
                    2
                };
                let short_dur = if j.print_duration >= 3600.0 {
                    format!("{:.1}h", j.print_duration / 3600.0)
                } else {
                    format!("{}m", (j.print_duration / 60.0).round() as u64)
                };
                let lbl = if j.start_time > 0.0 {
                    Local
                        .timestamp_opt(j.start_time as i64, 0)
                        .single()
                        .map(|dt| dt.format("%m/%d").to_string())
                        .unwrap_or_else(|| format!("#{}", idx + 1))
                } else {
                    format!("#{}", idx + 1)
                };
                HistoryChartBar {
                    label: lbl.into(),
                    duration_str: short_dur.into(),
                    norm_h: (j.print_duration / max_bar_dur).clamp(0.06, 1.0) as f32,
                    status: status_code,
                }
            })
            .collect();
        set_model_if_changed(win.get_hist_bars(), bars, |m| win.set_hist_bars(m));
        let hq = self.history_search.trim().to_lowercase();
        let hmode = self.history_filter_mode;
        let hist_items: Vec<HistoryJobItem> = st
            .history_jobs
            .iter()
            .filter(|j| history_matches_filter(&j.status, &j.filename, hmode, &hq))
            .map(|j| {
                let dstr = if j.start_time > 0.0 {
                    Local
                        .timestamp_opt(j.start_time as i64, 0)
                        .single()
                        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                HistoryJobItem {
                    filename: j.filename.clone().into(),
                    status: j.status.to_uppercase().into(),
                    duration_str: format_duration(j.print_duration).into(),
                    filament_str: format!("{:.1} m", j.filament_used_mm / 1000.0).into(),
                    date_str: dstr.into(),
                }
            })
            .collect();
        set_model_if_changed(win.get_history_jobs(), hist_items, |m| win.set_history_jobs(m));

        // Tray update
        self.update_tray();
    }

    fn update_tray(&self) {
        let st = &self.state;
        if !st.connection.is_connected() {
            self.tray.update("LayerOne".into(), "Offline".into());
            return;
        }
        let pct = (st.effective_progress() * 100.0).round() as u32;
        let ext = format!("{:.0}/{:.0}°C", st.extruder_temp, st.extruder_target);
        let bed = format!("{:.0}/{:.0}°C", st.bed_temp, st.bed_target);
        let mmu_tag = if st.mmu.present && st.mmu.active_tool >= 0 {
            format!(" · T{}", st.mmu.active_tool)
        } else {
            String::new()
        };
        if st.print_state == "printing" || st.print_state == "paused" {
            self.tray.update(
                format!("LayerOne — {} ({pct}%)", st.print_state),
                format!("{} · E:{ext} · B:{bed}{mmu_tag}", st.filename),
            );
        } else {
            self.tray.update(
                format!("LayerOne — {}", st.print_state),
                format!("E:{ext} · B:{bed}{mmu_tag}"),
            );
        }
    }

    fn drain_events(&mut self, win: &AppWindow) {
        while let Ok(evt) = self.evt_rx.try_recv() {
            self.ui_dirty = true;
            match evt {
                MoonrakerEvent::ConnectionChanged(conn) => {
                    if !conn.is_connected() {
                        self.config_loading_path = None;
                        self.config_saving_path = None;
                        win.set_config_busy(false);
                        self.state.action_prompt.clear();
                        self.mmu_pending_cmds.clear();
                        self.probe_cal_active_action = None;
                        self.probe_cal_busy = false;
                        self.probe_drift_active = false;
                    }
                    self.state.connection = conn;
                }
                MoonrakerEvent::KlippyReset => {
                    self.state.reset_klippy_session();
                    self.mmu_pending_cmds.clear();
                    self.mmu_feedback_text.clear();
                    self.mmu_feedback_kind = 0;
                    self.probe_cal_active_action = None;
                    self.probe_cal_busy = false;
                    self.probe_cal_status.clear();
                    self.probe_cal_kind = 0;
                    self.probe_drift_active = false;
                    self.probe_drive_done = false;
                    self.mesh_delta_baseline = None;
                    self.pending_open_latest_shaketune = false;
                    win.set_mesh_delta_baseline("".into());
                    self.ttg_draft.clear();
                    self.thumb_dirty = true;
                    self.mesh_dirty = true;
                    self.exclude_dirty = true;
                }
                MoonrakerEvent::KlippyInfo { state, message } => {
                    self.state.klippy_state = state;
                    self.state.klippy_message = message;
                }
                MoonrakerEvent::EventTime(et) => {
                    self.state.klippy_eventtime = Some(et);
                    self.state.klippy_eventtime_at = Some(std::time::Instant::now());
                }
                MoonrakerEvent::ActionPromptLine(line) => {
                    self.state.action_prompt.apply_line(&line);
                }
                MoonrakerEvent::StatusPatch(patch) => {
                    let was_locked = self.state.mmu.is_effectively_locked();
                    let was_paused = self.state.mmu.is_effectively_paused();
                    let was_filament = self.state.mmu.filament.clone();
                    self.apply_status_patch(&patch);
                    let now_locked = self.state.mmu.is_effectively_locked();
                    let now_paused = self.state.mmu.is_effectively_paused();
                    if was_locked && !now_locked {
                        self.mmu_pending_cmds
                            .retain(|(c, _)| !c.to_uppercase().starts_with("MMU_UNLOCK"));
                        self.mmu_feedback_text =
                            "MMU unlocked — heaters & recovery controls ready".into();
                        self.mmu_feedback_kind = 1;
                        self.toast(win, "MMU Unlocked — ready for recovery");
                    } else if !was_locked && now_locked {
                        self.mmu_feedback_text =
                            "MMU locked — click Unlock MMU to begin recovery".into();
                        self.mmu_feedback_kind = 3;
                        self.toast(win, "MMU Locked — click Unlock MMU");
                    }
                    if was_paused && !now_paused {
                        self.mmu_feedback_text = "MMU pause cleared".into();
                        self.mmu_feedback_kind = 1;
                        self.toast(win, "MMU pause cleared");
                    }
                    if was_filament != "Unknown"
                        && was_filament != self.state.mmu.filament
                        && !self.state.mmu.filament.is_empty()
                    {
                        let msg = format!("MMU filament → {}", self.state.mmu.filament);
                        self.mmu_feedback_text = msg.clone();
                        self.mmu_feedback_kind =
                            if self.state.mmu.filament.eq_ignore_ascii_case("loaded") {
                                1
                            } else {
                                0
                            };
                    }
                }
                MoonrakerEvent::GcodeFinished { script, ok, error } => {
                    let trimmed = script.trim();
                    let upper = trimmed.to_uppercase();
                    if upper.starts_with("MMU_") {
                        let matched_busy = if let Some(pos) =
                            self.mmu_pending_cmds.iter().position(|(c, _)| c == trimmed)
                        {
                            self.mmu_pending_cmds.remove(pos);
                            true
                        } else {
                            false
                        };
                        if ok {
                            if matched_busy
                                && self.mmu_pending_cmds.is_empty()
                                && self.mmu_feedback_kind == 2
                            {
                                self.mmu_feedback_text = format!("Done: {trimmed}");
                                self.mmu_feedback_kind = 1;
                                self.toast(win, format!("{trimmed} completed"));
                            }
                        } else {
                            let msg = error.clone().unwrap_or_else(|| "Command failed".into());
                            self.mmu_feedback_text = format!("Failed ({trimmed}): {msg}");
                            self.mmu_feedback_kind = 3;
                        }
                    }
                    if let Some((action_id, expected)) = self.probe_cal_active_action.clone() {
                        if trimmed == expected.trim() {
                            self.probe_cal_active_action = None;
                            self.probe_cal_busy = false;
                            if ok {
                                self.probe_cal_kind = 1;
                                let mut advance_to: Option<i32> = None;
                                match action_id.as_str() {
                                    "tap_prepare" => {
                                        self.probe_cal_status = "Nozzle positioned at center (Z = 5 mm). Verify tip is clean, then click Start Initial Tap.".into();
                                    }
                                    "tap_guess" => {
                                        self.probe_cal_status = "Initial tap succeeded! Ready to Refine & Verify.".into();
                                        advance_to = Some(1);
                                    }
                                    "tap_refine_verify" => {
                                        self.probe_cal_status = "5× tap verification passed! Click Save & Restart to apply.".into();
                                        advance_to = Some(2);
                                    }
                                    "eddy_pos_20" => {
                                        self.probe_cal_status = "Sensor positioned at center (Z = 20 mm). Click Calibrate Drive Current.".into();
                                    }
                                    "eddy_drive" => {
                                        self.probe_drive_done = true;
                                        self.probe_cal_status = "Drive current calibrated! Click Save & Restart before Step 2.".into();
                                    }
                                    "eddy_z_paper" => {
                                        self.probe_cal_status = "Paper test started — adjust Z until paper drags lightly, then Accept.".into();
                                    }
                                    "eddy_z_tap" => {
                                        self.probe_cal_status = "Eddy Z-height curve calibrated via Tap! Click Save & Restart.".into();
                                        advance_to = Some(3);
                                    }
                                    _ if action_id.starts_with("eddy_drift_tap")
                                        || action_id.starts_with("eddy_drift_manual") =>
                                    {
                                        if self.probe_drift_active {
                                            self.probe_cal_status = "Thermal drift calibration running — wait for samples or use Finish Early.".into();
                                        }
                                    }
                                    "eddy_drift_complete" => {
                                        self.probe_drift_active = false;
                                        self.probe_cal_status = "Thermal drift calibration finished! Click Save & Restart.".into();
                                        advance_to = Some(3);
                                    }
                                    "eddy_drift_abort" => {
                                        self.probe_drift_active = false;
                                        self.probe_cal_status = "Calibration aborted.".into();
                                    }
                                    _ => {
                                        self.probe_cal_status = "Calibration step completed.".into();
                                    }
                                }
                                if let Some(step) = advance_to {
                                    win.set_probe_cal_target_step(step);
                                    win.set_probe_cal_step_seq(
                                        win.get_probe_cal_step_seq().wrapping_add(1),
                                    );
                                }
                            } else {
                                let msg = error.unwrap_or_else(|| "Calibration command failed".into());
                                self.probe_cal_kind = 3;
                                self.probe_cal_status = format!("Failed: {msg}");
                                if action_id.starts_with("eddy_drift_tap")
                                    || action_id.starts_with("eddy_drift_manual")
                                {
                                    self.probe_drift_active = false;
                                }
                            }
                        }
                    }
                }
                MoonrakerEvent::GcodeStoreLoaded(entries) => {
                    let cleared_at = self.config.active_profile().console_cleared_at;
                    for &(ts, _, _, _) in &entries {
                        if ts > self.last_gcode_store_ts {
                            self.last_gcode_store_ts = ts;
                        }
                    }
                    if !self.gcode_store_hydrated {
                        self.gcode_store_hydrated = true;
                        let mut added = false;
                        for (ts, time_str, kind, text) in entries {
                            if ts > cleared_at {
                                self.state.push_console_at(time_str, kind, text);
                                added = true;
                            }
                        }
                        if added {
                            win.set_console_scroll_seq(
                                win.get_console_scroll_seq().wrapping_add(1),
                            );
                        }
                    }
                }
                MoonrakerEvent::AvailableServicesUpdated(svcs) => {
                    self.state.available_services = svcs;
                }
                MoonrakerEvent::TempHistory {
                    ext,
                    ext_target,
                    bed,
                    bed_target,
                    chamber_key,
                    chamber,
                } => {
                    if !ext.is_empty() {
                        self.state.extruder_history = VecDeque::from(ext);
                    }
                    if !ext_target.is_empty() {
                        self.state.extruder_target_history = VecDeque::from(ext_target);
                    }
                    if !bed.is_empty() {
                        self.state.bed_history = VecDeque::from(bed);
                    }
                    if !bed_target.is_empty() {
                        self.state.bed_target_history = VecDeque::from(bed_target);
                    }
                    if !chamber_key.is_empty() && !chamber.is_empty() {
                        self.state.chamber_sensor_key = chamber_key;
                        self.state.has_chamber_sensor = true;
                        self.state.chamber_temp = *chamber.last().unwrap_or(&0.0);
                        self.state.chamber_history = VecDeque::from(chamber);
                    }
                    self.chart_dirty = true;
                }
                MoonrakerEvent::GcodeHelpLoaded(entries) => {
                    self.state.gcode_help = entries;
                }
                MoonrakerEvent::ConsoleLine { kind, text } => {
                    if let Some(entry) = parse_screws_tilt_line(&text) {
                        if entry.is_base {
                            self.state.screws_tilt.clear();
                        }
                        if let Some(existing) = self
                            .state
                            .screws_tilt
                            .iter_mut()
                            .find(|s| s.name == entry.name)
                        {
                            *existing = entry;
                        } else {
                            self.state.screws_tilt.push(entry);
                        }
                    }
                    parse_probe_console_line(&mut self.state, &text);
                    self.state.push_console(kind, text);
                    win.set_console_scroll_seq(win.get_console_scroll_seq().wrapping_add(1));
                }
                MoonrakerEvent::FilesUpdated(files) => {
                    self.state.files = files;
                    self.sync_files_ui(win);
                }
                MoonrakerEvent::GcodeUploadedForPreflight(fname) => {
                    self.preflight_filename = fname.clone();
                    self.preflight_local_path = None;
                    self.preflight_extr_temp = None;
                    self.preflight_bed_temp = None;
                    win.set_preflight_filename(fname.into());
                    win.set_preflight_loading(true);
                    win.set_preflight_is_local(false);
                    win.set_preflight_has_thumb(false);
                    win.set_preflight_thumb(Image::default());
                    win.set_preflight_duration("--".into());
                    win.set_preflight_filament("--".into());
                    win.set_preflight_material("--".into());
                    win.set_preflight_nozzle("--".into());
                    win.set_preflight_temps("--".into());
                    win.set_preflight_has_mesh_xray(false);
                    win.set_preflight_mesh_xray_summary("".into());
                    win.set_preflight_warnings(ModelRc::new(VecModel::from(Vec::<SharedString>::new())));
                    win.set_preflight_mmu_mismatch(false);
                    win.set_preflight_can_preheat(false);
                    win.set_preflight_visible(true);
                }
                MoonrakerEvent::PreflightMetadataLoaded(meta) => {
                    if meta.filename != self.preflight_filename {
                        continue;
                    }
                    win.set_preflight_loading(false);
                    self.preflight_extr_temp = meta.first_layer_extr_temp.filter(|&t| t > 1.0);
                    self.preflight_bed_temp = meta.first_layer_bed_temp.filter(|&t| t > 1.0);
                    win.set_preflight_can_preheat(
                        self.preflight_extr_temp.is_some() || self.preflight_bed_temp.is_some(),
                    );
                    let (pf_warns, pf_mmu_mismatch) = evaluate_preflight_warnings(&self.state, &meta);
                    let pf_warn_models: Vec<SharedString> =
                        pf_warns.into_iter().map(SharedString::from).collect();
                    win.set_preflight_warnings(ModelRc::new(VecModel::from(pf_warn_models)));
                    win.set_preflight_mmu_mismatch(pf_mmu_mismatch);
                    let dur_str = meta
                        .estimated_time
                        .filter(|&s| s > 1.0)
                        .map(format_duration)
                        .unwrap_or_else(|| "--".into());
                    win.set_preflight_duration(dur_str.into());
                    let fil_str = match (meta.filament_total_mm, meta.filament_weight_g) {
                        (Some(mm), Some(g)) if mm > 1.0 && g > 0.1 => {
                            format!("{:.1} m · {:.0} g", mm / 1000.0, g)
                        }
                        (Some(mm), _) if mm > 1.0 => format!("{:.1} m", mm / 1000.0),
                        (_, Some(g)) if g > 0.1 => format!("{:.0} g", g),
                        _ => "--".into(),
                    };
                    win.set_preflight_filament(fil_str.into());
                    win.set_preflight_material(
                        if meta.filament_type.is_empty() {
                            "--".into()
                        } else {
                            meta.filament_type.into()
                        },
                    );
                    win.set_preflight_nozzle(
                        meta.nozzle_diameter
                            .filter(|&d| d > 0.05)
                            .map(|d| format!("{d:.2} mm"))
                            .unwrap_or_else(|| "--".into())
                            .into(),
                    );
                    let temps_str = match (meta.first_layer_extr_temp, meta.first_layer_bed_temp) {
                        (Some(e), Some(b)) => format!("Ext {e:.0}°C · Bed {b:.0}°C"),
                        (Some(e), None) => format!("Ext {e:.0}°C"),
                        (None, Some(b)) => format!("Bed {b:.0}°C"),
                        (None, None) => "--".into(),
                    };
                    win.set_preflight_temps(temps_str.into());
                    if let Some(bytes) = meta.thumbnail {
                        if let Ok(dyn_img) = image::load_from_memory(&bytes) {
                            let rgba = dyn_img.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                rgba.as_raw(),
                                w,
                                h,
                            );
                            win.set_preflight_thumb(Image::from_rgba8(buf));
                            win.set_preflight_has_thumb(true);
                        }
                    }
                }
                MoonrakerEvent::GcodeRangeLoaded {
                    filename,
                    start_byte,
                    bytes,
                } => {
                    if filename == self.state.filename {
                        let split = self
                            .state
                            .file_position
                            .saturating_sub(start_byte) as usize;
                        self.scope_segments =
                            parse_gcode_window(&bytes, split, self.state.filament_diameter);
                        self.update_nozzle_scope(win);
                    }
                }
                MoonrakerEvent::ConfigFilesUpdated(files) => {
                    self.state.config_files = files;
                    self.sync_config_files_ui(win);
                    if self.pending_open_latest_shaketune {
                        self.pending_open_latest_shaketune = false;
                        if let Some(best) = find_latest_shaketune_plot(&self.state.config_files) {
                            let path = best.path.clone();
                            win.set_active_page(5);
                            win.set_machine_sub_tab(1);
                            self.config_loading_path = Some(path.clone());
                            self.config_selected_dir = path
                                .rsplit_once('/')
                                .map(|(d, _)| d.to_string())
                                .unwrap_or_default();
                            win.set_config_busy(true);
                            win.set_config_status_str(format!("Opening {path}…").into());
                            let _ = self.cmd_tx.send(MoonrakerCommand::ReadConfigFile(path.clone()));
                            let fname = path.rsplit('/').next().unwrap_or(&path);
                            self.toast(win, format!("Opened latest Shake&Tune plot: {fname}"));
                        } else {
                            self.toast(win, "No Shake&Tune PNG plots found in config/");
                        }
                    }
                }
                MoonrakerEvent::ConfigFileLoaded { path, content } => {
                    if self.config_loading_path.as_deref() != Some(path.as_str()) {
                        continue;
                    }
                    self.config_loading_path = None;
                    self.config_active_path = path.clone();
                    self.config_is_image = false;
                    self.config_active_bytes = None;
                    self.config_original_content = content.clone();
                    self.config_line_count = content.split('\n').count().max(1);
                    self.config_dirty = false;
                    self.config_find_query.clear();
                    self.config_find_matches.clear();
                    self.config_find_idx = 0;
                    let line_nums = build_line_numbers(&content);
                    let lines = self.config_line_count;
                    win.set_config_active_path(path.into());
                    win.set_config_is_image(false);
                    win.set_config_find_query("".into());
                    win.set_config_editor_text(content.clone().into());
                    win.set_config_line_numbers(line_nums.into());
                    win.set_config_edit_mode(false);
                    win.set_config_dirty(false);
                    self.rebuild_config_highlights(win, &content);
                    if let Some(sec) = self.config_pending_find_section.take() {
                        let query = format!("[{sec}]");
                        self.config_find_query = query.clone();
                        self.config_find_idx = 0;
                        win.set_config_find_query(query.into());
                        self.rebuild_config_highlights(win, &content);
                        if let Some(&line_idx) = self.config_find_matches.first() {
                            self.jump_config_to_line(win, line_idx);
                        } else {
                            // Fall back to searching bare section name (e.g. if included from another file)
                            self.config_find_query = sec.clone();
                            win.set_config_find_query(sec.into());
                            self.rebuild_config_highlights(win, &content);
                            if let Some(&line_idx) = self.config_find_matches.first() {
                                self.jump_config_to_line(win, line_idx);
                            } else {
                                self.jump_config_to_line(win, 0);
                            }
                        }
                    } else {
                        self.jump_config_to_line(win, 0);
                    }
                    win.set_config_busy(self.config_saving_path.is_some());
                    win.set_config_status_str(format!("{lines} lines loaded").into());
                    self.sync_config_files_ui(win);
                }
                MoonrakerEvent::ConfigImageLoaded { path, bytes } => {
                    if self.config_loading_path.as_deref() != Some(path.as_str()) {
                        continue;
                    }
                    self.config_loading_path = None;
                    self.config_active_path = path.clone();
                    self.config_is_image = true;
                    self.config_original_content.clear();
                    self.config_line_count = 0;
                    self.config_dirty = false;
                    let byte_len = bytes.len() as u64;
                    match image::load_from_memory(&bytes) {
                        Ok(dyn_img) => {
                            let rgba = dyn_img.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                rgba.as_raw(),
                                w,
                                h,
                            );
                            win.set_config_preview_image(Image::from_rgba8(buf));
                            win.set_config_status_str(
                                format!("{w} × {h} px  ·  {}", format_bytes(byte_len)).into(),
                            );
                        }
                        Err(e) => {
                            win.set_config_status_str(format!("Image decode failed: {e}").into());
                        }
                    }
                    self.config_active_bytes = Some(bytes);
                    win.set_config_active_path(path.clone().into());
                    win.set_config_editor_text("".into());
                    win.set_config_is_image(true);
                    win.set_config_dirty(false);
                    win.set_config_can_go_back(!self.config_nav_stack.is_empty());
                    win.set_config_can_delete(!is_protected_config(&path));
                    win.set_config_is_backup(false);
                    win.set_config_busy(self.config_saving_path.is_some());
                    self.sync_config_files_ui(win);
                }
                MoonrakerEvent::ConfigFileDeleted(path) => {
                    if self.config_active_path == path {
                        self.config_active_path.clear();
                        self.config_original_content.clear();
                        self.config_dirty = false;
                        self.config_is_image = false;
                        self.config_find_query.clear();
                        self.config_find_matches.clear();
                        win.set_config_active_path("".into());
                        win.set_config_editor_text("".into());
                        win.set_config_highlighted_lines(ModelRc::new(VecModel::from(
                            Vec::<ConfigCodeLine>::new(),
                        )));
                        win.set_config_sections(ModelRc::new(VecModel::from(
                            Vec::<ConfigSectionItem>::new(),
                        )));
                        win.set_config_dirty(false);
                        win.set_config_can_delete(false);
                        win.set_config_is_backup(false);
                    }
                    self.config_nav_stack.retain(|p| p != &path);
                    win.set_config_can_go_back(!self.config_nav_stack.is_empty());
                    win.set_config_busy(false);
                    self.toast(win, format!("Deleted {path}"));
                }
                MoonrakerEvent::ConfigFileSaved {
                    path,
                    saved_content,
                    restarted,
                    restart_error,
                } => {
                    if self.config_saving_path.as_deref() == Some(path.as_str()) {
                        self.config_saving_path = None;
                    }
                    if !self.state.config_files.iter().any(|f| f.path == path) {
                        let _ = self.cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
                    }
                    if self.config_open_after_save.as_deref() == Some(path.as_str()) {
                        self.config_open_after_save = None;
                        self.config_loading_path = Some(path.clone());
                        let _ = self.cmd_tx.send(MoonrakerCommand::ReadConfigFile(path.clone()));
                    }
                    if path == self.config_active_path && !self.config_is_image {
                        self.config_original_content = saved_content;
                        let still_dirty =
                            win.get_config_editor_text().as_str() != self.config_original_content;
                        self.config_dirty = still_dirty;
                        win.set_config_dirty(still_dirty);
                    }
                    if self.config_loading_path.is_none() && self.config_saving_path.is_none() {
                        win.set_config_busy(false);
                    }
                    let msg = if let Some(err) = restart_error {
                        format!("Saved {path}, but Firmware Restart failed ({err})")
                    } else if restarted {
                        format!("Saved {path} & triggered Firmware Restart")
                    } else {
                        format!("Saved {path}")
                    };
                    if self.config_loading_path.is_none() {
                        win.set_config_status_str(msg.clone().into());
                    }
                    self.toast(win, msg);
                }
                MoonrakerEvent::ConfigOpFailed(msg) => {
                    self.config_loading_path = None;
                    self.config_saving_path = None;
                    win.set_config_busy(false);
                    win.set_config_status_str(msg.clone().into());
                    self.toast(win, msg);
                }
                MoonrakerEvent::ProbeInfoDetected(info) => {
                    self.state.probe = info;
                }
                MoonrakerEvent::MacrosUpdated(macros) => {
                    self.state.mmu.has_blobifier = macros.iter().any(|m| {
                        let u = m.to_uppercase();
                        u == "BLOBIFIER_CLEAN" || u == "BLOBIFIER_PARK"
                    });
                    self.state.mmu.has_cutter = macros.iter().any(|m| {
                        let u = m.to_uppercase();
                        u == "SERVO_CUTTER_ACTION" || u.contains("CUTTER")
                    });
                    if macros
                        .iter()
                        .any(|m| m.eq_ignore_ascii_case("set_nozzle_leds_on"))
                    {
                        self.state.has_sb_leds = true;
                    }
                    self.state.has_shaketune = macros.iter().any(|m| {
                        m.eq_ignore_ascii_case("axes_shaper_calibration")
                            || m.eq_ignore_ascii_case("compare_belts_responses")
                    });
                    self.state.macros = macros;
                }
                MoonrakerEvent::PowerDevicesUpdated(devs) => {
                    self.state.power_devices = devs;
                }
                MoonrakerEvent::PowerDeviceChanged { device, status } => {
                    if let Some(d) = self
                        .state
                        .power_devices
                        .iter_mut()
                        .find(|d| d.device == device)
                    {
                        d.status = status;
                    }
                }
                MoonrakerEvent::FileMetadata {
                    estimated_time,
                    layer_count,
                    gcode_start_byte,
                    gcode_end_byte,
                    filament_total,
                    object_height,
                    first_layer_height,
                    layer_height,
                    thumbnail,
                } => {
                    if let Some(est) = estimated_time {
                        self.state.estimated_time = est;
                    }
                    if let Some(lc) = layer_count {
                        if self.state.total_layers == 0 {
                            self.state.total_layers = lc;
                        }
                    }
                    if let Some(sb) = gcode_start_byte {
                        self.state.gcode_start_byte = sb;
                    }
                    if let Some(eb) = gcode_end_byte {
                        self.state.gcode_end_byte = eb;
                    }
                    if let Some(ft) = filament_total {
                        self.state.filament_total_mm = ft;
                    }
                    if let Some(oh) = object_height {
                        self.state.object_height = oh;
                    }
                    if let Some(flh) = first_layer_height {
                        self.state.first_layer_height = flh;
                    }
                    if let Some(lh) = layer_height {
                        self.state.layer_height = lh;
                    }
                    self.state.thumbnail_bytes = thumbnail;
                    self.thumb_dirty = true;
                }
                MoonrakerEvent::WebcamsDiscovered(cams) => {
                    if cams.is_empty() {
                        continue;
                    }
                    self.state.webcams = cams;
                    if self.state.active_webcam_idx >= self.state.webcams.len() {
                        self.state.active_webcam_idx = 0;
                    }
                    let active = &self.state.webcams[self.state.active_webcam_idx];
                    let changed = self.state.webcam_stream_url != active.stream_url
                        || self.state.webcam_flip_h != active.flip_h
                        || self.state.webcam_flip_v != active.flip_v
                        || self.state.webcam_rotation != active.rotation;
                    self.state.webcam_name = active.name.clone();
                    self.state.webcam_stream_url = active.stream_url.clone();
                    self.state.webcam_snapshot_url = active.snapshot_url.clone();
                    self.state.webcam_flip_h = active.flip_h;
                    self.state.webcam_flip_v = active.flip_v;
                    self.state.webcam_rotation = active.rotation;
                    if win.get_active_page() == 0
                        && !win.get_show_gantry()
                        && (self.cam_task.is_none() || changed)
                    {
                        self.start_camera(win);
                    }
                }
                MoonrakerEvent::HistoryUpdated { jobs, totals } => {
                    self.state.history_jobs = jobs;
                    self.state.history_totals = totals;
                }
                MoonrakerEvent::UpdatesUpdated(updates) => {
                    self.state.updates = updates;
                }
                MoonrakerEvent::HostStatsUpdated(stats) => {
                    self.state.host_stats = stats;
                }
                MoonrakerEvent::ServerWarningsUpdated(warnings) => {
                    self.state.server_warnings = warnings;
                }
                MoonrakerEvent::AnnouncementsUpdated(anns) => {
                    self.state.announcements = anns;
                }
                MoonrakerEvent::McuHealthUpdated(mut entries) => {
                    for e in &mut entries {
                        if let Some(prev) = self.state.mcu_health.iter().find(|p| p.name == e.name) {
                            e.prev_retransmit = Some(prev.bytes_retransmit);
                        }
                    }
                    self.state.mcu_health = entries;
                }
                MoonrakerEvent::JobQueueUpdated { jobs, queue_state } => {
                    if let Some(list) = jobs {
                        self.state.job_queue = list;
                    }
                    self.state.job_queue_state = queue_state;
                }
                MoonrakerEvent::Toast(msg) => {
                    self.toast(win, msg);
                }
            }
        }
    }

    fn apply_status_patch(&mut self, status: &Value) {
        if let Some(wh) = status.get("webhooks") {
            if let Some(s) = wh.get("state").and_then(|v| v.as_str()) {
                self.state.klippy_state = s.to_string();
            }
            if let Some(m) = wh.get("state_message").and_then(|v| v.as_str()) {
                self.state.klippy_message = m.to_string();
            }
        }

        if let Some(ps) = status.get("print_stats") {
            if let Some(new_state) = ps.get("state").and_then(|v| v.as_str()) {
                if new_state != self.state.print_state {
                    let old = self.state.print_state.clone();
                    self.handle_print_transition(&old, new_state);
                    self.state.print_state = new_state.to_string();
                }
            }
            if let Some(fname) = ps.get("filename").and_then(|v| v.as_str()) {
                if fname != self.state.filename {
                    self.state.filename = fname.to_string();
                    self.state.estimated_time = 0.0;
                    self.state.progress = 0.0;
                    self.state.display_progress = 0.0;
                    self.state.file_position = 0;
                    self.state.gcode_start_byte = 0;
                    self.state.gcode_end_byte = 0;
                    self.state.filament_total_mm = 0.0;
                    self.state.object_height = 0.0;
                    self.state.first_layer_height = 0.0;
                    self.state.layer_height = 0.0;
                    self.state.current_layer = 0;
                    self.state.total_layers = 0;
                    self.state.last_extruding_z = 0.0;
                    self.state.thumbnail_bytes = None;
                    self.thumb_dirty = true;
                }
            }
            if let Some(v) = ps.get("print_duration").and_then(|v| v.as_f64()) {
                self.state.print_duration = v;
            }
            if let Some(v) = ps.get("total_duration").and_then(|v| v.as_f64()) {
                self.state.total_duration = v;
            }
            if let Some(v) = ps.get("filament_used").and_then(|v| v.as_f64()) {
                self.state.filament_used_mm = v;
            }
            if let Some(m) = ps.get("message") {
                self.state.print_stats_message = m.as_str().unwrap_or("").to_string();
            }
            if let Some(info) = ps.get("info") {
                if let Some(cl) = info.get("current_layer") {
                    self.state.current_layer = cl.as_u64().unwrap_or(0) as u32;
                }
                if let Some(tl) = info.get("total_layer") {
                    self.state.total_layers = tl.as_u64().unwrap_or(0) as u32;
                }
            }
        }

        if let Some(vsd) = status.get("virtual_sdcard") {
            if let Some(p) = vsd.get("progress").and_then(|v| v.as_f64()) {
                self.state.progress = p as f32;
            }
            if let Some(fp) = vsd.get("file_position").and_then(|v| v.as_u64()) {
                self.state.file_position = fp;
            }
        }

        if let Some(ds) = status.get("display_status") {
            if let Some(m) = ds.get("message") {
                self.state.display_message = m.as_str().unwrap_or("").to_string();
            }
            if let Some(p) = ds.get("progress").and_then(|v| v.as_f64()) {
                self.state.display_progress = p as f32;
            }
        }

        if let Some(it) = status.get("idle_timeout") {
            if let Some(s) = it.get("state").and_then(|v| v.as_str()) {
                self.state.idle_timeout_state = s.to_string();
            }
        }

        if let Some(gc) = status.get("gcode") {
            if let Some(cmds) = gc.get("commands").and_then(|v| v.as_object()) {
                self.state.has_z_offset_apply_probe = cmds.contains_key("Z_OFFSET_APPLY_PROBE");
            }
        }

        if let Some(ext) = status.get("extruder") {
            if let Some(t) = ext.get("temperature").and_then(|v| v.as_f64()) {
                self.state.extruder_temp = t as f32;
            }
            if let Some(t) = ext.get("target").and_then(|v| v.as_f64()) {
                self.state.extruder_target = t as f32;
            }
            if let Some(p) = ext.get("power").and_then(|v| v.as_f64()) {
                self.state.extruder_power = p as f32;
            }
            if let Some(pa) = ext.get("pressure_advance").and_then(|v| v.as_f64()) {
                self.state.pressure_advance = pa as f32;
            }
            if let Some(ce) = ext.get("can_extrude").and_then(|v| v.as_bool()) {
                self.state.can_extrude = ce;
            }
        }

        if let Some(fr) = status.get("firmware_retraction") {
            self.state.has_firmware_retraction = true;
            if let Some(l) = fr.get("retract_length").and_then(|v| v.as_f64()) {
                self.state.retract_length = l as f32;
            }
            if let Some(s) = fr.get("retract_speed").and_then(|v| v.as_f64()) {
                self.state.retract_speed = s as f32;
            }
        }

        if let Some(pr) = status.get("probe") {
            if let Some(lq) = pr.get("last_query").and_then(|v| v.as_bool()) {
                self.state.probe_triggered = lq;
            }
            // Prefer modern probe.last_probe_position[2] over deprecated last_z_result
            let z_opt = pr
                .get("last_probe_position")
                .and_then(|v| v.as_array())
                .and_then(|a| a.get(2))
                .and_then(|v| v.as_f64())
                .or_else(|| pr.get("last_z_result").and_then(|v| v.as_f64()));
            if let Some(lz) = z_opt {
                if lz.abs() > 0.00001 || self.state.probe_last_z.is_some() {
                    self.state.probe_last_z = Some(lz as f32);
                }
            }
        }
        if let Some(pa) = status.get("probe_accuracy") {
            if let Some(samples) = pa.get("samples").and_then(|v| v.as_array()) {
                let zs: Vec<f32> = samples
                    .iter()
                    .filter_map(|s| s.as_array().and_then(|a| a.get(2)).and_then(|v| v.as_f64()))
                    .map(|z| z as f32)
                    .collect();
                if !zs.is_empty() {
                    let min_z = zs.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_z = zs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let avg = zs.iter().sum::<f32>() / zs.len() as f32;
                    let var = zs.iter().map(|z| (z - avg).powi(2)).sum::<f32>() / zs.len() as f32;
                    self.state.probe_accuracy.samples = zs;
                    self.state.probe_accuracy.min = min_z;
                    self.state.probe_accuracy.max = max_z;
                    self.state.probe_accuracy.range = max_z - min_z;
                    self.state.probe_accuracy.avg = avg;
                    self.state.probe_accuracy.std_dev = var.sqrt();
                    self.state.probe_accuracy.has_result = true;
                }
            }
        }
        if let Some(lc) = status.get("load_cell_probe") {
            if let Some(cal) = lc.get("is_calibrated").and_then(|v| v.as_bool()) {
                self.state.load_cell_calibrated = cal;
            }
        }
        if self.state.probe.has_temp_probe && !self.state.probe.temp_probe_name.is_empty() {
            let key = format!("temperature_probe {}", self.state.probe.temp_probe_name);
            if let Some(tp) = status.get(&key) {
                if let Some(t) = tp.get("temperature").and_then(|v| v.as_f64()) {
                    self.state.probe_coil_temp = Some(t as f32);
                }
            }
        }
        if let Some(mp) = status.get("manual_probe") {
            if let Some(active) = mp.get("is_active").and_then(|v| v.as_bool()) {
                self.state.manual_probe_active = active;
            }
            if let Some(z) = mp.get("z_position").and_then(|v| v.as_f64()) {
                self.state.manual_probe_z = z as f32;
            }
            if let Some(lo) = mp.get("z_position_lower") {
                self.state.manual_probe_lower = lo.as_f64().map(|v| v as f32);
            }
            if let Some(hi) = mp.get("z_position_upper") {
                self.state.manual_probe_upper = hi.as_f64().map(|v| v as f32);
            }
        }

        if let Some(bm) = status.get("bed_mesh") {
            let bx = if self.state.has_axis_bounds {
                (self.state.axis_max[0] - self.state.axis_min[0]).max(10.0)
            } else {
                self.config.bed_size_x
            };
            let by = if self.state.has_axis_bounds {
                (self.state.axis_max[1] - self.state.axis_min[1]).max(10.0)
            } else {
                self.config.bed_size_y
            };
            parse_bed_mesh_patch_with_bed(&mut self.state.bed_mesh, bm, bx, by);
            self.mesh_dirty = true;
        }

        if let Some(eo) = status.get("exclude_object") {
            parse_exclude_object_patch(&mut self.state.exclude_object, eo);
            self.exclude_dirty = true;
        }

        if let Some(bed) = status.get("heater_bed") {
            if let Some(t) = bed.get("temperature").and_then(|v| v.as_f64()) {
                self.state.bed_temp = t as f32;
            }
            if let Some(t) = bed.get("target").and_then(|v| v.as_f64()) {
                self.state.bed_target = t as f32;
            }
            if let Some(p) = bed.get("power").and_then(|v| v.as_f64()) {
                self.state.bed_power = p as f32;
            }
        }

        if let Some(cf) = status.get("configfile") {
            if let Some(pending) = cf.get("save_config_pending").and_then(|v| v.as_bool()) {
                self.state.save_config_pending = pending;
            }
            if let Some(items) = cf
                .get("save_config_pending_items")
                .and_then(|v| v.as_object())
            {
                let mut names: Vec<String> = items.keys().cloned().collect();
                names.sort();
                self.state.save_config_pending_items = names;
            }
            if let Some(warns) = cf.get("warnings").and_then(|v| v.as_array()) {
                self.state.config_warnings = warns
                    .iter()
                    .filter_map(|w| w.get("message").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect();
            }
            if let Some(settings) = cf.get("settings").and_then(|v| v.as_object()) {
                if let Some(printer_cfg) = settings.get("printer") {
                    if let Some(v) = printer_cfg.get("max_velocity").and_then(|v| v.as_f64()) {
                        self.state.cfg_max_velocity = v as f32;
                    }
                    if let Some(v) = printer_cfg.get("max_accel").and_then(|v| v.as_f64()) {
                        self.state.cfg_max_accel = v as f32;
                    }
                }
                // Detect Z-offset save target (probe:z_virtual_endstop -> Z_OFFSET_APPLY_PROBE)
                let kin = settings
                    .get("printer")
                    .and_then(|p| p.get("kinematics"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("cartesian");
                if let Some(ep) = find_z_endstop_pin(settings, kin) {
                    let compact: String = ep.chars().filter(|c| !c.is_whitespace()).collect();
                    self.state.z_offset_uses_probe = compact.contains("probe:z_virtual_endstop");
                }
                // Heater min/max temp, filament_diameter & extruder max_extrude_only_distance
                if let Some(ext_cfg) = settings.get("extruder") {
                    if let Some(v) = ext_cfg.get("min_temp").and_then(|v| v.as_f64()) {
                        self.state.extruder_min_temp = v as f32;
                    }
                    if let Some(v) = ext_cfg.get("max_temp").and_then(|v| v.as_f64()) {
                        self.state.extruder_max_temp = v as f32;
                    }
                    if let Some(v) = ext_cfg.get("filament_diameter").and_then(|v| v.as_f64()) {
                        if v > 0.5 {
                            self.state.filament_diameter = v as f32;
                        }
                    }
                    if let Some(v) = ext_cfg.get("nozzle_diameter").and_then(|v| v.as_f64()) {
                        if v > 0.05 {
                            self.state.extruder_nozzle_diameter = Some(v as f32);
                        }
                    }
                    if let Some(v) = ext_cfg
                        .get("max_extrude_only_distance")
                        .and_then(|v| v.as_f64())
                    {
                        self.state.max_extrude_only_distance = v as f32;
                    }
                }
                if let Some(bed_cfg) = settings.get("heater_bed") {
                    if let Some(v) = bed_cfg.get("min_temp").and_then(|v| v.as_f64()) {
                        self.state.bed_min_temp = v as f32;
                    }
                    if let Some(v) = bed_cfg.get("max_temp").and_then(|v| v.as_f64()) {
                        self.state.bed_max_temp = v as f32;
                    }
                }
                for key in ["load_cell_probe", "smart_effector", "dockable_probe"] {
                    if let Some(pcfg) = settings.get(key) {
                        if let Some(zo) = pcfg.get("z_offset").and_then(|v| v.as_f64()) {
                            self.state.cal_status.probe_z_offset = Some(zo as f32);
                        }
                    }
                }
                // Detect Nozzle / Voron Tap + saved calibration statuses from configfile.settings
                if let Some(probe_cfg) = settings.get("probe") {
                    if let Some(zo) = probe_cfg.get("z_offset").and_then(|v| v.as_f64()) {
                        self.state.cal_status.probe_z_offset = Some(zo as f32);
                    }
                    let xo = probe_cfg
                        .get("x_offset")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0);
                    let yo = probe_cfg
                        .get("y_offset")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0);
                    if xo.abs() < 0.01 && yo.abs() < 0.01 && self.state.probe.kind == "probe" {
                        self.state.probe.label = "Nozzle Tap Probe".into();
                        self.state.probe.supports_tap = true;
                        self.state.probe.tap_cmd = "PROBE_CALIBRATE".into();
                    }
                }
                if let Some(blt_cfg) = settings.get("bltouch") {
                    if let Some(zo) = blt_cfg.get("z_offset").and_then(|v| v.as_f64()) {
                        self.state.cal_status.probe_z_offset = Some(zo as f32);
                    }
                }
                if let Some(shaper) = settings.get("input_shaper") {
                    let fx = shaper
                        .get("shaper_freq_x")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let fy = shaper
                        .get("shaper_freq_y")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    let tx = shaper
                        .get("shaper_type_x")
                        .or_else(|| shaper.get("shaper_type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_uppercase();
                    let ty = shaper
                        .get("shaper_type_y")
                        .or_else(|| shaper.get("shaper_type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_uppercase();
                    if fx > 0.1 {
                        self.state.cal_status.shaper_x = format!("{tx} {fx:.0}Hz");
                    }
                    if fy > 0.1 {
                        self.state.cal_status.shaper_y = format!("{ty} {fy:.0}Hz");
                    }
                }
                for (sk, sv) in settings {
                    if sk.starts_with("probe_eddy_current ") || sk.starts_with("probe_eddy_ng ") {
                        if let Some(dc) = sv.get("reg_drive_current").and_then(|v| v.as_i64()) {
                            if dc > 0 {
                                self.state.cal_status.eddy_drive_current = Some(dc as i32);
                            }
                        }
                        if let Some(cal) = sv.get("calibrate").and_then(|v| v.as_str()) {
                            let pts = cal
                                .split(',')
                                .filter(|p| p.contains(':'))
                                .count();
                            self.state.cal_status.eddy_cal_points = pts;
                        }
                        if let Some(tt) = sv.get("tap_threshold").and_then(|v| v.as_f64()) {
                            if tt > 0.0 {
                                self.state.cal_status.tap_threshold = Some(tt as f32);
                                self.state.probe.supports_tap = true;
                                if self.state.probe.tap_cmd.is_empty() {
                                    self.state.probe.tap_cmd = if sk.starts_with("probe_eddy_ng ") {
                                        "PROBE_EDDY_NG_TAP".into()
                                    } else {
                                        "PROBE_EDDY_CURRENT_TAP_CALIBRATE".into()
                                    };
                                }
                            }
                        }
                    } else if sk.starts_with("temperature_probe ") {
                        if let Some(arr) = sv.get("drift_calibration").and_then(|v| v.as_array()) {
                            self.state.cal_status.eddy_drift_curves = arr.len();
                        }
                        if let Some(ct) = sv.get("calibration_temp").and_then(|v| v.as_f64()) {
                            if ct > 0.0 {
                                self.state.cal_status.eddy_cal_temp = Some(ct as f32);
                            }
                        }
                    }
                }
                // Screws tilt friendly names (screw1_name, screw2_name, ...)
                if let Some(st_cfg) = settings
                    .get("screws_tilt_adjust")
                    .and_then(|v| v.as_object())
                {
                    for (sk, sv) in st_cfg {
                        if let Some(base) = sk.strip_suffix("_name") {
                            if let Some(name) = sv.as_str() {
                                self.state
                                    .screw_names
                                    .insert(base.to_string(), name.to_string());
                            }
                        }
                    }
                }
                // Bed screws friendly names (screw1_name, screw2_name, ... -> 0-based index)
                if let Some(bs_cfg) = settings.get("bed_screws").and_then(|v| v.as_object()) {
                    for (sk, sv) in bs_cfg {
                        if let Some(num_str) = sk
                            .strip_prefix("screw")
                            .and_then(|s| s.strip_suffix("_name"))
                        {
                            if let (Ok(n), Some(name)) = (num_str.parse::<usize>(), sv.as_str()) {
                                if n > 0 {
                                    self.state
                                        .bed_screws_names
                                        .insert(n - 1, name.to_string());
                                }
                            }
                        }
                    }
                }
                // Output pins / PWM tools (pwm & scale), extra thermal max_temp, and gcode_macro rename_existing filter
                for (sk, sv) in settings {
                    if let Some(pin_name) = sk.strip_prefix("output_pin ") {
                        let is_pwm = sv.get("pwm").and_then(|v| v.as_bool()).unwrap_or(false);
                        let scale = sv
                            .get("scale")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(1.0)
                            .max(0.001) as f32;
                        self.state
                            .pin_configs
                            .insert(pin_name.to_lowercase(), (is_pwm, scale));
                        if let Some(ep) = self
                            .state
                            .output_pins
                            .iter_mut()
                            .find(|p| p.key.eq_ignore_ascii_case(pin_name))
                        {
                            ep.is_pwm = is_pwm;
                            ep.scale = scale;
                        }
                    } else if let Some(pin_name) = sk
                        .strip_prefix("pwm_tool ")
                        .or_else(|| sk.strip_prefix("pwm_cycle_time "))
                    {
                        let scale = sv
                            .get("scale")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(1.0)
                            .max(0.001) as f32;
                        self.state
                            .pin_configs
                            .insert(pin_name.to_lowercase(), (true, scale));
                        if let Some(ep) = self
                            .state
                            .output_pins
                            .iter_mut()
                            .find(|p| p.key.eq_ignore_ascii_case(pin_name))
                        {
                            ep.is_pwm = true;
                            ep.scale = scale;
                        }
                    } else if sk.starts_with("heater_generic ")
                        || sk.starts_with("temperature_fan ")
                    {
                        if let Some(mt) = sv.get("max_temp").and_then(|v| v.as_f64()) {
                            let mt_f = (mt as f32).max(40.0);
                            self.state
                                .extra_thermal_max_temps
                                .insert(sk.to_lowercase(), mt_f);
                            if let Some(es) = self
                                .state
                                .extra_sensors
                                .iter_mut()
                                .find(|s| s.key.eq_ignore_ascii_case(sk))
                            {
                                es.max_temp = mt_f;
                            }
                        }
                    } else if let Some(mac_name) = sk.strip_prefix("gcode_macro ") {
                        let lower_mac = mac_name.to_lowercase();
                        if sv.get("rename_existing").is_some() {
                            self.state.rename_existing_macros.insert(lower_mac.clone());
                        }
                        if let Some(gcode) = sv.get("gcode").and_then(|v| v.as_str()) {
                            let params = extract_klipper_macro_params(gcode);
                            if !params.is_empty() {
                                self.state.macro_params.insert(lower_mac, params);
                            }
                        }
                    }
                }
            }
        }

        if let Some(se) = status.get("stepper_enable") {
            if let Some(steppers) = se.get("steppers").and_then(|v| v.as_object()) {
                self.state.steppers_enabled = steppers.values().any(|v| v.as_bool() == Some(true));
            }
        }

        if let Some(zt) = status.get("z_tilt").or_else(|| status.get("z_tilt_ng")) {
            self.state.has_z_tilt = true;
            if let Some(applied) = zt.get("applied").and_then(|v| v.as_bool()) {
                self.state.z_tilt_applied = applied;
            }
        }

        if let Some(qgl) = status.get("quad_gantry_level") {
            self.state.has_qgl = true;
            if let Some(applied) = qgl.get("applied").and_then(|v| v.as_bool()) {
                self.state.qgl_applied = applied;
            }
        }

        if let Some(sta) = status.get("screws_tilt_adjust") {
            self.state.has_screws_tilt = true;
            if let Some(err) = sta.get("error").and_then(|v| v.as_bool()) {
                self.state.screws_tilt_error = err;
            }
            if let Some(entries) = parse_screws_tilt_object(sta, &self.state.screw_names) {
                if !entries.is_empty() {
                    self.state.screws_tilt = entries;
                }
            }
        }
        if let Some(bs) = status.get("bed_screws") {
            self.state.has_bed_screws = true;
            if let Some(act) = bs.get("is_active").and_then(|v| v.as_bool()) {
                self.state.bed_screws_active = act;
            }
            if let Some(st_s) = bs.get("state").and_then(|v| v.as_str()) {
                self.state.bed_screws_state = st_s.to_string();
            }
            if let Some(cur) = bs.get("current_screw") {
                self.state.bed_screws_current =
                    resolve_bed_screw_label(cur, &self.state.bed_screws_names);
            }
        }
        if status.get("axis_twist_compensation").is_some() {
            self.state.has_axis_twist = true;
        }
        if let Some(skew) = status.get("skew_correction") {
            self.state.has_skew_correction = true;
            if let Some(prof) = skew.get("current_profile_name").and_then(|v| v.as_str()) {
                self.state.skew_profile = prof.to_string();
            }
        }
        if status.get("resonance_tester").is_some() {
            self.state.has_resonance_tester = true;
        }

        if let Some(mm) = status.get("mmu_machine") {
            parse_mmu_machine_patch(&mut self.state.mmu, mm);
        }

        if let Some(mmu_val) = status.get("mmu") {
            let was_paused = self.state.mmu.is_effectively_paused();
            parse_mmu_patch(&mut self.state.mmu, mmu_val);
            if !was_paused && self.state.mmu.is_effectively_paused() && self.config.notify_paused {
                let reason = if self.state.mmu.reason_for_pause.is_empty() {
                    "MMU requires attention".to_string()
                } else {
                    self.state.mmu.reason_for_pause.clone()
                };
                send_notification("Happy Hare MMU Paused", &reason, "dialog-warning", true);
            }
        }

        if let Some(obj) = status.as_object() {
            for (k, val) in obj {
                if k.starts_with("temperature_sensor ")
                    || k.starts_with("temperature_fan ")
                    || k.starts_with("heater_generic ")
                    || k.starts_with("temperature_probe ")
                    || k.starts_with("temperature_host ")
                {
                    let raw_name = k.split_once(' ').map(|(_, n)| n).unwrap_or(k);
                    let pretty = prettify_name(raw_name);
                    let temp = val.get("temperature").and_then(|v| v.as_f64());
                    let target = val.get("target").and_then(|v| v.as_f64());
                    // Track chamber / enclosure curve for thermal chart
                    let kl = k.to_lowercase();
                    let is_chamber = (kl.starts_with("heater_generic ")
                        || kl.starts_with("temperature_fan ")
                        || kl.starts_with("temperature_sensor "))
                        && (kl.contains("chamber") || kl.contains("enclosure"));
                    if is_chamber
                        && (self.state.chamber_sensor_key.is_empty()
                            || self.state.chamber_sensor_key == *k)
                    {
                        self.state.chamber_sensor_key = k.clone();
                        self.state.has_chamber_sensor = true;
                        if let Some(t) = temp {
                            self.state.chamber_temp = t as f32;
                        }
                        if let Some(tg) = target {
                            self.state.chamber_target = tg as f32;
                        }
                    }
                    if let Some(existing) =
                        self.state.extra_sensors.iter_mut().find(|s| s.key == *k)
                    {
                        if let Some(t) = temp {
                            existing.temperature = t as f32;
                        }
                        if let Some(tg) = target {
                            existing.target = tg as f32;
                        }
                    } else {
                        let default_max = if k.starts_with("heater_generic ") {
                            120.0
                        } else {
                            80.0
                        };
                        let max_temp = self
                            .state
                            .extra_thermal_max_temps
                            .get(&k.to_lowercase())
                            .copied()
                            .unwrap_or(default_max);
                        let sensor = ExtraSensor {
                            key: k.clone(),
                            name: pretty,
                            temperature: temp.unwrap_or(0.0) as f32,
                            target: target.unwrap_or(0.0) as f32,
                            max_temp,
                        };
                        if k.starts_with("temperature_probe ") {
                            self.state.extra_sensors.insert(0, sensor);
                        } else {
                            self.state.extra_sensors.push(sensor);
                        }
                    }
                } else if let Some(mcu_name) = k.strip_prefix("canbus_stats ") {
                    let rx = val.get("rx_error").and_then(|v| v.as_u64());
                    let tx = val.get("tx_error").and_then(|v| v.as_u64());
                    let retries = val.get("tx_retries").and_then(|v| v.as_u64());
                    let bus_state = val.get("bus_state").and_then(|v| v.as_str());
                    if let Some(existing) =
                        self.state.canbus_stats.iter_mut().find(|c| c.key == *k)
                    {
                        if let Some(v) = rx {
                            existing.rx_error = v as u32;
                        }
                        if let Some(v) = tx {
                            existing.tx_error = v as u32;
                        }
                        if let Some(v) = retries {
                            existing.tx_retries = v as u32;
                        }
                        if let Some(s) = bus_state {
                            existing.bus_state = s.to_string();
                        }
                    } else {
                        self.state.canbus_stats.push(CanbusStat {
                            key: k.clone(),
                            name: mcu_name.to_string(),
                            rx_error: rx.unwrap_or(0) as u32,
                            tx_error: tx.unwrap_or(0) as u32,
                            tx_retries: retries.unwrap_or(0) as u32,
                            bus_state: bus_state.unwrap_or("active").to_string(),
                        });
                    }
                } else if let Some(raw_name) = k
                    .strip_prefix("filament_switch_sensor ")
                    .or_else(|| k.strip_prefix("filament_motion_sensor "))
                {
                    let detected = val.get("filament_detected").and_then(|v| v.as_bool());
                    let enabled = val.get("enabled").and_then(|v| v.as_bool());
                    if let Some(existing) = self
                        .state
                        .filament_sensors
                        .iter_mut()
                        .find(|s| s.name == raw_name)
                    {
                        if let Some(d) = detected {
                            existing.detected = d;
                        }
                        if let Some(e) = enabled {
                            existing.enabled = e;
                        }
                    } else {
                        self.state.filament_sensors.push(FilamentSensor {
                            name: raw_name.to_string(),
                            display_name: prettify_name(raw_name),
                            detected: detected.unwrap_or(false),
                            enabled: enabled.unwrap_or(true),
                        });
                    }
                } else if let Some(raw_name) = k
                    .strip_prefix("output_pin ")
                    .or_else(|| k.strip_prefix("pwm_tool "))
                    .or_else(|| k.strip_prefix("pwm_cycle_time "))
                {
                    if raw_name.starts_with('_') {
                        continue;
                    }
                    let v = val.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let (is_pwm, scale) = self
                        .state
                        .pin_configs
                        .get(&raw_name.to_lowercase())
                        .copied()
                        .unwrap_or((false, 1.0));
                    let pretty = prettify_name(raw_name);
                    if let Some(ep) = self.state.output_pins.iter_mut().find(|p| p.key == raw_name) {
                        ep.value = v;
                        ep.is_pwm = is_pwm;
                        ep.scale = scale;
                    } else {
                        self.state.output_pins.push(OutputPin {
                            key: raw_name.to_string(),
                            name: pretty,
                            value: v,
                            is_pwm,
                            scale,
                        });
                    }
                } else if k.starts_with("fan_generic ")
                    || k.starts_with("heater_fan ")
                    || k.starts_with("controller_fan ")
                {
                    let controllable = k.starts_with("fan_generic ");
                    let raw_name = k.split_once(' ').map(|(_, n)| n).unwrap_or(k);
                    if raw_name.starts_with('_') {
                        continue;
                    }
                    let speed = val.get("speed").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let pretty = prettify_name(raw_name);
                    if let Some(ef) = self.state.extra_fans.iter_mut().find(|f| f.key == raw_name) {
                        ef.speed = speed;
                    } else {
                        self.state.extra_fans.push(ExtraFan {
                            key: raw_name.to_string(),
                            name: pretty,
                            speed,
                            controllable,
                        });
                    }
                }
            }
        }

        if let Some(fan) = status.get("fan") {
            if let Some(s) = fan.get("speed").and_then(|v| v.as_f64()) {
                self.state.fan_speed = s as f32;
            }
        }

        if let Some(mr) = status.get("motion_report") {
            if let Some(lv) = mr.get("live_velocity").and_then(|v| v.as_f64()) {
                self.state.live_velocity = lv as f32;
            }
            if let Some(ev) = mr.get("live_extruder_velocity").and_then(|v| v.as_f64()) {
                self.state.live_extruder_velocity = ev as f32;
            }
        }

        if let Some(th) = status.get("toolhead") {
            if let Some(pos) = th.get("position").and_then(|v| v.as_array()) {
                if pos.len() >= 3 {
                    self.state.pos_x = pos[0].as_f64().unwrap_or(0.0) as f32;
                    self.state.pos_y = pos[1].as_f64().unwrap_or(0.0) as f32;
                    self.state.pos_z = pos[2].as_f64().unwrap_or(0.0) as f32;
                }
            }
            if let Some(amin) = th.get("axis_minimum").and_then(|v| v.as_array()) {
                if amin.len() >= 3 {
                    self.state.axis_min = [
                        amin[0].as_f64().unwrap_or(0.0) as f32,
                        amin[1].as_f64().unwrap_or(0.0) as f32,
                        amin[2].as_f64().unwrap_or(0.0) as f32,
                    ];
                    self.state.has_axis_bounds = true;
                }
            }
            if let Some(amax) = th.get("axis_maximum").and_then(|v| v.as_array()) {
                if amax.len() >= 3 {
                    self.state.axis_max = [
                        amax[0].as_f64().unwrap_or(235.0) as f32,
                        amax[1].as_f64().unwrap_or(235.0) as f32,
                        amax[2].as_f64().unwrap_or(250.0) as f32,
                    ];
                    self.state.has_axis_bounds = true;
                }
            }
            if let Some(ha) = th.get("homed_axes").and_then(|v| v.as_str()) {
                self.state.homed_axes = ha.to_string();
            }
            if let Some(mv) = th.get("max_velocity").and_then(|v| v.as_f64()) {
                self.state.max_velocity = mv as f32;
            }
            if let Some(ma) = th.get("max_accel").and_then(|v| v.as_f64()) {
                self.state.max_accel = ma as f32;
            }
            if let Some(mcr) = th.get("minimum_cruise_ratio").and_then(|v| v.as_f64()) {
                self.state.minimum_cruise_ratio = mcr as f32;
            }
            if let Some(scv) = th.get("square_corner_velocity").and_then(|v| v.as_f64()) {
                self.state.square_corner_velocity = scv as f32;
            }
        }

        if let Some(gm) = status.get("gcode_move") {
            if let Some(sf) = gm.get("speed_factor").and_then(|v| v.as_f64()) {
                self.state.speed_factor = sf as f32;
            }
            if let Some(ef) = gm.get("extrude_factor").and_then(|v| v.as_f64()) {
                self.state.extrude_factor = ef as f32;
            }
            if let Some(gp) = gm.get("gcode_position").and_then(|v| v.as_array()) {
                if gp.len() >= 3 {
                    self.state.gcode_pos = [
                        gp[0].as_f64().unwrap_or(0.0) as f32,
                        gp[1].as_f64().unwrap_or(0.0) as f32,
                        gp[2].as_f64().unwrap_or(0.0) as f32,
                    ];
                }
            }
            if let Some(ho) = gm.get("homing_origin").and_then(|v| v.as_array()) {
                if ho.len() >= 3 {
                    self.state.z_offset = ho[2].as_f64().unwrap_or(0.0) as f32;
                }
            }
        }

        // Track actual printing Z only while extruding during an active print (ignoring PRINT_START,
        // Z-hops, travel moves, pauses, and Happy Hare toolchange parks/purges) so fallback layer
        // calculation never jumps wildly.
        if self.state.print_state != "printing" && self.state.print_state != "paused" {
            self.state.last_extruding_z = 0.0;
        } else if self.state.print_state == "printing"
            && (self.state.print_duration > 0.0 || self.state.filament_used_mm > 0.0)
            && self.state.live_extruder_velocity > 0.01
            && self.state.gcode_pos[2] > 0.0
            && (self.state.mmu.action.is_empty()
                || self.state.mmu.action.eq_ignore_ascii_case("idle"))
            && (self.state.object_height <= 0.0
                || self.state.gcode_pos[2]
                    <= self.state.object_height + self.state.layer_height.max(0.5))
        {
            self.state.last_extruding_z = self.state.gcode_pos[2];
        }
    }

    fn handle_print_transition(&self, old: &str, new: &str) {
        if old == "printing" && new == "complete" && self.config.notify_complete {
            send_notification(
                "Print Complete",
                &format!("Finished printing {}.", self.state.filename),
                "task-complete",
                false,
            );
        } else if (old == "printing" || old == "paused")
            && new == "error"
            && self.config.notify_error
        {
            let detail = if !self.state.print_stats_message.is_empty() {
                format!(
                    "Error during {}: {}",
                    self.state.filename, self.state.print_stats_message
                )
            } else {
                format!("Printer reported an error during {}.", self.state.filename)
            };
            send_notification("Print Error", &detail, "dialog-error", true);
        } else if old == "printing" && new == "paused" && self.config.notify_paused {
            send_notification(
                "Print Paused",
                &format!("Print paused: {}.", self.state.filename),
                "media-playback-pause",
                false,
            );
        }
    }
}

fn legible_color(rgb: [f32; 3], dark: bool) -> Color {
    let lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let (r, g, b) = if dark && lum < 0.25 {
        (
            (rgb[0] + 0.45).min(0.82),
            (rgb[1] + 0.45).min(0.84),
            (rgb[2] + 0.48).min(0.88),
        )
    } else if !dark && lum > 0.80 {
        (
            (rgb[0] * 0.55).max(0.25),
            (rgb[1] * 0.55).max(0.25),
            (rgb[2] * 0.55).max(0.25),
        )
    } else {
        (rgb[0], rgb[1], rgb[2])
    };
    Color::from_rgb_u8((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

pub fn run(
    setup_flag: bool,
    url_override: Option<String>,
    initial_page: i32,
    preflight_file: Option<String>,
) -> Result<(), slint::PlatformError> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to create Tokio runtime");
    let _rt_guard = rt.enter();

    let config = AppConfig::load();
    let show_setup = setup_flag || (!config.setup_completed && url_override.is_none());

    let kde_theme = detect_system_theme();
    let tray = TrayHandle::spawn();
    let (cmd_tx, evt_rx) = spawn_worker();

    #[cfg(target_os = "linux")]
    let _ = slint::set_xdg_app_id("org.kde.layerone");
    let win = AppWindow::new()?;
    win.set_config_path(AppConfig::config_path().display().to_string().into());
    win.set_show_setup(show_setup);
    if (0..=6).contains(&initial_page) {
        win.set_active_page(initial_page);
    }

    let active_prof = config.active_profile();
    win.set_setup_name(active_prof.name.into());
    win.set_setup_url(active_prof.url.into());
    win.set_setup_api_key(active_prof.api_key.into());
    win.set_setup_webcam(active_prof.webcam_url.into());
    win.set_setup_bed_size(config.bed_size_x as i32);
    win.set_theme_mode(match config.theme {
        ThemePreference::FollowKde => 0,
        ThemePreference::Dark => 1,
        ThemePreference::Light => 2,
    });
    win.set_color_scheme(config.color_scheme.to_index());
    win.set_notify_complete(config.notify_complete);
    win.set_notify_error(config.notify_error);
    win.set_notify_paused(config.notify_paused);
    win.set_slicer_watch_dir(config.slicer_watch_dir.clone().into());

    let ctrl = Rc::new(RefCell::new(Controller {
        config,
        kde_theme,
        tray,
        state: PrinterState::default(),
        url_override,
        active_base_url: String::new(),
        cmd_tx,
        evt_rx,
        cam_task: None,
        cam_status: CameraStatus::Idle,
        cam_live: false,
        last_cam_rgb: Arc::new(std::sync::Mutex::new(None)),
        cam_capture_fullres: Arc::new(AtomicBool::new(false)),
        last_cam_fullres: Arc::new(std::sync::Mutex::new(None)),
        scope_stage_active: false,
        scope_trail: VecDeque::with_capacity(48),
        scope_segments: Vec::new(),
        scope_last_fetch_byte: 0,
        scope_last_filename: String::new(),
        preflight_local_path: None,
        pending_watch_dir: Arc::new(std::sync::Mutex::new(None)),
        pending_local_preflight: Arc::new(std::sync::Mutex::new(None)),
        slicer_watch_known: std::collections::HashMap::new(),
        z_pending_delta: 0.0,
        z_pending_ticks: 0,
        soak_samples: VecDeque::with_capacity(190),
        soak_notify_armed: false,
        soak_notified: false,
        editing_profile_id: None,
        files_search: String::new(),
        files_sort_mode: 0,
        config_search: String::new(),
        config_hide_backups: true,
        config_expanded_dirs: std::collections::HashSet::new(),
        config_selected_dir: String::new(),
        config_active_path: String::new(),
        config_loading_path: None,
        config_saving_path: None,
        config_open_after_save: None,
        config_is_image: false,
        config_active_bytes: None,
        config_original_content: String::new(),
        config_line_count: 0,
        config_dirty: false,
        config_nav_stack: Vec::new(),
        config_find_query: String::new(),
        config_find_matches: Vec::new(),
        config_find_idx: 0,
        config_pending_find_section: None,
        macro_search: String::new(),
        console_history: Vec::new(),
        console_hist_idx: None,
        console_filter: String::new(),
        hide_temp_spam: true,
        exclude_hovered_name: None,
        preflight_filename: String::new(),
        preflight_extr_temp: None,
        preflight_bed_temp: None,
        macro_modal_name: String::new(),
        macro_modal_params: Vec::new(),
        mesh_delta_baseline: None,
        pending_open_latest_shaketune: false,
        history_filter_mode: 0,
        history_search: String::new(),
        last_gcode_store_ts: 0.0,
        gcode_store_hydrated: false,
        ttg_draft: Vec::new(),
        mmu_pending_cmds: std::collections::VecDeque::new(),
        mmu_feedback_text: String::new(),
        mmu_feedback_kind: 0,
        probe_cal_active_action: None,
        probe_cal_busy: false,
        probe_cal_status: String::new(),
        probe_cal_kind: 0,
        probe_drift_active: false,
        probe_drive_done: false,
        pending_modal: None,
        toast_ttl: 0,
        sample_counter: 0,
        ui_dirty: true,
        chart_dirty: true,
        mesh_dirty: true,
        exclude_dirty: true,
        thumb_dirty: false,
        hm_opts: HeightmapOptions::default(),
        colorbar_dark: None,
    }));

    {
        let mut c = ctrl.borrow_mut();
        c.apply_theme(&win);
        c.sync_profiles_ui(&win);
        if !show_setup {
            c.apply_active_profile(&win);
        }
        c.sync_ui(&win);
    }

    // Wire First-Boot Setup callbacks
    {
        let w = win.as_weak();
        win.on_setup_test_connection(move || {
            let Some(win) = w.upgrade() else { return };
            let url = AppConfig::normalize_url(win.get_setup_url().as_str());
            let api_key = win.get_setup_api_key().trim().to_string();
            win.set_setup_test_state(1);
            win.set_setup_test_message("Testing connection to Moonraker…".into());
            let w2 = win.as_weak();
            tokio::spawn(async move {
                let res = probe_moonraker(url, api_key).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w2.upgrade() {
                        match res {
                            Ok((host, state, has_mmu)) => {
                                let mmu = if has_mmu { " · Happy Hare MMU detected" } else { "" };
                                win.set_setup_test_state(2);
                                win.set_setup_test_message(
                                    format!("Connected to {host} (Klipper: {state}{mmu})").into(),
                                );
                            }
                            Err(e) => {
                                win.set_setup_test_state(3);
                                win.set_setup_test_message(format!("Connection failed: {e}").into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_setup_save_and_launch(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let name = {
                let s = win.get_setup_name().trim().to_string();
                if s.is_empty() { "My 3D Printer".into() } else { s }
            };
            let url = AppConfig::normalize_url(win.get_setup_url().as_str());
            let api_key = win.get_setup_api_key().trim().to_string();
            let webcam_url = win.get_setup_webcam().trim().to_string();
            let bed = win.get_setup_bed_size().max(100) as f32;

            let prof = PrinterProfile {
                id: "default".into(),
                name,
                url,
                api_key,
                webcam_url,
                console_cleared_at: 0.0,
            };
            if let Some(first) = ctrl.config.profiles.first_mut() {
                *first = prof;
            } else {
                ctrl.config.profiles.push(prof);
            }
            ctrl.config.active_profile_id = ctrl.config.profiles[0].id.clone();
            ctrl.config.bed_size_x = bed;
            ctrl.config.bed_size_y = bed;
            ctrl.config.setup_completed = true;
            ctrl.config.save();

            win.set_show_setup(false);
            win.set_show_gantry(false);
            ctrl.sync_profiles_ui(&win);
            ctrl.apply_active_profile(&win);
            ctrl.toast(&win, "Saved to ~/.config/layerone/config.json");
        });
    }

    // Top bar & Navigation
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_page_selected(move |idx| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if idx == 0 && !win.get_show_gantry() {
                if ctrl.cam_task.is_none() {
                    ctrl.start_camera(&win);
                }
            } else {
                ctrl.stop_camera();
            }
            if idx == 5 {
                if win.get_machine_sub_tab() == 1 {
                    let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
                } else {
                    let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshMcuHealth);
                }
            }
        });
    }

    // Machine sub-tab switcher (0=Host & History, 1=Config Editor)
    {
        let c = Rc::clone(&ctrl);
        win.on_machine_sub_tab_changed(move |tab| {
            if tab == 1 {
                let _ = c.borrow().cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
            } else {
                let _ = c.borrow().cmd_tx.send(MoonrakerCommand::RefreshMcuHealth);
            }
        });
    }

    // Config File Editor callbacks
    {
        let c = Rc::clone(&ctrl);
        win.on_refresh_config_files(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_upload_config_file(move || {
            let (tx, target_dir) = {
                let ctrl = c.borrow();
                (ctrl.cmd_tx.clone(), ctrl.config_selected_dir.clone())
            };
            let w2 = w.clone();
            std::thread::spawn(move || {
                if let Some(local_path) = rfd::FileDialog::new()
                    .set_title("Upload File to Klipper Config")
                    .add_filter(
                        "Config & Images",
                        &["cfg", "conf", "txt", "png", "jpg", "jpeg", "json"],
                    )
                    .add_filter("All Files", &["*"])
                    .pick_file()
                {
                    let name = local_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("file")
                        .to_string();
                    let _ = tx.send(MoonrakerCommand::UploadConfigFile {
                        local_path,
                        target_dir,
                    });
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w2.upgrade() {
                            win.set_toast_text(format!("Uploading {name}…").into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_download_config_file(move || {
            let Some(win) = w.upgrade() else { return };
            let (path, is_img, img_bytes) = {
                let ctrl = c.borrow();
                (
                    ctrl.config_active_path.clone(),
                    ctrl.config_is_image,
                    ctrl.config_active_bytes.clone(),
                )
            };
            if path.is_empty() {
                return;
            }
            let filename = path.rsplit('/').next().unwrap_or(&path).to_string();
            let text_payload = if is_img {
                None
            } else {
                Some(win.get_config_editor_text().to_string())
            };
            let w2 = w.clone();
            std::thread::spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_title("Save Config File")
                    .set_file_name(&filename)
                    .save_file()
                {
                    let res = if is_img {
                        if let Some(bytes) = img_bytes {
                            std::fs::write(&dest, bytes)
                        } else {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "No image data loaded",
                            ))
                        }
                    } else if let Some(txt) = text_payload {
                        std::fs::write(&dest, txt)
                    } else {
                        Ok(())
                    };
                    let msg = match res {
                        Ok(()) => format!("Downloaded {filename}"),
                        Err(e) => format!("Download failed: {e}"),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w2.upgrade() {
                            win.set_toast_text(msg.into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_toggle_config_dir(move |dir| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let d = dir.to_string();
            if !ctrl.config_expanded_dirs.remove(&d) {
                ctrl.config_expanded_dirs.insert(d.clone());
                ctrl.config_selected_dir = d;
            } else {
                ctrl.config_selected_dir.clear();
            }
            ctrl.sync_config_files_ui(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_search_changed(move |q| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config_search = q.to_string();
            ctrl.sync_config_files_ui(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_toggle_config_backups(move |hide| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config_hide_backups = hide;
            ctrl.sync_config_files_ui(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_config_file(move |path| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let p = path.to_string();
            if p == ctrl.config_active_path {
                return;
            }
            if ctrl.config_dirty && !ctrl.config_active_path.is_empty() {
                let cur = ctrl.config_active_path.clone();
                ctrl.pending_modal = Some(ConfirmAction::DiscardConfigAndOpen(p));
                win.set_modal_title("Discard Unsaved Changes?".into());
                win.set_modal_body(
                    format!("You have unsaved edits in \"{cur}\". Discard them and open the selected file?")
                        .into(),
                );
                win.set_modal_confirm_label("Discard & Open".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
                return;
            }
            ctrl.config_loading_path = Some(p.clone());
            ctrl.config_selected_dir = p
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            win.set_config_busy(true);
            win.set_config_status_str(format!("Loading {p}…").into());
            ctrl.sync_config_files_ui(&win);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(p));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_content_edited(move |text| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let s = text.as_str();
            let dirty = s != ctrl.config_original_content;
            if ctrl.config_dirty != dirty {
                ctrl.config_dirty = dirty;
                win.set_config_dirty(dirty);
            }
            let lc = s.split('\n').count().max(1);
            if lc != ctrl.config_line_count {
                ctrl.config_line_count = lc;
                win.set_config_line_numbers(build_line_numbers(s).into());
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_config_include(move |target| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let p = target.to_string();
            if p.is_empty() || p == ctrl.config_active_path {
                return;
            }
            if ctrl.config_dirty && !ctrl.config_active_path.is_empty() {
                let cur = ctrl.config_active_path.clone();
                ctrl.pending_modal = Some(ConfirmAction::DiscardConfigAndOpen(p));
                win.set_modal_title("Discard Unsaved Changes?".into());
                win.set_modal_body(
                    format!("You have unsaved edits in \"{cur}\". Discard them and follow include?")
                        .into(),
                );
                win.set_modal_confirm_label("Discard & Open".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
                return;
            }
            if !ctrl.config_active_path.is_empty() {
                let cur = ctrl.config_active_path.clone();
                ctrl.config_nav_stack.push(cur);
                if ctrl.config_nav_stack.len() > 25 {
                    ctrl.config_nav_stack.remove(0);
                }
            }
            ctrl.config_loading_path = Some(p.clone());
            ctrl.config_selected_dir = p
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            win.set_config_busy(true);
            win.set_config_status_str(format!("Loading {p}…").into());
            ctrl.sync_config_files_ui(&win);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(p));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_go_back(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let Some(prev) = ctrl.config_nav_stack.pop() else {
                win.set_config_can_go_back(false);
                return;
            };
            if ctrl.config_dirty && !ctrl.config_active_path.is_empty() {
                let cur = ctrl.config_active_path.clone();
                ctrl.pending_modal = Some(ConfirmAction::DiscardConfigAndOpen(prev));
                win.set_modal_title("Discard Unsaved Changes?".into());
                win.set_modal_body(
                    format!("You have unsaved edits in \"{cur}\". Discard them and go back?")
                        .into(),
                );
                win.set_modal_confirm_label("Discard & Go Back".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
                return;
            }
            win.set_config_can_go_back(!ctrl.config_nav_stack.is_empty());
            ctrl.config_loading_path = Some(prev.clone());
            ctrl.config_selected_dir = prev
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            win.set_config_busy(true);
            win.set_config_status_str(format!("Loading {prev}…").into());
            ctrl.sync_config_files_ui(&win);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(prev));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_create_config_file(move |raw_path| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Creating config files is disabled during an active print");
                return;
            }
            let existing: Vec<&str> = ctrl
                .state
                .config_files
                .iter()
                .map(|f| f.path.as_str())
                .collect();
            let path = match validate_new_config_path(raw_path.as_str(), &existing) {
                Ok(p) => p,
                Err(msg) => {
                    ctrl.toast(&win, msg);
                    return;
                }
            };
            ctrl.config_saving_path = Some(path.clone());
            ctrl.config_open_after_save = Some(path.clone());
            win.set_config_busy(true);
            win.set_config_status_str(format!("Creating {path}…").into());
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SaveConfigFile {
                path: path.clone(),
                content: format!("# {path}\n"),
                restart_firmware: false,
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_delete_config_file(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Deleting config files is disabled during an active print");
                return;
            }
            let path = ctrl.config_active_path.clone();
            if path.is_empty() || is_protected_config(&path) {
                ctrl.toast(&win, "Core Klipper/Moonraker config files cannot be deleted");
                return;
            }
            ctrl.pending_modal = Some(ConfirmAction::DeleteConfigFile(path.clone()));
            win.set_modal_title("Delete Config File?".into());
            win.set_modal_body(
                format!(
                    "Permanently delete \"{path}\" from Moonraker config?\n\nWarning: If this file is referenced by an [include ...] in printer.cfg, Klipper will report a config error on next restart."
                )
                .into(),
            );
            win.set_modal_confirm_label("Delete File".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_restore_config_backup(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Restoring backups is disabled during an active print");
                return;
            }
            let path = ctrl.config_active_path.clone();
            if path.is_empty() || !is_klipper_backup(&path) || ctrl.config_is_image {
                return;
            }
            ctrl.pending_modal = Some(ConfirmAction::RestoreBackupAsPrinterCfg(path.clone()));
            win.set_modal_title("Restore Backup as printer.cfg?".into());
            win.set_modal_body(
                format!(
                    "Overwrite printer.cfg with \"{path}\"?\n\nWARNING: This rolls back the #*# SAVE_CONFIG block (Z-offset, PID tunes, bed meshes, and probe calibration). A Firmware Restart will be required afterward."
                )
                .into(),
            );
            win.set_modal_confirm_label("Restore printer.cfg".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_find_changed(move |q| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config_find_query = q.to_string();
            ctrl.config_find_idx = 0;
            let text = win.get_config_editor_text().to_string();
            ctrl.rebuild_config_highlights(&win, &text);
            if let Some(&line) = ctrl.config_find_matches.first() {
                ctrl.jump_config_to_line(&win, line);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_find_next(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config_find_matches.is_empty() {
                return;
            }
            ctrl.config_find_idx = (ctrl.config_find_idx + 1) % ctrl.config_find_matches.len();
            let line = ctrl.config_find_matches[ctrl.config_find_idx];
            let text = win.get_config_editor_text().to_string();
            ctrl.rebuild_config_highlights(&win, &text);
            ctrl.jump_config_to_line(&win, line);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_find_prev(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config_find_matches.is_empty() {
                return;
            }
            ctrl.config_find_idx = if ctrl.config_find_idx == 0 {
                ctrl.config_find_matches.len() - 1
            } else {
                ctrl.config_find_idx - 1
            };
            let line = ctrl.config_find_matches[ctrl.config_find_idx];
            let text = win.get_config_editor_text().to_string();
            ctrl.rebuild_config_highlights(&win, &text);
            ctrl.jump_config_to_line(&win, line);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_jump_to_line(move |line_idx| {
            if let Some(win) = w.upgrade() {
                c.borrow().jump_config_to_line(&win, line_idx.max(0) as usize);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_config_switch_edit_mode(move |edit| {
            let Some(win) = w.upgrade() else { return };
            let text = win.get_config_editor_text().to_string();
            if edit {
                win.set_config_line_numbers(build_line_numbers(&text).into());
            } else {
                c.borrow_mut().rebuild_config_highlights(&win, &text);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_revert_config_file(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config_active_path.is_empty() || ctrl.config_is_image {
                return;
            }
            let orig = ctrl.config_original_content.clone();
            let line_nums = build_line_numbers(&orig);
            ctrl.config_line_count = orig.split('\n').count().max(1);
            ctrl.config_dirty = false;
            win.set_config_editor_text(orig.clone().into());
            win.set_config_line_numbers(line_nums.into());
            ctrl.rebuild_config_highlights(&win, &orig);
            win.set_config_dirty(false);
            win.set_config_status_str("Reverted unsaved changes".into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_config_file(move |restart_firmware| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config_active_path.is_empty()
                || ctrl.config_is_image
                || ctrl.config_saving_path.is_some()
            {
                return;
            }
            if restart_firmware
                && matches!(ctrl.state.print_state.as_str(), "printing" | "paused")
            {
                ctrl.toast(
                    &win,
                    "Save & Restart disabled during active print (use Save instead)",
                );
                return;
            }
            let path = ctrl.config_active_path.clone();
            ctrl.config_saving_path = Some(path.clone());
            let content = win.get_config_editor_text().to_string();
            win.set_config_busy(true);
            win.set_config_status_str(
                if restart_firmware {
                    format!("Saving {path} & restarting firmware…")
                } else {
                    format!("Saving {path}…")
                }
                .into(),
            );
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SaveConfigFile {
                path,
                content,
                restart_firmware,
            });
        });
    }

    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_cycle_profile(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config.profiles.len() <= 1 {
                return;
            }
            let pos = ctrl
                .config
                .profiles
                .iter()
                .position(|p| p.id == ctrl.config.active_profile_id)
                .unwrap_or(0);
            let next = (pos + 1) % ctrl.config.profiles.len();
            let next_id = ctrl.config.profiles[next].id.clone();
            ctrl.switch_profile_clean(&win, next_id, false);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_profile_switcher(move || {
            let Some(win) = w.upgrade() else { return };
            let (items, to_probe) = {
                let ctrl = c.borrow();
                let st = &ctrl.state;
                let active_id = ctrl.config.active_profile_id.clone();
                let mut items = Vec::with_capacity(ctrl.config.profiles.len());
                let mut probes = Vec::new();
                for (idx, p) in ctrl.config.profiles.iter().enumerate() {
                    let is_active = p.id == active_id;
                    let (status, tier) = if is_active {
                        if !st.connection.is_connected() {
                            ("Offline".into(), 3)
                        } else if st.print_state == "printing" {
                            (
                                format!(
                                    "Printing {:.0}% · {:.0}°C",
                                    st.effective_progress() * 100.0,
                                    st.extruder_temp
                                ),
                                1,
                            )
                        } else if st.print_state == "paused" {
                            (format!("Paused · {:.0}°C", st.extruder_temp), 2)
                        } else if st.klippy_state != "ready" {
                            (format!("Klippy {} · {:.0}°C", st.klippy_state, st.extruder_temp), 2)
                        } else {
                            (format!("Idle · {:.0}°C", st.extruder_temp), 0)
                        }
                    } else {
                        probes.push((idx, AppConfig::normalize_url(&p.url), p.api_key.clone()));
                        ("Checking…".into(), 3)
                    };
                    items.push(ProfileStatusItem {
                        id: p.id.clone().into(),
                        name: p.name.clone().into(),
                        url: p.url.clone().into(),
                        active: is_active,
                        status: status.into(),
                        tier,
                    });
                }
                (items, probes)
            };
            win.set_profile_statuses(ModelRc::new(VecModel::from(items)));
            for (idx, url, api_key) in to_probe {
                let w_p = w.clone();
                tokio::spawn(async move {
                    let (status, tier) = probe_profile_status(url, api_key).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_p.upgrade() {
                            let model = win.get_profile_statuses();
                            if let Some(mut item) = model.row_data(idx) {
                                item.status = status.into();
                                item.tier = tier;
                                model.set_row_data(idx, item);
                            }
                        }
                    });
                });
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_switch_to_profile(move |id| {
            let Some(win) = w.upgrade() else { return };
            c.borrow_mut().switch_profile_clean(&win, id.to_string(), false);
        });
    }

    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_reconnect(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::Reconnect);
            ctrl.toast(&win, "Reconnecting to Moonraker…");
        });
    }

    // Print & Safety Controls
    {
        let c = Rc::clone(&ctrl);
        win.on_pause_print(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::PausePrint);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_resume_print(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::ResumePrint);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_cancel_print(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let fname = ctrl.state.filename.clone();
            ctrl.pending_modal = Some(ConfirmAction::CancelPrint);
            win.set_modal_title("Cancel Current Print?".into());
            win.set_modal_body(format!("Are you sure you want to cancel \"{fname}\"?").into());
            win.set_modal_confirm_label("Cancel Print".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_start_print(move |path| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Cannot start a new print while a job is active");
                return;
            }
            if !ctrl.state.connection.is_connected() || ctrl.state.klippy_state != "ready" {
                ctrl.toast(&win, "Printer is not ready to start a print");
                return;
            }
            ctrl.open_preflight_modal(&win, path.to_string(), 1);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_confirm_preflight_print(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if !ctrl.state.connection.is_connected() || ctrl.state.klippy_state != "ready" {
                ctrl.toast(&win, "Printer is not ready to start a print");
                return;
            }
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Cannot start a new print while a job is active");
                return;
            }
            let fname = ctrl.preflight_filename.clone();
            if let Some(local_path) = ctrl.preflight_local_path.take() {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::UploadGcode {
                    local_path,
                    start_print: true,
                });
                ctrl.toast(&win, format!("Uploading & starting {fname}…"));
                win.set_active_page(0);
            } else if !fname.is_empty() {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::StartPrint(fname));
                win.set_active_page(0);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_preflight_preheat(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if !ctrl.state.connection.is_connected() || ctrl.state.klippy_state != "ready" {
                ctrl.toast(&win, "Printer is not ready to preheat");
                return;
            }
            let mut cmds = Vec::new();
            let mut parts = Vec::new();
            if let Some(bed) = ctrl.preflight_bed_temp {
                let t = bed.clamp(0.0, ctrl.state.bed_max_temp.max(80.0));
                cmds.push(format!("SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET={t:.0}"));
                parts.push(format!("Bed {t:.0}°C"));
            }
            if let Some(ext) = ctrl.preflight_extr_temp {
                let t = ext.clamp(0.0, ctrl.state.extruder_max_temp.max(200.0));
                cmds.push(format!("SET_HEATER_TEMPERATURE HEATER=extruder TARGET={t:.0}"));
                parts.push(format!("Ext {t:.0}°C"));
            }
            for cmd in cmds {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
            }
            if !parts.is_empty() {
                ctrl.toast(&win, &format!("Preheating: {}", parts.join(" · ")));
                win.set_active_page(0);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_reprint_last_job(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if !ctrl.state.connection.is_connected() || ctrl.state.klippy_state != "ready" {
                ctrl.toast(&win, "Printer is not ready to start a print");
                return;
            }
            let fname = ctrl.state.filename.clone();
            if !fname.is_empty() {
                ctrl.open_preflight_modal(&win, fname, 1);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_config_warning(move |msg| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let section = extract_warning_section(msg.as_str());
            win.set_active_page(5);
            win.set_machine_sub_tab(1);
            let target = "printer.cfg".to_string();
            if ctrl.config_active_path == target && !ctrl.config_is_image && !ctrl.config_dirty {
                if let Some(sec) = section {
                    let text = win.get_config_editor_text().to_string();
                    let query = format!("[{sec}]");
                    ctrl.config_find_query = query.clone();
                    ctrl.config_find_idx = 0;
                    win.set_config_find_query(query.into());
                    ctrl.rebuild_config_highlights(&win, &text);
                    if let Some(&line_idx) = ctrl.config_find_matches.first() {
                        ctrl.jump_config_to_line(&win, line_idx);
                    } else {
                        ctrl.config_find_query = sec.clone();
                        win.set_config_find_query(sec.into());
                        ctrl.rebuild_config_highlights(&win, &text);
                        if let Some(&line_idx) = ctrl.config_find_matches.first() {
                            ctrl.jump_config_to_line(&win, line_idx);
                        }
                    }
                }
                return;
            }
            ctrl.config_pending_find_section = section;
            ctrl.config_loading_path = Some(target.clone());
            ctrl.config_selected_dir.clear();
            win.set_config_busy(true);
            win.set_config_status_str("Loading printer.cfg…".into());
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(target));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_estop(move || {
            let Some(win) = w.upgrade() else { return };
            c.borrow_mut().pending_modal = Some(ConfirmAction::EmergencyStop);
            win.set_modal_title("Trigger Emergency Stop?".into());
            win.set_modal_body("Immediately halts all heaters and motors via Klipper M112. Any active print will be lost.".into());
            win.set_modal_confirm_label("Trigger Emergency Stop".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_modal_dismiss(move || {
            c.borrow_mut().pending_modal = None;
            if let Some(win) = w.upgrade() {
                win.set_modal_visible(false);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_prompt_dismiss(move || {
            let mut ctrl = c.borrow_mut();
            ctrl.state.action_prompt.clear();
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(
                "RESPOND TYPE=command MSG=\"action:prompt_end\"".into(),
            ));
            if let Some(win) = w.upgrade() {
                win.set_prompt_visible(false);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_prompt_action(move |gcode| {
            let s = gcode.trim();
            if !s.is_empty() {
                let mut ctrl = c.borrow_mut();
                let upper = s.to_uppercase();
                if upper.starts_with("MMU_") && ctrl.state.connection.is_connected() {
                    let lbl = mmu_command_label(&upper, s);
                    ctrl.mmu_pending_cmds.push_back((s.to_string(), lbl.clone()));
                    ctrl.mmu_feedback_text = lbl.clone();
                    ctrl.mmu_feedback_kind = 2;
                    ctrl.ui_dirty = true;
                    if let Some(win) = w.upgrade() {
                        ctrl.toast(&win, lbl);
                        ctrl.sync_ui(&win);
                    }
                }
                let _ = ctrl
                    .cmd_tx
                    .send(MoonrakerCommand::SendGcode(s.to_string()));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_modal_accept(move || {
            let Some(win) = w.upgrade() else { return };
            win.set_modal_visible(false);
            let mut ctrl = c.borrow_mut();
            if let Some(action) = ctrl.pending_modal.take() {
                match action {
                    ConfirmAction::EmergencyStop => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::EmergencyStop);
                    }
                    ConfirmAction::FirmwareRestart => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::FirmwareRestart);
                        ctrl.toast(&win, "Restarting Klipper firmware…");
                    }
                    ConfirmAction::CancelPrint => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::CancelPrint);
                    }
                    ConfirmAction::DeleteFile(path) => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::DeleteGcode(path));
                    }
                    ConfirmAction::ExcludeObject(name) => {
                        let q = quote_klipper_param(&name);
                        let _ = ctrl
                            .cmd_tx
                            .send(MoonrakerCommand::SendGcode(format!("EXCLUDE_OBJECT NAME={q}")));
                        ctrl.toast(&win, format!("Excluded {name}"));
                    }
                    ConfirmAction::RemoveMesh(prof) => {
                        if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                            ctrl.toast(&win, "Cannot remove bed mesh during active print");
                            return;
                        }
                        let clean = prof.trim().replace('"', "");
                        let cmd = if clean.contains(' ') {
                            format!("BED_MESH_PROFILE REMOVE=\"{clean}\"")
                        } else {
                            format!("BED_MESH_PROFILE REMOVE={clean}")
                        };
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
                        // Immediately reflect removal in local state (Klipper patch will confirm)
                        ctrl.state.bed_mesh.profiles.retain(|p| p != &clean);
                        ctrl.state.bed_mesh.profile_matrices.remove(&clean);
                        ctrl.state.bed_mesh.profile_bounds.remove(&clean);
                        if ctrl.state.bed_mesh.profile_name == clean {
                            ctrl.state.bed_mesh.profile_name.clear();
                            ctrl.state.bed_mesh.matrix.clear();
                            ctrl.state.bed_mesh.probed_matrix.clear();
                            ctrl.state.bed_mesh.mesh_matrix.clear();
                            ctrl.state.bed_mesh.is_preview_only = false;
                            ctrl.state.bed_mesh.user_cleared = true;
                            ctrl.state.bed_mesh.min_z = 0.0;
                            ctrl.state.bed_mesh.max_z = 0.0;
                            ctrl.state.bed_mesh.variance = 0.0;
                        }
                        ctrl.mesh_dirty = true;
                        ctrl.ui_dirty = true;
                        ctrl.toast(
                            &win,
                            format!("Removed profile \"{clean}\" (use Save Config to persist)"),
                        );
                    }
                    ConfirmAction::DiscardConfigAndOpen(p) => {
                        ctrl.config_dirty = false;
                        ctrl.config_loading_path = Some(p.clone());
                        ctrl.config_selected_dir = p
                            .rsplit_once('/')
                            .map(|(d, _)| d.to_string())
                            .unwrap_or_default();
                        win.set_config_dirty(false);
                        win.set_config_busy(true);
                        win.set_config_status_str(format!("Loading {p}…").into());
                        ctrl.sync_config_files_ui(&win);
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(p));
                    }
                    ConfirmAction::DiscardConfigAndSwitchProfile(id) => {
                        ctrl.switch_profile_clean(&win, id, true);
                    }
                    ConfirmAction::DeleteConfigFile(path) => {
                        win.set_config_busy(true);
                        win.set_config_status_str(format!("Deleting {path}…").into());
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::DeleteConfigFile(path));
                    }
                    ConfirmAction::RestoreBackupAsPrinterCfg(backup_path) => {
                        let content = win.get_config_editor_text().to_string();
                        ctrl.config_saving_path = Some("printer.cfg".into());
                        win.set_config_busy(true);
                        win.set_config_status_str(
                            format!("Restoring {backup_path} → printer.cfg…").into(),
                        );
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::SaveConfigFile {
                            path: "printer.cfg".into(),
                            content,
                            restart_firmware: false,
                        });
                        ctrl.toast(
                            &win,
                            "Restored backup to printer.cfg — run Firmware Restart when ready",
                        );
                    }
                    ConfirmAction::RunMacro(mac) => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(mac.clone()));
                        ctrl.toast(&win, format!("Running macro {mac}"));
                    }
                    ConfirmAction::SaveConfig => {
                        if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                            ctrl.toast(&win, "Save Config disabled during active print");
                            return;
                        }
                        let _ = ctrl
                            .cmd_tx
                            .send(MoonrakerCommand::SendGcode("SAVE_CONFIG".into()));
                        ctrl.toast(&win, "Saving config & restarting Klipper…");
                    }
                    ConfirmAction::PowerOffHot(device) => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::SetPowerDevice {
                            device: device.clone(),
                            on: false,
                        });
                        ctrl.toast(&win, format!("Powering off {device}…"));
                    }
                    ConfirmAction::HostReboot => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::HostReboot);
                    }
                    ConfirmAction::HostShutdown => {
                        let _ = ctrl.cmd_tx.send(MoonrakerCommand::HostShutdown);
                    }
                }
            }
        });
    }

    // Save Config, Delete file, Exclude object, Host Reboot/Shutdown modals
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_save_config(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Save Config disabled during active print");
                return;
            }
            ctrl.pending_modal = Some(ConfirmAction::SaveConfig);
            win.set_modal_title("Save Configuration & Restart?".into());
            let body = if !ctrl.state.save_config_pending_items.is_empty() {
                format!(
                    "Write pending Klipper changes to printer.cfg and restart firmware now?\n\nPending sections: {}",
                    ctrl.state.save_config_pending_items.join(", ")
                )
            } else {
                "Write pending Klipper changes (Z-offset, bed mesh, PID, etc.) to printer.cfg and restart firmware now?".to_string()
            };
            win.set_modal_body(body.into());
            win.set_modal_confirm_label("Save & Restart".into());
            win.set_modal_danger(false);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_run_macro(move |mac| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let m = mac.to_string();
            if let Some(params) = ctrl.state.macro_params.get(&m.to_lowercase()).cloned() {
                if !params.is_empty() {
                    ctrl.macro_modal_name = m.clone();
                    ctrl.macro_modal_params =
                        params.iter().map(|p| (p.clone(), String::new())).collect();
                    let fields: Vec<MacroParamField> = params
                        .into_iter()
                        .map(|p| MacroParamField {
                            name: p.into(),
                            value: "".into(),
                        })
                        .collect();
                    win.set_macro_modal_name(m.into());
                    win.set_macro_modal_params(ModelRc::new(VecModel::from(fields)));
                    win.set_macro_modal_visible(true);
                    return;
                }
            }
            if ctrl.state.print_state == "printing" {
                ctrl.pending_modal = Some(ConfirmAction::RunMacro(m.clone()));
                win.set_modal_title("Run Macro While Printing?".into());
                win.set_modal_body(
                    format!("A print is currently active. Are you sure you want to execute macro \"{m}\"?")
                        .into(),
                );
                win.set_modal_confirm_label("Run Macro".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
            } else {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(m));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_macro_param_edited(move |idx, val| {
            let mut ctrl = c.borrow_mut();
            if let Some(entry) = ctrl.macro_modal_params.get_mut(idx as usize) {
                entry.1 = val.to_string();
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_execute_macro_with_params(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.macro_modal_name.is_empty() {
                return;
            }
            let cmd = build_macro_command(&ctrl.macro_modal_name, &ctrl.macro_modal_params);
            if ctrl.state.print_state == "printing" {
                ctrl.pending_modal = Some(ConfirmAction::RunMacro(cmd.clone()));
                win.set_modal_title("Run Macro While Printing?".into());
                win.set_modal_body(
                    format!("A print is currently active. Are you sure you want to execute \"{cmd}\"?")
                        .into(),
                );
                win.set_modal_confirm_label("Run Macro".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
            } else {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd.clone()));
                ctrl.toast(&win, format!("Running {cmd}"));
            }
        });
    }
    {
        let w = win.as_weak();
        win.on_gate_edit_hex_changed(move |hex| {
            let Some(win) = w.upgrade() else { return };
            if let Some([r, g, b]) = parse_color_string(hex.as_str()) {
                win.set_gate_edit_preview_color(Color::from_rgb_u8(
                    (r * 255.0).round() as u8,
                    (g * 255.0).round() as u8,
                    (b * 255.0).round() as u8,
                ));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_delete_file(move |path| {
            let Some(win) = w.upgrade() else { return };
            let p_str = path.to_string();
            let mut ctrl = c.borrow_mut();
            if p_str == ctrl.state.filename
                && matches!(ctrl.state.print_state.as_str(), "printing" | "paused")
            {
                ctrl.toast(&win, "Cannot delete the active print file");
                return;
            }
            ctrl.pending_modal = Some(ConfirmAction::DeleteFile(p_str.clone()));
            win.set_modal_title("Delete G-Code File?".into());
            win.set_modal_body(format!("Permanently delete \"{p_str}\" from the printer?").into());
            win.set_modal_confirm_label("Delete File".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_exclude_object(move |name| {
            let Some(win) = w.upgrade() else { return };
            let n = name.to_string();
            c.borrow_mut().pending_modal = Some(ConfirmAction::ExcludeObject(n.clone()));
            win.set_modal_title("Exclude Object Mid-Print?".into());
            win.set_modal_body(
                format!("Stop printing \"{n}\" while continuing all other parts on the bed?")
                    .into(),
            );
            win.set_modal_confirm_label("Exclude Object".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_reboot(move || {
            let Some(win) = w.upgrade() else { return };
            c.borrow_mut().pending_modal = Some(ConfirmAction::HostReboot);
            win.set_modal_title("Reboot Host?".into());
            win.set_modal_body("Reboot the Raspberry Pi / Klipper host machine now?".into());
            win.set_modal_confirm_label("Reboot".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_shutdown(move || {
            let Some(win) = w.upgrade() else { return };
            c.borrow_mut().pending_modal = Some(ConfirmAction::HostShutdown);
            win.set_modal_title("Shutdown Host?".into());
            win.set_modal_body("Power off the Klipper host machine safely?".into());
            win.set_modal_confirm_label("Shutdown".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }

    // Happy Hare v4 Gate Map Editor & TTG Map callbacks
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_edit_gate(move |idx| {
            let Some(win) = w.upgrade() else { return };
            let ctrl = c.borrow();
            if let Some(g) = ctrl.state.mmu.gates.get(idx as usize) {
                let r_u8 = (g.color_rgb[0] * 255.0).round() as u8;
                let g_u8 = (g.color_rgb[1] * 255.0).round() as u8;
                let b_u8 = (g.color_rgb[2] * 255.0).round() as u8;
                let hex = if g.has_color {
                    format!("{r_u8:02x}{g_u8:02x}{b_u8:02x}")
                } else {
                    String::new()
                };
                win.set_gate_edit_index(idx);
                win.set_gate_edit_name(g.name.clone().into());
                win.set_gate_edit_material(g.material.clone().into());
                win.set_gate_edit_temp(
                    if g.temperature > 0 {
                        g.temperature.to_string()
                    } else {
                        "210".into()
                    }
                    .into(),
                );
                win.set_gate_edit_color_hex(hex.into());
                win.set_gate_edit_preview_color(Color::from_rgb_u8(r_u8, g_u8, b_u8));
                win.set_gate_edit_status(g.status.clamp(-1, 2));
                win.set_gate_edit_endless_group(g.endless_spool_group.max(0));
                win.set_gate_editor_visible(true);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_mesh_toggle_delta(move |baseline| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let b = baseline.trim().to_string();
            if b.is_empty() {
                ctrl.mesh_delta_baseline = None;
                win.set_mesh_delta_baseline("".into());
                ctrl.mesh_dirty = true;
                ctrl.ui_dirty = true;
                ctrl.render_heightmap_now(&win);
                return;
            }
            match compute_mesh_delta(
                &ctrl.state.bed_mesh,
                &b,
                ctrl.config.bed_size_x,
                ctrl.config.bed_size_y,
            ) {
                Ok(_) => {
                    ctrl.mesh_delta_baseline = Some(b.clone());
                    win.set_mesh_delta_baseline(b.into());
                    ctrl.mesh_dirty = true;
                    ctrl.ui_dirty = true;
                    ctrl.render_heightmap_now(&win);
                }
                Err(msg) => {
                    ctrl.toast(&win, msg);
                }
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_latest_shaketune(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.pending_open_latest_shaketune = true;
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
            ctrl.toast(&win, "Locating latest Shake&Tune plot…");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_clear_gate_edit(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let idx = win.get_gate_edit_index();
            if ctrl.state.print_state == "printing" || idx == ctrl.state.mmu.active_gate {
                ctrl.toast(&win, "Cannot clear active/loaded gate or while printing");
                return;
            }
            let cmd = format!(
                "MMU_GATE_MAP GATE={idx} AVAILABLE=0 TEMP=-1 MATERIAL=\"\" COLOR=\"\" NAME=\"\" SPOOLID=-1 QUIET=1"
            );
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
            ctrl.toast(&win, format!("Cleared Happy Hare Gate {idx}"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_swap_gate_with(move |other_idx| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let idx_a = win.get_gate_edit_index();
            let idx_b = other_idx;
            if ctrl.state.print_state == "printing"
                || idx_a == ctrl.state.mmu.active_gate
                || idx_b == ctrl.state.mmu.active_gate
                || idx_a == idx_b
            {
                ctrl.toast(&win, "Cannot swap loaded gate or while printing");
                return;
            }
            let (Some(ga), Some(gb)) = (
                ctrl.state.mmu.gates.get(idx_a as usize).cloned(),
                ctrl.state.mmu.gates.get(idx_b as usize).cloned(),
            ) else {
                return;
            };
            let fmt_gate_cmd = |target_idx: i32, src: &MmuGate| -> String {
                let fmt_val = |v: &str| {
                    let clean = v.trim().replace(['"', ';', '\r', '\n'], "");
                    if clean.is_empty() || clean.contains(' ') {
                        format!("\"{clean}\"")
                    } else {
                        clean
                    }
                };
                let hex = if src.has_color {
                    format!(
                        "{:02x}{:02x}{:02x}",
                        (src.color_rgb[0] * 255.0).round() as u8,
                        (src.color_rgb[1] * 255.0).round() as u8,
                        (src.color_rgb[2] * 255.0).round() as u8
                    )
                } else {
                    String::new()
                };
                let temp = if src.temperature > 0 { src.temperature } else { -1 };
                let sid = if src.spool_id > 0 { src.spool_id } else { -1 };
                format!(
                    "MMU_GATE_MAP GATE={target_idx} AVAILABLE={} TEMP={temp} MATERIAL={} COLOR={} NAME={} SPOOLID={sid} QUIET=1",
                    src.status,
                    fmt_val(&src.material),
                    fmt_val(&hex),
                    fmt_val(&src.name),
                )
            };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(fmt_gate_cmd(idx_a, &gb)));
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(fmt_gate_cmd(idx_b, &ga)));

            // Also swap endless_spool_group so Happy Hare never auto-splices the wrong polymer on runout
            if ga.endless_spool_group != gb.endless_spool_group && !ctrl.state.mmu.gates.is_empty() {
                let groups: Vec<String> = ctrl
                    .state
                    .mmu
                    .gates
                    .iter()
                    .map(|g| {
                        let gi = g.index as i32;
                        if gi == idx_a {
                            gb.endless_spool_group.max(0).to_string()
                        } else if gi == idx_b {
                            ga.endless_spool_group.max(0).to_string()
                        } else {
                            g.endless_spool_group.max(0).to_string()
                        }
                    })
                    .collect();
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "MMU_ENDLESS_SPOOL GROUPS=\"{}\" QUIET=1",
                    groups.join(",")
                )));
            }
            ctrl.toast(&win, format!("Swapped Gate {idx_a} ↔ Gate {idx_b} (incl. ES group)"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_dismiss_announcement(move |entry_id| {
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::DismissAnnouncement(entry_id.to_string()));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_history_filter_changed(move |mode| {
            let mut ctrl = c.borrow_mut();
            ctrl.history_filter_mode = mode;
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_history_search_changed(move |q| {
            let mut ctrl = c.borrow_mut();
            ctrl.history_search = q.to_string();
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_export_history_csv(move || {
            let ts = Local::now().format("%Y%m%d-%H%M%S");
            let default_file = format!("layerone-history-{ts}.csv");
            let (csv, count) = {
                let ctrl = c.borrow();
                (
                    format_history_csv(&ctrl.state.history_jobs),
                    ctrl.state.history_jobs.len(),
                )
            };
            let w_done = w.clone();
            std::thread::spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_title("Export Print History CSV")
                    .set_file_name(&default_file)
                    .add_filter("CSV", &["csv"])
                    .save_file()
                {
                    let msg = match std::fs::write(&dest, csv) {
                        Ok(()) => format!("Exported {count} history jobs to CSV"),
                        Err(e) => format!("CSV export failed: {e}"),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_done.upgrade() {
                            win.set_toast_text(msg.into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_klippy_log(move || {
            let ts = Local::now().format("%Y%m%d-%H%M%S");
            let default_file = format!("klippy-{ts}.log");
            let tx = c.borrow().cmd_tx.clone();
            let w_done = w.clone();
            std::thread::spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_title("Save klippy.log")
                    .set_file_name(&default_file)
                    .add_filter("Log Files", &["log", "txt"])
                    .save_file()
                {
                    let _ = tx.send(MoonrakerCommand::DownloadKlippyLog(dest));
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_done.upgrade() {
                            win.set_toast_text("Streaming klippy.log to disk…".into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_open_shutdown_cfg(move |path| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let p = path.to_string();
            if p.is_empty() {
                return;
            }
            win.set_active_page(5);
            win.set_machine_sub_tab(1);
            ctrl.config_loading_path = Some(p.clone());
            ctrl.config_selected_dir = p
                .rsplit_once('/')
                .map(|(d, _)| d.to_string())
                .unwrap_or_default();
            win.set_config_busy(true);
            win.set_config_status_str(format!("Loading {p}…").into());
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshConfigFiles);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::ReadConfigFile(p));
        });
    }
    {
        let w = win.as_weak();
        win.on_test_editor_connection(move || {
            let Some(win) = w.upgrade() else { return };
            let url = AppConfig::normalize_url(win.get_editor_url().as_str());
            let api_key = win.get_editor_api_key().trim().to_string();
            win.set_editor_test_state(1);
            win.set_editor_test_message("Testing connection to Moonraker…".into());
            let w2 = win.as_weak();
            tokio::spawn(async move {
                let res = probe_moonraker(url, api_key).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w2.upgrade() {
                        match res {
                            Ok((host, state, has_mmu)) => {
                                win.set_editor_test_state(2);
                                let mmu_note = if has_mmu { " · Happy Hare MMU detected!" } else { "" };
                                win.set_editor_test_message(
                                    format!("Connected to {host} (Klippy: {state}){mmu_note}").into(),
                                );
                            }
                            Err(e) => {
                                win.set_editor_test_state(3);
                                win.set_editor_test_message(format!("Connection failed: {e}").into());
                            }
                        }
                    }
                });
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_gate_edit(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let idx = win.get_gate_edit_index();
            let clean_tok = |s: &str| {
                s.trim()
                    .replace(['"', ';', '\r', '\n'], "")
            };
            let name = clean_tok(win.get_gate_edit_name().as_str());
            let mat = clean_tok(win.get_gate_edit_material().as_str());
            let temp = win
                .get_gate_edit_temp()
                .trim()
                .parse::<i32>()
                .unwrap_or(210);
            let hex = clean_tok(win.get_gate_edit_color_hex().trim().trim_start_matches('#'));
            let status = win.get_gate_edit_status();
            let es_group = win.get_gate_edit_endless_group();

            // Happy Hare v3/v4 MMU_GATE_MAP syntax (matches Mainsail):
            // uses AVAILABLE= (not STATUS=), sends explicit empty strings when cleared
            let fmt_val = |v: &str| {
                if v.is_empty() || v.contains(' ') {
                    format!("\"{v}\"")
                } else {
                    v.to_string()
                }
            };
            let cmd = format!(
                "MMU_GATE_MAP GATE={idx} AVAILABLE={status} TEMP={temp} MATERIAL={} COLOR={} NAME={} QUIET=1",
                fmt_val(&mat),
                fmt_val(&hex),
                fmt_val(&name),
            );
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));

            // Only update Endless Spool groups if this gate's group actually changed
            let group_changed = ctrl
                .state
                .mmu
                .gates
                .iter()
                .find(|g| g.index as i32 == idx)
                .map(|g| g.endless_spool_group != es_group)
                .unwrap_or(false);
            if group_changed && !ctrl.state.mmu.gates.is_empty() {
                let groups: Vec<String> = ctrl
                    .state
                    .mmu
                    .gates
                    .iter()
                    .map(|g| {
                        if g.index as i32 == idx {
                            es_group.to_string()
                        } else {
                            g.endless_spool_group.to_string()
                        }
                    })
                    .collect();
                if !groups.is_empty() {
                    let gstr = groups.join(",");
                    let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                        "MMU_ENDLESS_SPOOL GROUPS=\"{gstr}\" QUIET=1"
                    )));
                }
            }

            win.set_gate_editor_visible(false);
            ctrl.toast(&win, format!("Updated Gate {idx} via MMU_GATE_MAP"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_cycle_ttg(move |tool| {
            let mut ctrl = c.borrow_mut();
            let n_gates = ctrl.state.mmu.gates.len().max(1) as i32;
            if ctrl.ttg_draft.len() != ctrl.state.mmu.ttg_map.len() {
                ctrl.ttg_draft = ctrl.state.mmu.ttg_map.clone();
            }
            if let Some(slot) = ctrl.ttg_draft.get_mut(tool as usize) {
                *slot = if *slot < 0 { 0 } else { (*slot + 1) % n_gates };
                ctrl.ui_dirty = true;
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_apply_ttg(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let map = if ctrl.ttg_draft.is_empty() {
                ctrl.state.mmu.ttg_map.clone()
            } else {
                ctrl.ttg_draft.clone()
            };
            if !map.is_empty() {
                let s = map
                    .iter()
                    .map(|g| g.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                ctrl.state.mmu.ttg_map = map.clone();
                ctrl.ttg_draft.clear();
                ctrl.ui_dirty = true;
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "MMU_TTG_MAP MAP={s} QUIET=1"
                )));
                ctrl.toast(&win, format!("Applied TTG Map: {s}"));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_reset_ttg(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.ttg_draft.clear();
            ctrl.ui_dirty = true;
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(
                "MMU_TTG_MAP RESET=1 QUIET=1".into(),
            ));
            ctrl.toast(&win, "Reset TTG Map to defaults");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_macro_search_changed(move |q| {
            let mut ctrl = c.borrow_mut();
            ctrl.macro_search = q.to_string();
            ctrl.ui_dirty = true;
        });
    }

    // Console temp-spam filter
    {
        let c = Rc::clone(&ctrl);
        win.on_toggle_temp_filter(move |on| {
            let mut ctrl = c.borrow_mut();
            ctrl.hide_temp_spam = on;
            ctrl.ui_dirty = true;
        });
    }

    // Output Pins, Extra Fans, Limits, PA & Retraction
    {
        let c = Rc::clone(&ctrl);
        win.on_set_output_pin(move |key, pct| {
            let ctrl = c.borrow();
            let (is_pwm, scale) = ctrl
                .state
                .output_pins
                .iter()
                .find(|p| p.key == key.as_str())
                .map(|p| (p.is_pwm, p.scale))
                .unwrap_or((false, 1.0));
            let val = if is_pwm {
                (pct / 100.0).clamp(0.0, 1.0) * scale
            } else if pct >= 50.0 {
                scale
            } else {
                0.0
            };
            let qkey = quote_klipper_param(&key);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_PIN PIN={qkey} VALUE={val:.2}"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_extra_fan(move |key, pct| {
            let val = (pct / 100.0).clamp(0.0, 1.0);
            let qkey = quote_klipper_param(&key);
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_FAN_SPEED FAN={qkey} SPEED={val:.2}"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_extra_thermal(move |kind, key, target| {
            let qkey = quote_klipper_param(&key);
            let t = target.max(0.0);
            let cmd = match kind.as_str() {
                "heater_generic" => {
                    format!("SET_HEATER_TEMPERATURE HEATER={qkey} TARGET={t:.0}")
                }
                "temperature_fan" => {
                    format!("SET_TEMPERATURE_FAN_TARGET TEMPERATURE_FAN={qkey} TARGET={t:.0}")
                }
                _ => return,
            };
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_velocity_limit(move |kind, val| {
            let cmd = match kind.as_str() {
                "vel" => format!("SET_VELOCITY_LIMIT VELOCITY={val:.0}"),
                "accel" => format!("SET_VELOCITY_LIMIT ACCEL={val:.0}"),
                "cruise" => format!(
                    "SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO={:.2}",
                    clamp_cruise_ratio(val)
                ),
                "scv" => format!("SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY={val:.1}"),
                _ => return,
            };
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_pa(move |pa| {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_PRESSURE_ADVANCE ADVANCE={pa:.4}"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_retraction(move |len, spd| {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_RETRACTION RETRACT_LENGTH={len:.2} RETRACT_SPEED={spd:.0}"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_pid_calibrate(move |heater, target| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "PID calibration is disabled during an active print");
                return;
            }
            let h = quote_klipper_param(&heater);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "PID_CALIBRATE HEATER={h} TARGET={target:.0}"
            )));
            ctrl.toast(&win, format!("Running PID calibration for {heater} at {target:.0}°C"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_mesh_action(move |action, name| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Bed mesh actions are disabled during an active print");
                return;
            }
            let trimmed = name.trim();
            let qname = quote_klipper_param(trimmed);
            let cmd = match action.as_str() {
                "calibrate" => {
                    if trimmed.is_empty() {
                        "BED_MESH_CALIBRATE".to_string()
                    } else {
                        format!("BED_MESH_CALIBRATE PROFILE={qname}")
                    }
                }
                "scan" => {
                    if trimmed.is_empty() {
                        "BED_MESH_CALIBRATE METHOD=scan HORIZONTAL_MOVE_Z=2".to_string()
                    } else {
                        format!("BED_MESH_CALIBRATE METHOD=scan HORIZONTAL_MOVE_Z=2 PROFILE={qname}")
                    }
                }
                "rapid_scan" => {
                    if trimmed.is_empty() {
                        "BED_MESH_CALIBRATE METHOD=rapid_scan HORIZONTAL_MOVE_Z=2".to_string()
                    } else {
                        format!(
                            "BED_MESH_CALIBRATE METHOD=rapid_scan HORIZONTAL_MOVE_Z=2 PROFILE={qname}"
                        )
                    }
                }
                "load" => {
                    let target = if trimmed.is_empty() { "default" } else { trimmed };
                    ctrl.state.bed_mesh.user_cleared = false;
                    format!("BED_MESH_PROFILE LOAD={}", quote_klipper_param(target))
                }
                "save" => {
                    let target = if trimmed.is_empty() { "default" } else { trimmed };
                    format!("BED_MESH_PROFILE SAVE={}", quote_klipper_param(target))
                }
                _ => return,
            };
            if action == "calibrate" || action == "scan" || action == "rapid_scan" || action == "load" {
                ctrl.state.bed_mesh.user_cleared = false;
                if ctrl.mesh_delta_baseline.is_some() {
                    ctrl.mesh_delta_baseline = None;
                    win.set_mesh_delta_baseline("".into());
                }
            }
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_set_filament_sensor(move |name, on| {
            let mut ctrl = c.borrow_mut();
            let flag = if on { 1 } else { 0 };
            let qname = quote_klipper_param(&name);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_FILAMENT_SENSOR SENSOR={qname} ENABLE={flag}"
            )));
            if let Some(win) = w.upgrade() {
                ctrl.toast(
                    &win,
                    format!(
                        "{} {}",
                        prettify_name(name.as_str()),
                        if on { "enabled" } else { "disabled" }
                    ),
                );
            }
        });
    }

    // Native KDE File Picker Upload
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_upload_file(move || {
            let tx = c.borrow().cmd_tx.clone();
            let w2 = w.clone();
            std::thread::spawn(move || {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("G-Code", &["gcode", "gco", "g"])
                    .set_title("Upload G-Code to Moonraker")
                    .pick_file()
                {
                    let _ = tx.send(MoonrakerCommand::UploadGcode {
                        local_path: path,
                        start_print: false,
                    });
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w2.upgrade() {
                            win.set_toast_text("Uploading G-code…".into());
                        }
                    });
                }
            });
        });
    }

    // Machine: Refresh, Update Manager, Service Restarts
    {
        let c = Rc::clone(&ctrl);
        win.on_refresh_machine(move || {
            let ctrl = c.borrow();
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshHostStats);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshUpdates);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshHistory);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshMcuHealth);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_trigger_update(move |name| {
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Updates disabled during active print");
                }
                return;
            }
            let _ = ctrl
                .cmd_tx
                .send(MoonrakerCommand::TriggerUpdate(name.to_string()));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_restart_service(move |svc| {
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Cannot restart services during active print");
                }
                return;
            }
            let _ = ctrl
                .cmd_tx
                .send(MoonrakerCommand::RestartService(svc.to_string()));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_clear_probe_accuracy(move || {
            let mut ctrl = c.borrow_mut();
            ctrl.state.probe_accuracy = crate::state::ProbeAccuracyState::default();
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_probe_cal_action(move |action| {
            let act = action.to_string();
            let mut ctrl = c.borrow_mut();
            let Some(win) = w.upgrade() else { return };
            if !ctrl.state.connection.is_connected() {
                ctrl.toast(&win, "Not connected to Moonraker");
                return;
            }
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Calibration is disabled during an active print");
                return;
            }
            let cx = (ctrl.state.axis_min[0] + ctrl.state.axis_max[0]) * 0.5;
            let cy = (ctrl.state.axis_min[1] + ctrl.state.axis_max[1]) * 0.5;
            let ha = ctrl.state.homed_axes.to_lowercase();
            let homed = ha.contains('x') && ha.contains('y') && ha.contains('z');
            let chip = quote_klipper_param(&ctrl.state.probe.chip_name);
            let temp_name = quote_klipper_param(&ctrl.state.probe.temp_probe_name);

            let (gcode, status_msg, set_busy) = match act.as_str() {
                "tap_prepare" => {
                    let g = if homed {
                        format!("G90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000")
                    } else {
                        format!("G28\nG90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000")
                    };
                    (
                        g,
                        if homed {
                            "Moving nozzle to bed center (Z = 5 mm)…".to_string()
                        } else {
                            "Homing & moving nozzle to bed center (Z = 5 mm)…".to_string()
                        },
                        true,
                    )
                }
                "tap_guess" => (
                    "PROBE_EDDY_CURRENT_TAP_CALIBRATE TAP=guess".to_string(),
                    "Running initial tap… watch nozzle & keep E-STOP ready".to_string(),
                    true,
                ),
                "tap_refine_verify" => (
                    "PROBE_EDDY_CURRENT_TAP_CALIBRATE TAP=refine\nPROBE_EDDY_CURRENT_TAP_CALIBRATE TAP=verify".to_string(),
                    "Refining threshold & running 5 verification taps…".to_string(),
                    true,
                ),
                "eddy_pos_20" => {
                    let g = if homed {
                        format!("G90\nG1 X{cx:.1} Y{cy:.1} Z20 F3000")
                    } else {
                        format!("G28\nG90\nG1 X{cx:.1} Y{cy:.1} Z20 F3000")
                    };
                    (
                        g,
                        "Positioning Eddy coil at bed center (Z = 20 mm)…".to_string(),
                        true,
                    )
                }
                "eddy_drive" => {
                    ctrl.probe_drive_done = false;
                    (
                        format!("LDC_CALIBRATE_DRIVE_CURRENT CHIP={chip}"),
                        "Calibrating Eddy drive current…".to_string(),
                        true,
                    )
                }
                "eddy_z_paper" => {
                    let g = if homed {
                        format!("G90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000\nPROBE_EDDY_CURRENT_CALIBRATE CHIP={chip}")
                    } else {
                        format!("G28\nG90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000\nPROBE_EDDY_CURRENT_CALIBRATE CHIP={chip}")
                    };
                    (
                        g,
                        "Homing & starting Eddy Z-height calibration (paper test)…".to_string(),
                        true,
                    )
                }
                "eddy_z_tap" => {
                    let g = if homed {
                        format!("G90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000\nPROBE_EDDY_CURRENT_CALIBRATE CHIP={chip} MANUAL_METHOD=tap")
                    } else {
                        format!("G28\nG90\nG1 X{cx:.1} Y{cy:.1} Z5 F3000\nPROBE_EDDY_CURRENT_CALIBRATE CHIP={chip} MANUAL_METHOD=tap")
                    };
                    (
                        g,
                        "Running hands-free Eddy Z-height calibration via Tap…".to_string(),
                        true,
                    )
                }
                _ if act.starts_with("eddy_drift_tap") => {
                    let mut parts = act.split(':');
                    let _ = parts.next();
                    let target = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(56);
                    let step = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(4);
                    ctrl.probe_drift_active = true;
                    (
                        format!("TEMPERATURE_PROBE_CALIBRATE PROBE={temp_name} TARGET={target} STEP={step} MANUAL_METHOD=tap"),
                        format!("Auto thermal drift calibration active (sampling every {step}°C up to {target}°C via Tap)…"),
                        false,
                    )
                }
                _ if act.starts_with("eddy_drift_manual") => {
                    let mut parts = act.split(':');
                    let _ = parts.next();
                    let target = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(56);
                    let step = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(4);
                    ctrl.probe_drift_active = true;
                    (
                        format!("TEMPERATURE_PROBE_CALIBRATE PROBE={temp_name} TARGET={target} STEP={step}"),
                        format!("Manual thermal drift active — complete paper tests every {step}°C up to {target}°C…"),
                        false,
                    )
                }
                "eddy_drift_next" => (
                    "TEMPERATURE_PROBE_NEXT".to_string(),
                    "Taking next thermal drift sample…".to_string(),
                    false,
                ),
                "eddy_drift_complete" => (
                    "TEMPERATURE_PROBE_COMPLETE".to_string(),
                    "Completing thermal drift calibration…".to_string(),
                    true,
                ),
                "eddy_drift_abort" => {
                    ctrl.probe_drift_active = false;
                    (
                        "ABORT".to_string(),
                        "Aborting calibration…".to_string(),
                        true,
                    )
                }
                _ => return,
            };

            ctrl.probe_cal_active_action = Some((act, gcode.clone()));
            ctrl.probe_cal_busy = set_busy;
            ctrl.probe_cal_status = status_msg;
            ctrl.probe_cal_kind = 2;
            ctrl.ui_dirty = true;
            ctrl.sync_ui(&win);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(gcode));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_request_remove_mesh(move |prof| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Cannot remove bed mesh during active print");
                return;
            }
            let p_str = prof.to_string();
            ctrl.pending_modal = Some(ConfirmAction::RemoveMesh(p_str.clone()));
            win.set_modal_title("Remove Bed Mesh Profile?".into());
            win.set_modal_body(format!("Remove saved bed mesh profile \"{p_str}\"?").into());
            win.set_modal_confirm_label("Remove Profile".into());
            win.set_modal_danger(true);
            win.set_modal_visible(true);
        });
    }

    // Heaters, Motion, Console, Camera
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_cooldown(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Cooldown disabled during active print");
                return;
            }
            let _ = ctrl
                .cmd_tx
                .send(MoonrakerCommand::SendGcode("TURN_OFF_HEATERS".into()));
            ctrl.toast(&win, "Heaters turned off");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_firmware_restart(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.pending_modal = Some(ConfirmAction::FirmwareRestart);
                win.set_modal_title("Restart Klipper Firmware?".into());
                win.set_modal_body(
                    "A print is currently active. Restarting firmware will immediately abort the print and turn off heaters."
                        .into(),
                );
                win.set_modal_confirm_label("Restart Firmware".into());
                win.set_modal_danger(true);
                win.set_modal_visible(true);
                return;
            }
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::FirmwareRestart);
            ctrl.toast(&win, "Restarting Klipper firmware…");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_home_axes(move |axes| {
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Homing disabled during active print");
                }
                return;
            }
            let a = axes.trim();
            let cmd = if a.is_empty() {
                "G28".to_string()
            } else {
                format!("G28 {a}")
            };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_jog_axis(move |axis, dist| {
            let mut ctrl = c.borrow_mut();
            if ctrl.state.print_state == "printing" {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Jogging disabled while printing");
                }
                return;
            }
            let feed = if axis == "Z" { 600 } else { 6000 };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SAVE_GCODE_STATE NAME=_layerone_jog\nG91\nG1 {axis}{dist:.2} F{feed}\nRESTORE_GCODE_STATE NAME=_layerone_jog"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_move_absolute(move |axis, val| {
            if let Ok(pos) = val.trim().parse::<f32>() {
                let mut ctrl = c.borrow_mut();
                if ctrl.state.print_state == "printing" {
                    if let Some(win) = w.upgrade() {
                        ctrl.toast(&win, "Absolute move disabled while printing");
                    }
                    return;
                }
                let feed = if axis == "Z" { 600 } else { 6000 };
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "SAVE_GCODE_STATE NAME=_layerone_move\nG90\nG1 {axis}{pos:.2} F{feed}\nRESTORE_GCODE_STATE NAME=_layerone_move"
                )));
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, format!("Moving {axis} → {pos:.2} mm"));
                }
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_center_bed(move || {
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Center Bed disabled during active print");
                }
                return;
            }
            let (cx, cy) = if ctrl.state.has_axis_bounds {
                (
                    (ctrl.state.axis_min[0] + ctrl.state.axis_max[0]) * 0.5,
                    (ctrl.state.axis_min[1] + ctrl.state.axis_max[1]) * 0.5,
                )
            } else {
                (ctrl.config.bed_size_x * 0.5, ctrl.config.bed_size_y * 0.5)
            };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SAVE_GCODE_STATE NAME=_layerone_center\nG90\nG1 X{cx:.1} Y{cy:.1} F6000\nRESTORE_GCODE_STATE NAME=_layerone_center"
            )));
            if let Some(win) = w.upgrade() {
                ctrl.toast(&win, format!("Centering bed ({cx:.0}, {cy:.0})"));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_disable_steppers(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Motors Off disabled during active print");
                return;
            }
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode("M84".into()));
            ctrl.toast(&win, "Stepper motors disabled");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_screws_tilt(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                ctrl.toast(&win, "Screws Tilt disabled during active print");
                return;
            }
            let _ = ctrl
                .cmd_tx
                .send(MoonrakerCommand::SendGcode("SCREWS_TILT_CALCULATE".into()));
            ctrl.toast(&win, "Running SCREWS_TILT_CALCULATE…");
        });
    }
    // Interactive Bed Mesh Heightmap callbacks
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_set_mode(move |is_3d| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.view = if is_3d {
                HeightmapView::Surface3D
            } else {
                HeightmapView::TopDown2D
            };
            ctrl.hm_opts.hover_uv = None;
            win.set_hm_is_3d(is_3d);
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_preset_camera(move |preset| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            match preset.as_str() {
                "front" => {
                    ctrl.hm_opts.yaw_deg = 0.0;
                    ctrl.hm_opts.pitch_deg = 22.0;
                }
                "side" => {
                    ctrl.hm_opts.yaw_deg = -90.0;
                    ctrl.hm_opts.pitch_deg = 22.0;
                }
                _ => {
                    ctrl.hm_opts.yaw_deg = -40.0;
                    ctrl.hm_opts.pitch_deg = 24.0;
                    ctrl.hm_opts.z_scale = 1.0;
                    win.set_hm_z_scale_str("1.0×".into());
                }
            }
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_toggle_wireframe(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.show_wireframe = !ctrl.hm_opts.show_wireframe;
            win.set_hm_wireframe(ctrl.hm_opts.show_wireframe);
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_toggle_zero_plane(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.show_zero_plane = !ctrl.hm_opts.show_zero_plane;
            win.set_hm_zero_plane(ctrl.hm_opts.show_zero_plane);
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_toggle_contours(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.show_contours = !ctrl.hm_opts.show_contours;
            win.set_hm_contours(ctrl.hm_opts.show_contours);
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_toggle_values(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.show_values = !ctrl.hm_opts.show_values;
            win.set_hm_values(ctrl.hm_opts.show_values);
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_move_to(move |u, v| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.state.print_state == "printing" {
                ctrl.toast(&win, "Cannot move nozzle while printing");
                return;
            }
            let ha = ctrl.state.homed_axes.to_lowercase();
            if !ha.contains('x') || !ha.contains('y') {
                ctrl.toast(&win, "Home X & Y before moving nozzle");
                return;
            }
            ctrl.hm_opts.bed_x = ctrl.config.bed_size_x;
            ctrl.hm_opts.bed_y = ctrl.config.bed_size_y;
            if let Some((bx, by)) = map_2d_uv_to_bed_xy(&ctrl.state.bed_mesh, &ctrl.hm_opts, u, v) {
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "SAVE_GCODE_STATE NAME=_layerone_hm_move\nG90\nG1 X{bx:.1} Y{by:.1} F6000\nRESTORE_GCODE_STATE NAME=_layerone_hm_move"
                )));
                ctrl.toast(&win, format!("Moving nozzle → X{bx:.1} Y{by:.1}"));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_toggle_matrix_source(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.use_mesh_matrix = !ctrl.hm_opts.use_mesh_matrix;
            win.set_hm_use_interpolated(ctrl.hm_opts.use_mesh_matrix);
            ctrl.ui_dirty = true;
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_adjust_z_scale(move |delta| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.z_scale = (ctrl.hm_opts.z_scale + delta).clamp(0.4, 3.5);
            win.set_hm_z_scale_str(format!("{:.1}×", ctrl.hm_opts.z_scale).into());
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_orbit(move |dx, dy| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.yaw_deg = (ctrl.hm_opts.yaw_deg + dx * 0.55) % 360.0;
            ctrl.hm_opts.pitch_deg = (ctrl.hm_opts.pitch_deg + dy * 0.45).clamp(8.0, 86.0);
            ctrl.hm_opts.hover_uv = None;
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hm_hover(move |u, v| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.hm_opts.hover_uv = if u >= 0.0 && v >= 0.0 && u <= 1.0 && v <= 1.0 {
                Some((u, v))
            } else {
                None
            };
            ctrl.render_heightmap_now(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_adjust_z_offset(move |delta| {
            let ctrl = c.borrow();
            let homed_all = ctrl.state.homed_axes.to_lowercase() == "xyz";
            let cmd = if homed_all {
                format!("SET_GCODE_OFFSET Z_ADJUST={delta:+.3} MOVE=1")
            } else {
                format!("SET_GCODE_OFFSET Z_ADJUST={delta:+.3}")
            };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_z_offset(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            // Mainsail rule: apply babystepping to probe or endstop FIRST (never raw SAVE_CONFIG!)
            let cmd = if ctrl.state.z_offset_uses_probe
                || (!ctrl.state.has_axis_bounds && ctrl.state.has_z_offset_apply_probe)
            {
                if ctrl.state.probe.kind == "eddy" && ctrl.state.cal_status.tap_threshold.is_some()
                {
                    "Z_OFFSET_APPLY_PROBE METHOD=tap"
                } else {
                    "Z_OFFSET_APPLY_PROBE"
                }
            } else {
                "Z_OFFSET_APPLY_ENDSTOP"
            };
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd.into()));
            let target_note = if cmd == "Z_OFFSET_APPLY_PROBE METHOD=tap" {
                " (saves to tap_z_offset)"
            } else {
                ""
            };
            if ctrl.state.print_state == "printing" {
                ctrl.toast(
                    &win,
                    format!("Applied Z-offset via {cmd}{target_note} — click Save Config after print finishes"),
                );
            } else {
                ctrl.toast(
                    &win,
                    format!("Applied Z-offset via {cmd}{target_note} — click amber Save Config to persist"),
                );
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_fan(move |pct| {
            let pwm = (pct.clamp(0.0, 100.0) * 2.55).round() as u32;
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::SendGcode(format!("M106 S{pwm}")));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_speed(move |pct| {
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::SendGcode(format!("M220 S{pct:.0}")));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_set_flow(move |pct| {
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::SendGcode(format!("M221 S{pct:.0}")));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_extrude(move |len| {
            let mut ctrl = c.borrow_mut();
            if ctrl.state.print_state == "printing" {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Manual extrusion disabled while printing");
                }
                return;
            }
            if !ctrl.state.can_extrude {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, "Extruder below minimum extrude temperature");
                }
                return;
            }
            let max_d = ctrl.state.max_extrude_only_distance.max(10.0);
            if len.abs() * ctrl.state.extrude_factor > max_d {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(
                        &win,
                        format!("Exceeds max_extrude_only_distance ({max_d:.0} mm)"),
                    );
                }
                return;
            }
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SAVE_GCODE_STATE NAME=_layerone_extrude\nM83\nG1 E{len:.1} F300\nRESTORE_GCODE_STATE NAME=_layerone_extrude"
            )));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_send_gcode(move |cmd| {
            let s = cmd.trim();
            if !s.is_empty() {
                let mut ctrl = c.borrow_mut();
                if ctrl.console_history.last().map(|x| x.as_str()) != Some(s) {
                    ctrl.console_history.push(s.to_string());
                    if ctrl.console_history.len() > 80 {
                        ctrl.console_history.remove(0);
                    }
                }
                ctrl.console_hist_idx = None;
                let upper = s.to_uppercase();
                let is_active_print =
                    matches!(ctrl.state.print_state.as_str(), "printing" | "paused");
                let is_destructive_during_print = upper.starts_with("BED_MESH_CALIBRATE")
                    || upper == "BED_MESH_CLEAR"
                    || upper.starts_with("PROBE_CALIBRATE")
                    || upper.starts_with("PROBE_EDDY_CURRENT_CALIBRATE")
                    || upper.starts_with("PROBE_EDDY_CURRENT_TAP_CALIBRATE")
                    || upper.starts_with("PROBE_EDDY_NG_")
                    || upper.starts_with("LDC_CALIBRATE_DRIVE_CURRENT")
                    || upper.starts_with("TEMPERATURE_PROBE_CALIBRATE")
                    || upper.starts_with("BEACON_CALIBRATE")
                    || upper.starts_with("BEACON_AUTO_CALIBRATE")
                    || upper.starts_with("CARTOGRAPHER_CALIBRATE")
                    || upper.starts_with("CARTOGRAPHER_TOUCH_CALIBRATE")
                    || upper.starts_with("Z_TILT_ADJUST")
                    || upper.starts_with("QUAD_GANTRY_LEVEL")
                    || upper.starts_with("SCREWS_TILT_CALCULATE")
                    || upper.starts_with("BED_SCREWS_ADJUST")
                    || upper.starts_with("AXIS_TWIST_COMPENSATION_CALIBRATE")
                    || upper.starts_with("PID_CALIBRATE")
                    || upper.starts_with("SHAPER_CALIBRATE")
                    || upper.starts_with("TEST_RESONANCES")
                    || upper.starts_with("MEASURE_AXES_NOISE")
                    || upper.starts_with("LOAD_CELL_CALIBRATE")
                    || upper.starts_with("LOAD_CELL_TEST_TAP")
                    || upper.starts_with("LOAD_CELL_DIAGNOSTIC")
                    || upper.starts_with("DELTA_CALIBRATE")
                    || upper.starts_with("AXES_SHAPER_CALIBRATION")
                    || upper.starts_with("COMPARE_BELTS_RESPONSES")
                    || upper.starts_with("CREATE_VIBRATIONS_PROFILE")
                    || upper == "SAVE_CONFIG"
                    || upper == "RESTART"
                    || upper == "FIRMWARE_RESTART";
                if is_active_print && is_destructive_during_print {
                    if let Some(win) = w.upgrade() {
                        ctrl.toast(&win, format!("{s} is disabled during an active print"));
                    }
                    return;
                }
                if upper == "BED_MESH_CLEAR" {
                    let bm = &mut ctrl.state.bed_mesh;
                    bm.profile_name.clear();
                    bm.matrix.clear();
                    bm.probed_matrix.clear();
                    bm.mesh_matrix.clear();
                    bm.has_bounds = false;
                    bm.is_preview_only = false;
                    bm.user_cleared = true;
                    bm.min_z = 0.0;
                    bm.max_z = 0.0;
                    bm.variance = 0.0;
                    ctrl.mesh_dirty = true;
                    ctrl.ui_dirty = true;
                } else if upper.starts_with("BED_MESH_PROFILE LOAD=")
                    || upper.starts_with("BED_MESH_CALIBRATE")
                {
                    ctrl.state.bed_mesh.user_cleared = false;
                } else if upper.starts_with("MMU_") {
                    if !ctrl.state.connection.is_connected() {
                        if let Some(win) = w.upgrade() {
                            ctrl.toast(&win, "Not connected to Moonraker");
                        }
                        return;
                    }
                    let lbl = mmu_command_label(&upper, s);
                    ctrl.mmu_pending_cmds.push_back((s.to_string(), lbl.clone()));
                    ctrl.mmu_feedback_text = lbl.clone();
                    ctrl.mmu_feedback_kind = 2;
                    ctrl.ui_dirty = true;
                    if let Some(win) = w.upgrade() {
                        ctrl.toast(&win, lbl);
                        ctrl.sync_ui(&win);
                    }
                }
                let _ = ctrl
                    .cmd_tx
                    .send(MoonrakerCommand::SendGcode(s.to_string()));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_console_history_prev(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.console_history.is_empty() {
                return;
            }
            let next_idx = match ctrl.console_hist_idx {
                None => ctrl.console_history.len() - 1,
                Some(i) => i.saturating_sub(1),
            };
            ctrl.console_hist_idx = Some(next_idx);
            win.set_console_input(ctrl.console_history[next_idx].clone().into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_console_history_next(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let Some(i) = ctrl.console_hist_idx else {
                return;
            };
            if i + 1 < ctrl.console_history.len() {
                ctrl.console_hist_idx = Some(i + 1);
                win.set_console_input(ctrl.console_history[i + 1].clone().into());
            } else {
                ctrl.console_hist_idx = None;
                win.set_console_input("".into());
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_clear_console(move || {
            let mut ctrl = c.borrow_mut();
            let now_ts = chrono::Utc::now().timestamp_millis() as f64 / 1000.0;
            let clear_ts = now_ts.max(ctrl.last_gcode_store_ts);
            let active_id = ctrl.config.active_profile_id.clone();
            if let Some(p) = ctrl.config.profiles.iter_mut().find(|p| p.id == active_id) {
                p.console_cleared_at = clear_ts;
            }
            ctrl.config.save();
            ctrl.state.console.clear();
            ctrl.ui_dirty = true;
            if let Some(win) = w.upgrade() {
                ctrl.sync_ui(&win);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_apply_ext_target(move |val| {
            if let Ok(t) = val.trim().parse::<f32>() {
                let ctrl = c.borrow();
                let max_t = if ctrl.state.extruder_max_temp > 0.0 {
                    ctrl.state.extruder_max_temp
                } else {
                    250.0
                };
                if t > 0.0 && ctrl.state.extruder_min_temp > 0.0 && t < ctrl.state.extruder_min_temp
                {
                    return;
                }
                let clamped = if t <= 0.0 { 0.0 } else { t.clamp(0.0, max_t) };
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "SET_HEATER_TEMPERATURE HEATER=extruder TARGET={clamped:.0}"
                )));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_apply_bed_target(move |val| {
            if let Ok(t) = val.trim().parse::<f32>() {
                let ctrl = c.borrow();
                let max_t = if ctrl.state.bed_max_temp > 0.0 {
                    ctrl.state.bed_max_temp
                } else {
                    100.0
                };
                if t > 0.0 && ctrl.state.bed_min_temp > 0.0 && t < ctrl.state.bed_min_temp {
                    return;
                }
                let clamped = if t <= 0.0 { 0.0 } else { t.clamp(0.0, max_t) };
                let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                    "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET={clamped:.0}"
                )));
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_apply_preset(move |ext, bed| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.state.print_state == "printing" {
                ctrl.toast(&win, "Preheat presets disabled while printing");
                return;
            }
            let max_e = if ctrl.state.extruder_max_temp > 0.0 {
                ctrl.state.extruder_max_temp
            } else {
                250.0
            };
            let max_b = if ctrl.state.bed_max_temp > 0.0 {
                ctrl.state.bed_max_temp
            } else {
                100.0
            };
            let e_clamped = ext.clamp(0.0, max_e);
            let b_clamped = bed.clamp(0.0, max_b);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(format!(
                "SET_HEATER_TEMPERATURE HEATER=extruder TARGET={e_clamped:.0}\nSET_HEATER_TEMPERATURE HEATER=heater_bed TARGET={b_clamped:.0}"
            )));
            ctrl.toast(&win, format!("Preheating to {e_clamped:.0}°C / {b_clamped:.0}°C"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_retry_camera(move || {
            if let Some(win) = w.upgrade() {
                c.borrow_mut().start_camera(&win);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_stage_changed(move |show_gantry| {
            let mut ctrl = c.borrow_mut();
            ctrl.scope_stage_active = show_gantry;
            if show_gantry {
                ctrl.stop_camera();
                if let Some(win) = w.upgrade() {
                    ctrl.update_nozzle_scope(&win);
                }
            } else if let Some(win) = w.upgrade() {
                ctrl.start_camera(&win);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_pin_cam_ref(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let pinned = ctrl
                .last_cam_rgb
                .lock()
                .ok()
                .and_then(|g| g.clone());
            if let Some(buf) = pinned {
                win.set_cam_ref_image(Image::from_rgb8(buf));
                win.set_cam_has_ref(true);
                if win.get_cam_wiper_mode() == 0 {
                    win.set_cam_wiper_mode(1);
                }
                ctrl.toast(&win, "Pinned baseline frame — drag Wipe or toggle Ghost");
            }
        });
    }
    {
        let w = win.as_weak();
        win.on_clear_cam_ref(move || {
            if let Some(win) = w.upgrade() {
                win.set_cam_has_ref(false);
                win.set_cam_ref_image(Image::default());
                win.set_cam_wiper_mode(0);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_toggle_cam_loupe(move |on| {
            let ctrl = c.borrow();
            ctrl.cam_capture_fullres.store(on, Ordering::Relaxed);
            if !on {
                if let Ok(mut g) = ctrl.last_cam_fullres.lock() {
                    *g = None;
                }
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_update_cam_loupe(move |nx, ny, stage_aspect, is_cover| {
            let Some(win) = w.upgrade() else { return };
            let ctrl = c.borrow();
            let map_uv = |fw: u32, fh: u32| -> (f32, f32) {
                let fa = fw.max(1) as f32 / fh.max(1) as f32;
                let sa = stage_aspect.max(0.1);
                let (u, v) = if is_cover {
                    if fa > sa {
                        (0.5 + (nx - 0.5) * (sa / fa), ny)
                    } else {
                        (nx, 0.5 + (ny - 0.5) * (fa / sa))
                    }
                } else if fa > sa {
                    (nx, 0.5 + (ny - 0.5) * (fa / sa))
                } else {
                    (0.5 + (nx - 0.5) * (sa / fa), ny)
                };
                (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
            };
            let full_opt = ctrl.last_cam_fullres.lock().ok().and_then(|g| g.clone());
            if let Some(fr) = full_opt {
                let (u, v) = map_uv(fr.width, fr.height);
                if let Some(crop) = crop_optical_loupe(&fr, u, v, 140) {
                    win.set_cam_loupe_image(Image::from_rgb8(crop));
                    return;
                }
            }
            // Fallback to preview buffer before first full-res frame arrives
            let prev_opt = ctrl.last_cam_rgb.lock().ok().and_then(|g| g.clone());
            if let Some(pb) = prev_opt {
                let fr = FullResFrame {
                    width: pb.width(),
                    height: pb.height(),
                    rgb: pb.as_bytes().to_vec(),
                };
                let (u, v) = map_uv(fr.width, fr.height);
                if let Some(crop) = crop_optical_loupe(&fr, u, v, 140) {
                    win.set_cam_loupe_image(Image::from_rgb8(crop));
                }
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_scope_click_jog(move |nx, ny| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let st = &ctrl.state;
            let homed_xy = st.homed_axes.contains('x') && st.homed_axes.contains('y');
            if !st.connection.is_connected() || st.print_state == "printing" || !homed_xy {
                return;
            }
            let (min_x, max_x, min_y, max_y) = if st.has_axis_bounds {
                (st.axis_min[0], st.axis_max[0], st.axis_min[1], st.axis_max[1])
            } else {
                (0.0, ctrl.config.bed_size_x.max(100.0), 0.0, ctrl.config.bed_size_y.max(100.0))
            };
            // Invert render_nozzle_scope's exact 260x260 pad=14px centered aspect-ratio mapping
            let (w_px, h_px, pad) = (260.0f32, 260.0f32, 14.0f32);
            let rx = (max_x - min_x).max(10.0);
            let ry = (max_y - min_y).max(10.0);
            let scale = ((w_px - pad * 2.0) / rx).min((h_px - pad * 2.0) / ry);
            let ox = (w_px - rx * scale) * 0.5;
            let oy = (h_px - ry * scale) * 0.5;
            let px = nx.clamp(0.0, 1.0) * w_px;
            let py = (1.0 - ny.clamp(0.0, 1.0)) * h_px;
            let tx = (min_x + (px - ox) / scale).clamp(min_x, max_x);
            let ty = (max_y - (py - oy) / scale).clamp(min_y, max_y);
            let cmd = format!(
                "SAVE_GCODE_STATE NAME=_layerone_scope\nG90\nG0 X{tx:.1} Y{ty:.1} F9000\nRESTORE_GCODE_STATE NAME=_layerone_scope"
            );
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
            ctrl.toast(&win, format!("Jogging to X{tx:.1} Y{ty:.1}"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_nudge_z_micrometer(move |delta| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if !ctrl.state.connection.is_connected() {
                return;
            }
            ctrl.z_pending_delta = (ctrl.z_pending_delta + delta).clamp(-2.0, 2.0);
            ctrl.z_pending_ticks = 3; // ~250-300ms debounce coalesce window
            win.set_z_pending_delta(ctrl.z_pending_delta);
            win.set_z_pending_str(format!("{:+.3} pending", ctrl.z_pending_delta).into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_toggle_soak_notify(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let armed = !ctrl.soak_notify_armed;
            ctrl.soak_notify_armed = armed;
            ctrl.soak_notified = false;
            win.set_soak_notify_armed(armed);
            ctrl.toast(
                &win,
                if armed {
                    "Heat-Soak alert armed — desktop notification when equilibrium holds"
                } else {
                    "Heat-Soak alert disarmed"
                },
            );
        });
    }
    {
        let pending_dir = Arc::clone(&ctrl.borrow().pending_watch_dir);
        win.on_browse_slicer_watch_dir(move || {
            let slot = Arc::clone(&pending_dir);
            std::thread::spawn(move || {
                let picked = rfd::FileDialog::new()
                    .set_title("Select Slicer Export Folder to Watch")
                    .pick_folder();
                if let Some(dir) = picked {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(dir.to_string_lossy().to_string());
                    }
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_clear_slicer_watch_dir(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config.slicer_watch_dir.clear();
            ctrl.slicer_watch_known.clear();
            ctrl.config.save();
            win.set_slicer_watch_dir("".into());
            ctrl.toast(&win, "Slicer Watch-Bridge disabled");
        });
    }
    {
        let pending_pf = Arc::clone(&ctrl.borrow().pending_local_preflight);
        win.on_inspect_local_gcode(move || {
            let slot = Arc::clone(&pending_pf);
            std::thread::spawn(move || {
                let picked = rfd::FileDialog::new()
                    .add_filter("G-Code", &["gcode", "gco", "g"])
                    .set_title("Inspect Local .gcode (Footprint-on-Mesh X-Ray)")
                    .pick_file();
                if let Some(path) = picked {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(path);
                    }
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_cycle_webcam(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.state.webcams.len() <= 1 {
                return;
            }
            ctrl.state.active_webcam_idx =
                (ctrl.state.active_webcam_idx + 1) % ctrl.state.webcams.len();
            let active = ctrl.state.webcams[ctrl.state.active_webcam_idx].clone();
            ctrl.state.webcam_name = active.name.clone();
            ctrl.state.webcam_stream_url = active.stream_url;
            ctrl.state.webcam_snapshot_url = active.snapshot_url;
            ctrl.state.webcam_flip_h = active.flip_h;
            ctrl.state.webcam_flip_v = active.flip_v;
            ctrl.state.webcam_rotation = active.rotation;
            ctrl.ui_dirty = true;
            ctrl.start_camera(&win);
            ctrl.toast(&win, format!("Switched camera to {}", active.name));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_camera_snapshot(move || {
            let (snap_url, transform, fallback_rgb, cam_name) = {
                let ctrl = c.borrow();
                let fb = ctrl
                    .last_cam_rgb
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                (
                    ctrl.state.webcam_snapshot_url.clone(),
                    CameraTransform {
                        flip_h: ctrl.state.webcam_flip_h,
                        flip_v: ctrl.state.webcam_flip_v,
                        rotation: ctrl.state.webcam_rotation,
                    },
                    fb,
                    ctrl.state.webcam_name.clone(),
                )
            };
            let ts = Local::now().format("%Y%m%d-%H%M%S");
            let safe_name: String = cam_name
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect();
            let default_file = format!("layerone-{safe_name}-{ts}.png");
            let rt_handle = tokio::runtime::Handle::current();
            let w_done = w.clone();
            std::thread::spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_title("Save Camera Snapshot")
                    .set_file_name(&default_file)
                    .add_filter("PNG Image", &["png"])
                    .save_file()
                {
                    let w_start = w_done.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_start.upgrade() {
                            win.set_toast_text("Saving native-resolution snapshot…".into());
                        }
                    });
                    rt_handle.spawn(async move {
                        let res =
                            save_native_snapshot(snap_url, transform, fallback_rgb, dest.clone())
                                .await;
                        let msg = match res {
                            Ok(()) => format!(
                                "Saved snapshot: {}",
                                dest.file_name()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or_else(|| dest.display().to_string())
                            ),
                            Err(e) => format!("Snapshot failed: {e}"),
                        };
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(win) = w_done.upgrade() {
                                win.set_toast_text(msg.into());
                            }
                        });
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_console_input_edited(move |text| {
            let Some(win) = w.upgrade() else { return };
            let ctrl = c.borrow();
            let (sugs, hint) = compute_console_completions(&text, &ctrl.state.gcode_help);
            let sug_items: Vec<SharedString> = sugs.into_iter().map(Into::into).collect();
            win.set_console_suggestions(ModelRc::new(VecModel::from(sug_items)));
            win.set_console_help_hint(hint.into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_console_tab_complete(move || {
            let Some(win) = w.upgrade() else { return };
            let cur = win.get_console_input().to_string();
            let ctrl = c.borrow();
            if let Some(completed) = apply_tab_completion(&cur, &ctrl.state.gcode_help) {
                win.set_console_input(completed.clone().into());
                let (sugs, hint) = compute_console_completions(&completed, &ctrl.state.gcode_help);
                let sug_items: Vec<SharedString> = sugs.into_iter().map(Into::into).collect();
                win.set_console_suggestions(ModelRc::new(VecModel::from(sug_items)));
                win.set_console_help_hint(hint.into());
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_console_pick_suggestion(move |sug| {
            let Some(win) = w.upgrade() else { return };
            let cur = win.get_console_input().to_string();
            let rest = cur
                .trim_start()
                .split_once(char::is_whitespace)
                .map(|(_, r)| format!(" {r}"))
                .unwrap_or_default();
            let next = format!("{sug}{rest}");
            win.set_console_input(next.clone().into());
            let ctrl = c.borrow();
            let (sugs, hint) = compute_console_completions(&next, &ctrl.state.gcode_help);
            let sug_items: Vec<SharedString> = sugs.into_iter().map(Into::into).collect();
            win.set_console_suggestions(ModelRc::new(VecModel::from(sug_items)));
            win.set_console_help_hint(hint.into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_console_filter_changed(move |q| {
            let mut ctrl = c.borrow_mut();
            ctrl.console_filter = q.to_string();
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_console_log(move || {
            let ts = Local::now().format("%Y%m%d-%H%M%S");
            let default_file = format!("layerone-console-{ts}.txt");
            let (out, count) = {
                let ctrl = c.borrow();
                let mut buf = String::new();
                for line in &ctrl.state.console {
                    buf.push_str(&format!("[{}] {}\n", line.time, line.text));
                }
                (buf, ctrl.state.console.len())
            };
            let w_done = w.clone();
            std::thread::spawn(move || {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_title("Save Console Log")
                    .set_file_name(&default_file)
                    .add_filter("Text Log", &["txt", "log"])
                    .save_file()
                {
                    let msg = match std::fs::write(&dest, out) {
                        Ok(()) => format!("Saved console log ({count} lines)"),
                        Err(e) => format!("Failed to save log: {e}"),
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_done.upgrade() {
                            win.set_toast_text(msg.into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_hover_thermal_chart(move |u| {
            let Some(win) = w.upgrade() else { return };
            if u < 0.0 {
                win.set_chart_hover_str("".into());
                return;
            }
            let ctrl = c.borrow();
            let st = &ctrl.state;
            let sample_at = |buf: &VecDeque<f32>| -> Option<f32> {
                if buf.is_empty() {
                    return None;
                }
                let idx = ((u.clamp(0.0, 1.0) * (buf.len().saturating_sub(1)) as f32).round()
                    as usize)
                    .min(buf.len() - 1);
                buf.get(idx).copied()
            };
            let ext_v = sample_at(&st.extruder_history).unwrap_or(st.extruder_temp);
            let bed_v = sample_at(&st.bed_history).unwrap_or(st.bed_temp);
            let label = if st.has_chamber_sensor && !st.chamber_history.is_empty() {
                let chm_v = sample_at(&st.chamber_history).unwrap_or(st.chamber_temp);
                if st.chamber_target > 0.5 {
                    format!("Ext {ext_v:.1}° · Bed {bed_v:.1}° · Chm {chm_v:.1}°/{:.0}°", st.chamber_target)
                } else {
                    format!("Ext {ext_v:.1}° · Bed {bed_v:.1}° · Chm {chm_v:.1}°")
                }
            } else {
                format!("Ext {ext_v:.1}° · Bed {bed_v:.1}°")
            };
            win.set_chart_hover_str(label.into());
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_exclude_map_hover(move |u, v| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let next = if u < 0.0 || v < 0.0 {
                None
            } else {
                let st = &ctrl.state;
                let (min_x, min_y, bx, by) = if st.has_axis_bounds {
                    (
                        st.axis_min[0],
                        st.axis_min[1],
                        (st.axis_max[0] - st.axis_min[0]).max(10.0),
                        (st.axis_max[1] - st.axis_min[1]).max(10.0),
                    )
                } else {
                    (0.0, 0.0, ctrl.config.bed_size_x, ctrl.config.bed_size_y)
                };
                hit_test_exclude_object(&st.exclude_object, u, v, min_x, min_y, bx, by)
            };
            if ctrl.exclude_hovered_name != next {
                win.set_exclude_hovered_name(next.clone().unwrap_or_default().into());
                ctrl.exclude_hovered_name = next;
                ctrl.exclude_dirty = true;
                ctrl.ui_dirty = true;
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_exclude_map_click(move |u, v| {
            let Some(win) = w.upgrade() else { return };
            let hit = {
                let ctrl = c.borrow();
                let st = &ctrl.state;
                let (min_x, min_y, bx, by) = if st.has_axis_bounds {
                    (
                        st.axis_min[0],
                        st.axis_min[1],
                        (st.axis_max[0] - st.axis_min[0]).max(10.0),
                        (st.axis_max[1] - st.axis_min[1]).max(10.0),
                    )
                } else {
                    (0.0, 0.0, ctrl.config.bed_size_x, ctrl.config.bed_size_y)
                };
                hit_test_exclude_object(&st.exclude_object, u, v, min_x, min_y, bx, by)
            };
            if let Some(name) = hit {
                if win.get_exclude_modal_visible() {
                    win.set_exclude_confirm_name(name.into());
                } else {
                    let mut ctrl = c.borrow_mut();
                    ctrl.pending_modal = Some(ConfirmAction::ExcludeObject(name.clone()));
                    win.set_modal_title("Exclude Object?".into());
                    win.set_modal_body(
                        format!(
                            "Cancel \"{name}\" for the remainder of this print? This cannot be undone."
                        )
                        .into(),
                    );
                    win.set_modal_confirm_label("Exclude Object".into());
                    win.set_modal_danger(true);
                    win.set_modal_visible(true);
                }
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_confirm_exclude_object(move |name| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let qname = quote_klipper_param(&name);
            let _ = ctrl
                .cmd_tx
                .send(MoonrakerCommand::SendGcode(format!("EXCLUDE_OBJECT NAME={qname}")));
            ctrl.toast(&win, format!("Excluding object {name}"));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_set_power(move |device, on| {
            let mut ctrl = c.borrow_mut();
            let locked = matches!(ctrl.state.print_state.as_str(), "printing" | "paused")
                && ctrl
                    .state
                    .power_devices
                    .iter()
                    .any(|d| d.device == device.as_str() && d.locked_while_printing);
            if locked {
                if let Some(win) = w.upgrade() {
                    ctrl.toast(&win, format!("{device} is locked while printing"));
                }
                return;
            }
            // Safety guard: warn before cutting power when hotend is >50°C (heat-creep clog risk)
            if !on && ctrl.state.extruder_temp > 50.0 {
                if let Some(win) = w.upgrade() {
                    ctrl.pending_modal = Some(ConfirmAction::PowerOffHot(device.to_string()));
                    win.set_modal_title(format!("Power Off \"{device}\" While Hot?").into());
                    win.set_modal_body(
                        format!(
                            "Extruder is currently at {:.0}°C (>50°C). Cutting PSU/heatsink fan power while hot can cause heat-creep clogs. Continue?",
                            ctrl.state.extruder_temp
                        )
                        .into(),
                    );
                    win.set_modal_confirm_label("Power Off".into());
                    win.set_modal_danger(true);
                    win.set_modal_visible(true);
                    return;
                }
            }
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::SetPowerDevice {
                device: device.to_string(),
                on,
            });
        });
    }

    // Files
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_files_search_changed(move |q| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.files_search = q.to_string();
            ctrl.sync_files_ui(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_files_sort_changed(move |mode| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.files_sort_mode = mode;
            ctrl.sync_files_ui(&win);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_refresh_files(move || {
            let ctrl = c.borrow();
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshFiles);
            let _ = ctrl.cmd_tx.send(MoonrakerCommand::RefreshJobQueue);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_upload_and_print(move || {
            let Some(win) = w.upgrade() else { return };
            {
                let mut ctrl = c.borrow_mut();
                if matches!(ctrl.state.print_state.as_str(), "printing" | "paused") {
                    ctrl.toast(&win, "Cannot upload & print while a job is active");
                    return;
                }
                if !ctrl.state.connection.is_connected() || ctrl.state.klippy_state != "ready" {
                    ctrl.toast(&win, "Printer is not ready to start a print");
                    return;
                }
            }
            let tx = c.borrow().cmd_tx.clone();
            let w_done = w.clone();
            std::thread::spawn(move || {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Upload & Print G-Code")
                    .add_filter("G-code Files", &["gcode", "gco", "g"])
                    .pick_file()
                {
                    let fname = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "file.gcode".into());
                    let _ = tx.send(MoonrakerCommand::UploadGcodeAndPreflight(path));
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w_done.upgrade() {
                            win.set_toast_text(format!("Uploading {fname} for Pre-Flight…").into());
                        }
                    });
                }
            });
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_enqueue_file(move |path| {
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::EnqueuePrint(path.to_string()));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_remove_queued_job(move |job_id| {
            let _ = c
                .borrow()
                .cmd_tx
                .send(MoonrakerCommand::RemoveQueuedJob(job_id.to_string()));
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_start_queue(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::StartJobQueue);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_pause_queue(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::PauseJobQueue);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_clear_queue(move || {
            let _ = c.borrow().cmd_tx.send(MoonrakerCommand::ClearJobQueue);
        });
    }

    // Settings
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_select_profile(move |id| {
            let Some(win) = w.upgrade() else { return };
            c.borrow_mut().switch_profile_clean(&win, id.to_string(), false);
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_edit_profile(move |id| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if let Some(p) = ctrl.config.profiles.iter().find(|p| p.id == id.as_str()).cloned() {
                ctrl.editing_profile_id = Some(p.id);
                win.set_editor_name(p.name.into());
                win.set_editor_url(p.url.into());
                win.set_editor_api_key(p.api_key.into());
                win.set_editor_webcam(p.webcam_url.into());
                win.set_editor_is_edit(true);
                win.set_editor_test_state(0);
                win.set_editor_test_message("".into());
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_delete_profile(move |id| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            if ctrl.config.profiles.len() > 1 {
                ctrl.config.profiles.retain(|p| p.id != id.as_str());
                if ctrl.config.active_profile_id == id.as_str() {
                    ctrl.url_override = None;
                    ctrl.config.active_profile_id = ctrl.config.profiles[0].id.clone();
                    ctrl.apply_active_profile(&win);
                }
                ctrl.config.save();
                ctrl.sync_profiles_ui(&win);
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_save_profile(move || {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            let name = {
                let s = win.get_editor_name().trim().to_string();
                if s.is_empty() { "3D Printer".into() } else { s }
            };
            let url = AppConfig::normalize_url(win.get_editor_url().as_str());
            let api_key = win.get_editor_api_key().trim().to_string();
            let webcam_url = win.get_editor_webcam().trim().to_string();

            if let Some(eid) = ctrl.editing_profile_id.take() {
                if let Some(p) = ctrl.config.profiles.iter_mut().find(|p| p.id == eid) {
                    p.name = name;
                    p.url = url;
                    p.api_key = api_key;
                    p.webcam_url = webcam_url;
                }
                if ctrl.config.active_profile_id == eid {
                    ctrl.url_override = None;
                    ctrl.apply_active_profile(&win);
                }
            } else {
                let new_id = format!("p{}", chrono::Utc::now().timestamp_millis() % 100_000);
                ctrl.config.profiles.push(PrinterProfile {
                    id: new_id.clone(),
                    name,
                    url,
                    api_key,
                    webcam_url,
                    console_cleared_at: 0.0,
                });
                ctrl.url_override = None;
                ctrl.config.active_profile_id = new_id;
                ctrl.apply_active_profile(&win);
            }
            ctrl.config.save();
            ctrl.sync_profiles_ui(&win);
            win.set_editor_name("".into());
            win.set_editor_url("".into());
            win.set_editor_api_key("".into());
            win.set_editor_webcam("".into());
            win.set_editor_is_edit(false);
            win.set_editor_test_state(0);
            win.set_editor_test_message("".into());
            ctrl.toast(&win, "Printer profile saved");
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_reset_editor(move || {
            c.borrow_mut().editing_profile_id = None;
            if let Some(win) = w.upgrade() {
                win.set_editor_name("".into());
                win.set_editor_url("".into());
                win.set_editor_api_key("".into());
                win.set_editor_webcam("".into());
                win.set_editor_is_edit(false);
                win.set_editor_test_state(0);
                win.set_editor_test_message("".into());
            }
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_set_theme_mode(move |m| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config.theme = match m {
                1 => ThemePreference::Dark,
                2 => ThemePreference::Light,
                _ => ThemePreference::FollowKde,
            };
            ctrl.config.save();
            ctrl.apply_theme(&win);
            ctrl.chart_dirty = true;
            ctrl.mesh_dirty = true;
            ctrl.exclude_dirty = true;
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        let w = win.as_weak();
        win.on_set_color_scheme(move |s| {
            let Some(win) = w.upgrade() else { return };
            let mut ctrl = c.borrow_mut();
            ctrl.config.color_scheme = ColorScheme::from_index(s);
            ctrl.config.save();
            ctrl.apply_theme(&win);
            ctrl.chart_dirty = true;
            ctrl.mesh_dirty = true;
            ctrl.exclude_dirty = true;
            ctrl.ui_dirty = true;
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_toggle_notify_complete(move |v| {
            let mut ctrl = c.borrow_mut();
            ctrl.config.notify_complete = v;
            ctrl.config.save();
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_toggle_notify_error(move |v| {
            let mut ctrl = c.borrow_mut();
            ctrl.config.notify_error = v;
            ctrl.config.save();
        });
    }
    {
        let c = Rc::clone(&ctrl);
        win.on_toggle_notify_paused(move |v| {
            let mut ctrl = c.borrow_mut();
            ctrl.config.notify_paused = v;
            ctrl.config.save();
        });
    }
    {
        let w = win.as_weak();
        win.on_open_setup(move || {
            if let Some(win) = w.upgrade() {
                win.set_show_setup(true);
            }
        });
    }

    // Seed opt-in Slicer Watch-Bridge & handle optional --preflight <file.gcode> CLI arg
    {
        let mut c = ctrl.borrow_mut();
        c.seed_slicer_watch_dir();
        if let Some(pf_path) = preflight_file {
            c.open_local_preflight(&win, std::path::PathBuf::from(pf_path));
        }
    }

    // 100ms Slint UI pump draining Moonraker & Camera channels smoothly
    let timer = Timer::default();
    let ctrl_tick = Rc::clone(&ctrl);
    let win_weak = win.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(win) = win_weak.upgrade() else { return };
        let mut ctrl = ctrl_tick.borrow_mut();
        ctrl.drain_events(&win);

        // Drain off-thread rfd folder/file picks safely on the UI thread
        if let Some(dir_str) = ctrl.pending_watch_dir.try_lock().ok().and_then(|mut g| g.take()) {
            ctrl.config.slicer_watch_dir = dir_str.clone();
            ctrl.config.save();
            ctrl.seed_slicer_watch_dir();
            win.set_slicer_watch_dir(dir_str.into());
            ctrl.toast(&win, "Slicer Watch-Bridge enabled");
        }
        if let Some(path) = ctrl.pending_local_preflight.try_lock().ok().and_then(|mut g| g.take()) {
            ctrl.open_local_preflight(&win, path);
        }

        // 250ms Vernier Z-Micrometer debounce coalescer
        if ctrl.z_pending_ticks > 0 {
            ctrl.z_pending_ticks -= 1;
            if ctrl.z_pending_ticks == 0 {
                let d = ctrl.z_pending_delta;
                ctrl.z_pending_delta = 0.0;
                win.set_z_pending_delta(0.0);
                win.set_z_pending_str("".into());
                if d.abs() >= 0.0005 {
                    let cmd = format!("SET_GCODE_OFFSET Z_ADJUST={d:+.3} MOVE=1");
                    let _ = ctrl.cmd_tx.send(MoonrakerCommand::SendGcode(cmd));
                }
            }
        }

        ctrl.sample_counter = ctrl.sample_counter.wrapping_add(1);
        if ctrl.sample_counter % 2 == 0 && ctrl.scope_stage_active {
            ctrl.update_nozzle_scope(&win);
        }
        if ctrl.sample_counter % 10 == 0 && ctrl.state.connection.is_connected() {
            ctrl.state.push_temp_sample();
            ctrl.update_heat_soak_radar(&win);
            ctrl.chart_dirty = true;
            ctrl.ui_dirty = true;
        }
        if ctrl.sample_counter % 20 == 0 {
            ctrl.poll_slicer_watch_dir(&win);
        }

        if ctrl.toast_ttl > 0 {
            ctrl.toast_ttl -= 1;
            if ctrl.toast_ttl == 0 {
                win.set_toast_text("".into());
            }
        } else if !win.get_toast_text().is_empty() {
            ctrl.toast_ttl = 30;
        }

        if ctrl.ui_dirty {
            ctrl.sync_ui(&win);
            ctrl.ui_dirty = false;
        }
    });

    win.run()
}

async fn probe_moonraker(base_url: String, api_key: String) -> Result<(String, String, bool), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client.get(format!("{base_url}/printer/info"));
    if !api_key.is_empty() {
        req = req.header("X-Api-Key", &api_key);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let json: Value = resp.json().await.map_err(|e| format!("Invalid JSON: {e}"))?;
    let res = json.get("result").unwrap_or(&json);
    let hostname = res
        .get("hostname")
        .and_then(|v| v.as_str())
        .unwrap_or("Moonraker")
        .to_string();
    let state = res
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("ready")
        .to_string();

    let mut oreq = client.get(format!("{base_url}/printer/objects/list"));
    if !api_key.is_empty() {
        oreq = oreq.header("X-Api-Key", &api_key);
    }
    let has_mmu = if let Ok(or) = oreq.send().await {
        if let Ok(ov) = or.json::<Value>().await {
            ov.get("result")
                .and_then(|r| r.get("objects"))
                .and_then(|a| a.as_array())
                .map(|arr| arr.iter().any(|x| x.as_str() == Some("mmu")))
                .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };

    Ok((hostname, state, has_mmu))
}

fn prettify_name(raw: &str) -> String {
    raw.trim_start_matches('_')
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_z_matrix(val: &Value) -> Option<(Vec<Vec<f32>>, f32, f32)> {
    let rows = val.as_array()?;
    let mut matrix = Vec::new();
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for row in rows {
        if let Some(cols) = row.as_array() {
            let mut r_vec = Vec::new();
            for c in cols {
                if let Some(f) = c.as_f64() {
                    let z = f as f32;
                    min_z = min_z.min(z);
                    max_z = max_z.max(z);
                    r_vec.push(z);
                }
            }
            if !r_vec.is_empty() {
                matrix.push(r_vec);
            }
        }
    }
    if matrix.is_empty() {
        return None;
    }
    let min_cols = matrix.iter().map(|r| r.len()).min().unwrap_or(0);
    if min_cols == 0 {
        return None;
    }
    for r in &mut matrix {
        r.truncate(min_cols);
    }
    Some((matrix, min_z, max_z))
}

#[allow(dead_code)]
pub fn parse_bed_mesh_patch(mesh: &mut crate::state::BedMeshState, val: &Value) {
    parse_bed_mesh_patch_with_bed(mesh, val, 235.0, 235.0);
}

pub fn parse_bed_mesh_patch_with_bed(
    mesh: &mut crate::state::BedMeshState,
    val: &Value,
    bed_x: f32,
    bed_y: f32,
) {
    let mut cleared_profile = false;
    if let Some(p) = val.get("profile_name").and_then(|v| v.as_str()) {
        if p.is_empty() && !mesh.profile_name.is_empty() && !mesh.is_preview_only {
            cleared_profile = true;
        }
        mesh.profile_name = p.to_string();
    }
    if let Some(arr) = val.get("mesh_min").and_then(|v| v.as_array()) {
        if arr.len() >= 2 {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                mesh.mesh_min = [x as f32, y as f32];
                mesh.has_bounds = mesh.mesh_max[0] > mesh.mesh_min[0] + 1.0
                    && mesh.mesh_max[1] > mesh.mesh_min[1] + 1.0;
            }
        }
    }
    if let Some(arr) = val.get("mesh_max").and_then(|v| v.as_array()) {
        if arr.len() >= 2 {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                mesh.mesh_max = [x as f32, y as f32];
                mesh.has_bounds = mesh.mesh_max[0] > mesh.mesh_min[0] + 1.0
                    && mesh.mesh_max[1] > mesh.mesh_min[1] + 1.0;
            }
        }
    }

    if let Some(profs) = val.get("profiles").and_then(|v| v.as_object()) {
        let mut names: Vec<String> = profs.keys().cloned().collect();
        names.sort();
        mesh.profiles = names;
        mesh.profile_matrices.retain(|k, _| profs.contains_key(k));
        mesh.profile_bounds.retain(|k, _| profs.contains_key(k));
        for (name, pval) in profs {
            if let Some(pts) = pval.get("points").or_else(|| pval.get("mesh_matrix")) {
                if let Some((mat, _, _)) = parse_z_matrix(pts) {
                    mesh.profile_matrices.insert(name.clone(), mat);
                }
            }
            if let Some(params) = pval.get("mesh_params") {
                if let (Some(min_x), Some(min_y), Some(max_x), Some(max_y)) = (
                    params.get("min_x").and_then(|v| v.as_f64()),
                    params.get("min_y").and_then(|v| v.as_f64()),
                    params.get("max_x").and_then(|v| v.as_f64()),
                    params.get("max_y").and_then(|v| v.as_f64()),
                ) {
                    mesh.profile_bounds.insert(
                        name.clone(),
                        ([min_x as f32, min_y as f32], [max_x as f32, max_y as f32]),
                    );
                }
            }
        }
    }

    // Explicitly clear matrices when Klipper sends empty `[[]]` on BED_MESH_CLEAR
    let mut probed_cleared = false;
    if let Some(pm) = val.get("probed_matrix") {
        if let Some((mat, _, _)) = parse_z_matrix(pm) {
            mesh.probed_matrix = mat;
        } else {
            mesh.probed_matrix.clear();
            probed_cleared = true;
        }
    }
    let mut mesh_cleared = false;
    if let Some(mm) = val.get("mesh_matrix") {
        if let Some((mat, _, _)) = parse_z_matrix(mm) {
            mesh.mesh_matrix = mat;
        } else {
            mesh.mesh_matrix.clear();
            mesh_cleared = true;
        }
    }

    let active_mat = val
        .get("probed_matrix")
        .and_then(parse_z_matrix)
        .or_else(|| val.get("mesh_matrix").and_then(parse_z_matrix));

    if let Some((matrix, _, _)) = active_mat {
        mesh.matrix = matrix;
        mesh.is_preview_only = false;
        mesh.user_cleared = false;
        mesh.recompute_stats(bed_x, bed_y);
    } else if cleared_profile || (probed_cleared && mesh_cleared && !mesh.is_preview_only && !mesh.matrix.is_empty()) {
        // Active mesh was explicitly cleared via BED_MESH_CLEAR
        mesh.matrix.clear();
        mesh.has_bounds = false;
        mesh.min_z = 0.0;
        mesh.max_z = 0.0;
        mesh.variance = 0.0;
        mesh.is_preview_only = false;
        mesh.user_cleared = true;
    } else if !mesh.user_cleared && (mesh.matrix.is_empty() || mesh.is_preview_only) {
        // Preview saved profile (e.g. "default") when Klipper booted idle without loading a mesh
        let preview_name = if !mesh.profile_name.is_empty()
            && mesh.profile_matrices.contains_key(&mesh.profile_name)
        {
            Some(mesh.profile_name.clone())
        } else if mesh.profile_matrices.contains_key("default") {
            Some("default".to_string())
        } else {
            mesh.profiles
                .iter()
                .find(|p| mesh.profile_matrices.contains_key(*p))
                .cloned()
        };
        if let Some(pname) = preview_name {
            if let Some(mat) = mesh.profile_matrices.get(&pname).cloned() {
                if let Some(&(bmin, bmax)) = mesh.profile_bounds.get(&pname) {
                    mesh.mesh_min = bmin;
                    mesh.mesh_max = bmax;
                    mesh.has_bounds = true;
                }
                mesh.matrix = mat;
                mesh.is_preview_only = true;
                if mesh.profile_name.is_empty() {
                    mesh.profile_name = pname;
                }
                mesh.recompute_stats(bed_x, bed_y);
            }
        } else if mesh.is_preview_only {
            // The previewed profile was deleted
            mesh.matrix.clear();
            mesh.profile_name.clear();
            mesh.is_preview_only = false;
            mesh.min_z = 0.0;
            mesh.max_z = 0.0;
            mesh.variance = 0.0;
        }
    }
}

fn parse_exclude_object_patch(eo: &mut crate::state::ExcludeObjectState, val: &Value) {
    if let Some(cur) = val.get("current_object") {
        eo.current_object = cur.as_str().map(|s| s.to_string());
    }
    if let Some(ex) = val.get("excluded_objects").and_then(|v| v.as_array()) {
        eo.excluded_objects = ex
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
    }
    if let Some(objs) = val.get("objects").and_then(|v| v.as_array()) {
        let mut entries = Vec::new();
        for o in objs {
            let Some(name) = o.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut polygon = Vec::new();
            if let Some(poly) = o.get("polygon").and_then(|v| v.as_array()) {
                for pt in poly {
                    if let Some(arr) = pt.as_array() {
                        if arr.len() >= 2 {
                            let x = arr[0].as_f64().unwrap_or(0.0) as f32;
                            let y = arr[1].as_f64().unwrap_or(0.0) as f32;
                            polygon.push([x, y]);
                            min_x = min_x.min(x);
                            min_y = min_y.min(y);
                            max_x = max_x.max(x);
                            max_y = max_y.max(y);
                        }
                    }
                }
            }
            if !min_x.is_finite() {
                if let Some(ctr) = o.get("center").and_then(|v| v.as_array()) {
                    if ctr.len() >= 2 {
                        let cx = ctr[0].as_f64().unwrap_or(100.0) as f32;
                        let cy = ctr[1].as_f64().unwrap_or(100.0) as f32;
                        min_x = cx - 15.0;
                        max_x = cx + 15.0;
                        min_y = cy - 15.0;
                        max_y = cy + 15.0;
                    }
                }
            }
            entries.push(ExcludeObjectEntry {
                name: name.to_string(),
                min_x: if min_x.is_finite() { min_x } else { 20.0 },
                min_y: if min_y.is_finite() { min_y } else { 20.0 },
                max_x: if max_x.is_finite() { max_x } else { 60.0 },
                max_y: if max_y.is_finite() { max_y } else { 60.0 },
                polygon,
            });
        }
        eo.objects = entries;
    }
}

/// Parses Klipper `SCREWS_TILT_CALCULATE` console output lines into structured visual entries.
pub fn parse_screws_tilt_line(line: &str) -> Option<ScrewTiltEntry> {
    let trimmed = line.trim().trim_start_matches("//").trim();
    if !trimmed.contains(": x=") {
        return None;
    }
    let (left, rest) = trimmed.split_once(':')?;
    let is_base = left.to_lowercase().contains("(base)");
    let name = left.replace("(base)", "").replace("(BASE)", "").trim().to_string();
    if is_base {
        return Some(ScrewTiltEntry {
            name,
            is_base: true,
            direction: "BASE".into(),
            amount: "00:00".into(),
        });
    }
    if let Some((_, adj)) = rest.split_once("adjust ") {
        let parts: Vec<&str> = adj.trim().split_whitespace().collect();
        if parts.len() >= 2 {
            return Some(ScrewTiltEntry {
                name,
                is_base: false,
                direction: parts[0].to_uppercase(),
                amount: parts[1].to_string(),
            });
        }
    }
    None
}

/// Safely quotes a Klipper extended G-code parameter value when it contains whitespace.
pub fn quote_klipper_param(val: &str) -> String {
    let clean = val.trim().replace('"', "");
    if clean.contains(char::is_whitespace) {
        format!("\"{clean}\"")
    } else {
        clean
    }
}

/// Parses a Klipper screw turn amount like `"00:05"` or `"01:15"` into total clock minutes.
fn parse_screw_minutes(amount: &str) -> u32 {
    let mut parts = amount.trim().split(':');
    let h = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let m = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    h.saturating_mul(60).saturating_add(m)
}

/// Parses native Klipper `screws_tilt_adjust` status object (`{ results: { screw1: { sign, adjust, is_base, z } } }`).
pub fn parse_screws_tilt_object(
    val: &Value,
    screw_names: &std::collections::HashMap<String, String>,
) -> Option<Vec<ScrewTiltEntry>> {
    let results = val.get("results")?.as_object()?;
    let mut keys: Vec<&String> = results.keys().collect();
    keys.sort();
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(item) = results.get(key) else {
            continue;
        };
        let is_base = item
            .get("is_base")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let direction = if is_base {
            "BASE".to_string()
        } else {
            item.get("sign")
                .and_then(|v| v.as_str())
                .unwrap_or("CW")
                .to_uppercase()
        };
        let amount = if is_base {
            "00:00".to_string()
        } else {
            item.get("adjust")
                .and_then(|v| v.as_str())
                .unwrap_or("00:00")
                .to_string()
        };
        let name = screw_names
            .get(key)
            .cloned()
            .unwrap_or_else(|| prettify_name(key));
        out.push(ScrewTiltEntry {
            name,
            is_base,
            direction,
            amount,
        });
    }
    Some(out)
}

/// Parses Happy Hare v4 `printer.mmu_machine` metadata (unit display name & version).
pub fn parse_mmu_machine_patch(mmu: &mut MmuState, val: &Value) {
    if let Some(ver) = val.get("happy_hare_version").and_then(|v| v.as_str()) {
        if !ver.is_empty() {
            mmu.happy_hare_version = ver.to_string();
        }
    }
    if let Some(obj) = val.as_object() {
        for (k, u) in obj {
            if let Some(idx_str) = k.strip_prefix("unit_") {
                if let Ok(idx) = idx_str.parse::<i32>() {
                    if let Some(dn) = u
                        .get("display_name")
                        .or_else(|| u.get("name"))
                        .and_then(|v| v.as_str())
                    {
                        if !dn.is_empty() {
                            mmu.units.insert(idx, dn.to_string());
                        }
                    }
                }
            }
        }
    }
    if let Some(name) = mmu
        .units
        .get(&mmu.active_unit)
        .or_else(|| mmu.units.get(&0))
    {
        mmu.current_unit = name.clone();
    }
}

/// Parses Happy Hare v3/v4 `printer.mmu` JSON updates into `MmuState`.
fn mmu_command_label(upper: &str, raw: &str) -> String {
    if upper.starts_with("MMU_UNLOCK") {
        "Unlocking MMU…".into()
    } else if upper.contains("BYPASS=1") && upper.contains("MMU_LOAD") {
        "Loading Bypass…".into()
    } else if upper.contains("BYPASS=1") {
        "Selecting Bypass…".into()
    } else if upper.contains("MMU_LOAD") {
        "Loading filament…".into()
    } else if upper.starts_with("MMU_UNLOAD") {
        "Unloading filament…".into()
    } else if upper.starts_with("MMU_EJECT") {
        "Ejecting filament…".into()
    } else if upper.starts_with("MMU_MOTORS_OFF") {
        "Releasing MMU motors…".into()
    } else if upper.starts_with("MMU_RECOVER") {
        if upper.contains("LOADED=0") {
            "Resetting state → Unloaded…".into()
        } else if upper.contains("LOADED=1") {
            "Resetting state → Loaded…".into()
        } else {
            "Auto-recovering MMU state…".into()
        }
    } else if upper.starts_with("MMU_CHECK_GATES") {
        "Checking all gates…".into()
    } else if upper.starts_with("MMU_CHECK_GATE") {
        "Checking gate…".into()
    } else if upper.starts_with("MMU_CHANGE_TOOL") {
        "Changing tool…".into()
    } else if upper.starts_with("MMU_SELECT") {
        "Selecting gate…".into()
    } else if upper.starts_with("MMU_HOME") {
        "Homing MMU…".into()
    } else if upper.starts_with("MMU_SERVO") {
        "Moving MMU servo…".into()
    } else {
        format!("Running {raw}…")
    }
}

pub fn parse_mmu_patch(mmu: &mut MmuState, val: &Value) {
    mmu.present = true;

    if let Some(b) = val.get("enabled").and_then(|v| v.as_bool()) {
        mmu.enabled = b;
    }
    if let Some(n) = val.get("num_gates").and_then(|v| v.as_u64()) {
        mmu.num_gates = n as usize;
    }
    if let Some(g) = val.get("gate").and_then(|v| v.as_i64()) {
        mmu.active_gate = g as i32;
    }
    if let Some(t) = val.get("tool").and_then(|v| v.as_i64()) {
        mmu.active_tool = t as i32;
    }
    if let Some(f) = val.get("filament").and_then(|v| v.as_str()) {
        mmu.filament = f.to_string();
    }
    if let Some(fp) = val.get("filament_pos").and_then(|v| v.as_i64()) {
        mmu.filament_pos = fp as i32;
    }
    if let Some(pos) = val.get("filament_position").and_then(|v| v.as_f64()) {
        mmu.filament_position_mm = pos as f32;
    }
    if let Some(live_val) = val.get("filament_position_live") {
        mmu.filament_position_live_mm = live_val.as_f64().map(|p| p as f32);
    }
    if let Some(bp) = val.get("bowden_progress").and_then(|v| v.as_i64()) {
        mmu.bowden_progress = bp as i32;
    }
    if let Some(a) = val.get("action").and_then(|v| v.as_str()) {
        mmu.action = a.to_string();
    }
    if let Some(b) = val.get("has_bypass").and_then(|v| v.as_bool()) {
        mmu.has_bypass = b;
    }
    if let Some(b) = val.get("is_homed").and_then(|v| v.as_bool()) {
        mmu.is_homed = b;
    }
    if let Some(b) = val.get("is_paused").and_then(|v| v.as_bool()) {
        mmu.is_paused = b;
    }
    if let Some(b) = val.get("is_locked").and_then(|v| v.as_bool()) {
        mmu.is_locked = b;
    }
    if let Some(ps) = val.get("print_state").and_then(|v| v.as_str()) {
        mmu.print_state = ps.to_string();
    }
    if let Some(r) = val.get("reason_for_pause").and_then(|v| v.as_str()) {
        mmu.reason_for_pause = r.to_string();
    }
    if let Some(h) = val.get("pause_hint").and_then(|v| v.as_str()) {
        mmu.pause_hint = h.to_string();
    }
    if let Some(v) = val.get("hotend_off_time") {
        mmu.hotend_off_time = v.as_f64().filter(|&t| t > 0.0);
    }
    if let Some(v) = val.get("idle_timeout_time") {
        mmu.idle_timeout_time = v.as_f64().filter(|&t| t > 0.0);
    }
    if let Some(sm) = val.get("sync_mode").and_then(|v| v.as_i64()) {
        mmu.sync_drive = sm > 0;
    } else if let Some(sd) = val.get("sync_drive").and_then(|v| v.as_bool()) {
        mmu.sync_drive = sd;
    }
    if let Some(esp) = val.get("espooler").and_then(|v| v.as_array()) {
        mmu.espooler = esp
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect();
    }
    if let Some(b) = val
        .get("endless_spool_enabled")
        .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
    {
        mmu.endless_spool_enabled = b;
    }
    if let Some(tc) = val.get("num_toolchanges").and_then(|v| v.as_u64()) {
        mmu.num_toolchanges = tc as u32;
    }
    if let Some(u_num) = val.get("unit").and_then(|v| v.as_i64()) {
        mmu.active_unit = u_num as i32;
        if let Some(name) = mmu.units.get(&mmu.active_unit) {
            mmu.current_unit = name.clone();
        }
    } else if let Some(u) = val.get("unit").and_then(|v| v.as_str()) {
        if !u.is_empty() {
            mmu.current_unit = u.to_string();
        }
    }
    if let Some(grip) = val
        .get("selector")
        .and_then(|s| s.get("grip"))
        .or_else(|| val.get("grip"))
        .and_then(|v| v.as_str())
    {
        mmu.selector_grip = grip.to_string();
    }
    if let Some(rem) = val
        .get("extruder_filament_remaining")
        .and_then(|v| v.as_f64())
    {
        mmu.extruder_filament_remaining = rem as f32;
    }
    if let Some(lt) = val.get("last_toolchange").and_then(|v| v.as_str()) {
        mmu.last_toolchange = lt.to_string();
    }
    if let Some(ttg) = val.get("ttg_map").and_then(|v| v.as_array()) {
        mmu.ttg_map = ttg
            .iter()
            .filter_map(|v| v.as_i64().map(|x| x as i32))
            .collect();
    }
    if let Some(sensors_obj) = val.get("sensors").and_then(|v| v.as_object()) {
        let mut s_vec: Vec<(String, Option<bool>)> = sensors_obj
            .iter()
            .map(|(k, v)| (k.clone(), v.as_bool()))
            .collect();
        s_vec.sort_by(|a, b| a.0.cmp(&b.0));
        mmu.sensors = s_vec;
    }

    let status_arr = val.get("gate_status").and_then(|v| v.as_array());
    let inferred = status_arr.map(|a| a.len()).unwrap_or(0);
    let count = mmu.num_gates.max(inferred);
    if count > 0 && mmu.gates.len() != count {
        mmu.gates.truncate(count);
        while mmu.gates.len() < count {
            let i = mmu.gates.len();
            mmu.gates.push(MmuGate {
                index: i,
                status: -1,
                has_color: false,
                color_rgb: [0.45, 0.50, 0.56],
                material: String::new(),
                name: String::new(),
                spool_id: -1,
                temperature: 0,
                endless_spool_group: i as i32,
            });
        }
    }

    if let Some(arr) = status_arr {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(s)) = (mmu.gates.get_mut(i), v.as_i64()) {
                g.status = s as i32;
            }
        }
    }
    if let Some(arr) = val.get("gate_color_rgb").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(rgb)) = (mmu.gates.get_mut(i), v.as_array()) {
                if rgb.len() >= 3 {
                    let r = rgb[0].as_f64().unwrap_or(0.0) as f32;
                    let gr = rgb[1].as_f64().unwrap_or(0.0) as f32;
                    let b = rgb[2].as_f64().unwrap_or(0.0) as f32;
                    if r > 0.001 || gr > 0.001 || b > 0.001 {
                        g.color_rgb = [r, gr, b];
                        g.has_color = true;
                    }
                }
            }
        }
    }
    // Also parse Happy Hare v3/v4 `gate_color` hex/named strings (e.g. ["ff6b4a", "blue", ""])
    if let Some(arr) = val.get("gate_color").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(s)) = (mmu.gates.get_mut(i), v.as_str()) {
                if let Some(rgb) = parse_color_string(s) {
                    g.color_rgb = rgb;
                    g.has_color = true;
                } else if s.trim().is_empty() {
                    g.has_color = false;
                    g.color_rgb = [0.45, 0.50, 0.56];
                }
            }
        }
    }
    if let Some(arr) = val.get("gate_material").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(s)) = (mmu.gates.get_mut(i), v.as_str()) {
                g.material = s.to_string();
            }
        }
    }
    if let Some(arr) = val
        .get("gate_filament_name")
        .or_else(|| val.get("gate_name"))
        .and_then(|v| v.as_array())
    {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(s)) = (mmu.gates.get_mut(i), v.as_str()) {
                g.name = s.to_string();
            }
        }
    }
    if let Some(arr) = val.get("gate_spool_id").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(id)) = (mmu.gates.get_mut(i), v.as_i64()) {
                g.spool_id = id as i32;
            }
        }
    }
    if let Some(arr) = val.get("gate_temperature").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(t)) = (mmu.gates.get_mut(i), v.as_i64()) {
                g.temperature = t as i32;
            }
        }
    }
    if let Some(arr) = val.get("endless_spool_groups").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let (Some(g), Some(grp)) = (mmu.gates.get_mut(i), v.as_i64()) {
                g.endless_spool_group = grp as i32;
            }
        }
    }
    // Parse Happy Hare v4 `slicer_tool_map` (used by Mainsail as fallback when gate_* fields are unset)
    if let Some(stm) = val.get("slicer_tool_map").and_then(|v| v.as_object()) {
        if let Some(tc) = stm.get("total_toolchanges") {
            mmu.slicer_total_toolchanges = tc.as_u64().map(|n| n as u32);
        }
        if let Some(tools) = stm.get("tools").and_then(|v| v.as_object()) {
            mmu.slicer_tools.clear();
            for (k, tv) in tools {
                let Ok(t_idx) = k.parse::<usize>() else {
                    continue;
                };
                let mut info = SlicerToolInfo::default();
                if let Some(c) = tv.get("color").and_then(|v| v.as_str()) {
                    if let Some(rgb) = parse_color_string(c) {
                        info.has_color = true;
                        info.color_rgb = rgb;
                    }
                }
                if let Some(m) = tv.get("material").and_then(|v| v.as_str()) {
                    info.material = m.to_string();
                }
                if let Some(n) = tv.get("name").and_then(|v| v.as_str()) {
                    info.name = n.to_string();
                }
                if let Some(temp) = tv.get("temp").and_then(|v| v.as_i64()) {
                    info.temperature = temp as i32;
                }
                mmu.slicer_tools.insert(t_idx, info);
            }
        }
    }
    if let Some(arr) = val.get("slicer_color_rgb").and_then(|v| v.as_array()) {
        for (i, v) in arr.iter().enumerate() {
            if let Some(rgb) = v.as_array() {
                if rgb.len() >= 3 {
                    let r = rgb[0].as_f64().unwrap_or(0.0) as f32;
                    let gr = rgb[1].as_f64().unwrap_or(0.0) as f32;
                    let b = rgb[2].as_f64().unwrap_or(0.0) as f32;
                    if r > 0.001 || gr > 0.001 || b > 0.001 {
                        let entry = mmu.slicer_tools.entry(i).or_default();
                        if !entry.has_color {
                            entry.has_color = true;
                            entry.color_rgb = [r, gr, b];
                        }
                    }
                }
            }
        }
    }
}

fn parse_color_string(raw: &str) -> Option<[f32; 3]> {
    let s = raw.trim().trim_start_matches('#').to_lowercase();
    if s.is_empty() {
        return None;
    }
    match s.as_str() {
        "red" => return Some([0.94, 0.27, 0.27]),
        "orange" => return Some([0.98, 0.45, 0.09]),
        "yellow" | "gold" => return Some([0.98, 0.80, 0.08]),
        "green" | "lime" => return Some([0.13, 0.77, 0.37]),
        "cyan" | "teal" => return Some([0.13, 0.83, 0.93]),
        "blue" => return Some([0.22, 0.74, 0.97]),
        "purple" | "violet" | "magenta" => return Some([0.66, 0.33, 0.97]),
        "pink" => return Some([0.93, 0.29, 0.60]),
        "white" | "natural" | "clear" => return Some([0.94, 0.96, 0.98]),
        "grey" | "gray" | "silver" => return Some([0.58, 0.64, 0.72]),
        "black" => return Some([0.14, 0.16, 0.20]),
        "brown" => return Some([0.55, 0.35, 0.22]),
        _ => {}
    }
    if s.len() >= 6 && s.as_bytes()[..6].iter().all(|b| b.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
        let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
        let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
        return Some([r, g, b]);
    }
    None
}

/// Parses Klipper probe console output into live Accuracy bars & the Guided Studio feedback log.
fn parse_probe_console_line(state: &mut PrinterState, raw: &str) {
    let clean = raw.trim().trim_start_matches("//").trim();
    if clean.is_empty() {
        return;
    }
    let lower = clean.to_lowercase();

    // Individual PROBE_ACCURACY sample: "probe at 117.500,117.500 is z=0.012500"
    if lower.starts_with("probe at ") {
        if let Some(idx) = lower.find("is z=") {
            let xy_part = lower[9..idx].trim();
            let xy = xy_part.split_once(',').and_then(|(xs, ys)| {
                let x = xs.trim().parse::<f32>().ok()?;
                let y = ys.trim().parse::<f32>().ok()?;
                Some((x, y))
            });
            let num_str = lower[idx + 5..]
                .split_whitespace()
                .next()
                .unwrap_or("");
            if let Ok(z) = num_str.parse::<f32>() {
                let moved_xy = match (state.probe_accuracy.last_probe_xy, xy) {
                    (Some((lx, ly)), Some((cx, cy))) => (lx - cx).abs() > 0.1 || (ly - cy).abs() > 0.1,
                    _ => false,
                };
                if state.probe_accuracy.has_result || moved_xy {
                    state.probe_accuracy = crate::state::ProbeAccuracyState::default();
                }
                state.probe_accuracy.last_probe_xy = xy;
                state.probe_accuracy.samples.push(z);
                if state.probe_accuracy.samples.len() > 20 {
                    state.probe_accuracy.samples.remove(0);
                }
                state.probe_last_z = Some(z);
            }
        }
    }

    // Eddy-NG Tap / Cartographer / Beacon probe lines:
    // "probe: at 104.500,98.000 bed will contact at z=0.062610"
    // "Tap probing reports z=0.062610"
    if let Some(z_pos) = lower
        .find("contact at z=")
        .map(|i| i + 13)
        .or_else(|| lower.find("reports z=").map(|i| i + 10))
    {
        let num_str = lower[z_pos..]
            .split(|c: char| c.is_whitespace() || c == ',' || c == ')')
            .next()
            .unwrap_or("");
        if let Ok(z) = num_str.parse::<f32>() {
            if z.is_finite() {
                state.probe_last_z = Some(z);
            }
        }
    }

    // PROBE_ACCURACY summary:
    // "probe accuracy results: maximum 0.015, minimum 0.010, range 0.005, average 0.012, median 0.012, standard deviation 0.001"
    if lower.starts_with("probe accuracy results:") {
        let extract = |key: &str| -> Option<f32> {
            let pos = lower.find(key)?;
            let rest = lower[pos + key.len()..].trim_start();
            let tok = rest.split([',', ' ']).next()?;
            tok.parse::<f32>().ok()
        };
        if let (Some(max), Some(min), Some(range), Some(avg), Some(std_dev)) = (
            extract("maximum"),
            extract("minimum"),
            extract("range"),
            extract("average"),
            extract("standard deviation"),
        ) {
            state.probe_accuracy.max = max;
            state.probe_accuracy.min = min;
            state.probe_accuracy.range = range;
            state.probe_accuracy.avg = avg;
            state.probe_accuracy.std_dev = std_dev;
            state.probe_accuracy.has_result = true;
        }
    }

    // Capture probe/calibration responses for the Studio's live feedback log
    if lower.contains("probe")
        || lower.contains("eddy")
        || lower.contains("ldc")
        || lower.contains("drift")
        || lower.contains("mad_hz")
        || lower.contains("noise")
        || lower.contains("bltouch")
        || lower.contains("beacon")
        || lower.contains("cartographer")
        || lower.contains("manual probe")
        || lower.contains("z_offset")
        || lower.contains("z position")
        || lower.contains("tap")
        || lower.contains("drive_current")
        || lower.contains("temperature_probe")
        || lower.contains("save_config")
    {
        if state.probe_log.len() >= 4 {
            state.probe_log.pop_front();
        }
        state.probe_log.push_back(clean.to_string());
    }
}

/// Replaces a Slint `ModelRc` only when its items actually changed, preventing 100ms
/// `sync_ui` ticks from destroying and recreating interactive widgets mid-click.
fn set_model_if_changed<T: PartialEq + Clone + 'static>(
    current: ModelRc<T>,
    next: Vec<T>,
    setter: impl FnOnce(ModelRc<T>),
) {
    let unchanged = current.row_count() == next.len()
        && next
            .iter()
            .enumerate()
            .all(|(i, item)| current.row_data(i).as_ref() == Some(item));
    if !unchanged {
        setter(ModelRc::new(VecModel::from(next)));
    }
}

/// Detects Klipper auto-backup files like `printer-20260312_104211.cfg` or `*.bkp`/`*.bak`.
fn is_klipper_backup(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    if name.ends_with(".bkp") || name.ends_with(".bak") {
        return true;
    }
    if let Some(rest) = name.strip_prefix("printer-").and_then(|s| s.strip_suffix(".cfg")) {
        return rest.len() >= 8 && rest.chars().all(|c| c.is_ascii_digit() || c == '_' || c == '-');
    }
    false
}

fn is_image_filename(name: &str) -> bool {
    let l = name.to_lowercase();
    l.ends_with(".png")
        || l.ends_with(".jpg")
        || l.ends_with(".jpeg")
        || l.ends_with(".webp")
        || l.ends_with(".gif")
        || l.ends_with(".bmp")
}

#[derive(Default)]
struct DirNode<'a> {
    subdirs: std::collections::BTreeMap<String, DirNode<'a>>,
    files: Vec<(String, &'a crate::state::ConfigFile)>,
}

/// Builds a flattened collapsible folder tree for the Config Editor sidebar.
fn build_config_tree(
    files: &[&crate::state::ConfigFile],
    expanded_dirs: &std::collections::HashSet<String>,
    active_path: &str,
    force_expand: bool,
) -> Vec<ConfigTreeItem> {
    let mut root = DirNode::default();
    for f in files {
        let parts: Vec<&str> = f.path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let mut node = &mut root;
        for dir in &parts[..parts.len() - 1] {
            node = node.subdirs.entry((*dir).to_string()).or_default();
        }
        node.files.push((parts[parts.len() - 1].to_string(), *f));
    }

    fn flatten(
        node: &DirNode<'_>,
        prefix: &str,
        depth: i32,
        expanded_dirs: &std::collections::HashSet<String>,
        active_path: &str,
        force_expand: bool,
        out: &mut Vec<ConfigTreeItem>,
    ) {
        // 1. Pinned root configs first (printer.cfg, moonraker.conf) when at depth 0
        let mut sorted_files = node.files.clone();
        sorted_files.sort_by(|a, b| {
            let rank = |n: &str| {
                if depth == 0 {
                    match n {
                        "printer.cfg" => 0,
                        "moonraker.conf" => 1,
                        "mainsail.cfg" | "fluidd.cfg" => 2,
                        _ => 3,
                    }
                } else {
                    3
                }
            };
            rank(&a.0)
                .cmp(&rank(&b.0))
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });

        // Emit pinned root files (rank < 3) before folders at root level
        if depth == 0 {
            for (name, f) in sorted_files
                .iter()
                .filter(|(n, _)| matches!(n.as_str(), "printer.cfg" | "moonraker.conf" | "mainsail.cfg" | "fluidd.cfg"))
            {
                out.push(ConfigTreeItem {
                    path: f.path.clone().into(),
                    name: name.clone().into(),
                    depth,
                    is_dir: false,
                    expanded: false,
                    is_image: is_image_filename(name),
                    size_str: format_bytes(f.size).into(),
                    active: active_path == f.path,
                });
            }
        }

        // 2. Subdirectories alphabetically
        for (dir_name, child) in &node.subdirs {
            let full_dir = if prefix.is_empty() {
                dir_name.clone()
            } else {
                format!("{prefix}/{dir_name}")
            };
            let is_exp = force_expand || expanded_dirs.contains(&full_dir);
            out.push(ConfigTreeItem {
                path: full_dir.clone().into(),
                name: dir_name.clone().into(),
                depth,
                is_dir: true,
                expanded: is_exp,
                is_image: false,
                size_str: "".into(),
                active: false,
            });
            if is_exp {
                flatten(
                    child,
                    &full_dir,
                    depth + 1,
                    expanded_dirs,
                    active_path,
                    force_expand,
                    out,
                );
            }
        }

        // 3. Remaining files alphabetically
        for (name, f) in &sorted_files {
            if depth == 0
                && matches!(
                    name.as_str(),
                    "printer.cfg" | "moonraker.conf" | "mainsail.cfg" | "fluidd.cfg"
                )
            {
                continue;
            }
            out.push(ConfigTreeItem {
                path: f.path.clone().into(),
                name: name.clone().into(),
                depth,
                is_dir: false,
                expanded: false,
                is_image: is_image_filename(name),
                size_str: format_bytes(f.size).into(),
                active: active_path == f.path,
            });
        }
    }

    let mut out = Vec::new();
    flatten(&root, "", 0, expanded_dirs, active_path, force_expand, &mut out);
    out
}

/// Builds `"1\n2\n3\n..."` matching the exact line count of a text buffer for the synced gutter.
fn build_line_numbers(text: &str) -> String {
    let count = text.split('\n').count().max(1);
    let mut out = String::with_capacity(count * 5);
    for i in 1..=count {
        if i > 1 {
            out.push('\n');
        }
        out.push_str(&i.to_string());
    }
    out
}

/// Lightweight Klipper `.cfg` / Moonraker `.conf` syntax highlighter with
/// in-file Find match flags, `[section]` jump list, and clickable `[include ...]` links.
fn tokenize_klipper_config(
    text: &str,
    active_path: &str,
    existing_files: &[&str],
    find_query_lower: &str,
    active_match_line: Option<usize>,
) -> (Vec<ConfigCodeLine>, Vec<ConfigSectionItem>) {
    let mut lines = Vec::new();
    let mut sections = Vec::new();
    for (idx, raw_line) in text.split('\n').enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let line_no = (idx + 1).to_string();
        let trimmed = line.trim_start();
        let matched = !find_query_lower.is_empty() && line.to_lowercase().contains(find_query_lower);
        let active_match = active_match_line == Some(idx);

        if trimmed.is_empty() {
            lines.push(ConfigCodeLine {
                line_no: line_no.into(),
                kind: 0,
                prefix: "".into(),
                key: "".into(),
                sep: "".into(),
                val: "".into(),
                val_kind: 0,
                comment: "".into(),
                matched,
                active_match,
                include_target: "".into(),
            });
            continue;
        }

        // Full-line comment (# or ;) — includes #*# SAVE_CONFIG lines for Find highlighting
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            lines.push(ConfigCodeLine {
                line_no: line_no.into(),
                kind: 2,
                prefix: line.into(),
                key: "".into(),
                sep: "".into(),
                val: "".into(),
                val_kind: 0,
                comment: "".into(),
                matched,
                active_match,
                include_target: "".into(),
            });
            continue;
        }

        // Section header: [stepper_x], [gcode_macro START_PRINT], or [include macros.cfg]
        if trimmed.starts_with('[') {
            let (code_part, comment_part) = split_inline_comment(line);
            let sec_label = code_part.trim();
            if sec_label.ends_with(']') {
                sections.push(ConfigSectionItem {
                    label: sec_label.into(),
                    line_idx: idx as i32,
                });
            }
            let include_target =
                resolve_klipper_include(sec_label, active_path, existing_files).unwrap_or_default();
            lines.push(ConfigCodeLine {
                line_no: line_no.into(),
                kind: 1,
                prefix: code_part.into(),
                key: "".into(),
                sep: "".into(),
                val: "".into(),
                val_kind: 0,
                comment: comment_part.into(),
                matched,
                active_match,
                include_target: include_target.into(),
            });
            continue;
        }

        // Jinja2 template lines inside macros ({% ... %} or {{ ... }})
        if trimmed.contains("{%") || trimmed.contains("{{") {
            lines.push(ConfigCodeLine {
                line_no: line_no.into(),
                kind: 4,
                prefix: line.into(),
                key: "".into(),
                sep: "".into(),
                val: "".into(),
                val_kind: 0,
                comment: "".into(),
                matched,
                active_match,
                include_target: "".into(),
            });
            continue;
        }

        // Key: Value or Key = Value
        let leading_len = line.len() - trimmed.len();
        let prefix = &line[..leading_len];
        let (code_part, comment_part) = split_inline_comment(trimmed);
        if let Some(sep_idx) = find_kv_separator(code_part) {
            let key = &code_part[..sep_idx];
            let sep_ch = &code_part[sep_idx..sep_idx + 1];
            let rest = &code_part[sep_idx + 1..];
            let ws_after = rest.len() - rest.trim_start().len();
            let sep = format!("{sep_ch}{}", &rest[..ws_after]);
            let val = &rest[ws_after..];
            let val_kind = classify_config_value(val.trim());
            lines.push(ConfigCodeLine {
                line_no: line_no.into(),
                kind: 3,
                prefix: prefix.into(),
                key: key.into(),
                sep: sep.into(),
                val: val.into(),
                val_kind,
                comment: comment_part.into(),
                matched,
                active_match,
                include_target: "".into(),
            });
            continue;
        }

        // Plain G-code / continuation line
        let (c_part, cm_part) = split_inline_comment(line);
        lines.push(ConfigCodeLine {
            line_no: line_no.into(),
            kind: 0,
            prefix: c_part.into(),
            key: "".into(),
            sep: "".into(),
            val: "".into(),
            val_kind: 0,
            comment: cm_part.into(),
            matched,
            active_match,
            include_target: "".into(),
        });
    }
    (lines, sections)
}

fn is_protected_config(path: &str) -> bool {
    let lower = path.trim().to_lowercase();
    matches!(lower.as_str(), "printer.cfg" | "moonraker.conf")
}

/// Validates a new config filename (rejects `..`, leading `/`, empty, or existing file overwrite).
fn validate_new_config_path(raw: &str, existing: &[&str]) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("Filename cannot be empty".into());
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return Err("Filename cannot start or end with '/'".into());
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err("Invalid path (cannot contain '..' or empty segments)".into());
    }
    if existing.iter().any(|e| e.eq_ignore_ascii_case(&trimmed)) {
        return Err(format!("\"{trimmed}\" already exists"));
    }
    Ok(trimmed)
}

/// Resolves an exact `[include <target>]` header against `parent_dir(active_path)` first,
/// then config root. Skips wildcard globs (`*`, `?`) and rejects path escapes outside `config/`.
fn resolve_klipper_include(
    section_header: &str,
    active_path: &str,
    existing_files: &[&str],
) -> Option<String> {
    let inner = section_header.trim().strip_prefix('[')?.strip_suffix(']')?.trim();
    let rest = inner
        .strip_prefix("include ")
        .or_else(|| inner.strip_prefix("INCLUDE "))?
        .trim();
    if rest.is_empty() || rest.contains('*') || rest.contains('?') || rest.starts_with('/') {
        return None;
    }

    let normalize = |base_dir: &str, rel: &str| -> Option<String> {
        let mut stack: Vec<&str> = if base_dir.is_empty() {
            Vec::new()
        } else {
            base_dir.split('/').filter(|s| !s.is_empty()).collect()
        };
        for seg in rel.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    stack.pop()?; // Reject escaping above config/ root
                }
                other => stack.push(other),
            }
        }
        if stack.is_empty() {
            None
        } else {
            Some(stack.join("/"))
        }
    };

    let parent_dir = active_path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .unwrap_or("");
    if let Some(rel_cand) = normalize(parent_dir, rest) {
        if let Some(&hit) = existing_files.iter().find(|&&f| f == rel_cand) {
            return Some(hit.to_string());
        }
    }
    if !parent_dir.is_empty() {
        if let Some(root_cand) = normalize("", rest) {
            if let Some(&hit) = existing_files.iter().find(|&&f| f == root_cand) {
                return Some(hit.to_string());
            }
        }
    }
    None
}

fn split_inline_comment(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' {
            // Preserve leading space before '#' so visual spacing stays exact
            let mut start = i;
            while start > 0 && bytes[start - 1] == b' ' {
                start -= 1;
            }
            return (&s[..start], &s[start..]);
        }
    }
    (s, "")
}

fn find_kv_separator(s: &str) -> Option<usize> {
    // Only treat as key: value if key is a simple identifier (no spaces before : or =)
    for (i, ch) in s.char_indices() {
        if ch == ':' || ch == '=' {
            if i > 0 {
                return Some(i);
            }
            return None;
        }
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.') {
            return None;
        }
    }
    None
}

fn classify_config_value(val: &str) -> i32 {
    if val.is_empty() {
        return 0;
    }
    let lower = val.to_lowercase();
    if matches!(lower.as_str(), "true" | "false" | "yes" | "no" | "on" | "off") {
        return 1;
    }
    // Numeric or comma-separated numeric coordinates (e.g., "40.0", "-0.25", "10, 20")
    let num_like = val
        .split(',')
        .all(|part| {
            let p = part.trim();
            !p.is_empty() && p.parse::<f64>().is_ok()
        });
    if num_like {
        return 1;
    }
    // Pin or serial path (e.g., "^!PA1", "EBBCan:PB13", "/dev/serial/...")
    if val.starts_with('/')
        || val.starts_with('^')
        || val.starts_with('!')
        || val.contains(':')
    {
        return 2;
    }
    0
}

/// Klipper `bed_screws.current_screw` is a 0-based integer index (or string in older/custom builds).
fn resolve_bed_screw_label(
    cur: &Value,
    names: &std::collections::HashMap<usize, String>,
) -> String {
    if let Some(idx) = cur.as_u64() {
        let i = idx as usize;
        return names
            .get(&i)
            .cloned()
            .unwrap_or_else(|| format!("Screw #{}", i + 1));
    }
    cur.as_str().unwrap_or("").to_string()
}

/// Klipper `SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO` enforces `0.0 <= val < 1.0`.
fn clamp_cruise_ratio(val: f32) -> f32 {
    val.clamp(0.0, 0.99)
}

/// Finds the Z-axis `endstop_pin` string across standard, delta, and `generic_cartesian` kinematics.
fn find_z_endstop_pin<'a>(
    settings: &'a serde_json::Map<String, Value>,
    kinematics: &str,
) -> Option<&'a str> {
    if kinematics == "generic_cartesian" {
        for (sk, sv) in settings {
            if let Some(name) = sk.strip_prefix("carriage ") {
                let is_z_axis = sv
                    .get("axis")
                    .and_then(|v| v.as_str())
                    .map(|a| a.eq_ignore_ascii_case("z"))
                    .unwrap_or(false)
                    || name.eq_ignore_ascii_case("z")
                    || name.eq_ignore_ascii_case("carriage_z");
                if is_z_axis {
                    if let Some(ep) = sv.get("endstop_pin").and_then(|v| v.as_str()) {
                        return Some(ep);
                    }
                }
            }
        }
        return None;
    }
    let key = if kinematics == "delta" {
        "stepper_a"
    } else {
        "stepper_z"
    };
    settings
        .get(key)
        .and_then(|s| s.get("endstop_pin"))
        .and_then(|v| v.as_str())
}

#[cfg(test)]
mod klipper_pass2_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bed_screws_current_screw_integer_and_named() {
        let mut names = std::collections::HashMap::new();
        names.insert(0, "Front Left".to_string());
        names.insert(1, "Front Right".to_string());
        assert_eq!(resolve_bed_screw_label(&json!(0), &names), "Front Left");
        assert_eq!(resolve_bed_screw_label(&json!(1), &names), "Front Right");
        assert_eq!(resolve_bed_screw_label(&json!(2), &names), "Screw #3");
        assert_eq!(resolve_bed_screw_label(&json!(null), &names), "");
    }

    #[test]
    fn cruise_ratio_strictly_below_one() {
        assert!((clamp_cruise_ratio(1.0) - 0.99).abs() < 1e-6);
        assert!((clamp_cruise_ratio(1.5) - 0.99).abs() < 1e-6);
        assert!((clamp_cruise_ratio(-0.2) - 0.0).abs() < 1e-6);
        assert!((clamp_cruise_ratio(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn generic_cartesian_z_carriage_endstop_detection() {
        let settings = json!({
            "carriage my_x": { "axis": "x", "endstop_pin": "^PA0" },
            "carriage z_lift": { "axis": "z", "endstop_pin": "probe:z_virtual_endstop" }
        });
        let map = settings.as_object().unwrap();
        assert_eq!(
            find_z_endstop_pin(map, "generic_cartesian"),
            Some("probe:z_virtual_endstop")
        );
    }

    #[test]
    fn console_autocomplete_first_token_and_hidden_underscore() {
        let help = vec![
            ("_INTERNAL".into(), "Hidden macro".into()),
            ("BED_MESH_CALIBRATE".into(), "Perform Mesh Bed Leveling".into()),
            ("BED_MESH_CLEAR".into(), "Clear the Mesh".into()),
            ("SET_PRESSURE_ADVANCE".into(), "Set pressure advance".into()),
        ];
        // Typing "bed_m" returns both BED_MESH_* and LCP is "BED_MESH_C"
        let (sugs, _) = compute_console_completions("bed_m", &help);
        assert_eq!(sugs, vec!["BED_MESH_CALIBRATE", "BED_MESH_CLEAR"]);
        assert_eq!(
            apply_tab_completion("bed_m", &help),
            Some("BED_MESH_C".to_string())
        );
        // Typing parameters preserves the active command's help hint
        let (sugs2, hint2) =
            compute_console_completions("SET_PRESSURE_ADVANCE ADVANCE=0.04", &help);
        assert!(sugs2.is_empty());
        assert!(hint2.contains("Set pressure advance"));
        // Leading '_' hides internal macros unless '_' is typed
        let (sugs3, _) = compute_console_completions("_int", &help);
        assert_eq!(sugs3, vec!["_INTERNAL"]);
    }

    #[test]
    fn exclude_object_polygon_hit_test_and_delta_negative_bounds() {
        let mut eo = crate::state::ExcludeObjectState::default();
        // L-shaped outer part + small inner part nested inside outer AABB
        eo.objects.push(ExcludeObjectEntry {
            name: "outer_L".into(),
            min_x: -50.0,
            min_y: -50.0,
            max_x: 50.0,
            max_y: 50.0,
            polygon: vec![
                [-50.0, -50.0],
                [50.0, -50.0],
                [50.0, -20.0],
                [-20.0, -20.0],
                [-20.0, 50.0],
                [-50.0, 50.0],
            ],
        });
        eo.objects.push(ExcludeObjectEntry {
            name: "inner_box".into(),
            min_x: 0.0,
            min_y: 0.0,
            max_x: 30.0,
            max_y: 30.0,
            polygon: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
        });
        // Bed bounds [-100..100, -100..100] (Delta style): point (15, 15) => u=0.575, v=0.425
        let hit = hit_test_exclude_object(&eo, 0.575, 0.425, -100.0, -100.0, 200.0, 200.0);
        assert_eq!(hit.as_deref(), Some("inner_box"));
        // Excluded objects are skipped
        eo.excluded_objects.push("inner_box".into());
        let hit2 = hit_test_exclude_object(&eo, 0.575, 0.425, -100.0, -100.0, 200.0, 200.0);
        assert_eq!(hit2, None);
    }
}

/// Computes up to 4 first-token command completions and an inline help hint from `printer.gcode.help`.
/// Hides `_`-prefixed internal macros unless the user explicitly types `_`.
/// Preserves the active command's help hint while typing parameters after the first space.
fn compute_console_completions(
    input: &str,
    help: &[(String, String)],
) -> (Vec<String>, String) {
    let trimmed = input.trim_start();
    if trimmed.is_empty() || help.is_empty() {
        return (Vec::new(), String::new());
    }
    let has_space = trimmed.contains(char::is_whitespace);
    let token = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_uppercase();
    if token.is_empty() {
        return (Vec::new(), String::new());
    }

    if has_space {
        let hint = help
            .iter()
            .find(|(cmd, _)| cmd.eq_ignore_ascii_case(&token))
            .map(|(cmd, desc)| format!("{cmd}: {desc}"))
            .unwrap_or_default();
        return (Vec::new(), hint);
    }

    let allow_internal = token.starts_with('_');
    let matches: Vec<&(String, String)> = help
        .iter()
        .filter(|(cmd, _)| {
            if !allow_internal && cmd.starts_with('_') {
                return false;
            }
            cmd.to_uppercase().starts_with(&token)
        })
        .collect();

    if matches.is_empty() {
        return (Vec::new(), String::new());
    }

    let exact_hint = matches
        .iter()
        .find(|(cmd, _)| cmd.eq_ignore_ascii_case(&token))
        .or_else(|| if matches.len() == 1 { matches.first() } else { None })
        .map(|(cmd, desc)| format!("{cmd}: {desc}"))
        .unwrap_or_default();

    let sugs: Vec<String> = matches
        .iter()
        .take(4)
        .map(|(cmd, _)| cmd.clone())
        .collect();
    (sugs, exact_hint)
}

/// Applies Tab completion (longest common prefix, or full match if unique) to the first token.
fn apply_tab_completion(input: &str, help: &[(String, String)]) -> Option<String> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) || help.is_empty() {
        return None;
    }
    let token = trimmed.to_uppercase();
    let allow_internal = token.starts_with('_');
    let matches: Vec<&str> = help
        .iter()
        .filter(|(cmd, _)| {
            if !allow_internal && cmd.starts_with('_') {
                return false;
            }
            cmd.to_uppercase().starts_with(&token)
        })
        .map(|(cmd, _)| cmd.as_str())
        .collect();

    if matches.is_empty() {
        return None;
    }
    if matches.len() == 1 {
        return Some(format!("{} ", matches[0]));
    }
    // Longest common prefix across all matches
    let first = matches[0].as_bytes();
    let mut lcp = first.len();
    for m in &matches[1..] {
        let mb = m.as_bytes();
        lcp = lcp.min(mb.len());
        for i in 0..lcp {
            if !first[i].eq_ignore_ascii_case(&mb[i]) {
                lcp = i;
                break;
            }
        }
    }
    while lcp > 0 && !matches[0].is_char_boundary(lcp) {
        lcp -= 1;
    }
    let prefix = &matches[0][..lcp];
    if prefix.len() > trimmed.len() {
        Some(prefix.to_string())
    } else {
        Some(matches[0].to_string())
    }
}

/// Extracts unique UPPERCASE Klipper macro parameter names from a Jinja2 `gcode` template.
/// Matches `params.KEY`, `params['KEY']`, `params["KEY"]`, and `params.get('KEY'...)` / `params.get("KEY"...)`.
/// Excludes Klipper's built-in `RAWPARAMS` and never evaluates Jinja default expressions.
fn extract_klipper_macro_params(gcode: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = gcode.as_bytes();
    let mut i = 0;
    while i + 6 < bytes.len() {
        // Pure byte-slice ASCII comparison so multi-byte UTF-8 chars (e.g. '³', '°') never panic
        if bytes[i..i + 6].eq_ignore_ascii_case(b"params") {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if prev_ok {
                let mut p = i + 6;
                while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                    p += 1;
                }
                let mut extracted: Option<String> = None;
                if p < bytes.len() && bytes[p] == b'.' {
                    p += 1;
                    let start = p;
                    while p < bytes.len() && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_')
                    {
                        p += 1;
                    }
                    let ident = std::str::from_utf8(&bytes[start..p]).unwrap_or("");
                    if ident.eq_ignore_ascii_case("get") {
                        // params.get('KEY', ...) or params.get("KEY", ...)
                        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                            p += 1;
                        }
                        if p < bytes.len() && bytes[p] == b'(' {
                            p += 1;
                            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                                p += 1;
                            }
                            if p < bytes.len() && (bytes[p] == b'\'' || bytes[p] == b'"') {
                                let q = bytes[p];
                                p += 1;
                                let ks = p;
                                while p < bytes.len() && bytes[p] != q {
                                    p += 1;
                                }
                                if p < bytes.len() && p > ks {
                                    if let Ok(s) = std::str::from_utf8(&bytes[ks..p]) {
                                        extracted = Some(s.to_string());
                                    }
                                }
                            }
                        }
                    } else if !ident.is_empty()
                        && !matches!(
                            ident.to_lowercase().as_str(),
                            "keys" | "values" | "items" | "copy" | "pop" | "update"
                        )
                    {
                        extracted = Some(ident.to_string());
                    }
                } else if p < bytes.len() && bytes[p] == b'[' {
                    p += 1;
                    while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                        p += 1;
                    }
                    if p < bytes.len() && (bytes[p] == b'\'' || bytes[p] == b'"') {
                        let q = bytes[p];
                        p += 1;
                        let ks = p;
                        while p < bytes.len() && bytes[p] != q {
                            p += 1;
                        }
                        if p < bytes.len() && p > ks {
                            if let Ok(s) = std::str::from_utf8(&bytes[ks..p]) {
                                extracted = Some(s.to_string());
                            }
                        }
                    }
                }
                if let Some(raw_key) = extracted {
                    let key = raw_key.trim().to_uppercase();
                    let valid = !key.is_empty()
                        && key != "RAWPARAMS"
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
                    if valid && !out.contains(&key) {
                        out.push(key);
                    }
                }
                i = p.max(i + 6);
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Builds a safe single-line Klipper macro invocation from user-entered optional parameters.
/// Skips blank values, strips `\r`/`\n` against G-code injection, and quotes values with spaces.
fn build_macro_command(name: &str, params: &[(String, String)]) -> String {
    let mut parts = vec![name.trim().to_string()];
    for (k, v) in params {
        let clean: String = v
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            continue;
        }
        let qv = quote_klipper_param(trimmed);
        parts.push(format!("{k}={qv}"));
    }
    parts.join(" ")
}

#[cfg(test)]
mod phase2_macro_tests {
    use super::*;

    #[test]
    fn extracts_all_klipper_jinja_param_variants() {
        let gcode = r#"
            # Flow rate 24 mm³/s at 240°C — multi-byte UTF-8 safe!
            {% set bed = params.BED|default(60)|float %}
            {% set ext = params['EXTRUDER']|default(210)|float %}
            {% set chm = params["CHAMBER"]|default(0)|int %}
            {% set msg = params.get('MATERIAL', 'PLA') %}
            {% set raw = params.RAWPARAMS %}
            {% set dup = params.bed|default(50) %}
        "#;
        assert_eq!(
            extract_klipper_macro_params(gcode),
            vec!["BED", "EXTRUDER", "CHAMBER", "MATERIAL"]
        );
    }

    #[test]
    fn builds_safe_macro_command_skipping_blanks_and_newlines() {
        let params = vec![
            ("BED".into(), "105".into()),
            ("CHAMBER".into(), "   ".into()),
            ("MSG".into(), "hello world\nM112".into()),
        ];
        assert_eq!(
            build_macro_command("PRINT_START", &params),
            "PRINT_START BED=105 MSG=\"hello worldM112\""
        );
    }

    #[test]
    fn resolves_klipper_relative_includes_and_blocks_globs_and_escapes() {
        let files = ["printer.cfg", "mmu/base/mmu.cfg", "mmu/base/mmu_hardware.cfg", "macros/clean.cfg"];
        assert_eq!(
            resolve_klipper_include("[include mmu_hardware.cfg]", "mmu/base/mmu.cfg", &files),
            Some("mmu/base/mmu_hardware.cfg".into())
        );
        assert_eq!(
            resolve_klipper_include("[include ../../macros/clean.cfg]", "mmu/base/mmu.cfg", &files),
            Some("macros/clean.cfg".into())
        );
        assert_eq!(
            resolve_klipper_include("[include macros/*.cfg]", "printer.cfg", &files),
            None
        );
        assert_eq!(
            resolve_klipper_include("[include ../../../etc/passwd]", "mmu/base/mmu.cfg", &files),
            None
        );
    }

    #[test]
    fn validates_new_config_paths_against_traversal_and_overwrite() {
        let files = ["printer.cfg", "macros/start.cfg"];
        assert!(validate_new_config_path("../evil.cfg", &files).is_err());
        assert!(validate_new_config_path("/abs.cfg", &files).is_err());
        assert!(validate_new_config_path("printer.cfg", &files).is_err());
        assert_eq!(
            validate_new_config_path("macros/new.cfg", &files).unwrap(),
            "macros/new.cfg"
        );
    }

    #[test]
    fn phase4_mesh_delta_bilinear_and_history_csv_and_cfg_extract() {
        // 1. Mesh delta bilinear resampling over intersection
        let mut bm = crate::state::BedMeshState {
            profile_name: "asa".into(),
            matrix: vec![vec![0.10, 0.20], vec![0.30, 0.40]],
            probed_matrix: vec![vec![0.10, 0.20], vec![0.30, 0.40]],
            mesh_min: [0.0, 0.0],
            mesh_max: [100.0, 100.0],
            has_bounds: true,
            ..Default::default()
        };
        bm.profile_matrices
            .insert("pla".into(), vec![vec![0.05, 0.05], vec![0.05, 0.05]]);
        bm.profile_bounds
            .insert("pla".into(), ([0.0, 0.0], [100.0, 100.0]));
        let delta = compute_mesh_delta(&bm, "pla", 200.0, 200.0).unwrap();
        assert!((delta.matrix[0][0] - 0.05).abs() < 1e-4);
        assert!((delta.matrix[1][1] - 0.35).abs() < 1e-4);

        // 2. Abnormal history status filter
        assert!(history_matches_filter("klippy_shutdown", "benchy.gcode", 3, ""));
        assert!(history_matches_filter("interrupted", "benchy.gcode", 3, "benchy"));
        assert!(!history_matches_filter("completed", "benchy.gcode", 3, ""));

        // 3. RFC-4180 CSV escaping
        assert_eq!(csv_escape("part, \"v2\".gcode"), "\"part, \"\"v2\"\".gcode\"");

        // 4. Extract .cfg from Klipper shutdown message (stripping printer_data/config/)
        let cfg_files = vec![crate::state::ConfigFile {
            path: "mmu/base/mmu.cfg".into(),
            size: 100,
            modified: 1.0,
        }];
        let msg = "Config error in '/home/pi/printer_data/config/mmu/base/mmu.cfg': pin invalid";
        assert_eq!(
            extract_cfg_from_klippy_message(msg, &cfg_files),
            Some("mmu/base/mmu.cfg".into())
        );

        // 5. UTF-8 safety in hex color parser and tab completion
        assert_eq!(parse_color_string("🔴🔴🔴"), None);
        assert_eq!(parse_color_string("éééé"), None);
        assert!(parse_color_string("#ff8800").is_some());
    }
}

fn find_latest_shaketune_plot(files: &[crate::state::ConfigFile]) -> Option<&crate::state::ConfigFile> {
    files
        .iter()
        .filter(|f| {
            let l = f.path.to_lowercase();
            l.contains("shaketune") && l.ends_with(".png")
        })
        .max_by(|a, b| {
            a.modified
                .partial_cmp(&b.modified)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.path.cmp(&b.path))
        })
}

fn history_matches_filter(status: &str, filename: &str, mode: i32, query_lower: &str) -> bool {
    if !query_lower.is_empty() && !filename.to_lowercase().contains(query_lower) {
        return false;
    }
    let s = status.to_lowercase();
    match mode {
        1 => s == "completed",
        2 => s == "cancelled" || s == "canceled",
        3 => matches!(
            s.as_str(),
            "error" | "klippy_shutdown" | "klippy_disconnect" | "interrupted" | "server_exit"
        ),
        _ => true,
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn format_history_csv(jobs: &[crate::state::HistoryJob]) -> String {
    let mut out = String::from("date,filename,status,duration_s,filament_mm\n");
    for j in jobs {
        let dstr = if j.start_time > 0.0 {
            Local
                .timestamp_opt(j.start_time as i64, 0)
                .single()
                .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{},{},{},{:.1},{:.1}\n",
            csv_escape(&dstr),
            csv_escape(&j.filename),
            csv_escape(&j.status),
            j.print_duration,
            j.filament_used_mm
        ));
    }
    out
}

/// Extracts a referenced `.cfg` path from Klipper's `webhooks.state_message`, stripping
/// any leading `.../printer_data/config/` prefix and matching against `config_files`.
fn extract_cfg_from_klippy_message(
    msg: &str,
    config_files: &[crate::state::ConfigFile],
) -> Option<String> {
    if msg.is_empty() {
        return None;
    }
    for raw_tok in msg.split(|c: char| {
        c.is_whitespace() || matches!(c, '\'' | '"' | '`' | ',' | ';' | '(' | ')' | '[' | ']')
    }) {
        let tok = raw_tok.trim_end_matches(':');
        if !tok.to_lowercase().ends_with(".cfg") {
            continue;
        }
        let stripped = if let Some((_, after)) = tok.split_once("printer_data/config/") {
            after
        } else if let Some((_, after)) = tok.split_once("/config/") {
            after
        } else {
            tok.trim_start_matches('/')
        };
        if let Some(hit) = config_files.iter().find(|f| f.path == stripped) {
            return Some(hit.path.clone());
        }
        if stripped == "printer.cfg" {
            return Some("printer.cfg".into());
        }
    }
    None
}

/// Evaluates Pre-Flight safety warnings by cross-checking parsed G-code metadata against
/// live Klipper and Happy Hare state (MMU active gate material/empty, nozzle diameter, SAVE_CONFIG).
fn evaluate_preflight_warnings(
    state: &PrinterState,
    meta: &crate::state::PreflightMetadata,
) -> (Vec<String>, bool) {
    let mut warnings = Vec::new();
    let mut mmu_mismatch = false;

    if state.mmu.present && state.mmu.active_gate >= 0 {
        let active_idx = state.mmu.active_gate as usize;
        if let Some(gate) = state.mmu.gates.iter().find(|g| g.index == active_idx) {
            if gate.status == 0 {
                warnings.push(format!("Active MMU gate G{} is empty", gate.index));
                mmu_mismatch = true;
            } else if !meta.filament_type.is_empty() && !gate.material.is_empty() {
                let gcode_primary = meta
                    .filament_type
                    .split([';', ','])
                    .next()
                    .unwrap_or("")
                    .trim();
                let g_up = gcode_primary.to_uppercase();
                let m_up = gate.material.trim().to_uppercase();
                if !g_up.is_empty()
                    && !m_up.is_empty()
                    && g_up != m_up
                    && !g_up.starts_with(&m_up)
                    && !m_up.starts_with(&g_up)
                {
                    warnings.push(format!(
                        "Material mismatch: G-code expects {gcode_primary}, active gate G{} has {}",
                        gate.index,
                        gate.material.trim()
                    ));
                    mmu_mismatch = true;
                }
            }
        }
    }

    if let (Some(g_noz), Some(cfg_noz)) = (meta.nozzle_diameter, state.extruder_nozzle_diameter) {
        if g_noz > 0.05 && cfg_noz > 0.05 && (g_noz - cfg_noz).abs() > 0.04 {
            warnings.push(format!(
                "Nozzle mismatch: G-code sliced for {g_noz:.2} mm, printer configured for {cfg_noz:.2} mm"
            ));
        }
    }

    if state.save_config_pending {
        warnings.push(
            "Pending SAVE_CONFIG changes — restart may discard unsaved calibration".into(),
        );
    }

    (warnings, mmu_mismatch)
}

/// Extracts a Klipper config `[section]` name from a `config_warnings` message, e.g.
/// `"Option 'z_offset' in section 'probe_eddy_current btt_eddy' is deprecated."`.
fn extract_warning_section(msg: &str) -> Option<String> {
    let idx = msg
        .as_bytes()
        .windows(8)
        .position(|w| w.eq_ignore_ascii_case(b"section "))?;
    let rest = msg[idx + 8..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '\'' || quote == '"' || quote == '[' {
        let end_ch = if quote == '[' { ']' } else { quote };
        let inner = &rest[quote.len_utf8()..];
        let end = inner.find(end_ch)?;
        let sec = inner[..end].trim();
        if !sec.is_empty() {
            return Some(sec.to_string());
        }
    }
    None
}

#[cfg(test)]
mod ux_audit_tests {
    use super::*;
    use crate::state::{MmuGate, PreflightMetadata};

    #[test]
    fn preflight_detects_material_nozzle_and_save_config_mismatches() {
        let mut st = PrinterState::default();
        st.mmu.present = true;
        st.mmu.active_gate = 1;
        st.mmu.gates.push(MmuGate {
            index: 1,
            status: 1,
            has_color: false,
            color_rgb: [0.0; 3],
            material: "PLA".into(),
            name: String::new(),
            spool_id: -1,
            temperature: 210,
            endless_spool_group: 0,
        });
        st.extruder_nozzle_diameter = Some(0.4);
        st.save_config_pending = true;

        let meta = PreflightMetadata {
            filename: "part.gcode".into(),
            filament_type: "ASA;PLA".into(),
            nozzle_diameter: Some(0.6),
            ..Default::default()
        };
        let (warns, mmu_mis) = evaluate_preflight_warnings(&st, &meta);
        assert!(mmu_mis);
        assert_eq!(warns.len(), 3);
        assert!(warns[0].contains("ASA") && warns[0].contains("PLA"));
        assert!(warns[1].contains("0.60 mm") && warns[1].contains("0.40 mm"));
        assert!(warns[2].contains("SAVE_CONFIG"));
    }

    #[test]
    fn preflight_passes_matching_material_and_nozzle() {
        let mut st = PrinterState::default();
        st.mmu.present = true;
        st.mmu.active_gate = 0;
        st.mmu.gates.push(MmuGate {
            index: 0,
            status: 2,
            has_color: false,
            color_rgb: [0.0; 3],
            material: "PLA".into(),
            name: String::new(),
            spool_id: -1,
            temperature: 210,
            endless_spool_group: 0,
        });
        st.extruder_nozzle_diameter = Some(0.4);

        let meta = PreflightMetadata {
            filename: "benchy.gcode".into(),
            filament_type: "PLA+".into(),
            nozzle_diameter: Some(0.4),
            ..Default::default()
        };
        let (warns, mmu_mis) = evaluate_preflight_warnings(&st, &meta);
        assert!(!mmu_mis);
        assert!(warns.is_empty());
    }

    #[test]
    fn extracts_section_from_klipper_config_warnings() {
        assert_eq!(
            extract_warning_section(
                "Option 'z_offset' in section 'probe_eddy_current btt_eddy' is deprecated."
            ),
            Some("probe_eddy_current btt_eddy".into())
        );
        assert_eq!(
            extract_warning_section("Deprecated option in section [extruder]"),
            Some("extruder".into())
        );
        assert_eq!(extract_warning_section("Generic warning with no section"), None);
    }

    #[test]
    fn heat_soak_radar_detects_ramping_vs_equilibrium() {
        let now = std::time::Instant::now();
        let mut samples = VecDeque::new();
        // Rapidly heating (+4°C/min) -> not at equilibrium
        samples.push_back((now - Duration::from_secs(60), 40.0, 0.95));
        samples.push_back((now, 44.0, 0.85));
        // Bed still ramping -> HEATING
        let st_heat = compute_heat_soak_status(&samples, 80.0, 105.0);
        assert!(!st_heat.ready);
        assert!(st_heat.label.contains("HEATING"));

        // Bed at target, chamber still rapidly heating (+4°C/min) -> SOAKING
        let st_ramp = compute_heat_soak_status(&samples, 104.8, 105.0);
        assert!(!st_ramp.ready);
        assert!(st_ramp.label.contains("SOAKING"));

        // Stable for 120s (|dT/dt| < 0.15°C/min, steady bed PWM) -> EQUILIBRIUM ✓
        samples.clear();
        for s in (0..=120).step_by(10) {
            samples.push_back((
                now - Duration::from_secs(120 - s),
                54.8 + (s as f32 * 0.0005),
                0.31,
            ));
        }
        let st_eq = compute_heat_soak_status(&samples, 105.0, 105.0);
        assert!(st_eq.ready);
        assert!(st_eq.label.contains("EQUILIBRIUM"));
    }
}

struct HeatSoakStatus {
    label: String,
    ready: bool,
}

/// Computes thermal equilibrium status from rolling `(timestamp, temp, bed_pwm)` samples.
fn compute_heat_soak_status(
    samples: &VecDeque<(std::time::Instant, f32, f32)>,
    bed_temp: f32,
    bed_target: f32,
) -> HeatSoakStatus {
    if (bed_target - bed_temp) > 1.0 {
        let pct = ((bed_temp / bed_target.max(1.0)) * 100.0).clamp(0.0, 99.0);
        return HeatSoakStatus {
            label: format!("HEATING {pct:.0}%"),
            ready: false,
        };
    }
    let Some(&(t0, temp0, _)) = samples.front() else {
        return HeatSoakStatus {
            label: "SOAKING 0%".into(),
            ready: false,
        };
    };
    let Some(&(t1, temp1, _)) = samples.back() else {
        return HeatSoakStatus {
            label: "SOAKING 0%".into(),
            ready: false,
        };
    };
    let elapsed_s = t1.saturating_duration_since(t0).as_secs_f32();
    let dt_per_min = if elapsed_s >= 10.0 {
        ((temp1 - temp0) / elapsed_s) * 60.0
    } else {
        1.0
    };

    // Bed PWM stability (standard deviation across recent samples)
    let n = samples.len().max(1) as f32;
    let mean_pwm = samples.iter().map(|s| s.2).sum::<f32>() / n;
    let pwm_var = samples
        .iter()
        .map(|s| (s.2 - mean_pwm).powi(2))
        .sum::<f32>()
        / n;
    let pwm_std = pwm_var.sqrt();

    let stable_drift = dt_per_min.abs() <= 0.20;
    let stable_pwm = pwm_std <= 0.04;
    if elapsed_s >= 90.0 && stable_drift && stable_pwm {
        HeatSoakStatus {
            label: "EQUILIBRIUM ✓".into(),
            ready: true,
        }
    } else {
        let time_frac = (elapsed_s / 120.0).clamp(0.0, 0.7);
        let drift_frac = (1.0 - (dt_per_min.abs() / 1.5).clamp(0.0, 1.0)) * 0.3;
        let pct = ((time_frac + drift_frac) * 100.0).clamp(5.0, 99.0);
        HeatSoakStatus {
            label: format!("SOAKING {pct:.0}% · {:+.1}°/m", dt_per_min),
            ready: false,
        }
    }
}
