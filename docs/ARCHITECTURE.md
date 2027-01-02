# LayerOne Architecture

**LayerOne is a 100% native Rust + Slint application — NOT Electron, Chromium, or a WebView wrapper.** Every UI view is compiled ahead of time from `.slint` declarations into native Rust code and rendered directly via GPU/CPU backends (`femtovg` / `skia` / `software`) with zero JavaScript or browser runtime overhead.

This document maps every Rust module and Slint UI file, explains runtime data flow across Desktop and Android, and documents how to extend LayerOne cleanly.

---

## 1. Directory & File Map

### Rust Backend & Controller (`src/`)

| File | Responsibility |
| :--- | :--- |
| [src/lib.rs](../src/lib.rs) | Shared library crate (`cdylib` + `rlib`), `#![recursion_limit = "256"]`, `run_app(...)` entry point, Android `#[unsafe(no_mangle)] pub fn android_main(app: slint::android::AndroidApp)` entry point (sets internal data dir + initializes Slint Android backend), and core unit tests (36 tests total across the crate). |
| [src/main.rs](../src/main.rs) | Thin desktop binary wrapper: CLI parsing (`clap`: `--setup`, `--url`, `--page`, `--preflight`) delegating to `layerone::run_app`. |
| [src/app.rs](../src/app.rs) | Slint `AppWindow` controller: owns `PrinterState`, `AppConfig`, `TrayHandle`, `MoonrakerCommand` sender, `MoonrakerEvent` receiver, camera task handle, interactive heightmap options, Pre-Flight X-Ray & Slicer Watch-Bridge state, Probe Calibration Studio state, Config Editor state, confirmation & action-prompt modals, 100 ms Slint `Timer` pump, all JSON status patch parsers, `sync_ui`, and all Slint callbacks. |
| [src/moonraker.rs](../src/moonraker.rs) | Background Tokio worker managing the Moonraker JSON-RPC 2.0 WebSocket (`/websocket`), `server.connection.identify`, 15 s heartbeat ping + watchdog, Klippy-ready polling, dynamic Klipper object discovery (`/printer/objects/list`), live notifications (`notify_status_update`, `notify_gcode_response`, `notify_proc_stat_update`, `notify_history_changed`, `notify_job_queue_changed`, `notify_update_response`, `notify_webcams_changed`, `notify_cpu_throttled`, `notify_filelist_changed`), probe & hardware auto-detection (Eddy, Eddy-NG, Beacon, Cartographer, BLTouch, Load Cell), and REST helpers (files, metadata/thumbnails, 600 s upload client, config file CRUD, `gcode_store`, `temperature_store`, `system_info`, MCU/CANbus stats, announcements, history, updates, webcams). |
| [src/state.rs](../src/state.rs) | Pure data model (`PrinterState`, `MmuState`, `MmuGate`, `BedMeshState`, `ExcludeObjectState`, `ProbeState`, `FilamentSensor`, `QueuedJob`, `ScrewTiltEntry`, `HostStats`, `McuHealth`, `CanbusStat`, `UpdateComponent`, `HistoryJob`, `ConfigFileEntry`), file-relative progress / Z-height layer fallback / blended ETA helpers, heat-soak equilibrium tracking, `is_temp_spam_line`, and `parse_console_html`. |
| [src/camera.rs](../src/camera.rs) | High-throughput MJPEG / snapshot streaming pipeline. Reads multipart MJPEG frames (with WebRTC-to-MJPEG candidate discovery), passes only the **latest** JPEG bytes via `tokio::sync::watch`, decodes JPEG on `spawn_blocking`, applies Moonraker `flip_horizontal` / `flip_vertical` / `rotation`, preserves full-res frame for **2.5× Optical Loupe** cropping & **Live-vs-Baseline Warp Wiper** reference pinning, downscales preview frames wider than `720px` with `FilterType::Triangle`, and pushes `SharedPixelBuffer<Rgb8Pixel>` to Slint with an `AtomicBool` `ui_busy` frame-drop guard + live FPS counter. |
| [src/toolpath.rs](../src/toolpath.rs) | Byte-windowed G-code parser & renderer for the **Nozzle Phosphor Scope & Flow X-Ray** (live toolpath trace colored by volumetric flow rate) and **Footprint-on-Mesh Z-Variance X-Ray** (projects a print's XY footprint onto the active bed mesh to compute local min/max/variance before starting a print). |
| [src/config.rs](../src/config.rs) | Persistent JSON config at `~/.config/layerone/config.json` on desktop or `set_data_dir(PathBuf)` internal storage on Android (`AppConfig`, `PrinterProfile`, `ThemePreference`, color scheme index, bed dimensions, notification flags, opt-in slicer watch directory, `setup_completed`, URL normalization). |
| [src/platform.rs](../src/platform.rs) | Cross-platform OS abstraction: reads KDE/GNOME/Windows/macOS dark/light theme & accent color, manages desktop notifications (`notify-rust`), Linux `StatusNotifierItem` system tray (`ksni`), and async native file/folder dialogs (`rfd` on desktop; safe no-op stubs on Android). |
| [src/chart.rs](../src/chart.rs) | Anti-aliased CPU renderer producing the Cockpit thermal sparkline (`(slint::Image, y_max)`) for extruder, bed, and optional chamber temperatures + target lines, with pointer-hover time/temp readout support. |
| [src/heightmap.rs](../src/heightmap.rs) | Interactive Z-buffered 3D perspective surface & 2D top-down Bed Mesh heightmap renderer (`760×440`, directional shading, adaptive contours, wireframe, translucent `Z = 0` plane, delta mesh diff mode, peak/valley pins, live nozzle marker, hover picking, 2D numeric `Values`, right-click `(u,v)→(X,Y)` unprojection), vertical colorbar renderer, and 2D Exclude Object bed map. |

### Slint UI (`ui/`)

| File | Responsibility |
| :--- | :--- |
| [ui/theme.slint](../ui/theme.slint) | Global `Theme` palette (reactive to System/Dark/Light mode + 10 built-in color schemes) and all shared Slint data structs. |
| [ui/components.slint](../ui/components.slint) | Reusable custom hardware widgets: `SurfaceCard`, `Well`, `ModernButton`, `ModernInput`, `SegmentedTrack`/`SegBtn`, `StatusPill`, `ThermalArcGauge` (270° radial gauge), `CircularJogDial` (with vector `Path` arrows), `SpoolCartridge`, `MmuSpoolCard`, `ZMicrometerDrum` (debounced vernier Z-offset micrometer + live nozzle-squish visualizer), sliders, and toggle switches. |
| [ui/main.slint](../ui/main.slint) | `AppWindow` root: adaptive breakpoints (`is-compact < 680px`, `is-mobile-nav < 960px`), Android safe-area top/bottom insets, slim 48px Top Bar (profile switcher, conditional amber `Save Config`, paired always-visible **Firmware Restart (`↻`) + E-STOP (`!`)** pill), touch-friendly bottom navigation bar (`< 960px`), page router (`0=Cockpit`, `1=MMU`, `2=Calibration`, `3=Tuning`, `4=Files`, `5=Machine`, `6=Settings`), and all global modals (Confirmation, Action Prompt, Pre-Flight Start Print X-Ray, Z-Offset Micrometer, Macro Parameter Runner, Exclude Object, Happy Hare Gate Editor, MMU Fix State, and Fullscreen Camera Overlay with Warp Wiper & 2.5× Loupe). |
| [ui/cockpit.slint](../ui/cockpit.slint) | Primary Cockpit view with adaptive Desktop 2-column (`>= 960px`) and Mobile/Foldable single-column (`< 960px`) workspaces: Job Ribbon, Camera / Nozzle Phosphor Scope stage (with floating HUD tooltips), Thermal Cluster (twin arc gauges, Heat-Soak Equilibrium Radar, extra sensors, hoverable sparkline), Happy Hare Spool Bay, Motion & Controls, and HTML-capable Console (autocomplete, search, export). |
| [ui/views.slint](../ui/views.slint) | Responsive `MmuPageView` (Happy Hare v3/v4 controls, 4-step interactive jam recovery, hardware LED sensor board, spool rack, dedicated Bypass Path card, TTG map, Cold Pull, Blobifier & Cutter), `MacrosPageView` (**Tuning** tab: Filament Control, Speed/Flow/Velocity/Accel/Cruise Ratio/SCV/PA/Retraction, PID Auto-Tuning, Stealthburner LEDs, Filament Sensors, Power Devices, PWM/digital Output Pins, Extra Fans, Controlled Thermals, and searchable Macros), `FilesPageView` (search, sort, upload, print, queue), and `SettingsPageView` (profiles, theme, 10 color schemes, desktop-only notifications & Slicer Watch-Bridge). |
| [ui/calibration.slint](../ui/calibration.slint) | Interactive 3D/2D Bed Mesh heightmap (with delta diff, colorbar, named profile calibrate/save, diagnostics), Z-Tilt / QGL, visual Screws Tilt cards + iterative retry footer, Exclude Object 2D map, Manual Bed Screws, Axis Twist Compensation, Shake&Tune / Klipper Input Shaper, and embeds `ProbeCalibrationStudio`. |
| [ui/probe_wizard.slint](../ui/probe_wizard.slint) | Guided **Probe Calibration Studio** supporting Eddy, Eddy-NG Tap, Eddy Auto Thermal Drift Calibration, Beacon, Cartographer, BLTouch, Load Cell, and standard probes — with inline progress sweeps on action buttons, accuracy sample statistics, and auto-scrolling `LIVE PROBE OUTPUT`. |
| [ui/machine.slint](../ui/machine.slint) | Sub-tabbed `Host & History` (clickable Klipper Config Warnings, Moonraker Warnings, Announcements, MCU Health, CAN Bus Diagnostics, Host CPU/RAM/Temp, dynamic Service Restarts, Update Manager, Print History KPIs + Outcome Breakdown + Duration Bar Chart + CSV export) and `Config Editor`. |
| [ui/config_editor.slint](../ui/config_editor.slint) | Full Klipper config file browser & editor: directory tree, search, hide-backups toggle, syntax-highlighted viewer/editor, `#include` deep-link navigation, section jump list, find bar, upload/download, backup restore, and Save / Save & Restart. |
| [ui/mmu_path.slint](../ui/mmu_path.slint) | Visual filament path diagram tracking Happy Hare's `filament_pos` state machine (`0..=10`) and `bowden_progress`. |
| [ui/setup.slint](../ui/setup.slint) | Scrollable First-Boot Setup wizard with live connection tester (`/printer/info` + MMU detection), bed size presets, webcam URL override, and persistent config save. |

### Assets, Android & Packaging (`build.rs`, `android-res/`, `assets/`, `.github/`)

- `build.rs`: Compiles `ui/main.slint` via `slint_build::compile("ui/main.slint")` and emits `-Wl,-z,max-page-size=16384` + `-Wl,-z,common-page-size=16384` when `CARGO_CFG_TARGET_OS == "android"` for Android 15+ 16 KB page-size compliance.
- `android-res/mipmap-xxxhdpi/ic_launcher.png`: Android launcher icon bundled via `[package.metadata.android]` in `Cargo.toml`.
- `assets/org.kde.layerone.svg` & `assets/org.kde.layerone.desktop`: Desktop application icon and launcher entry.
- `install.sh`: Builds desktop `--release`, installs to `~/.local/bin/layerone`, copies icon & `.desktop` file, and refreshes `kbuildsycoca6`.
- `.github/workflows/release.yml`: Automated multi-platform release workflow building `--profile dist` archives for Linux (`x86_64`), Windows (`x86_64`), and macOS (`arm64` / `x86_64`).

---

## 2. Runtime Data Flow

```text
Moonraker WS/REST (Tokio thread in moonraker.rs)
   │  MoonrakerEvent via tokio::sync::mpsc::UnboundedChannel
   ▼
100ms Slint Timer in app.rs (UI thread)
   │  drain_events() -> apply_status_patch() -> mutates PrinterState
   │  sets ui_dirty / chart_dirty / mesh_dirty / exclude_dirty / thumb_dirty / scope_dirty
   ▼
Controller::sync_ui(&mut self, win: &AppWindow)
   │  pushes updated properties & VecModels to Slint
   ▼
User interacts with Slint control -> callback in app.rs
   │  sends MoonrakerCommand via mpsc::UnboundedSender
   ▼
moonraker.rs executes JSON-RPC / REST call against printer
```

### Camera Pipeline (Independent of 100ms UI Timer)

```text
HTTP MJPEG stream (reqwest async task in camera.rs)
   │  extracts latest JPEG frame bytes -> watch::Sender (overwrites unread frames)
   ▼
Decoder task (tokio::task::spawn_blocking)
   │  image::load_from_memory -> flip/rotate -> optional 2.5x Optical Loupe crop
   │  downscale preview (>720px) -> pack RGB8 into slint::SharedPixelBuffer<Rgb8Pixel>
   ▼
AtomicBool `ui_busy` gate -> slint::invoke_from_event_loop
   │  win.set_cam_image(Image::from_rgb8(buf)) + win.set_cam_fps_str("MJPEG · 25 FPS")
```

Camera streaming is automatically stopped when switching away from the Cockpit tab or toggling to the Nozzle Phosphor Scope (`Bed`) stage, and resumed when returning to Cockpit camera view.

---

## 3. Android & Adaptive Form-Factor Architecture

- **Library + Binary Split**: `Cargo.toml` defines `[lib]` (`crate-type = ["cdylib", "rlib"]`) and `[[bin]]` so desktop compiles a native executable while `cargo-apk2` packages `liblayerone.so` into an Android APK (`org.layerone.app`, `minSdk 24`, `targetSdk 35`, `NativeActivity` with foldable `config_changes`).
- **NDK & 16 KB Alignment**: Slint 1.19's `backend-android-activity-06` links `skia-bindings v0.157.0`, which requires **Android NDK r30+** (`std::__ndk1::__hash_memory`). `build.rs` sets `16384`-byte ELF segment alignment (`LOAD p_align = 0x4000`), verified with `llvm-readelf` and `zipalign`.
- **Responsive Breakpoints**:
  - **Phone (`< 680 dp`)**: Single-column stacked cards across all 7 tabs, bottom navigation bar, Android top/bottom safe-area insets, and desktop-only Settings/Upload controls hidden.
  - **Foldable Inner Display / Tablet Portrait (`680–960 dp`)**: Bottom navigation bar, wide single-column Cockpit, 2-column Tuning & Machine, full 3D Bed Mesh + action rail, and stacked MMU (`< 920 dp`).
  - **Desktop / Tablet Landscape (`>= 960 dp`)**: Top centered segmented nav bar and full 2-column Cockpit.

---

## 4. Klipper / Happy Hare Schema Compatibility Notes

- **Happy Hare v3 & v4.2+**: Supports both integer `mmu.unit` (resolved via `mmu_machine.unit_<n>.display_name`) and string `mmu.unit`, both `mmu.selector.grip` (v4.2) and `mmu.grip` (v3), both `gate_filament_name` and `gate_name`, both bool and int `endless_spool_enabled`, full `filament_pos` (`0..=10`), dedicated Bypass Path (`MMU_SELECT BYPASS=1`), and HTML-formatted console messages.
- **Bed Mesh**: Handles active `probed_matrix` / `mesh_matrix`, idle saved-profile preview (`profiles.default.points`) when Klipper boots without a loaded mesh, delta diff comparisons between profiles, and explicit clearing on `BED_MESH_CLEAR`.
- **Probes & Calibration**: Auto-detects `probe_eddy_current` (stock Klipper & Eddy-NG Tap), `beacon`, `cartographer`, `bltouch`, `load_cell_probe`, `probe`, `z_tilt` / `z_tilt_ng`, `quad_gantry_level`, `screws_tilt_adjust`, `bed_screws`, `axis_twist_compensation`, `resonance_tester`, and Shake&Tune macros.
- **Hardware & Sensors**: Dynamically adapts to `temperature_probe`, `temperature_host`, `temperature_sensor`, `heater_generic`, `temperature_fan`, `filament_switch_sensor`, `filament_motion_sensor`, `output_pin` (`pwm` & `scale`), Stealthburner LED macros, Blobifier, Servo Cutter, MCU health, and CAN bus statistics.
