# LayerOne Architecture

This document maps every Rust module and Slint UI file, explains runtime data flow, and documents how to extend LayerOne cleanly.

---

## 1. Directory & File Map

### Rust Backend & Controller (`src/`)

| File | Responsibility |
| :--- | :--- |
| [src/main.rs](../src/main.rs) | CLI parsing (`clap`: `--setup`, `--url`), `#![recursion_limit = "256"]`, entry point into `app::run`, and the 13 unit tests. |
| [src/app.rs](../src/app.rs) | Slint `AppWindow` controller: owns `PrinterState`, `AppConfig`, `TrayHandle`, `MoonrakerCommand` sender, `MoonrakerEvent` receiver, camera task handle, interactive heightmap options, confirmation modal state, 100 ms Slint `Timer` pump, all JSON status patch parsers (`apply_status_patch`, `parse_mmu_patch`, `parse_mmu_machine_patch`, `parse_bed_mesh_patch_with_bed`, `parse_exclude_object_patch`, `parse_screws_tilt_object`, `parse_screws_tilt_line`), `sync_ui`, and all Slint callbacks. |
| [src/moonraker.rs](../src/moonraker.rs) | Background Tokio worker managing the Moonraker JSON-RPC 2.0 WebSocket (`/websocket`), `server.connection.identify`, 15 s heartbeat ping + watchdog, Klippy-ready polling, dynamic Klipper object discovery (`/printer/objects/list`), live notifications (`notify_status_update`, `notify_gcode_response`, `notify_proc_stat_update`, `notify_history_changed`, `notify_job_queue_changed`, `notify_update_response`, `notify_webcams_changed`, `notify_cpu_throttled`), and REST helpers (files, metadata/thumbnails, 600 s upload client, `gcode_store`, `temperature_store`, `system_info`, history, updates, webcams). |
| [src/state.rs](../src/state.rs) | Pure data model (`PrinterState`, `MmuState`, `MmuGate`, `BedMeshState`, `ExcludeObjectState`, `FilamentSensor`, `QueuedJob`, `ScrewTiltEntry`, `HostStats`, `UpdateComponent`, `HistoryJob`), file-relative progress / Z-height layer fallback / blended ETA helpers, `is_temp_spam_line`, and `parse_console_html`. |
| [src/camera.rs](../src/camera.rs) | High-throughput MJPEG / snapshot streaming pipeline. Reads multipart MJPEG frames (with WebRTC-to-MJPEG candidate discovery), passes only the **latest** JPEG bytes via `tokio::sync::watch`, decodes JPEG on `spawn_blocking`, applies Moonraker `flip_horizontal` / `flip_vertical` / `rotation`, downscales frames wider than `720px` with `FilterType::Triangle`, and pushes `SharedPixelBuffer<Rgb8Pixel>` to Slint with an `AtomicBool` `ui_busy` frame-drop guard + live FPS counter. |
| [src/config.rs](../src/config.rs) | Persistent JSON config at `~/.config/layerone/config.json` (`AppConfig`, `PrinterProfile`, `ThemePreference`, bed dimensions, notification flags, `setup_completed`, URL normalization). |
| [src/kde.rs](../src/kde.rs) | Native KDE Plasma 6 integration: reads `~/.config/kdeglobals` for dark/light color scheme and Plasma accent RGB, sends D-Bus notifications via `notify-rust`, and manages the KDE `StatusNotifierItem` tray icon via `ksni`. |
| [src/chart.rs](../src/chart.rs) | Anti-aliased CPU renderer producing the Cockpit thermal sparkline (`(slint::Image, y_max)`) for extruder & bed temperatures + target lines. |
| [src/heightmap.rs](../src/heightmap.rs) | Interactive Z-buffered 3D perspective surface & 2D top-down Bed Mesh heightmap renderer (`760×440`, directional shading, adaptive contours, wireframe, translucent `Z = 0` plane, peak/valley pins, live nozzle marker, hover picking, 2D numeric `Values`, right-click `(u,v)→(X,Y)` unprojection), vertical colorbar renderer, and 2D Exclude Object bed map. |

### Slint UI (`ui/`)

| File | Responsibility |
| :--- | :--- |
| [ui/theme.slint](../ui/theme.slint) | Global `Theme` palette (reactive to KDE Dark/Light mode + Plasma accent color) and all shared Slint data structs. |
| [ui/components.slint](../ui/components.slint) | Reusable hardware widgets: `SurfaceCard`, `ModernButton`, `ModernInput`, `SegmentedTrack`/`SegBtn`, `StatusPill`, `ThermalArcGauge` (270° radial gauge), `CircularJogDial`, `SpoolCartridge`, sliders, and toggle switches. |
| [ui/main.slint](../ui/main.slint) | `AppWindow` root: embedded LayerOne icon, slim 48px Top Bar (with conditional amber `Save Config` and auto-hidden `MMU` tab), page router (`0=Cockpit`, `1=MMU`, `2=Calibration`, `3=Tuning`, `4=Files`, `5=Machine`, `6=Settings`), confirmation modal, Happy Hare Gate Editor modal, fullscreen camera overlay (`Esc` to close), and floating toast bar. |
| [ui/cockpit.slint](../ui/cockpit.slint) | Primary Cockpit view: Job Ribbon (with 3D thumbnail & `M117` message), split **MOTION** + **CONTROLS** cards (with Fan presets, live `VEL/ACCEL/SCV/PA/FLOW` strip, and auto-detected Shake&Tune), HTML-capable auto-scrolling **Console** (`↑`/`↓` history + severity gutter), auto-hidden **Happy Hare Spool Bay**, **Side Camera** (`315px` tall with `Fill|Fit`, `Cam|Bed`, and `⤢` fullscreen), and **Thermal Cluster**. |
| [ui/views.slint](../ui/views.slint) | `MmuPageView` (Happy Hare v3/v4 controls, hardware LED sensor board, spool rack, TTG map + `Reset 1:1`, Cold Pull, Blobifier & Cutter), `MacrosPageView` (**Tuning** tab: 2-column layout with cold-extrude-guarded Filament Control, Speed/Flow/Limits/PA/Retraction, Stealthburner LEDs, Filament Sensors, Power Devices, PWM/digital Output Pins, Extra Fans, and searchable Macros), `FilesPageView` (search, `Newest|Name|Size` sort, upload, print, `+ Queue`, delete, Print Queue bar), and `SettingsPageView`. |
| [ui/calibration.slint](../ui/calibration.slint) | Interactive 3D/2D Bed Mesh heightmap (with toolbar, colorbar legend, named profile calibrate/save, diagnostics strip), Z-Tilt / QGL, visual Screws Tilt cards + table, Shake&Tune triggers, and Exclude Object 2D bed map. |
| [ui/machine.slint](../ui/machine.slint) | Moonraker Warnings banner, Host CPU/RAM/Temp telemetry, dynamic Service Restarts, Host Reboot/Shutdown, Update Manager, and Print History with success-rate pill + job list. |
| [ui/mmu_path.slint](../ui/mmu_path.slint) | Visual filament path diagram tracking Happy Hare's `filament_pos` state machine (`0..=10`) and `bowden_progress`. |
| [ui/setup.slint](../ui/setup.slint) | First-Boot Setup wizard with live connection tester (`/printer/info` + MMU detection), bed size, webcam URL override, and save to `~/.config/layerone/config.json`. |

### Assets & Build (`build.rs`, `assets/`, `install.sh`)

- `build.rs`: Compiles `ui/main.slint` at build time via `slint_build::compile("ui/main.slint")`.
- `assets/org.kde.layerone.svg` & `assets/org.kde.layerone.desktop`: KDE Plasma 6 launcher icon and desktop entry.
- `install.sh`: Builds `--release`, installs binary to `~/.local/bin/layerone`, copies icon & `.desktop` file, and refreshes `kbuildsycoca6`.

---

## 2. Runtime Data Flow

```text
Moonraker WS/REST (Tokio thread in moonraker.rs)
   │  MoonrakerEvent via tokio::sync::mpsc::UnboundedChannel
   ▼
100ms Slint Timer in app.rs (UI thread)
   │  drain_events() -> apply_status_patch() -> mutates PrinterState
   │  sets ui_dirty / chart_dirty / mesh_dirty / exclude_dirty / thumb_dirty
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
   │  image::load_from_memory -> downscale (>720px) -> flip/rotate
   │  packs RGB8 into slint::SharedPixelBuffer<Rgb8Pixel>
   ▼
AtomicBool `ui_busy` gate -> slint::invoke_from_event_loop
   │  win.set_cam_image(Image::from_rgb8(buf)) + win.set_cam_fps_str("MJPEG · 25 FPS")
```

Camera streaming is automatically stopped when switching away from the Cockpit tab or toggling to the 2D Gantry (`Bed`) stage, and resumed when returning to Cockpit camera view.

---

## 3. Klipper / Happy Hare Schema Compatibility Notes

- **Happy Hare v3 & v4.2+**: Supports both integer `mmu.unit` (resolved via `mmu_machine.unit_<n>.display_name`) and string `mmu.unit`, both `mmu.selector.grip` (v4.2) and `mmu.grip` (v3), both `gate_filament_name` and `gate_name`, both bool and int `endless_spool_enabled`, full `filament_pos` (`0..=10`), and HTML-formatted console messages.
- **Bed Mesh**: Handles active `probed_matrix` / `mesh_matrix`, idle saved-profile preview (`profiles.default.points`) when Klipper boots without a loaded mesh, and explicit clearing on `BED_MESH_CLEAR`.
- **Hardware Auto-Detection**: Dynamically adapts to `z_tilt` / `z_tilt_ng`, `quad_gantry_level`, `screws_tilt_adjust`, `temperature_probe`, `temperature_host`, `temperature_sensor`, `filament_switch_sensor`, `filament_motion_sensor`, `output_pin` (`pwm` & `scale`), Stealthburner LED macros, Shake&Tune macros, Blobifier, and Servo Cutter.
