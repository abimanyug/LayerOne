<p align="center">
  <img src="assets/org.kde.layerone.svg" alt="LayerOne Icon" width="96" height="96" />
</p>

<h1 align="center">LayerOne</h1>

<p align="center">
  <strong>Native Linux desktop cockpit for Klipper &amp; Moonraker 3D printers</strong><br/>
  Built in pure Rust + Slint 1.9 with interactive 3D bed mesh, Happy Hare v3/v4 MMU, Shake&amp;Tune, high-FPS webcam, and KDE Plasma 6 integration.
</p>

<p align="center">
  <img src="assets/screenshot-cockpit.png" alt="LayerOne Cockpit Screenshot" width="100%" />
</p>

---

## Highlights

- **Pure Rust + Slint 1.9**: Native Wayland/X11 desktop performance with bespoke hardware instruments (`ThermalArcGauge`, `CircularJogDial`, `SpoolCartridge`) and zero Electron/browser overhead.
- **KDE Plasma 6 Integration**:
  - Automatically follows KDE Dark/Light mode and system accent color from `~/.config/kdeglobals` (with manual theme override in Settings).
  - Native `StatusNotifierItem` system tray icon (`ksni`) with live print progress & temperatures.
  - Native D-Bus desktop notifications (`notify-rust`) for print complete, pause, error, and MMU attention alerts.
  - Native file picker (`rfd`) for G-code uploads.
- **Focused Cockpit**:
  - Slim top bar with multi-printer profile switcher, conditional amber **Save Config** button (`save_config_pending`), Cooldown, Restart FW, and confirmed E-Stop.
  - Job Ribbon with embedded G-code **3D thumbnail**, live `M117` status message, file-relative progress, layer count, and blended ETA.
  - Split **MOTION** (circular XY jog dial + Z rocker + step selector) and **CONTROLS** (interactive absolute X/Y/Z inputs, Home, Center Bed, smart Motors Off, auto-detected Z-Tilt / QGL, Screws Tilt, Z-Offset Apply via `Z_OFFSET_APPLY_PROBE`/`_ENDSTOP`, Part Cooling Fan + quick presets, live `VEL / ACCEL / SCV / PA / FLOW` motion telemetry, and auto-detected Shake&amp;Tune triggers).
  - High-FPS MJPEG side camera with automatic Moonraker flip/rotation, floating transport + FPS HUD, `Fill | Fit`, `Cam | Bed` 2D gantry toggle, and fullscreen overlay (`Esc` to close).
  - Twin 270° thermal arc gauges, auto-discovered probe/MCU/host sensor chips, quick material presets, and real-time thermal sparkline.
  - Auto-scrolling HTML-capable G-code console with `↑`/`↓` command history, `server.gcode_store` history on connect, immediate `M112` interception, and temp-spam filtering.
- **Interactive 3D / 2D Bed Mesh Heightmap**:
  - Drag-to-orbit shaded 3D surface with adaptive elevation contours, toggleable probe wireframe, translucent `Z = 0` reference plane, Z-scale exaggeration, peak/valley pins, live nozzle marker, hover `(X, Y, Z)` readout, 2D numeric `Values` mode + right-click nozzle move, named profile calibration/save, and bed diagnostics (flatness rating, mean/σ, X/Y tilt, peak/valley coordinates).
- **Auto-Detected Happy Hare v3/v4 MMU** (ERCF, PicoMMU, Tradrack, BoxTurtle, etc.):
  - Automatically hidden on non-MMU printers; when detected, shows animated filament path visualizer, hardware LED sensor board, Spool Bay, Gate Map Editor (`MMU_GATE_MAP`), TTG Map Editor (`MMU_TTG_MAP` + `Reset 1:1`), Endless Spool, Cold Pull, and auto-detected Blobifier &amp; Servo Cutter controls.
- **Tuning, Files &amp; Machine**:
  - 2-column **Tuning** page with cold-extrude-guarded Filament Control, Speed (`M220`), Flow (`M221`), Velocity/Accel/SCV/PA/Retraction limits, auto-detected Stealthburner LEDs, Filament Sensors, PWM/digital Output Pins, Extra Fans, Power Devices (respecting `locked_while_printing`), and searchable Klipper Macros.
  - Searchable &amp; sortable **Files** library (`Newest | Name | Size`) with native upload and live Moonraker Print Queue.
  - **Machine** dashboard with Moonraker Warnings, live Host CPU/RAM/Temp (`notify_proc_stat_update`), auto-discovered service restarts, Reboot/Shutdown, Update Manager, and Print History with success-rate stats.
- **First-Boot Setup**: Guided connection wizard with live Moonraker &amp; MMU detection, saved to `~/.config/layerone/config.json`.

---

## System Dependencies (Linux)

- **Rust toolchain** (stable via `rustup`)
- **System libraries**:
  - **Arch Linux**:
    ```bash
    sudo pacman -S --needed base-devel pkgconf openssl fontconfig freetype2 libxkbcommon wayland dbus
    ```
  - **Fedora**:
    ```bash
    sudo dnf install gcc-c++ pkgconf-pkg-config openssl-devel fontconfig-devel freetype-devel libxkbcommon-devel wayland-devel dbus-devel
    ```
  - **Ubuntu / Debian / KDE Neon**:
    ```bash
    sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev libfreetype6-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
    ```

---

## Build, Test &amp; Install

```bash
# Run unit tests
cargo test

# Build optimized release binary (recommended for full-speed camera & 3D heightmap)
cargo build --release

# Launch LayerOne
./target/release/layerone

# Useful CLI flags
./target/release/layerone --setup                        # Open First-Boot Setup
./target/release/layerone --url http://mainsailos.local  # Temporary Moonraker URL override

# Install to ~/.local/bin + KDE Plasma 6 Application Launcher
./install.sh
```

---

## Developer Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — Module map, runtime data flow, camera pipeline, and extension guide.
- [AGENTS.md](AGENTS.md) — Development conventions and Slint 1.9 guardrails.
