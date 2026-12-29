# MicMesh

[English](README.md) · [图文试用指南](docs/guide.zh-CN.md) · [持续集成](https://github.com/H-Chris233/MicMesh/actions/workflows/ci.yml) · [验证记录](docs/validation.md) · [AGPL-3.0-only](LICENSE)

**把已有的几支麦克风合成一路语音。** 平时留在菜单栏，听写和开会时按需收音。多支麦听到同一个人，MicMesh 会先校时、判断能否协作，再分配权重。走到另一个房间时，它会根据声音变化尝试跟随。处理在本机完成。

当前为 **0.8.0-alpha.1 开发版**。Rust 引擎和命令行支持 macOS、Windows 与 Linux。Mac 可以试用菜单栏和 GPUI 专业控制台。虚拟输入还在做系统验证，尚未完成正式签名、公证和实际会议验收。

![四路模拟输入中有三路协同收音的专业控制台](docs/media/console.png)

## 先试控制台

需要 macOS 13 或更高版本、Metal、Xcode 命令行工具、Python 3 和稳定版 Rust。在仓库目录执行以下命令。

```sh
platform/macos/build.sh --check-package
open "target/macos/MicMesh Demo.app"
```

演示版只生成模拟信号，不打开物理麦克风，不读取个人设置。可以先排除 USB 麦，观察剩余设备权重如何变化，再锁定客厅，最后切回自动跟随。关窗后从菜单栏重开，选择「退出 MicMesh」才会退出应用。

另一个应用 `MicMesh.app` 用于配套驱动开发。构建脚本不会安装插件、注册登录项、重启音频服务或更改默认设备。请勿将本地临时签名驱动直接装到日常工作机。[macOS 构建、验收和恢复说明](platform/macos/README.md)

## 日常使用逻辑

- 首次启动处于停用状态。主动启用并授权后，默认有应用请求才开麦。高级模式可确认开启持续预热。每次新会话都会丢弃请求前的声音。
- 内置和 USB 麦默认加入。蓝牙、iPhone 接力、虚拟或未知输入需手动加入。聚合设备和 MicMesh 自己的音频端点始终排除。
- 「自适应融合」允许多路同时贡献。「单麦择优」只输出其中一路，仍会采集候选麦。「排除设备」会停止采集对应设备。
- 可以调整增益和优先级、锁定区域或用耳机单独试听。锁定区域没有可用输入时保持静音。关闭控制台或耳机改道会停止试听。全局静音会释放输入并清掉待输出的数据。
- 可选声纹默认关闭。自然跟随会参考相似度，严格档需要等待约 1.15 秒，只放行确认过的片段。测试发现短句可能整句丢失，回放或重叠说话仍可能通过。请勿依靠它保护隐私或验证身份。

## 命令行

使用稳定版 Rust。Debian 和 Ubuntu 还需安装 `libasound2-dev` 和 `pkg-config`。以下两条命令只用合成数据。

```sh
cargo run --release --locked -- demo
cargo run --release --locked -p micmesh-engine --example replay -- 120 3
```

本地合并文件可使用以下命令。

```sh
cargo install --locked --path .
micmesh list
micmesh mix a.wav b.wav c.wav -o combined.wav
micmesh mix a.wav b.wav -o - > combined.pcm
```

`mix` 接收一路或多路等长、已同步的 16 kHz 单声道 WAV，支持 16/24/32 位整型和 32 位浮点。两路使用原版双麦算法，三路及以上使用自适应融合。输出 WAV 不覆盖原文件。`-o -` 向标准输出写入 16 位小端 PCM，重定向文件由 shell 管理。

以下命令**会开启指定设备并保存录音**。仅在有录音许可时使用，填入 `list` 中的实际设备 ID。命令行是独立进程，桌面菜单栏的静音不控制它。

```sh
micmesh record '设备ID一' '设备ID二' '设备ID三' --seconds 10 -o take.wav
```

`record` 支持一支或多支不同的设备。首路先到就先开始，慢设备随后加入。不可用的输入会在终端报告。

## 实现与效果

[采集层](crates/micmesh-capture/src/lib.rs) 使用 CPAL 和有界队列。[会话层](crates/micmesh-engine/src/lib.rs) 通过独立重采样器修正设备时钟。[融合层](crates/micmesh-core/src/array.rs) 以 10 毫秒为步长，预留 20 毫秒前瞻，在 ±18 毫秒范围内搜索残余时差。桌面端通过 [Core Audio 插件](platform/macos/driver) 提供 48 kHz 单声道输入。设备和系统缓冲会带来额外延迟。

在独立噪声模拟中，三麦比最佳双麦的信噪比高约 1.5 dB。中文短句识别中，第三支麦的收益随噪声变化。外放可能被当成共同声源，目前没有回声消除。详见[验证数据和反例](docs/validation.md)、[复现实验](tools/quality/README.md)和[第三方许可](THIRD_PARTY.md)。
