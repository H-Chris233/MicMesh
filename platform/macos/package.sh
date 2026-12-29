#!/bin/bash
# Called with a private scratch directory by build.sh. The test package
# lives only in this directory. Never install either kind during a build.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="$PWD/target/macos"
tmp="${1:?Run platform/macos/build.sh --check-package}"
mode="${2:?Missing mode}"
[[ "$(dirname "$tmp")" == "$out" && "$(basename "$tmp")" == .build.* && ! -L "$tmp" ]] ||
    { echo "Expected private build staging directory" >&2; exit 2; }
app="$tmp/MicMesh.app"
driver="$out/MicMesh.driver"
version="$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")"
build="$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")"
[[ "$version" == "$(plutil -extract CFBundleShortVersionString raw "$driver/Contents/Info.plist")" ]]
[[ "$build" == "$(plutil -extract CFBundleVersion raw "$driver/Contents/Info.plist")" ]]
sign=()
case "$mode" in
    --distribution)
        : "${MICMESH_INSTALL_IDENTITY:?Missing Developer ID Installer}"
        : "${MICMESH_TEAM_ID:?Missing application team}"
        [[ "$MICMESH_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] || exit 2
        for bundle in "$app" "$driver"; do
            codesign --verify --strict --test-requirement="anchor apple generic and certificate leaf[subject.OU] = \"$MICMESH_TEAM_ID\"" "$bundle"
        done
        sign=(--sign "$MICMESH_INSTALL_IDENTITY" --timestamp)
        ;;
    --check-package) ;;
    *) exit 2 ;;
esac
payload="$tmp/payload"
apps=Applications
hal=Library/Audio/Plug-Ins/HAL
mkdir -p "$payload/$apps" "$payload/$hal"
ditto --noextattr "$app" "$payload/$apps/MicMesh.app"
ditto --noextattr "$driver" "$payload/$hal/MicMesh.driver"
components="$tmp/components.plist"
pkgbuild --analyze --root "$payload" "$components"
# Explicit non-relocatable locations prevent Installer from upgrading a
# second copy under a developer's source checkout.
i=0
while path="$(/usr/libexec/PlistBuddy -c "Print :$i:RootRelativeBundlePath" "$components" 2>/dev/null)"; do
    [[ "$path" == "$apps/MicMesh.app" || "$path" == "$hal/MicMesh.driver" ]] ||
        { echo "Unexpected package component $path" >&2; exit 1; }
    # macOS 27 leaves non-relocatable out, older SDKs may emit true.
    for pair in BundleIsRelocatable=false BundleHasStrictIdentifier=true; do
        key=${pair%=*}
        value=${pair#*=}
        /usr/libexec/PlistBuddy -c "Set :$i:$key $value" "$components" 2>/dev/null ||
            /usr/libexec/PlistBuddy -c "Add :$i:$key bool $value" "$components"
    done
    /usr/libexec/PlistBuddy -c "Set :$i:BundleIsVersionChecked true" "$components"
    /usr/libexec/PlistBuddy -c "Set :$i:BundleOverwriteAction upgrade" "$components"
    i=$((i+1))
done
[[ $i == 2 ]] || { echo "Missing app or driver bundle metadata" >&2; exit 1; }
pkg="$tmp/MicMesh.pkg"
pkgbuild --identifier org.micmesh.desktop.pkg --version "$version.$build" --install-location / \
    --root "$payload" --ownership recommended --component-plist "$components" \
    "${sign[@]+"${sign[@]}"}" "$pkg"
pkgutil --expand-full "$pkg" "$tmp/expanded"
unpacked="$tmp/expanded/Payload"
for name in "$apps/MicMesh.app" "$hal/MicMesh.driver"; do
    codesign --verify --strict "$unpacked/$name"
    diff -qr "$payload/$name" "$unpacked/$name"
done
[[ ! -d "$tmp/expanded/Scripts" ]]
if [[ "$mode" == --distribution ]]; then
    pkgutil --check-signature "$pkg"
    destination="$out/MicMesh-$version-$build-$(uname -m).pkg"
    [[ ! -e "$destination" ]] || { echo "Existing package $destination" >&2; exit 1; }
    mv "$pkg" "$destination"
    printf 'Local signed package %s. Not submitted for notarization.\n' "$destination"
else
    echo "PASS: local package expanded, both payloads identical, no installer scripts"
fi
