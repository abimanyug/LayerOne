<p align="center">
  <img src="assets/org.kde.layerone.svg" alt="LayerOne Icon" width="96" height="96" />
</p>

<h1 align="center">LayerOne</h1>

<p align="center">
  <strong>A fast, native cross-platform desktop cockpit for Klipper &amp; Moonraker 3D printers.</strong><br/>
  Runs natively on <strong>Linux</strong> (any desktop environment), <strong>Windows</strong>, and <strong>macOS</strong> — monitor prints, inspect 3D bed meshes, manage Happy Hare MMUs, and tune your printer without keeping a browser tab open.
</p>

<p align="center">
  <img src="assets/screenshot-cockpit.png" alt="LayerOne Cockpit Screenshot" width="100%" />
</p>

---

## What LayerOne Provides

### Live Print Cockpit
Everything you use day-to-day, laid out in one calm, jitter-free screen:
- **Job Progress Bar**: Displays your model's 3D thumbnail, live printer messages, progress percentage, layer count, remaining time, ETA, and filament used — with one-click Pause, Resume, and confirmed Cancel.
- **Motion & Controls**: Circular XY jog dial with Z rocker and step-size selector, interactive X/Y/Z coordinate inputs, unified Home `X | Y | Z`, Center Bed, Motors Off, Z-Tilt / QGL leveling, Screws Tilt, Z-offset babystepping with save, and Part Cooling Fan presets.
- **Live Print Telemetry**: Real-time velocity, acceleration, square corner velocity, pressure advance, and volumetric flow monitoring, plus quick **Shake&Tune** calibration triggers when installed.
- **Camera & 2D Gantry View**: Smooth live camera feed with automatic orientation, `Fill | Fit` framing, fullscreen mode, and a toggleable 2D live nozzle position view.
- **Thermal Cluster**: Twin 270° extruder & bed gauges, quick material preheat presets (`Off`, `PLA`, `PETG`, `ASA`), extra temperature sensor chips, and a live temperature graph.
- **G-code Console**: Color-formatted terminal with command history (`↑`/`↓`), temperature spam filtering, and instant emergency stop protection.
- **Print-Time Safety**: Automatically disables homing, jogging, leveling, calibration, and service restarts while a print is active so accidental clicks can't ruin a job.

### Interactive 3D & 2D Bed Mesh
Turn bed leveling data into clear, actionable diagnostics:
- **Drag-to-Orbit 3D Heightmap**: Shaded surface with elevation contours, probe grid wireframe, zero-reference plane, adjustable Z-scale exaggeration, peak/valley markers, and live nozzle tracking.
- **2D Inspection Mode**: Toggle exact numeric Z values per probe point and right-click anywhere on the bed to move the nozzle directly to that spot.
- **Bed Diagnostics**: Instant flatness rating, min/max variance, mean & standard deviation, X/Y tilt hints, and named mesh profile calibration, loading, and saving.
- **Screws Tilt & Exclude Object**: Visual bed-screw adjustment guidance and an interactive map to cancel individual failed parts mid-print.

### Happy Hare Multi-Material (MMU)
Automatically appears when Happy Hare v3/v4 is detected (ERCF, PicoMMU, Tradrack, BoxTurtle, etc.) and stays completely hidden on single-extruder printers:
- **Visual Spool Bay**: Side-by-side filament spool cards showing each gate's color, material, temperature, status, and active highlight — with one-click Load, Select, and Edit.
- **Live Filament Path & Sensors**: Animated path tracker from Gate through Bowden to Nozzle alongside real-time hardware sensor LEDs.
- **Spool & Tool Mapping**: Visual gate editor with a 16-color filament palette and material presets, interactive Tool-to-Gate (TTG) remapping, Endless Spool toggle, and auto-detected Blobifier & Servo Cutter controls.

### Tuning, Files & Printer Management
- **Tuning & Macros**: Cold-extrude-protected filament loading, speed & flow overrides, live velocity/acceleration/SCV/pressure-advance/retraction limits, filament sensors, extra fans, output pins, LEDs, power devices, and searchable macros.
- **Files & Print Queue**: Searchable and sortable G-code library (`Newest`, `Name`, `Size`), native desktop file upload, and Moonraker print queue management.
- **Machine Health**: Live host CPU, memory, and temperature monitoring, Klipper/Moonraker/Crowsnest service restarts, software update manager, server warnings, and print history with success-rate stats.

### Desktop Integration & Personalization
- **Universal Native App**: Runs natively on **Linux** (KDE Plasma, GNOME, Hyprland, Sway, XFCE, X11 & Wayland), **Windows 10/11**, and **macOS** (Apple Silicon & Intel).
- **Multi-Printer Profiles**: Guided first-run setup wizard and instant profile switching from the top bar.
- **5 Built-in Color Schemes**: Switch live between **Plasma**, **Voron**, **Nord**, **Amber**, and **Emerald** in both Dark and Light modes, or automatically follow your OS Dark/Light theme and accent color.
- **System Tray & Notifications**: Native desktop notifications across Linux, Windows, and macOS (plus StatusNotifierItem system tray on Linux) when prints complete, pause, error, or need MMU attention.

---

## Getting Started

### Prebuilt Binaries (Linux · Windows · macOS)
Download the latest prebuilt archive for your platform from **[GitHub Releases](https://github.com/abimanyug/LayerOne/releases)**.

### Prerequisites (Building from Source)
Install the [Rust toolchain](https://rustup.rs/):

- **Linux (Arch)**:
  ```bash
  sudo pacman -S --needed base-devel pkgconf openssl fontconfig freetype2 libxkbcommon wayland dbus
  ```
- **Linux (Fedora)**:
  ```bash
  sudo dnf install gcc-c++ pkgconf-pkg-config openssl-devel fontconfig-devel freetype-devel libxkbcommon-devel wayland-devel dbus-devel
  ```
- **Linux (Ubuntu / Debian)**:
  ```bash
  sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev libfreetype6-dev libxkbcommon-dev libwayland-dev libdbus-1-dev
  ```
- **Windows**: Install [Rustup](https://rustup.rs/) with the MSVC C++ Build Tools (no extra system libraries needed).
- **macOS**: Install Xcode Command Line Tools (`xcode-select --install`) and [Rustup](https://rustup.rs/).

### Build & Install

#### Arch Linux (`PKGBUILD`)

```bash
# Stable tagged release (from GitHub Releases)
makepkg -si

# Or latest development snapshot from main
(cd packaging/arch/layerone-git && makepkg -si)
```

#### Any Linux / Windows / macOS

```bash
# Build the optimized release binary
cargo build --release

# Run directly (Linux / macOS)
./target/release/layerone

# Run directly (Windows)
.\target\release\layerone.exe

# Linux: optional install to ~/.local/bin and desktop application launcher
./install.sh
```

### Useful Launch Options

```bash
./target/release/layerone --setup                       # Re-open the first-time printer setup wizard
./target/release/layerone --url http://mainsailos.local # Connect to a different Moonraker URL for this session
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
