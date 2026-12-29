#!/bin/bash
# Build locally. No installation, audio server restart, notarization or upload.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="$PWD/target/macos"
native="$PWD/platform/macos/native"
mkdir -p "$out"
voice=no
package=none
features=()
for arg in "$@"; do
    case "$arg" in
        --voice) voice=yes; features=(--features voice) ;;
        --check-package|--distribution)
            [[ "$package" == none ]] || { echo "Choose one package mode" >&2; exit 2; }
            package="$arg" ;;
        *) echo "Usage: $0 [--voice] [--check-package|--distribution]" >&2; exit 2 ;;
    esac
done
export MACOSX_DEPLOYMENT_TARGET=13.0
identity=-
sign=()
if [[ "$package" == --distribution ]]; then
    : "${MICMESH_SIGN_IDENTITY:?Set a Developer ID Application identity}"
    : "${MICMESH_INSTALL_IDENTITY:?Set a Developer ID Installer identity}"
    : "${MICMESH_TEAM_ID:?Set the signing team ID}"
    [[ "$MICMESH_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] &&
        [[ "$MICMESH_SIGN_IDENTITY" == "Developer ID Application: "*" ($MICMESH_TEAM_ID)" ]] &&
        [[ "$MICMESH_INSTALL_IDENTITY" == "Developer ID Installer: "*" ($MICMESH_TEAM_ID)" ]] ||
        { echo "Use matching Developer ID identities for both components" >&2; exit 2; }
    identity="$MICMESH_SIGN_IDENTITY"
    sign=(--timestamp --options runtime)
else
    unset MICMESH_TEAM_ID MICMESH_SIGN_IDENTITY MICMESH_INSTALL_IDENTITY
fi
if [[ "$voice" == yes ]]; then
    asset="3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx"
    model="$PWD/target/assets/$asset"
    [[ -f "$model" && "$(shasum -a 256 "$model" | cut -d' ' -f1)" == e6af4d4c444f3dab01d991bb9b7d5af98eb979e329f6c8880a19d5553561ed25 ]] ||
        { echo "Missing or invalid CAM++ model. See tools/quality/README.md" >&2; exit 2; }
    if [[ -f "$PWD/target/assets/sherpa-onnx-v2.0.4-osx-$(uname -m)-static-lib.tar.bz2" ]]; then
        export SHERPA_ONNX_ARCHIVE_DIR="$PWD/target/assets"
    fi
fi
scratch="$(mktemp -d "$out/.build.XXXXXXXX")"
cleanup() {
    if [[ "$(dirname "$scratch")" == "$out" && "$(basename "$scratch")" == .build.* && ! -L "$scratch" ]]; then
        rm -r "$scratch"
    fi
}
trap cleanup EXIT
cargo build --manifest-path apps/desktop/Cargo.toml --release --locked ${features[@]+"${features[@]}"}
platform/macos/driver/build.sh --test
mkdir "$scratch/MicMesh.iconset"
xcrun clang -Wall -Werror -fobjc-arc -framework AppKit "$native/Icon.m" -o "$scratch/icon"
"$scratch/icon" "$scratch/MicMesh.iconset"
iconutil --convert icns "$scratch/MicMesh.iconset"
app="$scratch/MicMesh.app"
demo="$scratch/MicMesh Demo.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 apps/desktop/target/release/micmesh-desktop "$app/Contents/MacOS/MicMesh"
cp "$native/Info.plist" "$app/Contents/"
cp "$scratch/MicMesh.icns" LICENSE "$app/Contents/Resources/"
if [[ -f THIRD_PARTY.md ]]; then cp THIRD_PARTY.md "$app/Contents/Resources/"; fi
notices=(tools/notices/collect.py "$scratch/Notices.txt")
if [[ "$voice" == yes ]]; then notices+=(--voice); fi
python3 "${notices[@]}"
cp "$scratch/Notices.txt" "$app/Contents/Resources/"
cp "$scratch/Notices.txt" "$out/Notices.txt"
ditto "$app" "$demo"
info="$demo/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string org.micmesh.desktop.demo "$info"
plutil -replace CFBundleName -string "MicMesh Demo" "$info"
plutil -replace CFBundleDisplayName -string "MicMesh Demo" "$info"
plutil -insert MicMeshSimulationOnly -bool true "$info"
plutil -remove NSMicrophoneUsageDescription "$info"
if [[ "$voice" == yes ]]; then cp "$model" "$app/Contents/Resources/"; fi
recovery="$app/Contents/Helpers/micmesh-recover"
mkdir -p "$(dirname "$recovery")"
recovery_flags=()
if [[ "$package" == --distribution ]]; then
    recovery_flags+=("-DMM_TEAM=\"$MICMESH_TEAM_ID\"")
fi
xcrun clang -Wall -Werror -O2 -fobjc-arc -framework Foundation -framework Security \
    ${recovery_flags[@]+"${recovery_flags[@]}"} "$native/Recovery.m" -o "$recovery"
codesign --force --sign "$identity" --identifier org.micmesh.recovery ${sign[@]+"${sign[@]}"} "$recovery"
codesign --verify --strict "$recovery"
plutil -lint "$native/Info.plist" "$native/Entitlements.plist" "$info"
codesign --force --sign "$identity" ${sign[@]+"${sign[@]}"} --entitlements "$native/Entitlements.plist" "$app"
codesign --force --sign - "$demo"
for item in "$app" "$demo"; do
    codesign --verify --strict --verbose "$item"
    binary="$item/Contents/MacOS/MicMesh"
    otool -L "$binary" >"$scratch/deps"
    if tail -n +2 "$scratch/deps" | grep -Ev '^[[:space:]]+(/usr/lib/|/System/Library/)' ; then
        echo "Unexpected non-system dynamic dependency" >&2; exit 1
    fi
    "$binary" --build-info
done
"$demo/Contents/MacOS/MicMesh" --build-info | grep -q 'simulation_only=true · voice=false'
"$app/Contents/MacOS/MicMesh" --build-info | grep -q 'simulation_only=false'
if [[ "$package" != none ]]; then
    platform/macos/package.sh "$scratch" "$package"
fi
# Replace only prior generated products, after validating the new ones.
for name in "MicMesh.app" "MicMesh Demo.app"; do
    if [[ -e "$out/$name" || -L "$out/$name" ]]; then
        if ps -ax -o comm= | grep -Fxq "$out/$name/Contents/MacOS/MicMesh"; then
            printf 'Kept running bundle %s untouched. Quit it before rebuilding.\n' "$name" >&2
            continue
        fi
        [[ ! -L "$out/$name" ]] && [[ "$(plutil -extract CFBundleIdentifier raw "$out/$name/Contents/Info.plist")" == "$(plutil -extract CFBundleIdentifier raw "$scratch/$name/Contents/Info.plist")" ]] ||
            { echo "Unrelated build output at $out/$name" >&2; exit 1; }
        mv "$out/$name" "$scratch/old-$name"
    fi
    mv "$scratch/$name" "$out/$name"
done
printf "Built in %s\n" "$out"
