#!/usr/bin/env bash
# Install Focus Anchor CLI symlink and GNOME desktop launcher
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
chmod +x "$APP_DIR/focus-anchor" "$APP_DIR/scripts/setup-shortcut.sh"

mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
ln -sf "$APP_DIR/focus-anchor" "$HOME/.local/bin/focus-anchor"

cat > "$HOME/.local/share/applications/focus-anchor.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Focus Anchor
Comment=Single-task HUD, context stack, and X11 detour guard
Exec=$HOME/.local/bin/focus-anchor
Icon=preferences-system-time
Terminal=false
Categories=Utility;Office;
StartupNotify=false
StartupWMClass=focus-anchor
EOF

update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
echo "Installed: $HOME/.local/bin/focus-anchor"
echo "Run: focus-anchor &"
echo "Optional GNOME shortcut (Super+Shift+T): $APP_DIR/scripts/setup-shortcut.sh"
