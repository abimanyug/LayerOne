---
description: Project rules, user preferences, architecture pointers, and Slint 1.9 guardrails for LayerOne.
---

# LayerOne — Agent Development Guide (`AGENTS.md`)

**LayerOne** is a native **KDE Plasma 6** desktop application written in **pure Rust + Slint 1.9** for monitoring and controlling **Klipper / Moonraker** 3D printers with auto-detected **Happy Hare v3/v4** multi-material support.

> **Read on demand when needed:**
> - [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — full file map, data flow, camera pipeline, and Klipper/Happy Hare schema compatibility notes.

---

## Non-Negotiable Scope & Design Decisions

1. **Stack**: Pure **Rust + Slint 1.9** (`slint`, `tokio`, `tokio-tungstenite`, `reqwest`, `ksni`, `notify-rust`, `rfd`).
2. **Explicitly Excluded Features** (do NOT add these):
   - No **Spoolman** integration.
   - No **Config File Editor**.
   - No **Timelapse** viewer/manager.
   - No **Demo Mode**.
   - No **"Motors On"** button — stepper motors engage automatically on homing. Keep only **Motors Off** (`M84`), enabled only when `steppers_enabled || is_homed`.
3. **UI & Cockpit Philosophy**:
   - Dense, purposeful **Cockpit** without browser/Mainsail bloat:
     - Slim `48px` top telemetry/nav bar (embedded LayerOne icon, conditional amber `Save Config` when `configfile.save_config_pending` is true, auto-hidden `MMU` tab when `!mmu-present`, `Cooldown`, `Restart FW`, confirmed `E-STOP`).
     - Full-width compact Job Ribbon (embedded 3D thumbnail, live `M117` message, file-relative progress, layer count, blended ETA).
     - **Left column (~57%)**: Split **MOTION** (circular XY jog dial + Z rocker + `0.1|1|10|50|100` step selector) and **CONTROLS** (interactive absolute X/Y/Z inputs, Home All/X/Y/Z, Center Bed, Motors Off, auto-detected Z-Tilt / QGL, Screws Tilt, Z-Offset + `Z_OFFSET_APPLY_PROBE`/`_ENDSTOP`, Part Cooling Fan + `Off|50%|100%` presets, live `VEL/ACCEL/SCV/PA/FLOW` motion telemetry strip, and auto-detected Shake&Tune quick triggers); below that, an auto-scrolling HTML-capable **Console** (`↑`/`↓` history + severity gutter) and auto-hidden **Happy Hare Spool Bay**.
     - **Right column (~43%)**: Tall (`~315px`) **Side Camera** (floating HUD with transport+FPS, `Fill|Fit`, `Cam|Bed`, `⤢` fullscreen overlay) + **Thermal Cluster** (twin 270° `ThermalArcGauge`s + extra sensor chips + compact sparkline with Y-axis labels and legend).
   - Modern custom hardware controls (`ThermalArcGauge`, `CircularJogDial`, `SpoolCartridge`), never dated basic widgets.
   - Rarely used **Speed (`M220`)** and **Flow (`M221`)** sliders belong on the **Tuning** tab, not Cockpit.
4. **First-Boot Setup**: Persists printer profile(s) to `~/.config/layerone/config.json` (accessible via first boot, Settings, or `--setup`).

---

## Build, Test & Run Commands

```bash
# Run unit tests (13 tests)
cargo test

# Build optimized release binary (REQUIRED for smooth ~25 FPS camera streaming & 3D heightmap!)
cargo build --release

# Launch release binary
./target/release/layerone

# Useful CLI flags
./target/release/layerone --setup                        # Force First-Boot Setup screen
./target/release/layerone --url http://mainsailos.local  # Temporary Moonraker URL override

# Install into ~/.local/bin + KDE Plasma 6 application launcher
./install.sh
```

---

## Slint 1.9 & Rust Guardrails

- **No callback/property name collisions in Slint**: Slint forbids a `callback` and a `property` sharing the same name (e.g., `screws-tilt-items` for the property and `screws-tilt()` for the callback).
- **No calling element IDs inside `if` blocks**: Trigger UI actions via a reactive counter property instead (see `console-scroll-seq` + `changed console-scroll-seq => { ... }`).
- **Avoid deprecated `ScrollView` properties**: Use `content-y` / `content-height` (NOT `viewport-y` / `viewport-height`).
- **Explicit `height` for centered widgets in `HorizontalLayout`**: Whenever setting `y: (parent.height - self.height) / 2;` inside a `HorizontalLayout`, always set an explicit `height:` on that widget to prevent Slint layout warnings.
- **Prevent pill/button horizontal stretching**: Set `horizontal-stretch: 0;` on top-bar buttons and `StatusPill` inside `HorizontalLayout`.
- **`ThermalArcGauge` text clearance**: Keep the sensor label and power pill in the top header row *above* the 270° arc ring so they never overlap the arc.
- **`serde_json::json!` recursion limit**: Keep `#![recursion_limit = "256"]` at the top of `src/main.rs`.
- **`tokio::sync::watch::Receiver`**: Use async `.changed().await` inside Tokio tasks, never `blocking_changed()`.
- **Keep build warning-free**: Both `cargo test` and `cargo build --release` must compile with **0 Rust warnings and 0 Slint warnings**.
