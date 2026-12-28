# MicMesh

[English](README.md) · [持续集成](https://github.com/H-Chris233/MicMesh/actions/workflows/ci.yml) · [AGPL-3.0-only](LICENSE)

**把两支独立麦克风合成一路本地语音。** 可以用笔记本内置麦克风配一支 USB 麦克风。让它们都听到同一个人，把单独听起来更清楚的一支放在第一位。

MicMesh 会分别跟踪两台设备的采样时钟，再根据实际波形估计声音到达两支麦克风的时间差。连续估计稳定、信号质量合适时，副麦才会逐渐加入。判断不可靠时保留主麦。

## 不接麦克风也能试

安装 Rust 稳定版。Debian 和 Ubuntu 还需要 `pkg-config` 和 `libasound2-dev`。

```sh
git clone https://github.com/H-Chris233/MicMesh.git
cd MicMesh
cargo run --locked --release -- demo
```

演示生成两路相差 37 个采样点的宽带信号，分别加入等强的独立噪声，然后用干净信号计算误差。开发机上实测识别出 37.00 个采样点，输出相对较好单路提高约 2.84 dB。这组数据只反映理想合成场景。真实人声和听写准确率尚待验证。

## 录音与文件处理

```sh
cargo install --locked --path .
micmesh list
micmesh record '主麦ID' '副麦ID' --seconds 15 -o voice.wav
micmesh mix primary.wav auxiliary.wav -o combined.wav
```

- `list` 列出设备。复制每行第一列，包括前缀。
- `record` 打开两支指定麦克风。启动时两路都要就绪，录音中断一路则用另一路，两路同时缺帧则补静音。结束时在终端显示各模式帧数。
- `mix` 读取两份等长、共用时间线的 16 kHz 单声道 WAV。支持 16、24、32 位整数和 32 位浮点。文件模式不校正硬件时钟，起点偏差应小于 18 ms。
- 输出为 16 kHz、16 位单声道 WAV，已有文件不会被覆盖。使用 `-o -` 可将无文件头的 s16le 音频写到标准输出，统计信息走标准错误。
- 处理完全在本机进行，只写入合成后的一路音频。项目不安装系统驱动。

## 实现与边界

[采集层](src/capture.rs) 用 CPAL 采集并降为单声道。[时钟控制器](src/clock.rs) 使用 Rubato 调整重采样比率，校正范围为 ±1,000 ppm。[核心库](crates/micmesh-core/src/lib.rs) 每 10 ms 处理一次，使用 80 ms 的信号窗口，在 ±18 ms 内搜索时差，并按波形相关性和协方差调整副麦权重。核心前瞻为 20 ms，采集层给两路共用 120 ms 等待预算，实际延迟随硬件变化。

当前为双麦实验版，假设两路人声音量相近。共同噪声、扬声器回放、设备自带降噪或强反射都可能误导算法。尚未实现说话人识别、多房间自动切换、三路以上融合或系统虚拟麦克风。

运行 `cargo test --workspace --locked` 验证核心和命令行。所有自动化测试均使用生成的信号，不会打开麦克风。
