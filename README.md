# lynx-voice

macOS（Apple Silicon）、Linux 和 Windows x64 语音输入工具。按住配置的快捷键说话，松开直接上屏，平时零打扰。

Windows 使用 [TSF 语音文本服务](windows/README.md) 实现行内预编辑。安装、构建和测试请参阅 [Windows 说明](windows/README.md)。下面的 Fcitx5 操作适用于 Linux。

## 预览

<img src="docs/images/pill-listening-v2.png" alt="LynxVoice listening pill" width="380" />

## macOS（Apple Silicon）

```bash
brew install opus
cargo build --release --workspace
./scripts/lynx-voice
```

首次启动时系统会请求**麦克风**和**系统与 App 保护覆盖**（旧版 macOS 为“辅助功能”）权限。请到“系统设置 → 隐私与安全性 → 麦克风 / 系统与 App 保护覆盖”中，添加并勾选 `build/LynxVoice.app`（服务从应用包内运行）。之后在任意输入框按住快捷键说话，松开直接上屏（`Esc` 取消）；不在输入框内时按快捷键不会触发。识别过程中会在胶囊下方显示最多三行实时文字，可在设置中关闭“悬浮窗显示实时文字”。默认快捷键是 `F8`；Mac 笔记本可能需要配合 `Fn`，也可以在 `./scripts/lynx-voice settings` 里改成右 Control 或右 Option。

构建脚本会在 `~/Library/Application Support/LynxVoice/macos-signing/` 生成一次本地开发签名证书并复用，因此首次授权后重新编译不需要再次添加权限（删除该目录或使用不同签名身份后需要重新授权）。

配置保存在 `~/Library/Application Support/LynxVoice/lynxvoice.conf`。

## Linux 快速开始

```bash
# 安装 Fcitx5 插件
./fcitx5-lynxvoice/install-user.sh

# 启动 / 停止 / 状态
lynx-voice
lynx-voice stop
lynx-voice status
```

在任意输入框**按住快捷键说话、松开上屏**（`Esc` 取消，默认 `F8`，可在设置面板修改）。

## 架构方向

识别引擎和界面组件由各平台共享，平台适配负责音频采集、触发和文本提交。

- **核心内核（跨平台 Rust）**：会话状态机、音频缓冲与端点控制、统一 `AsrEngine` 接口（当前内置纯 Rust 豆包流式引擎）以及统一 NDJSON 事件协议。
- **UI 层（`lynx-rust`）**：复用同一套极简胶囊组件与状态驱动，仅由宿主 `lynx-host` 提供各平台的透明悬浮层能力。
- **平台接入层** 使用 macOS 的系统音频、全局快捷键与文字输入能力，Linux 的 PipeWire 和 `fcitx5-lynxvoice`，或 Windows 的 WinMM 和 `tsf-lynxvoice`。Windows 通过输入法接收快捷键，仅在可编辑的输入框内启动录音。

## 仓库结构

```text
lynx-voice/
├── Cargo.toml                         # Rust workspace (voice-daemon + lynx-voice-ui)
├── crates/
│   ├── voice-daemon/                  # 常驻守护进程 + voice-cli（PipeWire / 内置豆包流式 / NDJSON IPC）
│   └── lynx-voice-ui/                 # 基于 lynx-rust 的透明悬浮胶囊 + 设置面板
├── fcitx5-lynxvoice/                  # 极薄 C++20 fcitx5 Module 插件（无 Qt/DBus/ONNX）
├── scripts/
│   ├── lynx-voice                     # 统一 CLI 入口（start / ensure / stop / restart / settings / status / logs）
│   ├── start.sh                       # 启动后台服务（自动拉起并监管隐藏胶囊）
│   ├── stop.sh                        # 停止后台服务与胶囊
│   ├── build-macos-app.sh             # 构建并本地签名 build/LynxVoice.app
│   ├── test-overlay-lifecycle.sh      # 隔离 Wayland 气泡生命周期回归脚本
│   └── run-in-isolated-wayland.sh     # 隔离空 mutter + niri 截图验收脚本
└── docs/                              # 设计稿与端到端结果说明
```

## 构建与测试

```bash
# 1. Rust workspace (voice-daemon + voice-cli + lynx-voice-ui)，Linux / macOS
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
# 用户态安装 fcitx5-lynxvoice 到 ~/.local/lib/fcitx5/
./fcitx5-lynxvoice/install-user.sh

# 启动（自动完成引擎预热后拉起隐藏胶囊与 fcitx5）
./scripts/start.sh

# 停止
./scripts/stop.sh
```

- 默认快捷键：**按住 `F8` 说话、松开直接上屏**（`Esc` 取消）。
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

- **LynxEngine SDK**：`lynx-voice-ui` 通过相对路径依赖 `../lynx-rust`，构建后会自动准备 `.deps`（已 `.gitignore`），运行时从 `.deps/lynx-sdk/current/{linux,macos,windows}/` 读取对应内核资源。
- **音频编码库**：内置豆包流式引擎运行时动态加载系统 `libopus`（macOS 可用 `brew install opus`，也可通过 `LYNX_VOICE_LIBOPUS_PATH` 或 `--libopus` 覆盖），无需 Python 或外部 `vinput` 脚本。
- **性能与设计文档**：见 [docs/e2e-results.md](docs/e2e-results.md)、[docs/design.md](docs/design.md) 与 [docs/design-system-v2.md](docs/design-system-v2.md)。

## License

Apache-2.0（`voice-daemon` / `lynx-voice-ui` / 根仓库）
