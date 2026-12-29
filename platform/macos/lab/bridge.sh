#!/bin/bash
# Synthetic only. Stream to the signed private host, never a real device.
set -euo pipefail
cd "$(dirname "$0")/../../.."
seconds=${1:-30}
[[ "$seconds" =~ ^[0-9]+$ ]] || exit 2
export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --release --locked --manifest-path apps/desktop/Cargo.toml --features visual-test
platform/macos/driver/build.sh --test
apps/desktop/target/release/micmesh-desktop --render-test-stream "$seconds" | \
    target/macos/host target/macos/MicMesh.driver/Contents/MacOS/MicMesh --fixture "$seconds"
