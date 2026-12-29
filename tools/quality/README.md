# Offline evaluation

These tools accept explicit files and produce aggregate measurements. They do not start physical capture or modify the Keychain. Run commands from the repository root with stable Rust. [Measured results and caveats](../../docs/validation.md) · [Licensing](../../THIRD_PARTY.md)

## Dependencies

[assets.json](assets.json) pins the archive URLs, byte counts and SHA-256 digests. [fetch.py](fetch.py) downloads only the groups named on the command line. Review the terms before using weights and examples. The desktop and CLI do not call this downloader.

```sh
# For the optional local voice app on Apple Silicon
python3 tools/quality/fetch.py voice mac-arm64
platform/macos/build.sh --voice --check-package

# Extra assets for research only
python3 tools/quality/fetch.py asr comparison examples
python3 tools/quality/fetch.py --offline asr voice comparison examples mac-arm64
export SHERPA_ONNX_ARCHIVE_DIR="$PWD/target/assets"
export MACOSX_DEPLOYMENT_TARGET=13.0
cargo build --locked --release --manifest-path tools/quality/Cargo.toml --target-dir target --bins
cargo test --locked --release --manifest-path tools/quality/Cargo.toml --target-dir target -p micmesh-speaker
```

On other targets omit the Apple Silicon archive and the two environment variables. The sherpa-onnx build script needs a supported native library for your architecture. It can fetch this dependency during compilation. The fixture and measurement workspaces are separate from normal CLI builds.

## Mandarin recognition

Use the local macOS speech synthesizer to create files without playing them. The script requires the listed Mandarin system voices. Keep these files local.

```sh
tools/quality/synthesize-mac.sh dev
tools/quality/synthesize-mac.sh holdout
model=target/assets/sherpa-onnx-zipformer-ctc-small-zh-int8-2025-07-16
for snr in 0 6 12; do
  target/release/micmesh-quality "$model" target/holdout/fixtures.tsv "$snr"
done
for seed in 129601 918577 660119; do
  target/release/micmesh-quality "$model" target/holdout/fixtures.tsv 6 independent "$seed"
done
for scene in clean common copies fan echo clipping; do
  target/release/micmesh-quality "$model" target/quality/fixtures.tsv 6 "$scene"
done
```

You can supply an alternative UTF-8 TSV with three fields per line and no header. Each row has a speaker or session label, a path to a 16 kHz signed 16-bit mono WAV, and the reference transcript. Paths are relative to the current directory. Use distinct labels for the bootstrap clusters.

The fixed decoder uses one CPU thread and greedy Zipformer CTC. It strips non-alphanumeric characters and reports character edit distance, empty outputs, first and last character mismatches, and paired intervals from 10,000 cluster resamples. Endpoint mismatches include substitutions. They cannot establish onset clipping by themselves.

| Index | Signal |
| --- | --- |
| 0 | Unmodified source |
| 1, 2, 4 | Individual noisy tracks A, B, C |
| 3, 5, 6 | Adaptive pairs AB, AC, BC |
| 7 | Adaptive ABC |
| 8 | Online selection of one of ABC |
| 9 | Original fixed-primary AB baseline |

Each input has a fixed offset of 0, +13 or −7 samples. The independent scene adds uniform pseudo-random noise at the requested full-clip RMS ratio, then limits to ±1. The default seed is 163498. Other scenes deliberately change this model. The oracle columns pick the lowest error after reading the reference for each clip. They are unattainable online upper bounds.

## Recorded room array

For **noncommercial research only** under the [AliMeeting evaluation mirror's CC BY-NC 4.0 terms](../../THIRD_PARTY.md). The explicit downloader requests bounded byte ranges from three pinned 8-channel recordings and retains a local WAV and a per-hop count of active speakers for each. It discards the identities. Do not redistribute those fixtures with MicMesh.

```sh
python3 tools/quality/meeting-fixtures.py --download
target/release/meeting_check target/meetings/*.wav
```

Each excerpt is from 30 to 90 seconds. Channel numbers in output start at zero. The speech-to-pause ratio is aggregate mean power during labeled speech divided by mean power in pauses at least 200 ms away from a labeled segment, in dB. The short pause windows, room sounds and different speaker levels limit its interpretation.

## Close-talk turns

The same noncommercial terms apply to the optional near-field recordings. The two commands below download a fixed 90-second excerpt per session. The first cohort uses R8002_M8002, R8004_M8005 and R8008_M8014. The second uses R8005_M8007, R8006_M8012 and R8009_M8021. Files stay inside the ignored `target` tree.

```sh
python3 tools/quality/meeting-fixtures.py --download-near
python3 tools/quality/meeting-fixtures.py --download-near-check
for model in target/assets/3dspeaker*.onnx; do
  target/release/turn_check "$model" target/turns/*.wav target/turns-check/*.wav
done
```

The [turn checker](src/bin/turn_check.rs) uses one separate headset track per participant, plus a bit mask of active track indices for each 10 ms tick. It selects the person with the longest single-talker activity in the first 30 seconds. It concatenates six seconds of that speech for the same two-half enrollment check used by the app. This gives a cleaner input than unsupervised live enrollment. The next 60 seconds drive the mixer without labels.

The reported selection counts compare instantaneous loudness, default following and a soft speaker preference. Natural scoring here runs synchronously every 1.5 seconds. Strict scoring uses the desktop gate and three fixed thresholds, with each release matched to the source label at the gate's fixed delay. The last 1.15 seconds are discarded on simulated close. To print per-decision counts and similarity scores for public fixtures only, prefix the command with `MM_TRACE=1`.

## Speaker matching

Give the checker pairs of enrollment and test waveforms with a matching label in each pair. The example uses the upstream test filenames. The checks never save a voice template or print embeddings. They do not authenticate the identities of the source recordings.

```sh
set -- target/voice-samples/fangjun-sr-1.wav target/voice-samples/fangjun-test-sr-1.wav \
       target/voice-samples/leijun-sr-1.wav target/voice-samples/leijun-test-sr-1.wav \
       target/voice-samples/liudehua-sr-1.wav target/voice-samples/liudehua-test-sr-1.wav
for model in target/assets/3dspeaker*.onnx; do
  MM_WINDOW_MS=1000 target/release/voice_check "$model" "$@"
  MM_WINDOW_MS=2200 target/release/voice_check "$model" "$@"
  target/release/voice_check "$model" "$@"
done
target/release/gate_check target/assets/3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx "$@"
```

The gate test uses the full reference fixture and a continuous virtual stream. It pads incomplete windows with zeros. The live app instead discards pending audio when its last client stops. The measured offline timeout excludes task queue contention.
