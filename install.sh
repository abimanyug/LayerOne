#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "Building LayerOne (release)..."
cargo build --release --manifest-path "$PROJECT_DIR/Cargo.toml"

mkdir -p "$HOME/.local/bin" \
         "$HOME/.local/share/applications" \
         "$HOME/.local/share/icons/hicolor/scalable/apps"

cp "$PROJECT_DIR/target/release/layerone" "$HOME/.local/bin/layerone"
chmod +x "$HOME/.local/bin/layerone"

cp "$PROJECT_DIR/assets/org.kde.layerone.svg" \
   "$HOME/.local/share/icons/hicolor/scalable/apps/org.kde.layerone.svg"

awk -v p="$HOME/.local/bin/layerone" '
  /^Exec=layerone$/ {
    gsub(/\\/, "\\\\", p); gsub(/"/, "\\\"", p)
    print "Exec=\"" p "\""
    next
  }
  { print }
' "$PROJECT_DIR/assets/org.kde.layerone.desktop" \
  > "$HOME/.local/share/applications/org.kde.layerone.desktop"

if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
fi

echo "Installed LayerOne to ~/.local/bin/layerone and KDE Application Launcher."
