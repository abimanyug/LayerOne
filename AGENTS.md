---
description: Project rules, user preferences, architecture pointers, and Slint/Android guardrails for LayerOne.
---

# LayerOne — Agent Development Guide (`AGENTS.md`)

**LayerOne** is a native cross-platform (**Linux / KDE Plasma 6**, **Windows**, **macOS**, and **Android** Phone / Foldable / Tablet) application written in **pure Rust + Slint** for monitoring and controlling **Klipper / Moonraker** 3D printers with auto-detected **Happy Hare v3/v4** multi-material support.

> **Read on demand when needed:**
> - [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — full file map, data flow, camera/toolpath pipelines, Android build architecture, and Klipper/Happy Hare schema compatibility notes.

---

## Non-Negotiable Scope & Design Decisions

1. **Stack**: **100% Pure Native Rust + Slint** — **NOT Electron**, no Chromium, no WebView, no JavaScript/Node.js runtime (`slint`, `tokio`, `tokio-tungstenite`, `reqwest`, `image`; desktop adds `ksni`, `notify-rust`, `rfd`, `dirs`, `clap`; Android uses `slint 1.19` `backend-android-activity-06` + `rustls`).
2. **Explicitly Excluded Features** (do NOT add these):
   - No **Electron / Chromium / WebView / HTML wrapper** — all UI is compiled natively via Slint.
   - No **Spoolman** integration.
   - No **Timelapse** viewer/manager.
   - No **Demo Mode**.
   - No **"Motors On"** button — stepper motors engage automatically on homing. Keep only **Motors Off** (`M84`), enabled only when `steppers_enabled || is_homed`.
3. **UI & Cockpit Philosophy**:
   - Dense, purposeful **Cockpit** without browser/Mainsail bloat:
     - Slim `48px` top telemetry/nav bar (embedded LayerOne icon, multi-printer profile switcher, conditional amber `Save Config` when `configfile.save_config_pending` is true, auto-hidden `MMU` tab when `!mmu-present`, and a paired always-visible **Firmware Restart (`↻`) + confirmed E-STOP (`!`)** hardware control pill).
     - Full-width compact Job Ribbon (embedded 3D thumbnail, live `M117` message, file-relative progress, layer count, blended ETA, `Pause`/`Resume`/`Cancel`, `Exclude (N)`, `Reprint`, and `Print File`).
     - **Left column (~57% on desktop)**: Split **MOTION** (circular XY jog dial + Z rocker + `0.1|1|10|50|100` step selector) and **CONTROLS** (interactive absolute X/Y/Z inputs, Home All/X/Y/Z, Center Bed, Motors Off, auto-detected Z-Tilt / QGL, Screws Tilt, Z-Offset with active amber guard + **Debounced Vernier Z-Offset Micrometer** + `Z_OFFSET_APPLY_PROBE`/`_ENDSTOP`, Part Cooling Fan + `Off|50%|100%` presets, live `VEL/ACCEL/SCV/PA/FLOW` motion telemetry strip, and auto-detected Shake&Tune quick triggers); below that, an auto-scrolling HTML-capable **Console** (`↑`/`↓` history, tab autocomplete, search filter, log export) and auto-hidden **Happy Hare Spool Bay**.
     - **Right column (~43% on desktop)**: Tall **Side Camera** (floating HUD with transport+FPS, tooltips, `Snap`, `Fill|Fit`, `Cam|Bed` switching to the **Nozzle Phosphor Scope & Flow X-Ray**, **Live-vs-Baseline Warp Wiper**, **2.5× Optical Loupe**, and fullscreen overlay) + **Thermal Cluster** (twin 270° `ThermalArcGauge`s + **Alert-Only Heat-Soak Equilibrium Radar** + extra sensor chips + interactive hover sparkline with Y-axis labels and legend).
   - **Adaptive Mobile / Foldable / Tablet Support**:
     - `< 680px` (`is-compact`): Phone single-column stacked layouts, 2-row headers/cards, 2-column Color Scheme grid, bottom navigation bar, Android safe-area top (`40px`) and bottom (`18px`) insets, and desktop-only Settings sections hidden on Android.
     - `680px–960px`: Foldable inner display / tablet portrait (bottom nav bar, responsive 2-column Tuning & Machine, stacked MMU below `920px`).
     - `>= 960px`: Full desktop & tablet landscape layout (top segmented nav bar, 2-column Cockpit).
   - Modern custom hardware controls (`ThermalArcGauge`, `CircularJogDial`, `SpoolCartridge`, `ZMicrometerDrum`, `ProbeCalibrationStudio`), never dated basic widgets.
   - Rarely used **Speed (`M220`)** and **Flow (`M221`)** sliders belong on the **Tuning** tab, not Cockpit.
4. **First-Boot Setup**: Persists printer profile(s) to `~/.config/layerone/config.json` on desktop (or `app.internal_data_path()` on Android), accessible via first boot, Settings, or `--setup`.

---

## Build, Test & Run Commands

```bash
# Run unit tests (36 tests)
cargo test

# Build optimized desktop release binary (REQUIRED for smooth ~25 FPS camera streaming & 3D heightmap!)
cargo build --release

# Build stripped distribution binary
cargo build --profile dist

# Launch desktop release binary
./target/release/layerone

# Useful CLI flags (desktop)
./target/release/layerone --setup                        # Force First-Boot Setup screen
./target/release/layerone --url http://mainsailos.local  # Temporary Moonraker URL override
./target/release/layerone --page calibration             # Open directly on a specific tab

# Install into ~/.local/bin + KDE Plasma 6 application launcher
./install.sh

# Build & install Android debug APK (requires Android NDK r30+ for skia-bindings __hash_memory!)
ANDROID_HOME=~/Android/Sdk ANDROID_NDK_ROOT=~/Android/Sdk/ndk/30.0.16248370 \
  cargo apk2 build --lib
adb install -r --no-incremental target/debug/apk/layerone.apk
```

---

## Slint, Rust & Android Guardrails

- **No callback/property name collisions in Slint**: Slint forbids a `callback` and a `property` sharing the same name (e.g., `screws-tilt-items` for the property and `screws-tilt()` for the callback).
- **No calling element IDs inside `if` blocks**: Trigger UI actions via a reactive counter property instead (see `console-scroll-seq` + `changed console-scroll-seq => { ... }`).
- **Never put conditional layout `if` blocks directly inside `for` item containers or `SurfaceCard`**: Putting `if !is-compact: HorizontalLayout` and `if is-compact: VerticalLayout` inside a `for`-loop `Rectangle`/`SurfaceCard` collapses item heights to `0px`. Place the `if` **outside** the `for` loop or `SurfaceCard`.
- **Always constrain `ScrollView` vertical content width**: Set `x: 0px; width: scroll.visible-width;` on root `VerticalLayout`s inside vertical `ScrollView`s so narrow/phone screens never overflow or shift horizontally.
- **Avoid missing Android Unicode glyphs**: Android's default font renders `◄`, `►`, `◀`, `▶`, `⤢`, `⤮`, `⚙`, `↻`, `↺` as `▯` tofu boxes. Use Slint vector `Path` icons or ASCII/Latin-1 text instead.
- **Avoid deprecated `ScrollView` properties**: Use `content-y` / `content-height` (NOT `viewport-y` / `viewport-height`).
- **Explicit `height` for centered widgets in `HorizontalLayout`**: Whenever setting `y: (parent.height - self.height) / 2;` inside a `HorizontalLayout`, always set an explicit `height:` on that widget to prevent Slint layout warnings.
- **Prevent pill/button horizontal stretching**: Set `horizontal-stretch: 0;` on top-bar buttons and `StatusPill` inside `HorizontalLayout`.
- **`ThermalArcGauge` text clearance**: Keep the sensor label and power pill in the top header row *above* the 270° arc ring so they never overlap the arc.
- **`serde_json::json!` recursion limit**: Keep `#![recursion_limit = "256"]` at the top of `src/lib.rs`.
- **`tokio::sync::watch::Receiver`**: Use async `.changed().await` inside Tokio tasks, never `blocking_changed()`.
- **Android 15+ 16 KB Page-Size & NDK r30**: `build.rs` emits `-Wl,-z,max-page-size=16384` and `-Wl,-z,common-page-size=16384` for `target_os = "android"`, and Android builds MUST link with **NDK r30+** so `skia-bindings`'s `_ZNSt6__ndk113__hash_memoryEPKvm` symbol resolves cleanly at runtime.
- **Keep builds warning-free**: `cargo test`, `cargo build --release`, and `cargo apk2 build --lib` must all compile with **0 Rust warnings and 0 Slint warnings**.
