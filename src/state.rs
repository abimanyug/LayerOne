use std::collections::VecDeque;

pub const MAX_TEMP_HISTORY: usize = 120;
pub const MAX_CONSOLE_LINES: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

impl ConnectionState {
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }
}

#[derive(Debug, Clone)]
pub struct ExtraSensor {
    pub key: String,
    pub name: String,
    pub temperature: f32,
    pub target: f32,
    pub max_temp: f32,
}

#[derive(Debug, Clone)]
pub struct CanbusStat {
    pub key: String,
    pub name: String,
    pub rx_error: u32,
    pub tx_error: u32,
    pub tx_retries: u32,
    pub bus_state: String,
}

#[derive(Debug, Clone)]
pub struct GcodeFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: f64,
}

#[derive(Debug, Clone)]
pub struct ConfigFile {
    pub path: String,
    pub size: u64,
    pub modified: f64,
}

#[derive(Debug, Clone)]
pub struct AnnouncementEntry {
    pub entry_id: String,
    pub title: String,
    pub description: String,
    pub url: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct McuHealthEntry {
    pub name: String,
    pub mcu_version: String,
    pub awake_pct: f32,
    pub bytes_retransmit: u64,
    pub prev_retransmit: Option<u64>,
    pub bytes_invalid: u64,
}

#[derive(Debug, Clone)]
pub struct PowerDevice {
    pub device: String,
    pub status: String,
    pub locked_while_printing: bool,
}

#[derive(Debug, Clone)]
pub struct OutputPin {
    pub key: String,
    pub name: String,
    pub value: f32, // 0.0..=1.0 normalized
    pub is_pwm: bool,
    pub scale: f32,
}

#[derive(Debug, Clone)]
pub struct ExtraFan {
    pub key: String,
    pub name: String,
    pub speed: f32, // 0.0..=1.0
    pub controllable: bool,
}

#[derive(Debug, Clone)]
pub struct WebcamInfo {
    pub name: String,
    pub stream_url: String,
    pub snapshot_url: String,
    pub flip_h: bool,
    pub flip_v: bool,
    pub rotation: u16,
}

#[derive(Debug, Clone, Default)]
pub struct PreflightMetadata {
    pub filename: String,
    pub estimated_time: Option<f64>,
    pub filament_total_mm: Option<f64>,
    pub filament_weight_g: Option<f64>,
    pub filament_type: String,
    pub nozzle_diameter: Option<f32>,
    pub first_layer_extr_temp: Option<f32>,
    pub first_layer_bed_temp: Option<f32>,
    pub layer_height: Option<f32>,
    pub thumbnail: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct ExcludeObjectEntry {
    pub name: String,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub polygon: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Default)]
pub struct ExcludeObjectState {
    pub objects: Vec<ExcludeObjectEntry>,
    pub excluded_objects: Vec<String>,
    pub current_object: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FilamentSensor {
    pub name: String,
    pub display_name: String,
    pub detected: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct QueuedJob {
    pub job_id: String,
    pub filename: String,
}

#[derive(Debug, Clone, Default)]
pub struct CalibrationStatus {
    pub eddy_drive_current: Option<i32>,
    pub eddy_cal_points: usize,
    pub eddy_drift_curves: usize,
    pub eddy_cal_temp: Option<f32>,
    pub tap_threshold: Option<f32>,
    pub probe_z_offset: Option<f32>,
    pub shaper_x: String,
    pub shaper_y: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProbeAccuracyState {
    pub samples: Vec<f32>,
    pub last_probe_xy: Option<(f32, f32)>,
    pub min: f32,
    pub max: f32,
    pub range: f32,
    pub avg: f32,
    pub std_dev: f32,
    pub has_result: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProbeInfo {
    pub present: bool,
    pub label: String,
    pub kind: String, // "eddy" | "eddy_ng" | "bltouch" | "beacon" | "cartographer" | "load_cell" | "dockable" | "smart_effector" | "probe"
    pub chip_name: String,
    pub has_temp_probe: bool,
    pub temp_probe_name: String,
    pub supports_rapid_scan: bool,
    pub supports_tap: bool,
    pub tap_cmd: String,
}

#[derive(Debug, Clone, Default)]
pub struct BedMeshState {
    pub profile_name: String,
    pub is_preview_only: bool,
    pub user_cleared: bool,
    pub profiles: Vec<String>,
    pub profile_matrices: std::collections::HashMap<String, Vec<Vec<f32>>>,
    pub profile_bounds: std::collections::HashMap<String, ([f32; 2], [f32; 2])>,
    pub probed_matrix: Vec<Vec<f32>>,
    pub mesh_matrix: Vec<Vec<f32>>,
    pub matrix: Vec<Vec<f32>>,
    pub mesh_min: [f32; 2],
    pub mesh_max: [f32; 2],
    pub has_bounds: bool,
    pub min_z: f32,
    pub max_z: f32,
    pub variance: f32,
    pub mean_z: f32,
    pub std_dev: f32,
    pub min_pos: [f32; 2],
    pub max_pos: [f32; 2],
    pub min_rc: (usize, usize),
    pub max_rc: (usize, usize),
    pub tilt_x: f32, // right edge avg - left edge avg (mm)
    pub tilt_y: f32, // rear edge avg - front edge avg (mm)
}

impl BedMeshState {
    /// Returns the effective (min_xy, max_xy) bounds, falling back to bed dimensions.
    pub fn effective_bounds(&self, bed_x: f32, bed_y: f32) -> ([f32; 2], [f32; 2]) {
        if self.has_bounds
            && self.mesh_max[0] > self.mesh_min[0] + 1.0
            && self.mesh_max[1] > self.mesh_min[1] + 1.0
        {
            (self.mesh_min, self.mesh_max)
        } else {
            ([0.0, 0.0], [bed_x.max(10.0), bed_y.max(10.0)])
        }
    }

    /// Recomputes min/max/mean/std-dev/peak/valley/X-tilt/Y-tilt from a chosen matrix.
    pub fn recompute_stats(&mut self, bed_x: f32, bed_y: f32) {
        let mat = &self.matrix;
        if mat.is_empty() || mat[0].is_empty() {
            return;
        }
        let rows = mat.len();
        let cols = mat[0].len();
        let (bmin, bmax) = self.effective_bounds(bed_x, bed_y);

        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        let mut min_rc = (0usize, 0usize);
        let mut max_rc = (0usize, 0usize);
        let mut sum = 0.0f64;
        let mut count = 0usize;

        for (r, row) in mat.iter().enumerate() {
            for (c, &z) in row.iter().enumerate() {
                if !z.is_finite() {
                    continue;
                }
                if z < min_z {
                    min_z = z;
                    min_rc = (r, c);
                }
                if z > max_z {
                    max_z = z;
                    max_rc = (r, c);
                }
                sum += z as f64;
                count += 1;
            }
        }
        if count == 0 || !min_z.is_finite() || !max_z.is_finite() {
            return;
        }
        let mean = (sum / count as f64) as f32;
        let mut sq_sum = 0.0f64;
        for row in mat {
            for &z in row {
                if z.is_finite() {
                    let d = (z - mean) as f64;
                    sq_sum += d * d;
                }
            }
        }
        let std_dev = ((sq_sum / count as f64).sqrt()) as f32;

        let rc_to_xy = |r: usize, c: usize| -> [f32; 2] {
            let fx = if cols > 1 {
                c as f32 / (cols - 1) as f32
            } else {
                0.5
            };
            let fy = if rows > 1 {
                r as f32 / (rows - 1) as f32
            } else {
                0.5
            };
            [
                bmin[0] + fx * (bmax[0] - bmin[0]),
                bmin[1] + fy * (bmax[1] - bmin[1]),
            ]
        };

        // X tilt: average of rightmost column minus leftmost column
        let mut left_sum = 0.0f32;
        let mut right_sum = 0.0f32;
        for row in mat {
            left_sum += row[0];
            right_sum += row[cols - 1];
        }
        let tilt_x = (right_sum - left_sum) / rows as f32;

        // Y tilt: average of rear row (rows-1) minus front row (0)
        let front_avg = mat[0].iter().sum::<f32>() / cols as f32;
        let rear_avg = mat[rows - 1].iter().sum::<f32>() / cols as f32;
        let tilt_y = rear_avg - front_avg;

        self.min_z = min_z;
        self.max_z = max_z;
        self.variance = (max_z - min_z).max(0.0);
        self.mean_z = mean;
        self.std_dev = std_dev;
        self.min_rc = min_rc;
        self.max_rc = max_rc;
        self.min_pos = rc_to_xy(min_rc.0, min_rc.1);
        self.max_pos = rc_to_xy(max_rc.0, max_rc.1);
        self.tilt_x = tilt_x;
        self.tilt_y = tilt_y;
    }

    /// Flatness rating label based on total mesh range (variance).
    pub fn flatness_rating(&self) -> (&'static str, u8) {
        // tier: 0 = excellent, 1 = good, 2 = fair, 3 = needs leveling
        if self.variance <= 0.08 {
            ("EXCELLENT", 0)
        } else if self.variance <= 0.18 {
            ("GOOD", 1)
        } else if self.variance <= 0.35 {
            ("FAIR", 2)
        } else {
            ("LEVEL BED", 3)
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScrewTiltEntry {
    pub name: String,
    pub is_base: bool,
    pub direction: String, // "CW" | "CCW" | "BASE"
    pub amount: String,    // e.g. "00:15"
}

#[derive(Debug, Clone)]
pub struct HistoryJob {
    #[allow(dead_code)]
    pub job_id: String,
    pub filename: String,
    pub status: String,
    pub print_duration: f64,
    pub filament_used_mm: f64,
    pub start_time: f64,
}

#[derive(Debug, Clone, Default)]
pub struct HistoryTotals {
    pub total_jobs: u64,
    pub total_print_time: f64,
    pub total_filament_mm: f64,
}

#[derive(Debug, Clone)]
pub struct UpdateComponent {
    pub name: String,
    pub current_version: String,
    pub remote_version: String,
    pub needs_update: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HostStats {
    pub cpu_usage: f32,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
    pub host_temp: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleKind {
    Send,
    Recv,
    Info,
    Error,
    Warning,
    Accent,
}

#[derive(Debug, Clone)]
pub struct ConsoleLine {
    pub time: String,
    pub kind: ConsoleKind,
    pub text: String,
    pub bold: bool,
    pub custom_rgb: Option<[u8; 3]>,
}

/// Interactive Klipper `// action:prompt_*` button.
#[derive(Debug, Clone)]
pub struct ActionPromptButton {
    pub label: String,
    pub gcode: String,
    pub color: String, // "primary" | "secondary" | "info" | "warning" | "error" | ""
}

/// Interactive Klipper `// action:prompt_*` dialog state (used by Happy Hare v4 & macros).
#[derive(Debug, Clone, Default)]
pub struct ActionPromptState {
    pub visible: bool,
    pub title: String,
    pub texts: Vec<String>,
    pub buttons: Vec<ActionPromptButton>,
    pub footer_buttons: Vec<ActionPromptButton>,
}

impl ActionPromptState {
    pub fn clear(&mut self) {
        self.visible = false;
        self.title.clear();
        self.texts.clear();
        self.buttons.clear();
        self.footer_buttons.clear();
    }

    /// Parses a Klipper `// action:prompt_*` line. Returns `true` if consumed.
    pub fn apply_line(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        let rest = trimmed
            .strip_prefix("//")
            .map(str::trim)
            .unwrap_or(trimmed);
        let Some(action) = rest.strip_prefix("action:") else {
            return false;
        };
        let action = action.trim();
        if !action.starts_with("prompt_") {
            return false;
        }
        if let Some(title) = action.strip_prefix("prompt_begin") {
            self.clear();
            self.title = title.trim().to_string();
            return true;
        }
        if let Some(txt) = action.strip_prefix("prompt_text ") {
            let t = txt.trim();
            if !t.is_empty() {
                self.texts.push(t.to_string());
            }
            return true;
        }
        if let Some(spec) = action.strip_prefix("prompt_footer_button ") {
            if let Some(btn) = Self::parse_button(spec.trim()) {
                self.footer_buttons.push(btn);
            }
            return true;
        }
        if action == "prompt_button_group_start" || action == "prompt_button_group_end" {
            return true;
        }
        if let Some(spec) = action.strip_prefix("prompt_button ") {
            if let Some(btn) = Self::parse_button(spec.trim()) {
                self.buttons.push(btn);
            }
            return true;
        }
        if action == "prompt_show" {
            self.visible = true;
            return true;
        }
        if action == "prompt_end" {
            self.clear();
            return true;
        }
        true
    }

    fn parse_button(spec: &str) -> Option<ActionPromptButton> {
        if spec.is_empty() {
            return None;
        }
        let mut parts = spec.split('|');
        let label = parts.next()?.trim().to_string();
        if label.is_empty() {
            return None;
        }
        let gcode = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| label.clone());
        let color = parts
            .next()
            .map(str::trim)
            .unwrap_or("")
            .to_lowercase();
        Some(ActionPromptButton {
            label,
            gcode,
            color,
        })
    }
}

/// Slicer-provided tool metadata from Happy Hare `slicer_tool_map.tools`.
#[derive(Debug, Clone, Default)]
pub struct SlicerToolInfo {
    pub has_color: bool,
    pub color_rgb: [f32; 3],
    pub material: String,
    pub name: String,
    pub temperature: i32,
}

/// Happy Hare v3/v4 single gate metadata.
#[derive(Debug, Clone)]
pub struct MmuGate {
    pub index: usize,
    pub status: i32, // -1 unknown, 0 empty, 1 available, 2 buffered
    pub has_color: bool,
    pub color_rgb: [f32; 3],
    pub material: String,
    pub name: String,
    pub spool_id: i32,
    pub temperature: i32,
    pub endless_spool_group: i32,
}

impl MmuGate {
    pub fn status_label(&self) -> &'static str {
        match self.status {
            0 => "Empty",
            1 => "Available",
            2 => "Buffered",
            _ => "Unknown",
        }
    }
}

/// Happy Hare v3/v4 Multi-Material Unit runtime state (`printer.mmu`).
#[derive(Debug, Clone)]
pub struct MmuState {
    pub present: bool,
    pub enabled: bool,
    pub num_gates: usize,
    pub active_gate: i32, // -1 none, -2 bypass
    pub active_tool: i32, // -1 none, -2 bypass
    pub filament: String, // "Loaded" | "Unloaded" | "Unknown"
    pub filament_pos: i32, // Happy Hare state machine 0..=10
    pub filament_position_mm: f32,
    pub filament_position_live_mm: Option<f32>,
    pub bowden_progress: i32, // -1 idle, 0..=100
    pub action: String,       // "Idle" | "Loading" | "Unloading" | "Forming Tip" | "Heating" | ...
    pub is_homed: bool,
    pub is_paused: bool,
    pub is_locked: bool,
    pub print_state: String,
    pub reason_for_pause: String,
    pub pause_hint: String,
    pub hotend_off_time: Option<f64>,
    pub idle_timeout_time: Option<f64>,
    pub sync_drive: bool,
    pub endless_spool_enabled: bool,
    pub num_toolchanges: u32,
    pub active_unit: i32,
    pub current_unit: String,
    pub units: std::collections::HashMap<i32, String>,
    pub happy_hare_version: String,
    pub selector_grip: String,
    pub last_toolchange: String,
    pub extruder_filament_remaining: f32,
    pub has_blobifier: bool,
    pub has_cutter: bool,
    pub has_bypass: bool,
    pub gates: Vec<MmuGate>,
    pub espooler: Vec<String>,
    pub slicer_tools: std::collections::HashMap<usize, SlicerToolInfo>,
    pub slicer_total_toolchanges: Option<u32>,
    pub ttg_map: Vec<i32>,
    pub sensors: Vec<(String, Option<bool>)>, // Some(true)=triggered, Some(false)=clear, None=disabled
}

impl Default for MmuState {
    fn default() -> Self {
        Self {
            present: false,
            enabled: true,
            num_gates: 0,
            active_gate: -1,
            active_tool: -1,
            filament: "Unknown".into(),
            filament_pos: 0,
            filament_position_mm: 0.0,
            filament_position_live_mm: None,
            bowden_progress: -1,
            action: "Idle".into(),
            is_homed: false,
            is_paused: false,
            is_locked: false,
            print_state: String::new(),
            reason_for_pause: String::new(),
            pause_hint: String::new(),
            hotend_off_time: None,
            idle_timeout_time: None,
            sync_drive: false,
            endless_spool_enabled: false,
            num_toolchanges: 0,
            active_unit: 0,
            current_unit: String::new(),
            units: std::collections::HashMap::new(),
            happy_hare_version: String::new(),
            selector_grip: String::new(),
            last_toolchange: String::new(),
            extruder_filament_remaining: 0.0,
            has_blobifier: false,
            has_cutter: false,
            has_bypass: false,
            gates: Vec::new(),
            espooler: Vec::new(),
            slicer_tools: std::collections::HashMap::new(),
            slicer_total_toolchanges: None,
            ttg_map: Vec::new(),
            sensors: Vec::new(),
        }
    }
}

impl MmuState {
    pub fn is_effectively_paused(&self) -> bool {
        self.is_paused
            || self.print_state == "paused"
            || self.print_state == "pause_locked"
    }

    pub fn is_effectively_locked(&self) -> bool {
        self.is_locked || self.print_state == "pause_locked"
    }

    pub fn effective_position_mm(&self) -> f32 {
        self.filament_position_live_mm
            .unwrap_or(self.filament_position_mm)
    }

    pub fn filament_pos_label(&self) -> &'static str {
        match self.filament_pos {
            -1 => "Unknown",
            0 => "Unloaded",
            1 => "Homed Gate",
            2 => "Start Bowden",
            3 => "In Bowden",
            4 => "End Bowden",
            5 => "Homed Entry",
            6 => "At Extruder Gear",
            7 => "Past Extruder Gear",
            8 => "Homed Toolhead",
            9 => "In Extruder",
            10.. => "Loaded (Nozzle)",
            _ => "Unknown",
        }
    }

    /// Resolves effective `(has_color, color_rgb, material, name, temp)` for a gate,
    /// falling back to `slicer_tool_map.tools` (mapped via `ttg_map`) when gate fields are unset.
    pub fn effective_gate_meta(&self, gate_idx: usize) -> (bool, [f32; 3], String, String, i32) {
        let Some(g) = self.gates.get(gate_idx) else {
            return (false, [0.45, 0.50, 0.56], String::new(), String::new(), 0);
        };
        let slicer = self
            .tools_for_gate(gate_idx)
            .into_iter()
            .find_map(|t| self.slicer_tools.get(&t))
            .or_else(|| {
                if self.ttg_map.is_empty() {
                    self.slicer_tools.get(&gate_idx)
                } else {
                    None
                }
            });

        let (has_color, color_rgb) = if g.has_color {
            (true, g.color_rgb)
        } else if let Some(st) = slicer.filter(|s| s.has_color) {
            (true, st.color_rgb)
        } else {
            (false, g.color_rgb)
        };
        let material = if !g.material.is_empty() {
            g.material.clone()
        } else {
            slicer.map(|s| s.material.clone()).unwrap_or_default()
        };
        let name = if !g.name.is_empty() {
            g.name.clone()
        } else {
            slicer.map(|s| s.name.clone()).unwrap_or_default()
        };
        let temp = if g.temperature > 0 && (!g.material.is_empty() || g.has_color || !g.name.is_empty()) {
            g.temperature
        } else if let Some(st) = slicer.filter(|s| s.temperature > 0) {
            st.temperature
        } else {
            g.temperature
        };
        (has_color, color_rgb, material, name, temp)
    }

    pub fn active_gate_color(&self) -> [f32; 3] {
        if self.active_gate >= 0 {
            let (has_col, rgb, _, _, _) = self.effective_gate_meta(self.active_gate as usize);
            if has_col {
                return rgb;
            }
            if let Some(g) = self.gates.get(self.active_gate as usize) {
                return g.color_rgb;
            }
        }
        [0.24, 0.68, 0.91]
    }

    /// Returns tools (e.g. [0, 2]) mapped to a given physical gate index.
    pub fn tools_for_gate(&self, gate_idx: usize) -> Vec<usize> {
        self.ttg_map
            .iter()
            .enumerate()
            .filter_map(|(t, &g)| if g == gate_idx as i32 { Some(t) } else { None })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct PrinterState {
    pub connection: ConnectionState,
    pub klippy_state: String,
    pub klippy_message: String,
    pub print_state: String,
    pub filename: String,
    pub display_message: String,
    pub progress: f32,
    pub display_progress: f32,
    pub file_position: u64,
    pub gcode_start_byte: u64,
    pub gcode_end_byte: u64,
    pub filament_total_mm: f64,
    pub object_height: f32,
    pub first_layer_height: f32,
    pub layer_height: f32,
    pub print_duration: f64,
    pub total_duration: f64,
    pub estimated_time: f64,
    pub filament_used_mm: f64,
    pub current_layer: u32,
    pub total_layers: u32,
    pub last_extruding_z: f32,
    pub thumbnail_bytes: Option<Vec<u8>>,

    // Temperatures & Extruder Safety
    pub extruder_temp: f32,
    pub extruder_target: f32,
    pub extruder_power: f32,
    pub can_extrude: bool,
    pub max_extrude_only_distance: f32,
    pub extruder_min_temp: f32,
    pub extruder_max_temp: f32,
    pub bed_temp: f32,
    pub bed_target: f32,
    pub bed_power: f32,
    pub bed_min_temp: f32,
    pub bed_max_temp: f32,
    pub extra_sensors: Vec<ExtraSensor>,

    // Temperature History
    pub extruder_history: VecDeque<f32>,
    pub extruder_target_history: VecDeque<f32>,
    pub bed_history: VecDeque<f32>,
    pub bed_target_history: VecDeque<f32>,

    // Motion & Tuning
    pub pos_x: f32,
    pub pos_y: f32,
    pub pos_z: f32,
    pub gcode_pos: [f32; 3],
    pub axis_min: [f32; 3],
    pub axis_max: [f32; 3],
    pub has_axis_bounds: bool,
    pub homed_axes: String,
    pub idle_timeout_state: String,
    pub steppers_enabled: bool,
    pub save_config_pending: bool,
    pub save_config_pending_items: Vec<String>,
    pub extruder_nozzle_diameter: Option<f32>,
    pub z_offset_uses_probe: bool,
    pub has_z_offset_apply_probe: bool,
    pub has_z_tilt: bool,
    pub z_tilt_applied: bool,
    pub has_qgl: bool,
    pub qgl_applied: bool,
    pub has_screws_tilt: bool,
    pub has_bed_screws: bool,
    pub bed_screws_active: bool,
    pub bed_screws_state: String,
    pub bed_screws_current: String,
    pub bed_screws_names: std::collections::HashMap<usize, String>,
    pub has_axis_twist: bool,
    pub has_skew_correction: bool,
    pub skew_profile: String,
    pub canbus_stats: Vec<CanbusStat>,
    pub extra_thermal_max_temps: std::collections::HashMap<String, f32>,
    pub has_firmware_retraction: bool,
    pub has_resonance_tester: bool,
    pub has_sb_leds: bool,
    pub has_shaketune: bool,
    pub filament_diameter: f32,
    pub print_stats_message: String,
    pub config_warnings: Vec<String>,
    pub load_cell_calibrated: bool,
    pub pin_configs: std::collections::HashMap<String, (bool, f32)>, // lower name -> (is_pwm, scale)
    pub screw_names: std::collections::HashMap<String, String>,      // screw1 -> friendly name
    pub rename_existing_macros: std::collections::HashSet<String>,   // lowercase macro names
    pub macro_params: std::collections::HashMap<String, Vec<String>>, // lowercase macro -> UPPERCASE param keys
    pub fan_speed: f32,
    pub speed_factor: f32,
    pub extrude_factor: f32,
    pub z_offset: f32,
    pub max_velocity: f32,
    pub max_accel: f32,
    pub cfg_max_velocity: f32,
    pub cfg_max_accel: f32,
    pub minimum_cruise_ratio: f32,
    pub square_corner_velocity: f32,
    pub live_velocity: f32,
    pub live_extruder_velocity: f32,
    pub pressure_advance: f32,
    pub retract_length: f32,
    pub retract_speed: f32,

    // Calibration & Active Print Tools
    pub probe: ProbeInfo,
    pub cal_status: CalibrationStatus,
    pub probe_triggered: bool,
    pub probe_last_z: Option<f32>,
    pub probe_coil_temp: Option<f32>,
    pub probe_accuracy: ProbeAccuracyState,
    pub probe_log: VecDeque<String>,
    pub manual_probe_active: bool,
    pub manual_probe_z: f32,
    pub manual_probe_lower: Option<f32>,
    pub manual_probe_upper: Option<f32>,
    pub bed_mesh: BedMeshState,
    pub exclude_object: ExcludeObjectState,
    pub screws_tilt: Vec<ScrewTiltEntry>,
    pub screws_tilt_error: bool,

    // Happy Hare v4 MMU
    pub mmu: MmuState,
    pub action_prompt: ActionPromptState,
    pub klippy_eventtime: Option<f64>,
    pub klippy_eventtime_at: Option<std::time::Instant>,

    // Collections
    pub console: VecDeque<ConsoleLine>,
    pub files: Vec<GcodeFile>,
    pub config_files: Vec<ConfigFile>,
    pub macros: Vec<String>,
    pub power_devices: Vec<PowerDevice>,
    pub output_pins: Vec<OutputPin>,
    pub extra_fans: Vec<ExtraFan>,
    pub filament_sensors: Vec<FilamentSensor>,
    pub job_queue: Vec<QueuedJob>,
    pub job_queue_state: String,
    pub server_warnings: Vec<String>,
    pub announcements: Vec<AnnouncementEntry>,
    pub mcu_health: Vec<McuHealthEntry>,
    pub available_services: Vec<String>,
    pub history_jobs: Vec<HistoryJob>,
    pub history_totals: HistoryTotals,
    pub updates: Vec<UpdateComponent>,
    pub host_stats: HostStats,

    // Webcam
    pub webcams: Vec<WebcamInfo>,
    pub active_webcam_idx: usize,
    pub webcam_name: String,
    pub webcam_stream_url: String,
    pub webcam_snapshot_url: String,
    pub webcam_flip_h: bool,
    pub webcam_flip_v: bool,
    pub webcam_rotation: u16,

    // Chamber curve & Console autocomplete
    pub chamber_sensor_key: String,
    pub chamber_temp: f32,
    pub chamber_target: f32,
    pub has_chamber_sensor: bool,
    pub chamber_history: VecDeque<f32>,
    pub gcode_help: Vec<(String, String)>,
}

impl Default for PrinterState {
    fn default() -> Self {
        Self {
            connection: ConnectionState::Disconnected,
            klippy_state: "offline".to_string(),
            klippy_message: String::new(),
            print_state: "standby".to_string(),
            filename: String::new(),
            display_message: String::new(),
            progress: 0.0,
            display_progress: 0.0,
            file_position: 0,
            gcode_start_byte: 0,
            gcode_end_byte: 0,
            filament_total_mm: 0.0,
            object_height: 0.0,
            first_layer_height: 0.0,
            layer_height: 0.0,
            print_duration: 0.0,
            total_duration: 0.0,
            estimated_time: 0.0,
            filament_used_mm: 0.0,
            current_layer: 0,
            total_layers: 0,
            last_extruding_z: 0.0,
            thumbnail_bytes: None,
            extruder_temp: 0.0,
            extruder_target: 0.0,
            extruder_power: 0.0,
            can_extrude: false,
            max_extrude_only_distance: 50.0,
            extruder_min_temp: 0.0,
            extruder_max_temp: 300.0,
            bed_temp: 0.0,
            bed_target: 0.0,
            bed_power: 0.0,
            bed_min_temp: 0.0,
            bed_max_temp: 120.0,
            extra_sensors: Vec::new(),
            extruder_history: VecDeque::from(vec![0.0; 60]),
            extruder_target_history: VecDeque::from(vec![0.0; 60]),
            bed_history: VecDeque::from(vec![0.0; 60]),
            bed_target_history: VecDeque::from(vec![0.0; 60]),
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            gcode_pos: [0.0; 3],
            axis_min: [0.0; 3],
            axis_max: [235.0, 235.0, 250.0],
            has_axis_bounds: false,
            homed_axes: String::new(),
            idle_timeout_state: "Idle".to_string(),
            steppers_enabled: false,
            save_config_pending: false,
            save_config_pending_items: Vec::new(),
            extruder_nozzle_diameter: None,
            z_offset_uses_probe: false,
            has_z_offset_apply_probe: false,
            has_z_tilt: false,
            z_tilt_applied: false,
            has_qgl: false,
            qgl_applied: false,
            has_screws_tilt: false,
            has_bed_screws: false,
            bed_screws_active: false,
            bed_screws_state: String::new(),
            bed_screws_current: String::new(),
            bed_screws_names: std::collections::HashMap::new(),
            has_axis_twist: false,
            has_skew_correction: false,
            skew_profile: String::new(),
            canbus_stats: Vec::new(),
            extra_thermal_max_temps: std::collections::HashMap::new(),
            has_firmware_retraction: false,
            has_resonance_tester: false,
            has_sb_leds: false,
            has_shaketune: false,
            filament_diameter: 1.75,
            print_stats_message: String::new(),
            config_warnings: Vec::new(),
            load_cell_calibrated: true,
            pin_configs: std::collections::HashMap::new(),
            screw_names: std::collections::HashMap::new(),
            rename_existing_macros: std::collections::HashSet::new(),
            macro_params: std::collections::HashMap::new(),
            fan_speed: 0.0,
            speed_factor: 1.0,
            extrude_factor: 1.0,
            z_offset: 0.0,
            max_velocity: 300.0,
            max_accel: 3000.0,
            cfg_max_velocity: 500.0,
            cfg_max_accel: 15000.0,
            minimum_cruise_ratio: 0.5,
            square_corner_velocity: 5.0,
            live_velocity: 0.0,
            live_extruder_velocity: 0.0,
            pressure_advance: 0.04,
            retract_length: 0.6,
            retract_speed: 40.0,
            probe: ProbeInfo::default(),
            cal_status: CalibrationStatus::default(),
            probe_triggered: false,
            probe_last_z: None,
            probe_coil_temp: None,
            probe_accuracy: ProbeAccuracyState::default(),
            probe_log: VecDeque::new(),
            manual_probe_active: false,
            manual_probe_z: 0.0,
            manual_probe_lower: None,
            manual_probe_upper: None,
            bed_mesh: BedMeshState::default(),
            exclude_object: ExcludeObjectState::default(),
            screws_tilt: Vec::new(),
            screws_tilt_error: false,
            mmu: MmuState::default(),
            action_prompt: ActionPromptState::default(),
            klippy_eventtime: None,
            klippy_eventtime_at: None,
            console: VecDeque::new(),
            files: Vec::new(),
            config_files: Vec::new(),
            macros: Vec::new(),
            power_devices: Vec::new(),
            output_pins: Vec::new(),
            extra_fans: Vec::new(),
            filament_sensors: Vec::new(),
            job_queue: Vec::new(),
            job_queue_state: "ready".into(),
            server_warnings: Vec::new(),
            announcements: Vec::new(),
            mcu_health: Vec::new(),
            available_services: vec!["klipper".into(), "moonraker".into(), "crowsnest".into()],
            history_jobs: Vec::new(),
            history_totals: HistoryTotals::default(),
            updates: Vec::new(),
            host_stats: HostStats::default(),
            webcams: Vec::new(),
            active_webcam_idx: 0,
            webcam_name: "Printer Camera".to_string(),
            webcam_stream_url: String::new(),
            webcam_snapshot_url: String::new(),
            webcam_flip_h: false,
            webcam_flip_v: false,
            webcam_rotation: 0,
            chamber_sensor_key: String::new(),
            chamber_temp: 0.0,
            chamber_target: 0.0,
            has_chamber_sensor: false,
            chamber_history: VecDeque::new(),
            gcode_help: Vec::new(),
        }
    }
}

impl PrinterState {
    /// Resets per-Klippy-session objects across firmware restarts or reconnects.
    pub fn reset_klippy_session(&mut self) {
        self.extra_sensors.clear();
        self.output_pins.clear();
        self.extra_fans.clear();
        self.filament_sensors.clear();
        self.screws_tilt.clear();
        self.screws_tilt_error = false;
        self.probe = ProbeInfo::default();
        self.cal_status = CalibrationStatus::default();
        self.probe_triggered = false;
        self.probe_last_z = None;
        self.probe_coil_temp = None;
        self.probe_accuracy = ProbeAccuracyState::default();
        self.probe_log.clear();
        self.manual_probe_active = false;
        self.manual_probe_z = 0.0;
        self.manual_probe_lower = None;
        self.manual_probe_upper = None;
        self.bed_mesh = BedMeshState::default();
        self.exclude_object = ExcludeObjectState::default();
        self.mmu = MmuState::default();
        self.action_prompt.clear();
        self.klippy_eventtime = None;
        self.klippy_eventtime_at = None;
        self.pin_configs.clear();
        self.screw_names.clear();
        self.rename_existing_macros.clear();
        self.macro_params.clear();
        self.has_z_tilt = false;
        self.z_tilt_applied = false;
        self.has_qgl = false;
        self.qgl_applied = false;
        self.has_screws_tilt = false;
        self.has_bed_screws = false;
        self.bed_screws_active = false;
        self.bed_screws_state.clear();
        self.bed_screws_current.clear();
        self.has_axis_twist = false;
        self.has_firmware_retraction = false;
        self.has_resonance_tester = false;
        self.has_sb_leds = false;
        self.has_shaketune = false;
        self.filament_diameter = 1.75;
        self.print_stats_message.clear();
        self.config_warnings.clear();
        self.load_cell_calibrated = true;
        self.max_velocity = 300.0;
        self.max_accel = 3000.0;
        self.cfg_max_velocity = 500.0;
        self.cfg_max_accel = 15000.0;
        self.minimum_cruise_ratio = 0.5;
        self.square_corner_velocity = 5.0;
        self.pressure_advance = 0.0;
        self.retract_length = 0.6;
        self.retract_speed = 40.0;
        self.max_extrude_only_distance = 50.0;
        self.can_extrude = false;
        self.homed_axes.clear();
        self.steppers_enabled = false;
        self.save_config_pending = false;
        self.save_config_pending_items.clear();
        self.extruder_nozzle_diameter = None;
        self.canbus_stats.clear();
        self.has_skew_correction = false;
        self.skew_profile.clear();
        self.bed_screws_names.clear();
        self.extra_thermal_max_temps.clear();
        self.z_offset = 0.0;
        self.z_offset_uses_probe = false;
        self.has_z_offset_apply_probe = false;
        self.has_axis_bounds = false;
        self.extruder_min_temp = 0.0;
        self.extruder_max_temp = 300.0;
        self.bed_min_temp = 0.0;
        self.bed_max_temp = 120.0;
        self.print_state = "standby".to_string();
        self.idle_timeout_state = "Ready".to_string();
        self.filename.clear();
        self.display_message.clear();
        self.progress = 0.0;
        self.display_progress = 0.0;
        self.file_position = 0;
        self.current_layer = 0;
        self.total_layers = 0;
        self.last_extruding_z = 0.0;
        self.print_duration = 0.0;
        self.total_duration = 0.0;
        self.estimated_time = 0.0;
        self.filament_used_mm = 0.0;
        self.filament_total_mm = 0.0;
        self.gcode_start_byte = 0;
        self.gcode_end_byte = 0;
        self.object_height = 0.0;
        self.first_layer_height = 0.0;
        self.layer_height = 0.0;
        self.extruder_target = 0.0;
        self.extruder_power = 0.0;
        self.bed_target = 0.0;
        self.bed_power = 0.0;
        self.fan_speed = 0.0;
        self.live_velocity = 0.0;
        self.live_extruder_velocity = 0.0;
        self.thumbnail_bytes = None;
    }

    /// Computes file-relative progress (excluding G-code header/thumbnail bytes) like Mainsail,
    /// falling back to `display_status.progress` or raw `virtual_sdcard.progress`.
    pub fn effective_progress(&self) -> f32 {
        if self.gcode_end_byte > self.gcode_start_byte
            && (self.file_position > 0
                || self.print_state == "printing"
                || self.print_state == "paused")
        {
            let span = (self.gcode_end_byte - self.gcode_start_byte) as f64;
            let pos = self.file_position.saturating_sub(self.gcode_start_byte) as f64;
            return (pos / span).clamp(0.0, 1.0) as f32;
        }
        if self.display_progress > 0.0 && self.progress == 0.0 {
            return self.display_progress.clamp(0.0, 1.0);
        }
        self.progress.clamp(0.0, 1.0)
    }

    /// Returns `(current_layer, total_layers)` using Klipper's `print_stats.info` when available,
    /// with Mainsail's Z-height / object-height fallback for slicers that don't emit `SET_PRINT_STATS_INFO`.
    pub fn effective_layers(&self) -> (u32, u32) {
        let total = if self.total_layers > 0 {
            self.total_layers
        } else if self.object_height > 0.0 && self.layer_height > 0.0 {
            let first = if self.first_layer_height > 0.0 {
                self.first_layer_height
            } else {
                self.layer_height
            };
            (((self.object_height - first).max(0.0) / self.layer_height).ceil() as u32) + 1
        } else {
            0
        };
        let current = if self.current_layer > 0 {
            self.current_layer
        } else if (self.print_state == "printing" || self.print_state == "paused")
            && self.layer_height > 0.0
            && self.last_extruding_z > 0.0
        {
            let first = if self.first_layer_height > 0.0 {
                self.first_layer_height
            } else {
                self.layer_height
            };
            let calc =
                (((self.last_extruding_z - first).max(0.0) / self.layer_height).floor() as u32) + 1;
            if total > 0 { calc.min(total) } else { calc }
        } else {
            0
        };
        (current, total)
    }

    /// Mainsail-style blended remaining-time estimator (file-relative, filament, and slicer ETA).
    pub fn remaining_seconds(&self) -> f64 {
        if self.print_state != "printing" && self.print_state != "paused" {
            return 0.0;
        }
        let mut estimates = Vec::new();
        let prog = self.effective_progress() as f64;
        if prog > 0.02 && self.print_duration > 10.0 {
            estimates.push(((self.print_duration / prog) - self.print_duration).max(0.0));
        }
        if self.filament_total_mm > 1.0 && self.filament_used_mm > 1.0 && self.print_duration > 10.0
        {
            let fprog = (self.filament_used_mm / self.filament_total_mm).clamp(0.01, 1.0);
            if fprog > 0.02 {
                estimates.push(((self.print_duration / fprog) - self.print_duration).max(0.0));
            }
        }
        if self.estimated_time > 0.0 && self.print_duration < self.estimated_time {
            estimates.push((self.estimated_time - self.print_duration).max(0.0));
        }
        if estimates.is_empty() {
            return 0.0;
        }
        estimates.iter().sum::<f64>() / estimates.len() as f64
    }

    pub fn push_temp_sample(&mut self) {
        if self.extruder_history.len() >= MAX_TEMP_HISTORY {
            self.extruder_history.pop_front();
        }
        self.extruder_history.push_back(self.extruder_temp);

        if self.extruder_target_history.len() >= MAX_TEMP_HISTORY {
            self.extruder_target_history.pop_front();
        }
        self.extruder_target_history.push_back(self.extruder_target);

        if self.bed_history.len() >= MAX_TEMP_HISTORY {
            self.bed_history.pop_front();
        }
        self.bed_history.push_back(self.bed_temp);

        if self.bed_target_history.len() >= MAX_TEMP_HISTORY {
            self.bed_target_history.pop_front();
        }
        self.bed_target_history.push_back(self.bed_target);

        if self.has_chamber_sensor {
            if self.chamber_history.len() >= MAX_TEMP_HISTORY {
                self.chamber_history.pop_front();
            }
            self.chamber_history.push_back(self.chamber_temp);
        }
    }

    pub fn push_console(&mut self, kind: ConsoleKind, text: impl Into<String>) {
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        self.push_console_at(now, kind, text);
    }

    pub fn push_console_at(
        &mut self,
        time: String,
        kind: ConsoleKind,
        text: impl Into<String>,
    ) {
        let raw = text.into();
        let parsed_lines = parse_console_html(&raw, kind);
        for (line_kind, clean_text, bold, custom_rgb) in parsed_lines {
            if self.console.len() >= MAX_CONSOLE_LINES {
                self.console.pop_front();
            }
            self.console.push_back(ConsoleLine {
                time: time.clone(),
                kind: line_kind,
                text: clean_text,
                bold,
                custom_rgb,
            });
        }
    }
}

/// Matches Klipper temperature status responses (`B:...`, `C:...`, `T:...`, `T0:...`, with optional `ok ` prefix)
/// without hiding normal standalone `ok` command acknowledgements (mirrors Mainsail's `^(?:ok\s+)?(B|C|T\d*):`).
pub fn is_temp_spam_line(text: &str) -> bool {
    let t = text.trim();
    let rest = if let Some(after) = t.strip_prefix("ok") {
        let trimmed = after.trim_start();
        if trimmed.len() == after.len() {
            return false; // "ok" alone or "okay" -> not temp spam
        }
        trimmed
    } else {
        t
    };
    if rest.starts_with("B:") || rest.starts_with("C:") {
        return true;
    }
    if let Some(after_t) = rest.strip_prefix('T') {
        let digits = after_t.bytes().take_while(|b| b.is_ascii_digit()).count();
        return after_t.as_bytes().get(digits) == Some(&b':');
    }
    false
}

/// Parses basic HTML tags emitted by Happy Hare / Klipper RESPOND into clean, styled console lines.
/// Handles `<br>`, `<span class=...>`, `<span style="color:#...">`, `<font color=...>`, `<b>`,
/// strips unknown tags, and decodes standard HTML entities.
pub fn parse_console_html(
    raw: &str,
    default_kind: ConsoleKind,
) -> Vec<(ConsoleKind, String, bool, Option<[u8; 3]>)> {
    // Normalize <br>, <br/>, <br /> and </p><p> into newlines first
    let normalized = raw
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<BR/>", "\n")
        .replace("<BR />", "\n")
        .replace("<BR>", "\n")
        .replace("</p><p>", "\n")
        .replace("</div><div>", "\n");

    let mut out = Vec::new();
    let mut inherit_kind = default_kind;
    let mut inherit_bold = false;
    let mut inherit_rgb: Option<[u8; 3]> = None;

    for segment in normalized.split('\n') {
        let mut kind = inherit_kind;
        let mut bold = inherit_bold;
        let mut custom_rgb = inherit_rgb;

        let mut clean = String::with_capacity(segment.len());
        let mut chars = segment.chars().peekable();

        while let Some(ch) = chars.next() {
            if ch == '<' {
                let mut tag = String::new();
                let mut closed = false;
                for tc in chars.by_ref() {
                    if tc == '>' {
                        closed = true;
                        break;
                    }
                    tag.push(tc);
                }
                if !closed {
                    clean.push('<');
                    clean.push_str(&tag);
                    break;
                }
                let lower = tag.trim().to_lowercase();
                if lower == "b" || lower == "strong" {
                    bold = true;
                    inherit_bold = true;
                } else if lower == "/b" || lower == "/strong" {
                    inherit_bold = false;
                } else if lower.starts_with("/span") || lower.starts_with("/font") {
                    inherit_kind = default_kind;
                    inherit_rgb = None;
                } else {
                    if lower.contains("error--text") || lower.contains("danger") {
                        kind = ConsoleKind::Error;
                        inherit_kind = ConsoleKind::Error;
                    } else if lower.contains("warning--text") || lower.contains("amber") {
                        kind = ConsoleKind::Warning;
                        inherit_kind = ConsoleKind::Warning;
                    } else if lower.contains("success--text") {
                        kind = ConsoleKind::Info;
                        inherit_kind = ConsoleKind::Info;
                    } else if lower.contains("info--text") || lower.contains("primary--text") {
                        kind = ConsoleKind::Accent;
                        inherit_kind = ConsoleKind::Accent;
                    }
                    if let Some(rgb) = extract_hex_color(&lower) {
                        custom_rgb = Some(rgb);
                        inherit_rgb = Some(rgb);
                    }
                }
            } else {
                clean.push(ch);
            }
        }

        let decoded = decode_html_entities(&clean);
        if !decoded.trim().is_empty() || out.is_empty() {
            out.push((kind, decoded, bold, custom_rgb));
        }
    }

    if out.is_empty() {
        out.push((default_kind, String::new(), false, None));
    }
    out
}

fn extract_hex_color(tag_lower: &str) -> Option<[u8; 3]> {
    let idx = tag_lower.find('#')?;
    let rest = &tag_lower[idx + 1..];
    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some([r, g, b])
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some([r, g, b])
    } else {
        None
    }
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

pub fn format_duration(seconds: f64) -> String {
    if seconds <= 0.0 {
        return "--:--".to_string();
    }
    let total = seconds as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m {s:02}s")
    }
}

pub fn format_eta(remaining_secs: f64) -> String {
    format_eta_with_clock(remaining_secs, crate::platform::uses_24h_clock())
}

pub fn format_eta_with_clock(remaining_secs: f64, use_24h: bool) -> String {
    if remaining_secs <= 0.0 {
        return "--:--".to_string();
    }
    let eta = chrono::Local::now() + chrono::Duration::seconds(remaining_secs as i64);
    if use_24h {
        eta.format("%H:%M").to_string()
    } else {
        eta.format("%-I:%M %p").to_string()
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}
