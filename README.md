# MicMesh

[![CI](https://github.com/H-Chris233/MicMesh/actions/workflows/ci.yml/badge.svg)](https://github.com/H-Chris233/MicMesh/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](LICENSE)
[简体中文](README.zh-CN.md)

**Two independent microphones, one local voice stream.** MicMesh is an experimental Rust library and CLI for combining a pair of microphones that hear the same person. Try a laptop mic and a USB mic. Put the better one first.

MicMesh tracks each device clock, checks whether the signals agree, and aligns the second waveform before mixing. When the evidence is weak, the primary plays alone. All processing runs locally.

## Try it without microphones

Install stable Rust. On Debian or Ubuntu, install `pkg-config` and `libasound2-dev` for ALSA.

```sh
git clone https://github.com/H-Chris233/MicMesh.git
cd MicMesh
cargo run --locked --release -- demo
```

The demo generates a broadband source with a 37-sample delay and independent, equal-strength noise. It measures the result against the clean source. A typical run on Apple Silicon produced the following result.

```text
MicMesh  /  synthetic broadband source + independent noise
Delay       37.00 samples  (injected 37)
Blended     195 of 200 frames
SNR gain    +2.84 dB vs better input
```

This is a favorable synthetic case. Speech recognition, moving speakers and real rooms still need evaluation. Shared noise may yield no benefit, and mismatched levels or acoustic paths can make the result worse.

## Use the CLI

```sh
cargo install --locked --path .
micmesh list
micmesh record 'PRIMARY_ID' 'AUXILIARY_ID' --seconds 15 -o voice.wav
micmesh mix primary.wav auxiliary.wav -o combined.wav
```

- **list** prints a device ID and name on each line. Copy the first field, including the host prefix.
- **record** requests access to the two selected inputs. Both need to start. Each device uses its native default format, downmixed to mono. During capture a missing device falls back to the other one. If neither delivers a frame, the output contains silence for that tick.
- **mix** reads two equal-length mono 16 kHz WAVs on a common clock. It accepts 16/24/32-bit integer PCM and 32-bit float. Align the starts to within 18 ms. File mode skips the live clock controller.
- Output is 16 kHz mono 16-bit PCM. Existing files are preserved. Use `-o -` for headerless signed little-endian PCM on stdout. Diagnostics go to stderr. Only the resulting stream is written. The CLI has no network service or virtual audio driver.

## How it works

| Stage | Implementation |
| --- | --- |
| Capture | [CPAL callbacks](src/capture.rs) downmix into bounded queues. They never wait on the other input or write audio to disk. |
| Clock tracking | [Per-device controller](src/clock.rs) compares produced samples against host time and steers an asynchronous Rubato sinc resampler within ±1,000 ppm. Missing packets reset that track. |
| Acoustic alignment | [Band-limited generalized cross-correlation](crates/micmesh-core/src/delay.rs) uses partial PHAT whitening, an 80 ms history and a ±18 ms search. Ambiguous peaks are rejected. |
| Fusion | [Mixer](crates/micmesh-core/src/lib.rs) checks successive estimates, interpolates fractional delays and uses a covariance-based weight capped at 50%. |

Clock drift and acoustic delay are separate problems. The controller corrects slow timing errors. The mixer follows the residual sample offset. The core buffers 20 ms of lookahead and the CLI gives capture a shared 120 ms deadline. Actual end-to-end latency also depends on the device and host.

## Embed the core

`micmesh-core` has no device or filesystem dependency. Feed synchronized pairs of 160-sample normalized mono frames. Use `None` for a missing tick. Drain the two-frame lookahead at EOF.

```rust
use micmesh_core::{Frame, Mixer};

fn fuse(input: impl Iterator<Item = (Frame, Frame)>, mut emit: impl FnMut(Frame)) {
    let mut mixer = Mixer::new();
    for (a, b) in input {
        if let Some(output) = mixer.push(Some(&a), Some(&b)) {
            emit(output.samples);
        }
    }
    for output in mixer.finish() {
        emit(output.samples);
    }
}
```

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
```

Tests use generated signals only. The current two-input experiment assumes comparable voice levels and a common source. It cannot identify a speaker or distinguish shared playback from desired speech. The next benchmarks are paired speech recognition, moving sources and device interruptions. Larger arrays, automatic room selection and a system virtual microphone are future work.

[GNU Affero General Public License v3.0 only](LICENSE)
