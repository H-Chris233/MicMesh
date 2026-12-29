# MicMesh 0.8.0-alpha.1 · validation

**中文结论**　在独立噪声模拟中，三麦比最佳双麦高 1.51 dB。中文合成短句里，多麦平均优于单麦，但三麦和双麦胜负各半。真实八通道阵列可以融合。这些数据无法证明蓝牙、接力麦和 USB 混用就能改善听写。严格声纹会漏话，也会放行回放或重叠语音。系统级安装和会议端到端验收仍未完成。

Measured on Apple Silicon, macOS 27.3.1, Rust 1.100.1, optimized builds. DSP source corresponds to `1a8481a`. The desktop and evaluation tools use the same enrollment check and strict decision threshold. [Offline reproduction](../tools/quality/README.md) · [macOS validation](../platform/macos/README.md)

## Evidence and limits

| Area | Observation | Still open |
| --- | --- | --- |
| Core and CLI | 30 Rust tests passed, including short files, missing frames, duplicate channels, delayed inputs, locked rooms, speaker selection and generation boundaries. | Physical latency, clipping under real hardware AGC and room acoustics across independent devices. |
| Desktop | 12 tests passed both with and without speaker inference. An additional GPUI input test clicked device inclusion, reset, gain, area lock, monitoring, prewarm and mute controls in a simulated window. Solo listening, headphone change and window closure preserved the synthetic program sample for sample. Three hidden AppKit/GPUI open-close cycles retained the program with one window. | Visible interaction on multiple displays, real headphone routing, login registration, sleep/wake, actual fast user switching and Keychain prompts. |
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

### macOS wakeups and desktop output

A wall-paced run of the earlier portable mixer (`ee4e368`) delivered every expected buffer but 82 of 360,000 iterations exceeded 10 ms from scheduled start to completion. Seven exceeded 10 ms within packet processing and DSP alone. Portable replay uses ordinary thread sleep. Test timing includes unrelated system scheduling and cannot prove client-side continuity.

A separate two-minute [paired wake-up test](../platform/macos/lab/PacingTest.m) issued 12,000 deadlines per method. The median / p99 wake error was 3.195 / 4.823 ms for relative sleep and 0.038 / 0.065 ms for the one-shot dispatch timer. Two versus one iteration exceeded 10 ms. The desktop only uses the stricter timer when capturing. A timeout retires the handle, so a delayed callback cannot release a later wait.

A 30-second [desktop fixture](../platform/macos/lab/bridge.sh) exercised four synthetic inputs, the Rust session, 48 kHz conversion, production output ring and callback, a local pipe and a signed private host. Of 3,000 ticks, 2,997 had multiple contributors. Two readers overlapped for 1,800 ticks. Seventy-five deliberate mute ticks read as zero. All other samples matched the delivered program. Scheduled start to pipe write was 0.666 ms at p99. This excludes real audio devices and the system HAL process.

### Two one-hour runs at wall-clock speed

| Path and observation point | 10 ms ticks | p95 | p99 | Maximum | Over 10 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Three simulated clocks, packet processing and mixing only | 360,000 | 0.4432 ms | 0.4567 ms | 3.2180 ms | 0 |
| Same run, scheduled start through input synthesis and mixing | 360,000 | 4.6771 ms | 5.1510 ms | 20.6612 ms | 23 |
| Four simulated desktop inputs, scheduled start through local pipe write | 360,000 | 0.6188 ms | 0.6393 ms | 22.5575 ms | 19 |

The first two rows are the same `--paced` run on `c9e82ad`. All 360,000 output frames were present, with all three channels contributing on 359,995 frames. The 60-minute desktop run used the dispatch timer and the synthetic bridge developed for `2d1cf2c`, before source-only fixture reorganization and formatting. The reorganized fixture was checked for 30 seconds as described above. These tests differ in input generation, timing method, output path and host load. They are not a controlled comparison of clock implementations.

For the desktop run, 359,997 ticks had multiple contributors, the program before driver mute contained zero fully silent blocks, and readers overlapped for 216,000 ticks. The private host verified 9,000 intentional mute ticks, with **zero mismatched samples** across the complete run. A correct sample can still arrive too late for a hardware deadline. The fixture runs device callbacks on demand. It cannot establish real end-to-end latency, absence of audible dropouts, or the behavior of macOS applications that share a real driver.

[Minute-by-minute counters](wall-clock.csv) are cumulative. The portable replay prints its progress before counting the current result and draining two lookahead frames, so its last progress count is one short of its final all-contributor total.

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

### Close-talk source selection

[Six AliMeeting sessions](../tools/quality/README.md#close-talk-turns) supply a separate near-field track for each participant. A correct reference means the selected track belongs to the only annotated talker at that instant. This metric is a proxy for selection, independent of whether the speech on another track was also intelligible. These are conversations in a shared room, with no labels for walking between rooms.

| Cohort | Single-talker hops | Loudest frame | Default following | Natural speaker preference |
| --- | ---: | ---: | ---: | ---: |
| First three rooms | 13,429 | 86.48% | 92.63% | 92.60% |
| Second three rooms | 12,499 | 89.17% | 92.00% | 92.10% |
| Combined | 25,928 | 87.77% | 92.32% | 92.36% |

The default made 411 reference changes versus 2,849 for the loudest-frame comparison over six minutes. This includes silence and overlap. The natural preference result uses synchronous offline decisions every 1.5 seconds. The live worker may skip jobs. On this material the benefit of adding a speaker template to the default was small.

## Local speaker matching

The desktop uses an experimental 0.55 cosine threshold for CAM++. Inference is off by default. The strict gate collects 1 second of signal and reserves 150 ms of grace. Any late or out-of-generation match is ignored. A change of reference discards the pending segment.

The [gate test](../tools/quality/src/bin/gate_check.rs) used three public reference/test pairs with matching file labels, no Keychain and no live microphone. Each scenario below counts complete decision windows, including a final zero-padded window.

| Scenario | Approved / presented |
| --- | ---: |
| Same label, different clip | 11 / 19 |
| Other label | 0 / 38 |
| First 300 ms of the test clip | 0 / 3 |
| Exact reference replay | 9 / 11 |
| Equal-coefficient overlap | 5 / 28 |
| Interferer scaled to one quarter | 8 / 28 |

The gate missed desired speech and admitted replay and overlapping talkers. The different-label sample is too small to estimate a general false-acceptance rate. Actual permission prompts, reenrollment on a real microphone and multi-device speaker handoffs still require consent and a controlled lab.

### Strict threshold trade-off

For each close-talk session we built one template using six seconds of single-talker frames from the first 30 seconds. Only the following minute was scored. Records from the test minute were never used to construct the template. Recognition ran on the adaptive output. Rejected or unfinished intervals, reference changes and undelivered tails all count against coverage.

| CAM++ threshold | Target-only time admitted / 86.03 s | Other-only time admitted / 173.25 s | Overlap time admitted / 75.96 s |
| --- | ---: | ---: | ---: |
| 0.48 | 37.12 s | 1.00 s | 2.29 s |
| 0.55 | 32.92 s | 0 s | 2.29 s |
| 0.60 | 30.61 s | 0 s | 2.10 s |

The observed other-only error scored 0.5142 on one channel. Choosing 0.55 blocked that case at the cost of 4.20 seconds of additional target-only suppression. In the second three rooms all three settings passed zero other-only frames, so the change is a conservative engineering choice. This does not establish a general false-acceptance rate. Passing an interval that overlaps a label is a risk indicator and cannot determine the audibility of each person.

The larger ERes2NetV2 comparator at the same numeric 0.55 threshold passed 7/19 same-label windows and 10/28 equal-coefficient overlaps on the small upstream fixture set. Cosine scales differ between encoders. These results do not rank models at equal error rates. The local app continues to use CAM++ and keeps speaker matching optional.
