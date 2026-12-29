# MicMesh

[简体中文](README.zh-CN.md) · [图文试用指南](docs/guide.zh-CN.md) · [Builds](https://github.com/H-Chris233/MicMesh/actions/workflows/ci.yml) · [Benchmarks](docs/validation.md) · [AGPL-3.0-only](LICENSE)

**One voice stream from the microphones you already have.** MicMesh follows a voice across inputs and combines microphones that hear the same sound. Its first use cases are dictation and video calls. Audio processing stays local.

**0.8.0-alpha.1 development build.** The Rust engine and CLI run on macOS, Linux and Windows. The Mac menu bar and GPUI console can be tried without a microphone. The Core Audio virtual input is experimental. System installation, application-to-application delivery, hardware latency and notarization are still open.

![MicMesh GPUI console with four synthetic inputs and three contributors](docs/media/console.png)

## Try it without recording

Use stable Rust. On Debian or Ubuntu install `pkg-config` and `libasound2-dev`. On macOS, install the Xcode command-line tools. Run the following from the checkout.

```sh
cargo run --release --locked -- demo
cargo run --release --locked -p micmesh-engine --example replay -- 120 3
```

The first command measures a synthetic pair against a known source. The second drives three independent clocks through the session for 120 simulated seconds. Neither accesses a device.

On macOS 13 or later with Metal and Python 3, build two local apps and check the packaging without installing anything.

```sh
platform/macos/build.sh --check-package
open "target/macos/MicMesh Demo.app"
```

The demo forces synthetic inputs and never reads personal preferences. Compare **自适应融合** (adaptive fusion) and **单麦择优** (select one), adjust gain, exclude a microphone or lock a room. Closing the window leaves the engine in the menu bar. Quit from that menu.

[Mac setup and recovery](platform/macos/README.md) covers the separate system app, verification, signing and removal. Do not install the ad-hoc driver for everyday use.

## Use the CLI

```sh
cargo install --locked --path .
micmesh list
micmesh mix a.wav b.wav c.wav -o combined.wav
micmesh mix a.wav b.wav -o - > combined.pcm
```

`mix` takes one or more equal-length, synchronized 16 kHz mono WAVs (16/24/32-bit PCM or float32). A pair uses the original two-channel mixer for reproducibility. Three or more tracks use the adaptive array. The CLI refuses to replace existing WAVs. `-o -` sends signed 16-bit little-endian mono PCM to stdout. Shell redirection controls its own destination.

The following command **opens the selected microphones and writes a recording**. Supply actual IDs from `list` only with permission to record.

```sh
micmesh record 'INPUT_ID' 'SECOND_ID' 'THIRD_ID' --seconds 10 -o take.wav
```

`record` accepts one or more distinct inputs. The first available source starts the timeline. Other devices can join while recording. Monitor stderr for unavailable inputs. Desktop privacy controls do not govern independent CLI processes.

## Desktop behavior

- First launch starts disabled. After explicit enablement, physical capture follows client demand. Enabling prewarming in the console keeps devices open. Samples recorded before a fresh request are discarded.
- Built-in and USB inputs join automatically. Bluetooth, Continuity, virtual and unknown inputs require opt-in. Aggregate inputs and MicMesh's own endpoints stay excluded.
- Both adaptive fusion and single-source selection listen to eligible inputs. Use **排除设备** to stop capturing an individual source. A locked, unavailable room produces silence.
- Solo monitoring uses an independently routed, recognized headphone output. Changing route or closing the console stops monitoring. Global mute releases the inputs and invalidates queued audio.
- Optional speaker matching is off by default. Natural following biases selection. Strict mode delays audio by 1.15 seconds and only releases approved segments. It can drop an entire short phrase, accept a replay or pass another person talking at the same time. Never rely on it for privacy or authentication.

## Implementation

| Layer | Responsibility |
| --- | --- |
| [Capture](crates/micmesh-capture/src/lib.rs) | CPAL callbacks downmix into bounded queues. No disk or model operations run inside callbacks. |
| [Session](crates/micmesh-engine/src/lib.rs) | Stream generations, privacy boundaries, a monotonic 16 kHz timeline, per-device drift correction via Rubato. |
| [Array](crates/micmesh-core/src/array.rs) | Band-limited lag estimation, direct agreement between peers, fractional alignment, gain calibration and nonnegative covariance weights. |
| [Console](apps/desktop/src) | A native menu, a separate GPUI window, local settings, background capture and an optional speaker worker. |
| [Core Audio](platform/macos/driver) | A visible 48 kHz input, a hidden writer and a time-indexed ring with independent reads. |

The mixer advances in 160-sample hops with 20 ms lookahead. The acoustic search covers ±18 ms after clock correction. Full device latency includes capture, resampling, scheduling and delivery. Shared playback can be mistaken for speech. There is no echo canceller.

The [validation report](docs/validation.md) separates synthetic, recorded-array and host tests. An additional microphone improved a controlled noise benchmark. Its benefit over the best pair varied across Mandarin recognition trials.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
```

[macOS checks](platform/macos/README.md) · [Offline quality tools](tools/quality/README.md) · [Third-party notices](THIRD_PARTY.md)
