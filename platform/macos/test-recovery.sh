#!/bin/bash
# Operates on a private copy of the built app and driver. No sudo, HAL or I/O.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="$PWD/target/macos"
[[ $EUID != 0 ]] || exit 2
base="$(mktemp -d "$out/fake.XXXXXXXX")"
cleanup() {
    if [[ "$(dirname "$base")" == "$out" && "$(basename "$base")" == fake.* && ! -L "$base" ]]; then
        rm -r "$base"
    fi
}
trap cleanup EXIT
tool="$base/test-recovery"
xcrun clang -O2 -Wall -Werror -fobjc-arc -DMM_RECOVERY_TEST -framework Foundation -framework Security \
    platform/macos/native/Recovery.m -o "$tool"
hal="$base/Library/Audio/Plug-Ins/HAL"
app="$base/Applications/MicMesh.app"
driver="$hal/MicMesh.driver"
mkdir -p "$base/Applications" "$hal" "$base/Library/Application Support"
printf 'unrelated\n' >"$hal/Other.driver"
ditto "$out/MicMesh.app" "$app"
ditto "$out/MicMesh.driver" "$driver"
version() { plutil -extract CFBundleVersion raw "$1/Contents/Info.plist"; }
before="$(version "$app")"
old="$("$tool" "$base" snapshot)"
plutil -replace CFBundleVersion -string 9001 "$app/Contents/Info.plist"
codesign --force --sign - "$app"
if MM_TEST_INTERRUPTION=1 "$tool" "$base" restore "$old" 2>/dev/null; then exit 1; fi
[[ "$(version "$app")" == 9001 && -d "$driver" ]]
new="$("$tool" "$base" restore "$old")"
[[ "$(version "$app")" == "$before" ]]
"$tool" "$base" restore "$new" >/dev/null
[[ "$(version "$app")" == 9001 ]]
saved="$("$tool" "$base" uninstall)"
[[ ! -e "$app" && ! -e "$driver" && "$(cat "$hal/Other.driver")" == unrelated ]]
"$tool" "$base" restore "$saved" >/dev/null
codesign --verify --strict "$app"
codesign --verify --strict "$driver"
mv "$driver" "$base/backup"
ln -s "$base/backup" "$driver"
if "$tool" "$base" uninstall 2>/dev/null; then exit 1; fi
[[ -L "$driver" && -d "$app" && -d "$base/backup" ]]
if "$tool" "$base" restore ../ 2>/dev/null; then exit 1; fi
echo "PASS: isolated recovery / upgrade / interrupted swap / rollback / uninstall / symlink refusal"
