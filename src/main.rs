#![recursion_limit = "256"]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod camera;
mod chart;
mod config;
mod heightmap;
mod moonraker;
mod platform;
mod state;
mod toolpath;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "layerone",
    version,
    about = "Fast, native cross-platform desktop cockpit for Klipper/Moonraker 3D printers"
)]
struct Cli {
    /// Open the First-Boot Setup screen to configure your printer
    #[arg(long)]
    setup: bool,

    /// Override Moonraker URL for this session (e.g. http://192.168.1.50)
    #[arg(long)]
    url: Option<String>,

    /// Open directly on a specific tab (cockpit, mmu, calibration, tuning, files, machine, settings)
    #[arg(long)]
    page: Option<String>,

    /// Inspect a local .gcode file in Pre-Flight X-Ray before uploading
    #[arg(long)]
    preflight: Option<String>,
}

fn parse_page_arg(p: Option<&str>) -> i32 {
    match p.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("mmu") | Some("1") => 1,
        Some("calibration") | Some("cal") | Some("2") => 2,
        Some("tuning") | Some("macros") | Some("3") => 3,
        Some("files") | Some("4") => 4,
        Some("machine") | Some("5") => 5,
        Some("settings") | Some("6") => 6,
        _ => 0,
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let cli = Cli::parse();
    let url = cli
        .url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let initial_page = parse_page_arg(cli.page.as_deref());
    let preflight_file = cli
        .preflight
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    app::run(cli.setup, url, initial_page, preflight_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_moonraker_status_patch() {
        let mut st = state::PrinterState::default();
        st.print_state = "printing".into();
        st.progress = 0.5;
        st.print_duration = 600.0;
        assert!((st.remaining_seconds() - 600.0).abs() < 1.0);
        assert_eq!(state::format_duration(3665.0), "1h 01m");
        assert_eq!(state::format_bytes(1_572_864), "1.5 MB");
    }

    #[test]
    fn normalizes_moonraker_urls() {
        assert_eq!(
            config::AppConfig::normalize_url("192.168.1.50/"),
            "http://192.168.1.50"
        );
        assert_eq!(
            config::AppConfig::normalize_url("https://voron.local/"),
            "https://voron.local"
        );
    }

    #[test]
    fn detects_system_theme_without_panicking() {
        let info = platform::detect_system_theme();
        assert!(info.accent_rgb.iter().any(|&c| c > 0));
    }

    #[test]
    fn parses_happy_hare_v4_mmu_object() {
        let mut mmu = state::MmuState::default();
        let patch = json!({
            "enabled": true,
            "num_gates": 4,
            "gate": 2,
            "tool": 2,
            "filament": "Loaded",
            "filament_pos": 10,
            "filament_position": 685.4,
            "bowden_progress": 100,
            "action": "Idle",
            "is_homed": true,
            "is_paused": false,
            "endless_spool_enabled": true,
            "num_toolchanges": 9,
            "gate_status": [1, 0, 2, 1],
            "gate_color_rgb": [[0.1, 0.1, 0.1], [0.9, 0.2, 0.2], [0.2, 0.6, 0.9], [1.0, 1.0, 1.0]],
            "gate_material": ["ASA", "PLA", "PETG", "ASA"],
            "gate_name": ["Black", "Red", "Blue", "White"],
            "gate_spool_id": [10, -1, 14, 19],
            "gate_temperature": [245, 210, 235, 245],
            "endless_spool_groups": [0, 1, 2, 0],
            "ttg_map": [0, 1, 2, 3],
            "sensors": { "mmu_gate": true, "extruder": true, "toolhead": true }
        });
        app::parse_mmu_patch(&mut mmu, &patch);

        assert!(mmu.present);
        assert_eq!(mmu.num_gates, 4);
        assert_eq!(mmu.active_gate, 2);
        assert_eq!(mmu.filament_pos_label(), "Loaded (Nozzle)");
        assert_eq!(mmu.gates.len(), 4);
        assert_eq!(mmu.gates[2].status_label(), "Buffered");
        assert_eq!(mmu.gates[2].material, "PETG");
        assert_eq!(mmu.tools_for_gate(2), vec![2]);
        assert_eq!(mmu.sensors.len(), 3);
    }

    #[test]
    fn parses_screws_tilt_calculate_lines() {
        let base = app::parse_screws_tilt_line("// front left (base) : x=30.0, y=30.0, z=0.12500")
            .expect("should parse base screw");
        assert!(base.is_base);
        assert_eq!(base.name, "front left");

        let adj = app::parse_screws_tilt_line(
            "// rear right : x=200.0, y=200.0, z=0.04500 : adjust CCW 00:42",
        )
        .expect("should parse adjust screw");
        assert!(!adj.is_base);
        assert_eq!(adj.name, "rear right");
        assert_eq!(adj.direction, "CCW");
        assert_eq!(adj.amount, "00:42");
    }

    #[test]
    fn renders_bed_mesh_heightmap() {
        let mut mesh = state::BedMeshState {
            profile_name: "default".into(),
            is_preview_only: false,
            profiles: vec!["default".into()],
            matrix: vec![vec![-0.05, 0.02], vec![0.01, 0.04]],
            mesh_min: [20.0, 20.0],
            mesh_max: [220.0, 220.0],
            has_bounds: true,
            ..Default::default()
        };
        mesh.recompute_stats(235.0, 235.0);
        let img = heightmap::render_heightmap(&mesh, true);
        assert_eq!(img.size().width, heightmap::HEIGHTMAP_W);
        assert_eq!(img.size().height, heightmap::HEIGHTMAP_H);

        // Verify 2D top-down mode & hover readout
        let opts = heightmap::HeightmapOptions {
            view: heightmap::HeightmapView::TopDown2D,
            hover_uv: Some((0.5, 0.5)),
            ..Default::default()
        };
        let (img2d, hover, _) = heightmap::render_heightmap_interactive(&mesh, &opts);
        assert_eq!(img2d.size().width, heightmap::HEIGHTMAP_W);
        assert!(hover.active);
        assert!((hover.x_mm - 120.0).abs() < 2.0);
        assert!((hover.y_mm - 120.0).abs() < 2.0);

        // Verify diagnostics (tilt_x, tilt_y, mean, std_dev)
        assert!((mesh.tilt_x - 0.05).abs() < 0.001);
        assert!((mesh.tilt_y - 0.04).abs() < 0.001);
        assert!(mesh.std_dev > 0.0);
    }

    #[test]
    fn parses_happy_hare_v42_picommu_schema() {
        let mut mmu = state::MmuState::default();
        let machine = json!({
            "happy_hare_version": "4.2.0",
            "unit_0": { "display_name": "PicoMMU", "num_gates": 4 }
        });
        app::parse_mmu_machine_patch(&mut mmu, &machine);

        let patch = json!({
            "enabled": true,
            "num_gates": 4,
            "unit": 0,
            "gate": 3,
            "tool": 3,
            "endless_spool_enabled": 1,
            "extruder_filament_remaining": 25.8,
            "last_toolchange": "< T3",
            "selector": { "grip": "Released" },
            "gate_status": [1, 1, 1, 2],
            "gate_filament_name": ["Overture Matte", "eSUN Red", "Polymaker Blue", "Hatchbox White"],
            "gate_material": ["PLA", "PLA", "PETG", "PLA"]
        });
        app::parse_mmu_patch(&mut mmu, &patch);

        assert_eq!(mmu.current_unit, "PicoMMU");
        assert_eq!(mmu.happy_hare_version, "4.2.0");
        assert!(mmu.endless_spool_enabled);
        assert_eq!(mmu.selector_grip, "Released");
        assert_eq!(mmu.last_toolchange, "< T3");
        assert!((mmu.extruder_filament_remaining - 25.8).abs() < 0.01);
        assert_eq!(mmu.gates[0].name, "Overture Matte");
        assert_eq!(mmu.gates[3].name, "Hatchbox White");
    }

    #[test]
    fn falls_back_to_slicer_tool_map_colors_and_materials() {
        let mut mmu = state::MmuState::default();
        let patch = serde_json::json!({
            "num_gates": 4,
            "gate": 1,
            "tool": 1,
            "ttg_map": [0, 1, 2, 3],
            "gate_status": [2, 2, 2, 2],
            "gate_color": ["", "", "", ""],
            "gate_material": ["", "", "", ""],
            "gate_filament_name": ["", "", "", ""],
            "gate_temperature": [200, 200, 200, 200],
            "slicer_tool_map": {
                "tools": {
                    "0": {"color": "8d1aff", "material": "PLA", "temp": 220, "name": "Purple PLA+"},
                    "2": {"color": "000000", "material": "PLA", "temp": 220, "name": "Black PLA"}
                },
                "total_toolchanges": 53
            }
        });
        app::parse_mmu_patch(&mut mmu, &patch);
        let (has0, rgb0, mat0, name0, temp0) = mmu.effective_gate_meta(0);
        assert!(has0);
        assert!(rgb0[2] > 0.9);
        assert_eq!(mat0, "PLA");
        assert_eq!(name0, "Purple PLA+");
        assert_eq!(temp0, 220);

        // Pure black ("000000") must be recognized as an explicit color
        let (has2, rgb2, _, _, _) = mmu.effective_gate_meta(2);
        assert!(has2);
        assert_eq!(rgb2, [0.0, 0.0, 0.0]);
        assert_eq!(mmu.slicer_total_toolchanges, Some(53));
    }

    #[test]
    fn previews_saved_bed_mesh_when_idle() {
        let mut mesh = state::BedMeshState::default();
        let patch = json!({
            "profile_name": "",
            "probed_matrix": [[]],
            "mesh_matrix": [[]],
            "profiles": {
                "default": {
                    "points": [[-0.192, -0.05], [0.01, 0.079]]
                }
            }
        });
        app::parse_bed_mesh_patch(&mut mesh, &patch);
        assert!(mesh.is_preview_only);
        assert_eq!(mesh.profile_name, "default");
        assert_eq!(mesh.matrix.len(), 2);
        assert!((mesh.min_z - (-0.192)).abs() < 0.001);
        assert!((mesh.max_z - 0.079).abs() < 0.001);
    }

    #[test]
    fn parses_happy_hare_html_console_lines() {
        let raw = "<span class=warning--text><b>MMU</b>&nbsp;Gate&nbsp;1</span><br><span style=\"color:#f97316\">Loaded &lt;ASA&gt; &amp; Ready</span>";
        let lines = state::parse_console_html(raw, state::ConsoleKind::Recv);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, state::ConsoleKind::Warning);
        assert_eq!(lines[0].1, "MMU Gate 1");
        assert!(lines[0].2); // bold
        assert_eq!(lines[1].1, "Loaded <ASA> & Ready");
        assert_eq!(lines[1].3, Some([0xf9, 0x73, 0x16]));
    }

    #[test]
    fn clears_active_bed_mesh_on_bed_mesh_clear() {
        let mut mesh = state::BedMeshState::default();
        let active = json!({
            "profile_name": "default",
            "probed_matrix": [[-0.05, 0.02], [0.01, 0.04]],
            "mesh_matrix": [[-0.05, 0.02], [0.01, 0.04]],
            "mesh_min": [20.0, 20.0],
            "mesh_max": [220.0, 220.0]
        });
        app::parse_bed_mesh_patch(&mut mesh, &active);
        assert!(!mesh.matrix.is_empty());
        assert!(!mesh.is_preview_only);

        let cleared = json!({
            "profile_name": "",
            "probed_matrix": [[]],
            "mesh_matrix": [[]],
            "mesh_min": [0.0, 0.0],
            "mesh_max": [0.0, 0.0]
        });
        app::parse_bed_mesh_patch(&mut mesh, &cleared);
        assert!(mesh.matrix.is_empty());
        assert!(mesh.probed_matrix.is_empty());
        assert!(mesh.mesh_matrix.is_empty());
    }

    #[test]
    fn parses_native_screws_tilt_adjust_object() {
        let mut names = std::collections::HashMap::new();
        names.insert("screw1".into(), "Front Left".into());
        names.insert("screw2".into(), "Front Right".into());
        let obj = json!({
            "error": false,
            "results": {
                "screw1": { "is_base": true, "sign": "CW", "adjust": "00:00", "z": 0.125 },
                "screw2": { "is_base": false, "sign": "CCW", "adjust": "00:25", "z": 0.095 }
            }
        });
        let entries = app::parse_screws_tilt_object(&obj, &names).expect("should parse");
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_base);
        assert_eq!(entries[0].name, "Front Left");
        assert_eq!(entries[1].direction, "CCW");
        assert_eq!(entries[1].amount, "00:25");
    }

    #[test]
    fn filters_klipper_temp_spam_like_mainsail() {
        assert!(state::is_temp_spam_line("B:60.0 /60.0 T0:210.0 /210.0"));
        assert!(state::is_temp_spam_line("ok T:210.0 /210.0 B:60.0 /60.0"));
        assert!(state::is_temp_spam_line("T0:200.0 /200.0"));
        assert!(state::is_temp_spam_line("C:45.0 /50.0"));
        assert!(!state::is_temp_spam_line("ok"));
        assert!(!state::is_temp_spam_line("// Klipper state: Ready"));
    }

    #[test]
    fn computes_file_relative_progress_and_layer_fallback() {
        let mut st = state::PrinterState::default();
        st.print_state = "printing".into();
        st.gcode_start_byte = 1000;
        st.gcode_end_byte = 11000;
        st.file_position = 6000;
        assert!((st.effective_progress() - 0.5).abs() < 0.001);

        st.object_height = 20.2;
        st.first_layer_height = 0.2;
        st.layer_height = 0.2;
        st.gcode_pos[2] = 15.0; // e.g. Z-hop / park during PRINT_START
        let (cur0, tot0) = st.effective_layers();
        assert_eq!(tot0, 101);
        assert_eq!(cur0, 0);
        st.last_extruding_z = 2.2;
        let (cur, tot) = st.effective_layers();
        assert_eq!(tot, 101);
        assert_eq!(cur, 11);

        let mut mmu = state::MmuState::default();
        mmu.filament_pos = 6;
        assert_eq!(mmu.filament_pos_label(), "At Extruder Gear");
        mmu.filament_pos = 7;
        assert_eq!(mmu.filament_pos_label(), "Past Extruder Gear");
        mmu.filament_pos = 8;
        assert_eq!(mmu.filament_pos_label(), "Homed Toolhead");
        mmu.filament_pos = 10;
        assert_eq!(mmu.filament_pos_label(), "Loaded (Nozzle)");
    }

    #[test]
    fn parses_klipper_action_prompt_lifecycle() {
        let mut p = state::ActionPromptState::default();
        assert!(!p.apply_line("// normal response"));
        assert!(p.apply_line("// action:prompt_begin MMU Recovery"));
        assert!(p.apply_line("// action:prompt_text Clear jam and choose an action"));
        assert!(p.apply_line("// action:prompt_button Unlock|MMU_UNLOCK|primary"));
        assert!(p.apply_line("// action:prompt_footer_button Resume|RESUME|info"));
        assert!(!p.visible);
        assert!(p.apply_line("// action:prompt_show"));
        assert!(p.visible);
        assert_eq!(p.title, "MMU Recovery");
        assert_eq!(p.texts, vec!["Clear jam and choose an action"]);
        assert_eq!(p.buttons.len(), 1);
        assert_eq!(p.buttons[0].gcode, "MMU_UNLOCK");
        assert_eq!(p.footer_buttons.len(), 1);
        assert_eq!(p.footer_buttons[0].gcode, "RESUME");
        assert!(p.apply_line("// action:prompt_end"));
        assert!(!p.visible);
    }

    #[test]
    fn handles_happy_hare_v4_print_state_disabled_sensors_and_multi_unit() {
        let mut mmu = state::MmuState::default();
        app::parse_mmu_machine_patch(
            &mut mmu,
            &serde_json::json!({
                "happy_hare_version": "4.2.0",
                "unit_0": { "display_name": "PicoMMU" },
                "unit_1": { "display_name": "BoxTurtle" }
            }),
        );
        app::parse_mmu_patch(
            &mut mmu,
            &serde_json::json!({
                "enabled": true,
                "unit": 1,
                "print_state": "pause_locked",
                "is_paused": false,
                "is_locked": false,
                "filament_position": -100.0,
                "filament_position_live": -42.5,
                "sync_mode": 1,
                "espooler": ["assist", "stopped"],
                "sensors": {
                    "mmu_gate": true,
                    "mmu_pre_gate": null
                }
            }),
        );
        assert_eq!(mmu.current_unit, "BoxTurtle");
        assert!(mmu.is_effectively_paused());
        assert!(mmu.is_effectively_locked());
        assert!((mmu.effective_position_mm() - (-42.5)).abs() < 0.01);
        assert!(mmu.sync_drive);
        assert_eq!(mmu.espooler[0], "assist");
        assert_eq!(mmu.sensors.len(), 2);
        assert!(mmu.sensors.iter().any(|(n, s)| n == "mmu_gate" && *s == Some(true)));
        assert!(mmu.sensors.iter().any(|(n, s)| n == "mmu_pre_gate" && s.is_none()));
    }

    #[test]
    fn quotes_klipper_params_with_spaces_only() {
        assert_eq!(app::quote_klipper_param("default"), "default");
        assert_eq!(app::quote_klipper_param("PLA 60C"), "\"PLA 60C\"");
        assert_eq!(app::quote_klipper_param("bad\"name"), "badname");
    }
}
