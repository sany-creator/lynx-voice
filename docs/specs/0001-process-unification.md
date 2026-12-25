# Spec 0001: 统一进程架构（CLI + 常驻服务 + UI）

- Issue: [#1](https://github.com/sany-creator/lynx-voice/issues/1)
- PR: [#2](https://github.com/sany-creator/lynx-voice/pull/2)
- Status: In review
- Platforms: Linux, macOS（Windows legacy 不在本次范围）

## 1. 背景

旧结构由三个可执行文件和 shell 脚本拼装：

```text
scripts/lynx-voice → scripts/start.sh / stop.sh
  ├─ voice-daemon
  │    └─ lynx-voice-ui --mode pill（子进程，由 supervisor 拉起/重启）
  └─ voice-cli（控制与事件监听）
```

问题：

- 启动、停止、重启、环境变量、日志和平台差异散落在 `scripts/` 中。
- UI、语音服务、CLI 通过 socket 通信，但需要三个二进制和进程间监管。
- 设置窗口会再启动一个 `lynx-voice-ui --mode settings` 进程，并用单实例锁避免重复。
- 本地开发依赖同级 `../lynx-rust` 与 `.deps` 缓存，构建和运行都容易漂移。

## 2. 目标

统一为单个可执行文件 `lynx-voice`：

```text
lynx-voice
├─ CLI 模式（短生命周期）
│  start / ensure / stop / restart / status / settings / logs
├─ serve 模式（隐藏内部命令，常驻进程）
│  ├─ 主线程：平台 UI 事件循环（胶囊 + 设置窗口）
│  ├─ 后台线程：语音服务（录音 / ASR / 会话状态机 / 本地 socket）
│  └─ 本地 NDJSON socket：供 CLI、fcitx5 插件和测试通信
└─ ctl 模式（默认隐藏，隔离测试用的控制/回放入口）
```

原则：

- 主线程归平台 UI（macOS AppKit / Linux Wayland / Windows 消息循环），daemon 不占主线程。
- CLI 只作为命令壳，不参与音频与识别；需要后台服务时拉起同一个可执行文件的 `serve` 模式。
- 删除 shell 启动脚本，生命周期逻辑进入 Rust。
- 设置窗口是常驻进程 UI 事件循环里的第二个窗口，不再单独起进程。
- 外部协议保持兼容：fcitx5 插件仍使用本地 socket 的 `start/stop/cancel/status`；新增 `{"cmd":"settings"}` 请求打开设置窗口。
- Linux/macOS 构建依赖只使用 crates.io 发布的 Lynx 组件，不再引用本地 `../lynx-rust` 源码。

## 3. 代码结构与职责

| 路径 | 职责 |
| --- | --- |
| `crates/lynx-voice/` | 统一入口二进制：CLI 命令、`serve` 生命周期、PID 文件、后台线程、LaunchServices 启动 |
| `crates/lynx-voice-ui/` | UI 库：胶囊与设置面板、系统事件监听、设置窗口生命周期；`runtime.rs` 是常驻 UI runtime |
| `crates/voice-daemon/` | 语音服务库：会话状态机、ASR、IPC server、`DaemonHooks` |
| `crates/voice-config/` | 配置解析与保存 |
| `scripts/build-macos-app.sh` | 打包并签名 `build/LynxVoice.app`（单二进制 + SDK 资源） |
| `scripts/test-overlay-lifecycle.sh` | Linux 隔离 Wayland 生命周期回归 |
| `scripts/test-overlay-settings.py` | Linux 隔离 Wayland 设置窗口回归 |

已删除：

- `scripts/lynx-voice`
- `scripts/start.sh`
- `scripts/stop.sh`
- `crates/voice-daemon/src/ui.rs`（旧 UI 子进程 supervisor）
- `crates/voice-daemon/src/unix_main.rs`、`unix_cli.rs`
- `crates/lynx-voice-ui/build.rs` 中访问本地 `../lynx-rust/.deps` 的逻辑（被 crates.io 获取逻辑替代，路径仍为 `crates/lynx-voice-ui/build.rs`）

## 4. 关键实现约束

### 4.1 crates.io 依赖与 SDK 资源

- `lynx-voice` / `lynx-voice-ui` 依赖 `lynx-host = "0.3.0"`、`lynx-dioxus = "0.3.0"`、`lynx-css-build = "0.3.0"`，均来自 crates.io。
- 不允许在运行时从可执行文件向上扫描 `lynx-rust` 目录或写 `LYNX_DYLIB_PATH`；已移除 `configure_sdk_env()`。
- `lynx-host` 构建脚本自动下载预编译 Lynx SDK 到 Cargo `OUT_DIR`。
- `lynx-voice-ui/build.rs` 在 `LYNX_CSSC` / `LYNX_CACHE_DIR` 不可用时，从同一官方 GitHub Release tag 下载 `lynx-cssc` 到 `OUT_DIR`，仅用于编译 `src/pill.css`。
- macOS 打包脚本从 `target/release/build/lynx-host-*/out/lynx-sdk/*/` 收集 `libLynx.dylib` 和 `icudtl.dat` 放入 app bundle。

### 4.2 主线程与后台线程

- `lynx_voice_ui::run_pill_ui()` 调用 `lynx_host::run()`，在主线程运行 UI 事件循环。
- `run_pill_ui()` 在胶囊窗口创建后通过回调把 `HostApp` 交给 `crates/lynx-voice`；后者在名为 `voice-daemon` 的线程运行 `run_daemon_with_hooks()`。
- daemon 线程结束后：
  - 正常退出：释放 PID 文件，调用 `close_all_windows()` 关闭胶囊和设置窗口，等待 UI 主线程自然退出。
  - 错误或 panic：记录错误、清理 socket/PID，退出码为 1。
- 不允许从后台线程调用 AppKit/主线程专属 API。

### 4.3 生命周期与进程控制

- `lynx-voice start` / `ensure`：
  - `serve` 启动时原子 claim `<socket>.pid`（写入临时文件后 `hard_link` 到目标路径），重复 `serve` 发现另一个存活的 `lynx-voice` 会以成功码退出，不重复启动 UI。
  - 父进程即使看到子进程提前退出（例如重复实例退出 0），也会继续轮询 socket 到最多 5 秒。
  - 启动失败（非 0 退出）返回错误信息；不把致命错误吞成 0。
- Linux 使用 `setsid` 直接启动自身 `serve`。
- macOS 必须通过 LaunchServices 启动 app bundle：
  - 当前可执行文件在 `.app` 内则找到该 bundle；否则在可执行文件祖先目录附近寻找 `build/LynxVoice.app`。
  - 使用 `open -n -g --stdout <log> --stderr <log> <app> --args serve ...`。
  - 找不到 `.app` 时返回明确错误，不裸 `setsid` 启动 Mac 服务。
- `stop`：
  - 先向 socket 发送 `Shutdown`，等待目标 PID 真正退出，而不是只看 socket 文件。
  - 若启动中（PID 已写入但 socket 尚未 bind）或进程卡死，等待超时后升级 `SIGTERM`，再升级 `SIGKILL`。
  - 僵尸进程视为已退出。
  - 清理 socket 与 PID 文件。
- daemon 线程用 `catch_unwind` 捕获 panic；PID 文件内容只在仍属于当前进程时删除。

### 4.4 设置窗口生命周期

- `open_settings_window(&HostApp)` 只保存一个设置窗口槽位，不单独起进程。
- 状态包含：

```rust
handle: Option<WindowHandle>
opening: bool
mounted: bool
requested_at: Option<Instant>
generation: u64
```

- 不持有 mutex guard 跨 `HostApp::open()`、`handle.close()` 调用。
- `SettingsApp` 挂载成功后在 UI 主线程的 `use_effect` 中：
  - 调用 `mark_settings_mounted(generation)` 确认窗口真实创建；
  - macOS 上在这里切换到 `Regular` activation policy。
- 设置窗口关闭回调按 generation 清理对应槽位；macOS 上恢复 `Accessory` policy。
- 异步打开失败/文件未挂载时，2 秒后允许下一次点击清理 stale handle 并重新尝试。
- macOS 的 keeper window（透明保活窗口，避免隐藏唯一窗口时 AppKit 退出）只在 `run_pill_ui()` 启动时创建一次，不在每次关闭设置时创建。
- 点击胶囊设置按钮：先取消当前录音并等待 idle，再发送 `{"cmd":"settings"}`；CLI `lynx-voice settings` 执行同样的等待逻辑。

### 4.5 协议与 hooks

- `voice-daemon` 新增 `DaemonHooks { on_settings: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>> }`。
- 协议新增 `Command::Settings`（NDJSON `{"cmd":"settings"}`）。
- 成功返回 `status` event；hook 缺失或失败返回 `error` event，CLI/UI 必须把失败作为错误处理。
- `request_settings(None)` 只在录音非活动、idle 或目标 session 结束时继续；不会被其他 session 事件提前打断。
- 外部 NDJSON 协议和 fcitx5 插件的 `start/stop/cancel/status` 不变。

## 5. 待 macOS Agent 验证的事项

当前修复是在 Linux 上完成的；以下项目无法在 Linux 验证，必须在 Mac 真机/虚拟机运行：

### 5.1 构建与打包

1. 确认没有本地 `../lynx-rust` 也能构建：

   ```bash
   ls -ld .deps ../lynx-rust 2>/dev/null || true
   cargo build --release --workspace
   ```

   期望：
   - 使用 crates.io 的 `lynx-host` / `lynx-dioxus` / `lynx-css-build` 0.3.0；
   - 自动下载 macOS SDK 到 `target/release/build/lynx-host-*/out/lynx-sdk/...` 和 `lynx-cssc` 到 `target/release/build/lynx-voice-ui-*/out/...`；
   - `cargo test --release --workspace` 通过（包括 `runtime.rs` 下的 macOS headless pill 测试）。

2. 打包并检查 app bundle：

   ```bash
   ./scripts/build-macos-app.sh
   plutil -p build/LynxVoice.app/Contents/Info.plist
   codesign --verify --deep --strict build/LynxVoice.app
   ls -l build/LynxVoice.app/Contents/MacOS/ build/LynxVoice.app/Contents/Frameworks/ build/LynxVoice.app/Contents/Resources/
   ```

   期望：
   - `CFBundleExecutable` 为 `lynx-voice`；
   - `Contents/MacOS/lynx-voice` 可执行；
   - `Contents/Frameworks/libLynx.dylib` 和 `Contents/Resources/icudtl.dat` 存在；
   - 二进制内嵌 `__TEXT,__info_plist`（可用 `otool -l build/LynxVoice.app/Contents/MacOS/lynx-voice | grep -A2 __info_plist` 检查）；
   - `serve` 通过 `open` 启动的是 app 实例而不是裸 CLI 进程（用 `ps -axo pid,command | grep lynx-voice` 和 `lsappinfo` 检查路径和 bundle 归属）。

### 5.2 TCC 权限与进程模型

1. `open build/LynxVoice.app` 启动服务。
2. 确认麦克风、辅助功能权限提示归属 `LynxVoice.app`（不是 Terminal / Python / 裸二进制）。
3. 在文本编辑器按住快捷键录音、松开上屏；确认 `lynx-voice status` 显示运行中。
4. 从 app bundle 内执行 `settings` 或用 CLI 触发时，确认不会出现两个独立的 UI pill 进程。

### 5.3 设置窗口与 activation policy

1. 录音中悬停胶囊 1 秒，右侧出现设置按钮；点击后：
   - 当前录音取消；
   - 设置窗口作为同一进程的第二个窗口出现；
   - 进程 PID 与常驻 `serve` 相同。
2. 设置窗口打开期间检查 activation policy 为 `Regular`（可聚焦、菜单/Dock 行为符合旧 settings 窗口）。
3. 关闭设置窗口后：
   - 回到 `Accessory`（隐藏闲置胶囊行为不变）；
   - 再次悬停点击仍能重新打开设置（连续 5-10 次）；
   - 没有持续出现额外的透明 keeper 窗口/窗口泄漏（可用 Activity Monitor 观察窗口数或调试打印 `NSApp.windows`）。
4. 模拟异常：强制使设置窗口创建失败或 2 秒内不挂载，确认再次点击可以恢复而不是永久卡住（若 Mac Agent 有调试手段）。
5. 录音中点击设置后确认待提交文本不会输入到错误窗口；取消后状态回到 idle 再打开设置。

### 5.4 生命周期

1. `lynx-voice stop` 后确认进程真正退出（`ps` 无残留）、socket 和 `.pid` 清理。
2. 启动后立刻 `lynx-voice stop`（启动竞态）：确认进程被杀掉而不是继续启动。
3. 并发执行两个 `lynx-voice ensure`：两个命令都应成功，最终只有一个常驻进程和一个 pill 窗口。
4. `lynx-voice settings` 在服务未运行时应自动拉起服务并打开设置窗口。

## 6. 已完成的 Linux 验证（作为回归基线）

在 Linux 隔离 headless `niri` 环境已通过：

```bash
cargo test --release --workspace
cargo clippy --workspace --all-targets -- -D warnings
scripts/test-overlay-lifecycle.sh
scripts/run-in-isolated-wayland.sh --log target/settings-unified-final.log --delay-secs 22 -- python scripts/test-overlay-settings.py
```

覆盖：

- 60 项单元测试；
- 胶囊多轮显示/隐藏、快速连点、退场打断、Overlay layer 保持、统一进程干净退出；
- 三轮悬停点击设置 + 关闭后再录音 + CLI `settings` + 停止；
- 隔离环境手动验证：仅 `--socket` 默认执行 `start`、并发 `ensure`、启动瞬间 `stop`、缺参数不 panic、停止清理 socket/PID。

## 7. 已知未统一/非本次范围

- Windows 仍保留旧三二进制布局，通过 `legacy-windows` feature gate 隔离；本次只保证 Linux/macOS 统一入口。Windows 构建脚本已更新为显式开启该 feature，但本次未在 Windows 运行验证。
- Linux/macOS 的 SDK 下载预编译二进制来自 `lynx-host` / `lynx-css-build` 对应的官方 GitHub Release；这里“不依赖本地源码”指不依赖 `../lynx-rust` checkout，不是禁止下载预编译运行时资源。
- Linux 的隔离测试脚本不会在 macOS 上直接运行；Mac Agent 需要按第 5 节人工/脚本验证。
