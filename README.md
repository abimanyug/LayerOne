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

### Running Tests & Launch Options

```bash
# Run unit tests
cargo test

# Useful CLI flags
./target/release/layerone --setup                       # Re-open the first-time printer setup wizard
./target/release/layerone --url http://mainsailos.local # Connect to a different Moonraker URL for this session
./target/release/layerone --page calibration            # Open directly on a specific tab (cockpit, mmu, calibration, tuning, files, machine, settings)
```

---

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
