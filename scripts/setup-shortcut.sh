#!/usr/bin/env bash
# Bind Super+Shift+T in GNOME to `focus-anchor --capture`
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_PATH="${HOME}/.local/bin/focus-anchor"
if [[ ! -x "$BIN_PATH" ]]; then
  BIN_PATH="${SCRIPT_DIR}/focus-anchor"
fi

SCHEMA="org.gnome.settings-daemon.plugins.media-keys"
SLOT="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/focus-anchor-capture/"

CURRENT=$(gsettings get "$SCHEMA" custom-keybindings)
if [[ "$CURRENT" != *"$SLOT"* ]]; then
  if [[ "$CURRENT" == "@as []" || "$CURRENT" == "[]" ]]; then
    NEW_LIST="['$SLOT']"
  else
    NEW_LIST="${CURRENT%]*}, '$SLOT']"
  fi
  gsettings set "$SCHEMA" custom-keybindings "$NEW_LIST"
fi

gsettings set "${SCHEMA}.custom-keybinding:${SLOT}" name "Focus Anchor Quick Capture"
gsettings set "${SCHEMA}.custom-keybinding:${SLOT}" command "$BIN_PATH --capture"
gsettings set "${SCHEMA}.custom-keybinding:${SLOT}" binding "<Super><Shift>t"

echo "Shortcut terpasang: Super+Shift+T -> $BIN_PATH --capture"
