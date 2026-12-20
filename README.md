# lynx-voice

面向 Linux（Wayland + `niri` + `fcitx5`）的低延迟语音输入工具，UI 基于 [`lynx-rust`](../lynx-rust) 构建（零 JS 运行时，原生 `zwlr_layer_shell_v1` 透明悬浮胶囊）。

## 预览

| 聆听中（7 柱 EMA 对称声波） | 错误提示（仅真出错时出现） |
| --- | --- |
| ![Listening](docs/images/pill-listening.png) | ![Error](docs/images/pill-error.png) |

- 日常闲置：`Idle` 完全 `unmap` 隐藏，桌面零浮窗。
- 说话 / 识别：始终保持同一颗 `168×40` 椭圆胶囊，**无 `"处理中"` / `"已输入"` 噪音闪烁**；实时文字通过 `fcitx5` `preedit` 直接出现在光标处，完成即 `commitString` 上屏并立即隐藏胶囊。
- 控制台（按需打开，保留开发与基准数据）：

![Dashboard](docs/images/dashboard.png)

## 架构方向

采用「**跨平台核心内核 + 平台薄接入层**」分层，后续扩展 macOS / Windows / 移动端时保持内核不变：

- **核心内核（跨平台 Rust）**：会话状态机、音频缓冲与端点控制、ASR 引擎抽象（本地 `x-asr` / 云端长连接池）以及统一 NDJSON 事件协议。
- **UI 层（`lynx-rust`）**：复用同一套极简胶囊组件与状态驱动，仅由宿主 `lynx-host` 提供各平台的透明悬浮层能力。
- **平台接入层（尽量薄）**：只负责平台专属的音频采集、快捷键触发与上屏提交（例如 Linux 侧的 PipeWire + `fcitx5-lynxvoice`；未来 macOS 的 CoreAudio + IMK/CGEvent、Windows 的 WASAPI + TSF/SendInput）。

## 仓库结构

```text
lynx-voice/
├── Cargo.toml                         # Rust workspace (voice-daemon + lynx-voice-ui)
├── crates/
│   ├── voice-daemon/                  # 常驻守护进程 + voice-cli（PipeWire / x-asr / NDJSON IPC）
│   └── lynx-voice-ui/                 # 基于 lynx-rust 的透明悬浮胶囊 + 控制台
├── fcitx5-lynxvoice/                  # 极薄 C++20 fcitx5 Module 插件（无 Qt/DBus/ONNX）
├── scripts/
│   ├── start.sh                       # 一键启动 daemon + 常驻隐藏胶囊 + fcitx5 -r
│   ├── stop.sh                        # 停止 daemon 与胶囊
│   └── run-in-isolated-wayland.sh     # 隔离空 mutter + niri 截图验收脚本
├── bench/                             # 可复现的 ASR 延迟基准与报告
└── docs/                              # 设计稿、端到端结果与隔离 Wayland 说明
```

## 构建与测试

```bash
# 1. Rust workspace (voice-daemon + voice-cli + lynx-voice-ui)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --workspace

# 2. fcitx5-lynxvoice 插件（需要 Fcitx5Core/Config/Utils、cmake、ninja）
cmake -B fcitx5-lynxvoice/build -G Ninja fcitx5-lynxvoice
cmake --build fcitx5-lynxvoice/build
ctest --test-dir fcitx5-lynxvoice/build --output-on-failure
```

## 安装与日常使用

```bash
# 用户态安装 fcitx5-lynxvoice 到 ~/.local/lib/fcitx5/（不修改 /usr 或现有 vinput 配置）
./fcitx5-lynxvoice/install-user.sh

# 启动（自动等待 x-asr 预热完成后拉起隐藏胶囊与 fcitx5）
./scripts/start.sh

# 停止
./scripts/stop.sh
```

- 默认快捷键：**按住 `F8` 说话、松开直接上屏**（`Esc` 取消），避免与 `fcitx5-vinput`（`Control_R`）或拼音 `Shift` 冲突。
- 修改触发键或模式：编辑 `~/.config/fcitx5/conf/lynxvoice.conf`（`TriggerKey` 须使用 `[TriggerKey]\n0=...` INI 节格式，`TriggerMode=Hold|Toggle`）。
- 若要开机自动加载用户态 `.so`，在会话环境中设置：
  `FCITX_ADDON_DIRS=/usr/lib/fcitx5:$HOME/.local/lib/fcitx5`

## 常用命令

```bash
# 打开按需控制台（开发/基准调试）
cargo run --release -p lynx-voice-ui -- --mode dashboard

# 实时查看守护进程状态或事件流
./target/release/voice-cli status
./target/release/voice-cli watch

# 隔离空 Wayland 截图测试（不影响当前桌面）
./scripts/run-in-isolated-wayland.sh --out out.png --delay-secs 2.5 -- \
  ./target/release/lynx-voice-ui --mode pill --transparent --state listening
```

## 依赖说明

- **LynxEngine Linux SDK**：`lynx-voice-ui` 通过相对路径依赖 `../lynx-rust`，运行时自动向上查找 `.deps/lynx-sdk/current/linux/{liblynx.so,icudtl.dat}`（该目录已 `.gitignore`）。
- **本地 ASR 模型**：`voice-daemon --engine xasr` 运行时加载 `/usr/lib/fcitx5-vinput/libsherpa-onnx-c-api.so`（1.13.8）与本机 `x-asr-960ms` 模型，支持 800ms 尾静音自动补零防止尾词截断。
- **性能与设计文档**：见 [bench/REPORT.md](bench/REPORT.md)、[docs/e2e-results.md](docs/e2e-results.md)、[docs/design.md](docs/design.md) 与 [docs/wayland-env.md](docs/wayland-env.md)。

## License

Apache-2.0（`voice-daemon` / `lynx-voice-ui` / 根仓库）
