# Third-party software and fixtures

MicMesh source is distributed under [AGPL-3.0-only](LICENSE).
Source, lockfiles, native glue and build scripts are in the [MicMesh repository](https://github.com/H-Chris233/MicMesh).
Redistributing a binary requires the corresponding source for that exact build and compliance with its dependencies' terms.
No binary distribution is made by this development branch.

## Desktop and CLI

| Component | Purpose | Upstream |
| --- | --- | --- |
| CPAL | Capture and stream callbacks | [Apache-2.0](https://github.com/RustAudio/cpal) |
| Rubato | Asynchronous sample rate conversion | [MIT or Apache-2.0](https://github.com/HEnquist/rubato) |
| RustFFT | Delay estimation and metering | [MIT or Apache-2.0](https://github.com/ejmahler/RustFFT) |
| Hound | CLI and fixture WAV I/O | [Apache-2.0](https://github.com/ruuda/hound) |
| GPUI and platform crates | macOS professional window | [Apache-2.0](https://github.com/zed-industries/gpui) |
| Apple frameworks | Menu bar, microphone permission, login settings, Keychain and audio | Supplied by macOS. Building uses the [Xcode SDK terms](https://www.apple.com/legal/sla/docs/xcode.pdf). |

The macOS build runs [collect.py](tools/notices/collect.py) against the locked target graph.
The resulting `Contents/Resources/Notices.txt` includes package names, versions, authors, licensing expressions, URLs and locally available license and notice texts.
[Supplemental notices](tools/notices/registry-supplement.txt) cover upstream projects with missing root license files.
The inventory also includes build-time dependencies. Check the dependency graph again after changing the lockfile or enabling features.

## Optional local inference

- [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx/blob/master/LICENSE) and the Rust bindings use Apache-2.0. The optional voice and evaluation targets pin version 2.0.4. A native archive can contain ONNX Runtime, Kaldi components, KissFFT, OpenFst, SentencePiece, PortAudio and utf8proc. These have separate terms. See [ONNX Runtime's license](https://github.com/microsoft/onnxruntime/blob/main/LICENSE) and [third-party notices](https://github.com/microsoft/onnxruntime/blob/main/ThirdPartyNotices.txt).
- The local development build can load a SHA-256-pinned CAM++ speaker encoder. ERes2NetV2 is an offline comparator. [3D-Speaker](https://github.com/modelscope/3D-Speaker/blob/main/LICENSE) publishes its code under Apache-2.0. Check the terms of the exact exported weights separately. [Speaker model source](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models).
- The small Mandarin Zipformer CTC model runs only in the [offline quality tool](tools/quality/README.md). [ASR model source](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models).

The generated Rust inventory cannot establish redistribution rights for model exports or their native static archives. Complete the native-library notice and model-license review before any distribution containing them. The default desktop build omits speaker inference. The desktop app never downloads a model.

## Evaluation material

[AliMeeting](https://www.openslr.org/119/) by Fan Yu et al., *M2MeT, The ICASSP 2022 Multi-Channel Multi-Party Meeting Transcription Challenge*, ICASSP 2022.
The [evaluation mirror](https://huggingface.co/datasets/ggfox00000/dia-alimeeting-test/tree/cef2837c4a1a0762074522c1bbbbb90eb4d1acf5) declares [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/).
Use these excerpts only for noncommercial evaluation under those terms. The optional fixture script extracts the interval from 30 to 90 seconds of three synchronized far-field arrays. It can also take the first 90 seconds of six sessions' separate close-talk tracks. It converts annotations to active-speaker counts or track-index masks.
Apple system voices can generate local evaluation utterances from the included text. Check the applicable system voice terms before reuse.
No recording, speaker template, system-voice output, meeting annotation file or model is included in Git or in a public release.
