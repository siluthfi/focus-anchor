#!/usr/bin/env bash
set -euo pipefail
APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
archive_name=focus-anchor-linux-x86_64.tar.gz
binary_path="$APP_DIR/target/release/focus-anchor"
[[ -x "$binary_path" ]] || { echo 'Build Focus Anchor in release mode first.' >&2; exit 1; }
[[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]] || { echo 'This package targets Linux x86_64.' >&2; exit 1; }
stage_dir="$(mktemp -d)"
trap 'rm -rf "$stage_dir"' EXIT
mkdir -p "$stage_dir/focus-anchor" "$APP_DIR/dist"
# Only committed source enters the release; never include local state or credentials.
git -C "$APP_DIR" archive HEAD | tar -xf - -C "$stage_dir/focus-anchor"
mkdir -p "$stage_dir/focus-anchor/bin"
install -m 755 "$binary_path" "$stage_dir/focus-anchor/bin/focus-anchor"
tar -czf "$APP_DIR/dist/$archive_name" -C "$stage_dir" focus-anchor
install -m 755 "$APP_DIR/scripts/install-release.sh" "$APP_DIR/dist/install-release.sh"
(cd "$APP_DIR/dist" && sha256sum "$archive_name" install-release.sh > SHA256SUMS)
printf 'Package: %s/dist/%s\n' "$APP_DIR" "$archive_name"
