# MicMesh 0.8.0-alpha.1 · validation

**中文结论**　在独立噪声模拟中，三麦比最佳双麦高 1.51 dB。中文合成短句里，多麦平均优于单麦，但三麦和双麦胜负各半。真实八通道阵列可以融合。这些数据无法证明蓝牙、接力麦和 USB 混用就能改善听写。严格声纹会漏话，也会放行回放或重叠语音。系统级安装和会议端到端验收仍未完成。

Measured on Apple Silicon, macOS 27.3.1, Rust 1.100.1, optimized builds. DSP source corresponds to `1a8481a`. Desktop lifecycle and voice checks include `99c06bb`. [Offline reproduction](../tools/quality/README.md) · [macOS validation](../platform/macos/README.md)

## Evidence and limits

| Area | Observation | Still open |
| --- | --- | --- |
| Core and CLI | 29 Rust tests passed, including short files, missing frames, duplicate channels, delayed inputs, locked rooms, overflow protection and generation boundaries. | Physical latency, clipping under real hardware AGC and room acoustics across independent devices. |
| Desktop | 12 tests passed both with and without speaker inference. Solo listening, headphone change and window closure preserved the synthetic program sample for sample. Three hidden AppKit/GPUI open-close cycles retained the program with one window. | Visible interaction on multiple displays, real headphone routing, login registration, sleep/wake, actual fast user switching and Keychain prompts. |
| Driver | The ad-hoc signed bundle loaded in a private host. Two subprocesses verified unequal marker reads, mute and abrupt retirement. The app output callback also passed wrap, underflow, mute and route-change checks. | Actual sandboxed Core Audio host, UID and authorization checks, installed signal delivery, app contention, latency, multiple user accounts. |
| Packaging | Bundle, strict local signature, expansion, byte comparison, private upgrade, interrupted swap, recovery, uninstall and symlink refusal passed. | Developer ID signing, notarization, physical installation, upgrade and removal, license and source delivery review. |

The private host invokes the driver in one process. Two separate client processes request blocks and validate every sample. The installed-device lab tool's self-test passed. Its read-only preflight stopped at the absent system driver. No conferencing or dictation application was exercised in this setup.

## Independent clocks

```sh
cargo run --release --locked -p micmesh-engine --example replay -- 120 3
cargo run --release --locked -p micmesh-engine --example replay -- 120 3 --nominal
cargo run --release --locked -p micmesh-engine --example replay -- 3600 3
cargo run --release --locked -p micmesh-engine --example replay -- 3600 3 --paced
```

The generator alternates 44.1 and 48 kHz, variable packet lengths and deterministic jitter. The first three clocks run at +150, 0 and −180 ppm. A nominal-clock control hides the true sample-time mapping. Every row below is an **accelerated** replay with a 10 ms hop. Costs include session packet processing and the mixer. Generation, host callbacks and app output latency are excluded.

| Seconds | Inputs | All contributors / ticks | No input | p99 compute | Worst compute |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 120 | 1 | 12,000 / 12,000 | 0 | 0.0077 ms | 0.0248 ms |
| 120 | 2 | 11,995 / 12,000 | 0 | 0.0372 ms | 0.0582 ms |
| 120 | 3 | 11,995 / 12,000 | 0 | 0.0838 ms | 0.2509 ms |
| 120 | 5 | 11,995 / 12,000 | 0 | 0.1313 ms | 0.2394 ms |
| 120 | 8 | 11,995 / 12,000 | 0 | 0.2276 ms | 0.3193 ms |
| 120 | 3, nominal control | 5,242 / 12,000 | 0 | 0.0574 ms | 0.3425 ms |
| 3,600 | 3 | 359,995 / 360,000 | 0 | 0.0630 ms | 0.3927 ms |

The corrected hour ended at +150, 0 and −180 ppm estimated trim. A separate regression introduces a 980 ms late stream and 250 ms of missing callbacks on that stream. The fast input still supplies 1,000 consecutive output frames over ten simulated seconds. The model of that outage does not identify the cause of any specific hardware gap.

## Does the third input help?

The controlled [array test](../crates/micmesh-core/tests/array.rs) uses the full signal, including lock acquisition. The best pair reached **8.814 dB SNR** and the triple reached **10.320 dB**, a 1.506 dB improvement. This is a shared broadband source with independent, equal-strength noise. A copied waveform carries no new information.

### Mandarin character error rate

The development set has 36 synthesized clips. The separate comparison set has 16 different phrases, six different macOS voice presets and a faster speaking rate, totaling 96 clips and 1,020 reference characters. The comparison set was inspected during engineering and is not a blind human evaluation. The clean recognizer already makes 204 errors. Character error rate (CER) is lower when recognition is better.

For seed 163498, fixed A, pair AB, adaptive ABC, automatic selection among ABC, and the original AB baseline used identical waveforms within a row. Best single and best pair are chosen over the entire set after evaluation.

| Input SNR | A | Best single | Select one | Original AB | Adaptive AB | Best pair | Adaptive ABC |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 dB | 48.33% | 47.35% | 47.84% | 47.65% | 44.41% | 44.41% | 44.51% |
| 6 dB | 38.24% | 38.24% | 38.53% | 38.82% | 35.29% | 35.29% | 35.69% |
| 12 dB | 32.94% | 31.47% | 32.16% | 33.24% | 29.22% | 29.22% | 30.98% |

At 6 dB, ABC produced six empty transcripts versus four with A and four with AB. Its first and last characters differed from the reference on 50 and 40 clips respectively. The worst ABC clip had four more errors than A. Per-clip hindsight selection from the singles or pairs would yield 322 and 318 errors respectively, versus 364 for ABC. Hindsight selection uses the answer and is not an online algorithm.

| Noise seed at 6 dB | A | AB | ABC | Paired 95% cluster interval for ABC minus AB |
| ---: | ---: | ---: | ---: | ---: |
| 163498 | 38.24% | 35.29% | 35.69% | −1.08 to +1.76 pp |
| 129601 | 37.45% | 34.51% | 33.43% | −3.53 to +0.88 pp |
| 918577 | 38.82% | 36.47% | 35.29% | −3.92 to +1.47 pp |
| 660119 | 37.65% | 35.29% | 35.59% | −0.88 to +1.96 pp |
| Mean | 38.04% | 35.39% | 35.00% | Same phrases repeated |

ABC won twice and lost twice against AB. All four paired intervals include zero. These intervals resample just six synthetic voice clusters. Do not generalize them to people, rooms or microphone models.

### Counterexamples

Development clips, seed 163498. Noise where present uses a nominal 6 dB setting before the scenario-specific transformation. The fan-like input has a strong 96 Hz component and less broadband noise. It can be loud yet easier for this recognizer.

| Condition | Best single | Best pair | ABC |
| --- | ---: | ---: | ---: |
| Clean | 9.73% | 9.73% | 9.73% |
| Identical copies | 35.10% | 35.10% | 35.10% |
| Common noise | 34.81% | 35.10% | 35.40% |
| Fan-like interference | 23.89% | 31.56% | 32.15% |
| Clipped C | 35.99% | 30.09% | 30.09% |
| Added reflections | 38.64% | 35.10% | 33.92% |

### Recorded eight-channel meetings

Three 60-second [AliMeeting](../THIRD_PARTY.md#evaluation-material) excerpts, from 30 to 90 seconds. These are synchronized physical arrays. All speaker labels are used only for measurement. A reference change can be desirable when a different speaker takes over. A low count alone does not prove correct tracking.

| Recording | Labeled speech hops | Overlap hops | At least three contributors | Reference changes before → after | Speech-to-pause power, A → eight |
| --- | ---: | ---: | ---: | ---: | ---: |
| R8002_M8002_MS802 | 5,718 | 1,396 | 5,616 | 32 → 19 | 24.30 → 25.86 dB |
| R8004_M8005_MS803 | 5,809 | 1,756 | 5,669 | 34 → 13 | 25.20 → 25.50 dB |
| R8008_M8014_MS807 | 5,474 | 420 | 5,263 | 16 → 10 | 7.87 → 10.50 dB |

At least three inputs contributed on 16,548 of 17,001 labeled speech hops. The measured silent intervals are short (0.91, 0.88 and 2.70 seconds). Relative speech-to-pause power cannot establish intelligibility, a clean-target SNR, independent device synchronization or actual movement tracking.

## Local speaker matching

The desktop uses an experimental 0.48 cosine threshold for CAM++. Inference is off by default. The strict gate collects 1 second of signal and reserves 150 ms of grace. Any late or out-of-generation match is ignored. A change of reference discards the pending segment.

The [gate test](../tools/quality/src/bin/gate_check.rs) used three public reference/test pairs with matching file labels, no Keychain and no live microphone. Each scenario below counts complete decision windows, including a final zero-padded window.

| Scenario | Approved / presented |
| --- | ---: |
| Same label, different clip | 11 / 19 |
| Other label | 0 / 38 |
| First 300 ms of the test clip | 0 / 3 |
| Exact reference replay | 9 / 11 |
| Equal-coefficient overlap | 6 / 28 |
| Interferer scaled to one quarter | 12 / 28 |

The gate missed desired speech and admitted replay and overlapping talkers. The different-label sample is too small to estimate a general false-acceptance rate. Actual permission prompts, reenrollment on a real microphone and multi-device speaker handoffs still require consent and a controlled lab.
