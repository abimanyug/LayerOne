#![recursion_limit = "256"]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "layerone",
    version,
    about = "Fast, native cross-platform desktop & mobile cockpit for Klipper/Moonraker 3D printers"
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
    layerone::run_app(cli.setup, url, initial_page, preflight_file)
}
