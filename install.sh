#!/usr/bin/env bash
set -euo pipefail
APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# --with-rust-pet remains accepted for compatibility; the whole application is Rust now.
[[ "${1:-}" == '' || "${1:-}" == --with-rust-pet ]] || { echo 'Usage: install.sh [--with-rust-pet]' >&2; exit 1; }
binary="$APP_DIR/bin/focus-anchor"
if [[ ! -x "$binary" ]]; then
  "${CARGO:-cargo}" build --locked --manifest-path "$APP_DIR/Cargo.toml" --release -j 1
  binary="$APP_DIR/target/release/focus-anchor"
fi
prefix="${FOCUS_ANCHOR_PREFIX:-$HOME/.local}"
mkdir -p "$prefix"
prefix="$(cd "$prefix" && pwd)"
mkdir -p "$prefix/bin" "$prefix/lib/focus-anchor" "$prefix/share/applications"
install -m 755 "$binary" "$prefix/lib/focus-anchor/focus-anchor.new"
mv "$prefix/lib/focus-anchor/focus-anchor.new" "$prefix/lib/focus-anchor/focus-anchor"
for command in focus-anchor achor; do ln -sfn "$prefix/lib/focus-anchor/focus-anchor" "$prefix/bin/$command"; done
command_path="$prefix/bin/focus-anchor"
command_path="${command_path//\\/\\\\}"
command_path="${command_path//\"/\\\"}"
command_path="${command_path//\$/\\\$}"
command_path="${command_path//\`/\\\`}"
command_path="${command_path//%/%%}"
for name in focus-anchor achor; do
  cat > "$prefix/share/applications/$name.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$name
Comment=Focus Anchor task manager and imported pet companion
Exec="$command_path"
Icon=preferences-system-time
Terminal=false
Categories=Utility;Office;
StartupNotify=false
DESKTOP
done
printf 'Installed Focus Anchor and achor in %s/bin\n' "$prefix"
