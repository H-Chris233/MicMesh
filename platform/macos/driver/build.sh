#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out="../../../target/macos"
bundle="$out/MicMesh.driver"
mkdir -p "$bundle/Contents/MacOS"
cp Info.plist "$bundle/Contents/Info.plist"
flags=(-std=gnu11 -Wall -Werror -O2 -fvisibility=hidden -mmacosx-version-min=13.0)
if [[ -n "${MICMESH_TEAM_ID:-}" ]]; then
  [[ "$MICMESH_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] || { echo "Invalid signing team" >&2; exit 1; }
  flags+=("-DMM_TEAM=\"$MICMESH_TEAM_ID\"")
fi
xcrun clang "${flags[@]}" -bundle Plugin.c -o "$bundle/Contents/MacOS/MicMesh" \
    -framework CoreAudio -framework CoreFoundation -framework Security
plutil -lint "$bundle/Contents/Info.plist"
identity=${MICMESH_SIGN_IDENTITY:--}
options=()
if [[ "$identity" != "-" ]]; then
  : "${MICMESH_TEAM_ID:?A release build needs a signing team}"
  options=(--options runtime --timestamp)
fi
codesign --force --sign "$identity" ${options[@]+"${options[@]}"} "$bundle"
codesign --verify --strict "$bundle"
if [[ ${1:-} = --test ]]; then
  xcrun clang "${flags[@]}" test_host.c -o "$out/host" -framework CoreFoundation -framework CoreAudio -framework AudioToolbox
  codesign --force --sign "$identity" --identifier org.micmesh.desktop "$out/host"
  "$out/host" "$bundle/Contents/MacOS/MicMesh"
fi
