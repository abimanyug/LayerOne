<p align="center">
  <img src="assets/org.kde.layerone.svg" alt="LayerOne Icon" width="96" height="96" />
</p>

<h1 align="center">LayerOne</h1>

<p align="center">
  <strong>A fast, 100% native Rust cockpit for Klipper &amp; Moonraker 3D printers — no Electron, no Chromium, no WebView.</strong><br/>
  Compiled directly to native machine code with <strong>Rust + Slint</strong> on <strong>Linux</strong>, <strong>Windows</strong>, <strong>macOS</strong>, and <strong>Android</strong> (Phone, Foldable &amp; Tablet) — instant startup, minimal RAM, and GPU-accelerated UI without keeping a browser or Electron wrapper running.
</p>

<p align="center">
  <img src="assets/screenshot-cockpit.png" alt="LayerOne Cockpit Screenshot" width="100%" />
</p>

---

## What LayerOne Provides

### Live Print Cockpit
Everything you use day-to-day, laid out in one calm, jitter-free screen:
- **Always-Visible Safety Header**: Slim top bar with multi-printer profile switcher, conditional amber `Save Config` alert when Klipper has pending config changes, and a paired **Firmware Restart (`↻`) + confirmed E-STOP (`!`)** hardware control pill.
- **Job Progress Ribbon**: Displays your model's 3D thumbnail, live `M117` printer messages, file-relative progress percentage, layer count, remaining time, blended ETA, and filament used — with one-click Pause, Resume, confirmed Cancel, mid-print **Exclude Object**, and 1-click **Reprint**.
- **Motion & Controls**: Circular XY jog dial with Z rocker and step-size selector, interactive X/Y/Z coordinate inputs, unified Home `X | Y | Z`, Center Bed, Motors Off, Z-Tilt / QGL leveling, Screws Tilt, Z-offset babystepping with active amber guard + **Debounced Vernier Z-Offset Micrometer** (live nozzle-squish visualizer), and Part Cooling Fan presets.
- **Live Print Telemetry**: Real-time velocity, acceleration, square corner velocity, pressure advance, and volumetric flow monitoring, plus quick **Shake&Tune** calibration triggers when installed.
- **Camera, Warp Wiper, Optical Loupe & Nozzle Phosphor Scope**: Smooth live MJPEG camera feed with automatic orientation, floating HUD tooltips, `Snap` PNG capture, `Fill | Fit` framing, fullscreen mode, **Live-vs-Baseline Warp Wiper** (pin a reference frame and wipe to detect lifting/warping), **2.5× pre-downscale Optical Loupe**, and a toggleable **Nozzle Phosphor Scope & Flow X-Ray** live toolpath view.
- **Thermal Cluster & Heat-Soak Radar**: Twin 270° extruder & bed gauges, quick material preheat presets (`Off`, `PLA`, `PETG`, `ASA`), **Alert-Only Heat-Soak Equilibrium Radar**, extra temperature sensor chips, and an interactive hoverable temperature sparkline.
- **G-code Console**: Color-formatted HTML-capable terminal with command history (`↑`/`↓`), tab autocomplete, search filter, temperature spam filtering, and log export.
- **Print-Time Safety**: Automatically disables homing, jogging, leveling, calibration, and service restarts while a print is active so accidental clicks can't ruin a job.

### Interactive 3D & 2D Bed Mesh & Probe Calibration Studio
Turn bed leveling and probe setup into clear, guided diagnostics:
- **Drag-to-Orbit 3D Heightmap**: Shaded surface with elevation contours, probe grid wireframe, zero-reference plane, adjustable Z-scale exaggeration, **Delta Mesh Diff** between profiles, peak/valley markers, and live nozzle tracking.
- **2D Inspection Mode**: Toggle exact numeric Z values per probe point and right-click anywhere on the bed to move the nozzle directly to that spot.
- **Bed Diagnostics**: Instant flatness rating, min/max variance, mean & standard deviation, X/Y tilt hints, and named mesh profile calibration, loading, and saving.
- **Guided Probe Calibration Studio**: Auto-detects **Eddy**, **Eddy-NG Tap**, **Beacon**, **Cartographer**, **BLTouch**, **Load Cell**, and standard probes — supporting guided drive current, Z-offset, **Eddy Auto Thermal Drift** calibration, repeatability accuracy runs, inline progress sweeps on action buttons, and auto-scrolling `LIVE PROBE OUTPUT`.
- **Leveling & Fail Recovery**: Visual **Screws Tilt** adjustments with iterative retry until level, Manual Bed Screws (`BED_SCREWS_ADJUST`), Axis Twist Compensation, Klipper Input Shaper / Shake&Tune triggers, and an interactive **Exclude Object** 2D bed map.

### Happy Hare Multi-Material (MMU)
Automatically appears when Happy Hare v3/v4 is detected (ERCF, PicoMMU, Tradrack, BoxTurtle, etc.) and stays completely hidden on single-extruder printers:
- **Visual Spool Bay**: Filament spool cards showing each gate's color, material, temperature, status, and active highlight — with one-click Load, Unload, Select, Check, and Edit.
- **Dedicated Bypass Path**: First-class external spool path card for TPU, CF/GF, or single external spools.
- **Guided 4-Step Jam Recovery**: Contextual recovery banner (`Unlock → Fix & Reset → Load → Resume Print`) plus Fix State modal when an MMU pause/lock occurs.
- **Live Filament Path & Sensors**: Animated path tracker from Gate through Bowden to Nozzle alongside real-time hardware sensor LEDs.
- **Spool & Tool Mapping**: Visual gate editor with a 16-color filament palette and material presets, interactive Tool-to-Gate (TTG) remapping, Endless Spool toggle, and auto-detected Blobifier & Servo Cutter controls.

### Tuning, Files, Pre-Flight X-Ray & Printer Management
- **Tuning & Macros**: Cold-extrude-protected filament loading, speed (`M220`) & flow (`M221`) overrides, live velocity / acceleration / minimum cruise ratio / SCV / pressure-advance / firmware retraction limits, **PID Auto-Tuning**, filament sensors, extra fans, controlled chamber thermals, output pins, Stealthburner LEDs, power devices, and searchable macros with an interactive parameter modal.
- **Files, Pre-Flight Safety & Print Queue**: Searchable and sortable G-code library (`Newest`, `Name`, `Size`), Moonraker print queue management, **Pre-Flight Safety Interlock** (checks nozzle/material/save-config mismatches + **Footprint-on-Mesh Z-Variance X-Ray** before starting), and an opt-in **Desktop Slicer Watch-Bridge** for instant pre-flight inspection of newly exported `.gcode` files.
- **Machine Health & Print Analytics**: Live host CPU, memory, and temperature monitoring, **MCU Health** & **CAN Bus Diagnostics**, Moonraker Announcements, clickable **Klipper Config Warnings** (jumps straight to the offending section), dynamic service restarts, Update Manager, and **Print History Analytics** (KPI tiles, outcome stacked bar, recent print duration bar chart, and CSV export).
- **Built-in Config File Editor**: Browse your Klipper `config/` directory tree, follow `#include` links, jump to `[section]` headers, search, edit with syntax highlighting, restore backups, and Save & Restart Klipper.

### Cross-Platform, Android & Personalization
- **100% Native Rust (Zero Electron / Zero WebView)**: Built purely in **Rust + Slint** — compiles to a single native binary on desktop and a native ARM64 shared library (`liblayerone.so`) on Android. No Electron, no bundled Chromium, no Node.js, and no browser tabs eating RAM.
- **Desktop & Mobile Native App**: Runs natively on **Linux** (KDE Plasma, GNOME, Hyprland, Sway, XFCE, X11 & Wayland), **Windows 10/11**, **macOS** (Apple Silicon & Intel), and **Android** (adaptive Phone, Foldable inner/cover screen, and Tablet layouts, Android 15+ 16 KB page-size compliant).
- **Multi-Printer Profiles**: Guided first-run setup wizard and instant profile switching from the top bar.
- **10 Built-in Color Schemes**: Switch live between **Plasma**, **Voron**, **Nord**, **Amber**, **Emerald**, **Dracula**, **Tokyo Night**, **Sunset**, **Catppuccin**, and **Slate** in both Dark and Light modes, or automatically follow your OS Dark/Light theme and accent color.
- **System Tray & Notifications**: Native desktop notifications across Linux, Windows, and macOS (plus StatusNotifierItem system tray on Linux) when prints complete, pause, error, or need MMU attention.

---

## Screenshots

### Happy Hare v4 MMU
<p align="center">
  <img src="assets/screenshot-mmu.png" alt="LayerOne Happy Hare MMU Tab" width="100%" />
</p>

### 3D Bed Mesh & Calibration
<p align="center">
  <img src="assets/screenshot-calibration.png" alt="LayerOne 3D Bed Mesh Calibration Tab" width="100%" />
</p>

### Tuning, Limits & Macros
<p align="center">
  <img src="assets/screenshot-tuning.png" alt="LayerOne Tuning and Macros Tab" width="100%" />
</p>

### G-Code Files & Print Queue
<p align="center">
  <img src="assets/screenshot-files.png" alt="LayerOne Files Tab" width="100%" />
</p>

### Machine Health, Updates & History
<p align="center">
  <img src="assets/screenshot-machine.png" alt="LayerOne Machine Health Tab" width="100%" />
</p>

### Settings & 10 Color Schemes
<p align="center">
  <img src="assets/screenshot-settings.png" alt="LayerOne Settings and Color Schemes Tab" width="100%" />
</p>

### Android (Phone &amp; Foldable)
<p align="center">
  <img src="assets/screenshot-android-cockpit.png" alt="LayerOne Android Phone Cockpit" width="31%" />
  &nbsp;
  <img src="assets/screenshot-android-calib.png" alt="LayerOne Android Phone 3D Bed Mesh" width="31%" />
  &nbsp;
  <img src="assets/screenshot-android-probe.png" alt="LayerOne Android Phone Probe Studio" width="31%" />
</p>

<p align="center">
  <img src="assets/screenshot-android-foldable.png" alt="LayerOne Android Foldable Inner Display" width="72%" />
</p>

---

## Getting Started

### Prebuilt Binaries (Linux · Windows · macOS)
Download the latest prebuilt archive for your platform from **[GitHub Releases](https://github.com/abimanyug/LayerOne/releases)**.

---

## Building from Source

> **Tip:** Always build with `--release` for smooth ~25 FPS camera streaming and responsive 3D heightmap rendering.

### Linux (Arch / EndeavourOS / Manjaro)

**Option A — Native `PKGBUILD` (recommended on Arch):**
```bash
git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne

# Build & install latest tagged release
makepkg -si

# Or build & install latest development commit from main
(cd packaging/arch/layerone-git && makepkg -si)
```

**Option B — Build directly with Cargo:**
```bash
sudo pacman -S --needed base-devel git rust pkgconf openssl fontconfig freetype2 libxkbcommon wayland dbus libxcb
git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
./target/release/layerone

# Optional: install into ~/.local/bin and your desktop application launcher
./install.sh
```

### Linux (Ubuntu / Debian / Mint / Pop!_OS)
```bash
sudo apt update
sudo apt install -y \
  build-essential git pkg-config libssl-dev \
  libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-dev libwayland-dev libdbus-1-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev

# Install Rust if not already installed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
./target/release/layerone

# Optional: install into ~/.local/bin and your desktop application launcher
./install.sh
```

### Linux (Fedora / RHEL)
```bash
sudo dnf install -y \
  gcc-c++ git pkgconf-pkg-config openssl-devel \
  fontconfig-devel freetype-devel \
  libxkbcommon-devel wayland-devel dbus-devel libxcb-devel

# Install Rust if not already installed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
./target/release/layerone

# Optional: install into ~/.local/bin and your desktop application launcher
./install.sh
```

### Linux (openSUSE Tumbleweed / Leap)
```bash
sudo zypper install -y \
  gcc-c++ git pkg-config libopenssl-devel \
  fontconfig-devel freetype2-devel \
  libxkbcommon-devel wayland-devel dbus-1-devel libxcb-devel

# Install Rust if not already installed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
./target/release/layerone

# Optional: install into ~/.local/bin and your desktop application launcher
./install.sh
```

### Windows (10 / 11)
1. Install **[Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)** (select the *Desktop development with C++* workload).
2. Install **[Git for Windows](https://git-scm.com/download/win)** and **[Rustup](https://rustup.rs/)** (MSVC toolchain).
3. In PowerShell:
```powershell
git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
.\target\release\layerone.exe
```

### macOS (Apple Silicon & Intel)
```bash
# Install Xcode Command Line Tools
xcode-select --install

# Install Rust if not already installed
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

git clone https://github.com/abimanyug/LayerOne.git
cd LayerOne
cargo build --release
./target/release/layerone
```

### Android (Phone, Foldable & Tablet — ARM64, Android 15+ 16 KB Compatible)
Requires **JDK 21**, **Android SDK** (`platforms;android-35`, `build-tools;35.0.0`, `platform-tools`), **Android NDK r30+** (`ndk;30.0.16248370`), Rust target `aarch64-linux-android`, and `cargo-apk2`:
```bash
rustup target add aarch64-linux-android
cargo install cargo-apk2

ANDROID_HOME=~/Android/Sdk \
ANDROID_NDK_ROOT=~/Android/Sdk/ndk/30.0.16248370 \
  cargo apk2 build --lib

# Install on a connected device via ADB
adb install -r --no-incremental target/debug/apk/layerone.apk
```

### Running Tests & Launch Options

```bash
# Run unit tests (36 tests)
cargo test

# Useful CLI flags (desktop)
./target/release/layerone --setup                       # Re-open the first-time printer setup wizard
./target/release/layerone --url http://mainsailos.local # Connect to a different Moonraker URL for this session
./target/release/layerone --page calibration            # Open directly on a specific tab (cockpit, mmu, calibration, tuning, files, machine, settings)
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
