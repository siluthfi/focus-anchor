#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
(cd "$root/dist" && sha256sum --check --status SHA256SUMS)
tar -xzf "$root/dist/focus-anchor-linux-x86_64.tar.gz" -C "$work"
package="$work/focus-anchor"
[[ -x "$package/bin/focus-anchor" ]]
[[ -z "$(find "$package" -name '*.py' -print -quit)" ]]
FOCUS_ANCHOR_PREFIX="$work/prefix with spaces" "$package/install.sh"
installed="$work/prefix with spaces/bin/focus-anchor"
[[ -L "$installed" && -L "$work/prefix with spaces/bin/achor" ]]
"$installed" --version | grep -q 'Rust'
FOCUS_ANCHOR_DB="$work/test.db" "$installed" --status | grep -q 'No active task'
FOCUS_ANCHOR_DB="$work/test.db" "$installed" --export all > "$work/report.md"
[[ -s "$work/report.md" ]]
grep -q 'Exec="' "$work/prefix with spaces/share/applications/focus-anchor.desktop"
# A second install must safely replace the executable and preserve unrelated files.
printf 'preserve\n' > "$work/prefix with spaces/lib/focus-anchor/user-file"
FOCUS_ANCHOR_PREFIX="$work/prefix with spaces" "$package/install.sh" --with-rust-pet
[[ -f "$work/prefix with spaces/lib/focus-anchor/user-file" ]]
printf 'Release install checks passed.\n'
