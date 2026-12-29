# macOS developer guide

MicMesh is a menu bar app with a GPUI professional window. The local build uses runtime Metal shaders. The deployment target is macOS 13. Both the engine and CLI stay independent of these frameworks. [Validation status](../../docs/validation.md) · [Driver](driver/README.md) · [Privacy and controls](../../README.md#desktop-behavior)

## Local build without installation

On a Mac with Metal, stable Rust, Xcode command-line tools and Python 3, run these commands from the repository root.

```sh
platform/macos/build.sh --check-package
platform/macos/test-recovery.sh
open "target/macos/MicMesh Demo.app"
```

| Output under `target/macos` | Behavior |
| --- | --- |
| `MicMesh Demo.app` | Forces a synthetic four-input session. No hardware capture, headphones, personal preferences, login registration, enrollment or Keychain access. |
| `MicMesh.app` | Regular menu bar app. Initially disabled. Requires a compatible virtual input for system output. |
| `MicMesh.driver` | Local development bundle. Keep this ad-hoc copy outside the system HAL directory. |
| `Notices.txt` | Local Cargo inventory and license notices. |

The default app has no speaker model. For a local build with speaker matching, follow the [optional dependency instructions](../../tools/quality/README.md). The `--check-package` option builds a temporary component package, expands it, verifies signatures and contents, and discards the temporary package. It does not start the audio server or install files. Test recovery uses disposable copies of the app and driver under `target/macos`.

The standalone desktop workspace has its own lockfile. The following development checks need no live devices.

```sh
export MACOSX_DEPLOYMENT_TARGET=13.0
cargo test --manifest-path apps/desktop/Cargo.toml --locked --features visual-test
cargo run --manifest-path apps/desktop/Cargo.toml --locked --features visual-test -- --ui-smoke
cargo run --manifest-path apps/desktop/Cargo.toml --locked --features visual-test -- --snapshot target/console.png
platform/macos/driver/build.sh --test
platform/macos/lab/bridge.sh 30
```

`--ui-smoke` invokes a detached AppKit menu, creates hidden GPUI windows, exercises duplicate opening and explicit quit, and checks that the synthetic program advances while the window is closed. It needs a working macOS graphics session. `--snapshot` requires a new PNG path, optionally followed by `--voice-panel`.

The [bridge script](lab/bridge.sh) pipes a four-input simulated session through the real Rust output resampler and native output callback into the signed private host. The test uses an in-memory feed. It never creates an AudioUnit or discovers a physical device. It toggles the simulated monitor and window state, overlaps two reader IDs, checks every output sample, and explicitly mutes 25 of every 1,000 ticks. Run with `3600` for a wall-clock hour. A scheduling delay here is measured up to the local pipe write. This test cannot quantify actual HAL latency or establish whether macOS coalesces reads across applications.

For an independent comparison of the scheduler's wake-up error, run the following on an idle and on a loaded Mac. The optional argument is the duration in seconds. This benchmark never opens an audio device.

```sh
mkdir -p target/lab
xcrun clang -fobjc-arc -O2 -framework Foundation platform/macos/native/Pacing.m \
    platform/macos/lab/PacingTest.m -o target/lab/PacingTest
target/lab/PacingTest 120
```

## Normal app

Open `MicMesh.app` before choosing MicMesh in a client. The menu includes enablement, global mute, optional login startup, the professional console and quit. The first explicit enablement requests microphone permission. If denied, review **System Settings → Privacy & Security → Microphone**. The app never changes the default audio input or output.

- **按需** releases devices when the last reader stops. An explicit monitor or enrollment also creates a local capture request.
- **持续预热** requires confirmation in the console and keeps eligible devices open. Stop it from the menu. A new reader generation starts with empty history.
- **单麦择优** still samples candidates. **排除设备** stops sampling that device. Bluetooth can change headset playback quality, and Continuity can wake a nearby phone.
- **全局静音** affects MicMesh's own stream. It cannot retract audio already delivered to another application or mute a separate recorder.
- Closing the window stops solo monitoring. Screen lock suspends prewarming and new device starts. Existing calls may continue on already-open devices. These decisions use console session state and advisory notifications. Validate on each supported OS with a second user and sleep/wake.
- `--doctor` prints the virtual protocol state, authorization code, availability of a confirmed headphone route and input transport classes. It does not start streams or print device names. `--build-info` reports the build and simulation flags.

Preferences are written by atomic replacement with mode 0600 at `~/Library/Application Support/MicMesh/settings-v1.json`. They include device identifiers and choices. Unknown schema versions and corrupt settings are preserved, and startup defaults to disabled on a read error. Unknown input types require opt-in.

Voice enrollment is optional and takes six seconds in memory. Both halves must meet an initial similarity threshold. The normalized model-tagged vector is stored in a non-synchronizing local Keychain item with service `org.micmesh.desktop.voice` and account `speaker-template-v1`. The desktop saves no raw enrollment audio. Use **删除声纹 → 确认删除并静音** to delete the template. Turning off matching unloads inference without deleting enrollment. The strict gate can accept replay and overlapping talkers. It can also suppress short phrases.

![Voice settings in the synthetic GPUI console](../../docs/media/voice.png)

## Signed lab build

Use a dedicated Mac and a verified Apple signing team. The local ad-hoc identity check only proves the bundle identifier. The distribution path also checks the team. Configure `MICMESH_TEAM_ID`, `MICMESH_SIGN_IDENTITY` (a full Developer ID Application identity) and `MICMESH_INSTALL_IDENTITY` (a Developer ID Installer identity for the same team) in the build environment. Never store credentials in the repository.

```sh
platform/macos/build.sh --distribution
```

This path requests timestamped signatures and produces a local signed component package. Verify both components and run `pkgutil --check-signature` on the package. Apple notarization and stapling require a separate authorized submission. No build command here publishes a release. Before distribution, verify license obligations, notarization, Gatekeeper acceptance, and clean installation and removal on the exact target system. Keep the previous signed package and its corresponding source.

The package targets `/Applications/MicMesh.app` and `/Library/Audio/Plug-Ins/HAL/MicMesh.driver`. It does not relocate a bundle to a working tree or restart Core Audio. Quit audio clients and plan a reboot on the test machine after installation or removal.

## Installed-device acceptance

The separate lab bundle has the same signing identifier as the intended writer. Keep it private and outside the installed application. Use the same signing team as the driver. Its isolated marker check is independent of the application UI.

1. Build with `platform/macos/lab/run.sh --build`. It runs the marker parser on synthetic memory only. In CI, stop here.
2. Quit MicMesh and any clients. Run `platform/macos/lab/run.sh --preflight`. It validates the two exact UIDs, virtual transports, hidden writer, protocol and idle state. Exit 3 means no compatible pair. There is no fallback input.
3. Only on an isolated test machine with explicit consent, run `platform/macos/lab/run.sh --request-virtual-permission`. macOS may require microphone permission even for a virtual input. This command does not start I/O.
4. With no other clients, use `platform/macos/lab/run.sh --exercise-virtual-only`. It sends synthetic markers via the hidden writer and reads only the MicMesh input from two offset processes. Both check exact marker order, a deliberate silent interval, end silence and discontinuities. A nonzero result blocks acceptance. No real microphone reading is part of this check.
5. Separately test a real call with consenting participants, a second dictation client, mute, revocation, global disable, removal, replug, an engine crash, fast user switching, lock and sleep. Confirm demand returns to zero after the final reader. Measure latency at the actual application, including first and last syllables.

## Upgrade, recovery and removal

The release helper lives at `/Applications/MicMesh.app/Contents/Helpers/micmesh-recover`. Only a build compiled for a signing team and run with administrator access can change system paths. The helper validates exact bundle identifiers, signatures and team. It refuses indirect bundle paths. It does not stop running applications, reboot the machine or change user settings.

- Before an upgrade, quit the app and clients. Run the verified helper with argument `snapshot` as administrator. Keep the printed UUID and a separate verified copy of the helper for recovery if the app disappears.
- To roll back, run the same helper with `restore UUID`. It checks both copies before moving any live component, retains the displaced installation, and attempts to undo a failed swap. A power loss during a filesystem operation still needs manual inspection.
- Before removal, disable login startup and delete the voice template from the app if desired. Quit MicMesh, run the helper with `uninstall`, reboot and verify that the virtual input is gone. The helper moves only the two verified bundles into a private snapshot under `/Library/Application Support/MicMesh-Recovery`. It leaves the installer receipt, recovery copies, preferences and any undeleted Keychain item intact. Remove retained data separately only after confirming it is no longer needed.
