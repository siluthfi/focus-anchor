#!/usr/bin/env bash
# Download a published bundle; never install Rust or invoke sudo.
set -euo pipefail
option="${1:-}"
[[ "$option" == '' || "$option" == --with-rust-pet ]] || { echo 'Usage: install-release.sh [--with-rust-pet]' >&2; exit 1; }
[[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]] || { echo 'Prebuilt releases support Linux x86_64.' >&2; exit 1; }
repo="${FOCUS_ANCHOR_REPO:-siluthfi/focus-anchor}"
version="${FOCUS_ANCHOR_VERSION:-latest}"
[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || { echo 'Invalid repository.' >&2; exit 1; }
[[ "$version" == latest || "$version" =~ ^v[0-9][A-Za-z0-9._-]*$ ]] || { echo 'Invalid version.' >&2; exit 1; }
base="https://github.com/$repo/releases/latest/download"
[[ "$version" == latest ]] || base="https://github.com/$repo/releases/download/$version"
work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT
asset=focus-anchor-linux-x86_64.tar.gz
for file in "$asset" SHA256SUMS; do
  curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 "$base/$file" -o "$work_dir/$file"
done
checksum="$(awk -v name="$asset" '$2 == name { print $1 }' "$work_dir/SHA256SUMS")"
[[ "$checksum" =~ ^[a-f0-9]{64}$ ]] || { echo 'Missing release checksum.' >&2; exit 1; }
(cd "$work_dir" && printf '%s  %s\n' "$checksum" "$asset" | sha256sum --check --status) || { echo 'Release checksum mismatch.' >&2; exit 1; }
# Immutable release directories preserve running instances and permit rollback.
release_root="${FOCUS_ANCHOR_INSTALL_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/focus-anchor/releases}"
install_dir="$release_root/$checksum"
if [[ ! -d "$install_dir" ]]; then
  mkdir -p "$release_root"
  stage_dir="$(mktemp -d "$release_root/.install-XXXXXX")"
  trap 'rm -rf "$work_dir" "${stage_dir:-}"' EXIT
  tar -xzf "$work_dir/$asset" -C "$stage_dir" --strip-components=1
  [[ -x "$stage_dir/install.sh" ]] || { echo 'Release installer is missing.' >&2; exit 1; }
  mv "$stage_dir" "$install_dir"
fi
if [[ -n "$option" ]]; then "$install_dir/install.sh" "$option"; else "$install_dir/install.sh"; fi
