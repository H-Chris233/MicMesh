#!/bin/bash
# Only --exercise-virtual-only starts IO. Quit MicMesh and all real clients first.
set -euo pipefail
cd "$(dirname "$0")/../../.."
out="$PWD/target/lab"
app="$out/VirtualCheck.app"
exe="$app/Contents/MacOS/VirtualCheck"
if [[ ${1:-} == --build ]]; then
    mkdir -p "$app/Contents/MacOS"
    cp platform/macos/native/Info.plist "$app/Contents/Info.plist"
    plutil -replace CFBundleExecutable -string VirtualCheck "$app/Contents/Info.plist"
    plutil -replace CFBundleName -string "MicMesh Lab" "$app/Contents/Info.plist"
    plutil -replace CFBundleDisplayName -string "MicMesh Lab" "$app/Contents/Info.plist"
    plutil -replace NSMicrophoneUsageDescription -string 'Read synthetic markers from the MicMesh virtual input on an isolated test Mac.' "$app/Contents/Info.plist"
    plutil -remove CFBundleIconFile "$app/Contents/Info.plist"
    xcrun clang -Wall -Werror -fobjc-arc -O2 -mmacosx-version-min=13.0 \
        -framework Foundation -framework AVFoundation -framework AudioToolbox -framework CoreAudio \
        platform/macos/lab/VirtualCheck.m -o "$exe"
    codesign --force --sign "${MICMESH_SIGN_IDENTITY:--}" --entitlements platform/macos/native/Entitlements.plist "$app"
    codesign --verify --strict "$app"
    "$exe" self-test
    exit 0
fi
if [[ ${1:-} == --preflight ]]; then exec "$exe" preflight; fi
if [[ ${1:-} == --request-virtual-permission ]]; then
    "$exe" preflight
    export MICMESH_ISOLATED_LAB=virtual-only
    exec "$exe" authorize
fi
[[ ${1:-} == --exercise-virtual-only ]] || { echo "Expected --build, --preflight, --request-virtual-permission or --exercise-virtual-only" >&2; exit 2; }
if pgrep -x MicMesh >/dev/null; then echo "Quit the normal MicMesh app first." >&2; exit 2; fi
"$exe" preflight
export MICMESH_ISOLATED_LAB=virtual-only
"$exe" read-a & a=$!
sleep 1
"$exe" write & writer=$!
sleep 1
"$exe" read-b & b=$!
failed=0
for pid in "$writer" "$a" "$b"; do wait "$pid" || failed=1; done
"$exe" preflight
exit "$failed"
