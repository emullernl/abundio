#!/usr/bin/env bash
# The Tauri CLI as the release workflow runs it (tauri-action's `tauriScript`).
#
# After a macOS `build`, it checks that the app is ad-hoc signed (ADR-0082),
# both the bundle and the copy inside the updater archive. tauri-action only
# uploads to the release once this command returns, so a failed check means
# nothing unsigned reaches the draft. Every other command and platform passes
# straight through to `pnpm tauri`.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"

pnpm tauri "$@"

[[ "${1:-}" == "build" && "$(uname)" == "Darwin" ]] || exit 0

target=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
	if [[ "${args[$i]}" == "--target" ]]; then target="${args[$((i + 1))]:-}"; fi
done
bundle="$root/src-tauri/target/${target:+$target/}release/bundle/macos"

# Fails unless the whole app verifies and every architecture of its
# executable carries an ad-hoc signature.
verify() {
	local app="$1" exe archs info
	codesign --verify --deep --strict --verbose=2 "$app"
	exe="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")"
	archs="$(lipo -archs "$app/Contents/MacOS/$exe")"
	for arch in $archs; do
		info="$(codesign --display --verbose=2 --arch "$arch" "$app" 2>&1)"
		echo "$info"
		grep -qx 'Signature=adhoc' <<<"$info" || {
			echo "$app: the $arch slice is not ad-hoc signed" >&2
			exit 1
		}
	done
}

apps=("$bundle"/*.app)
[[ -d "${apps[0]}" ]] || { echo "no .app in $bundle" >&2; exit 1; }
verify "${apps[0]}"

# The updater installs the app from this archive, not from the bundle above.
shopt -s nullglob
for archive in "$bundle"/*.app.tar.gz; do
	unpacked="$(mktemp -d "${TMPDIR:-/tmp}/abundio-sign.XXXXXX")"
	tar -xzf "$archive" -C "$unpacked"
	verify "$unpacked"/*.app
	rm -rf "$unpacked"
done
