# Repository Guidelines (`lynx-voice`)

## 产品视角与 UX 原则（Product-First）

本项目是给终端用户日常使用的语音输入工具，**不是开发者调试台**。任何新增或修改的用户可见内容（CLI 输出、GUI 界面、设置项、输入法插件描述、错误提示、README）都必须站在**第一次使用它的用户**角度设计：

- **少解释、低心智负担**：不要向用户展示内部架构、进程/协议名（`daemon`、`pill`、`NDJSON`、`x-asr`、`Preedit`）、回落策略、日志路径或基准数据。CLI 正常执行时只输出一行简洁结果；细节留给 `--raw` / `logs`。
- **安静克制**：闲置时完全隐藏，零桌面存在感；说话时只展示呼吸圆点、声波与必要反馈，**不闪烁 `"处理中"` / `"已输入"` 等高频噪音状态**；云端回落本地应静默完成，仅真正出错或缺失必要依赖时才提示。
- **绝不做假控件**：设置面板中的每个开关、按钮、选项都必须**真实读写配置文件并即时生效**。开发调试、状态机预览或样例回放放到 CLI flag，绝不混入默认用户界面。
- **禁止硬编码快捷键**：用户可见的提示文字、脚本输出与界面文案不得写死 `F8`；必须从配置文件（`lynxvoice.conf` 的 `[TriggerKey]`）动态读取真实快捷键（仅在用户尚未配置时以 `F8` 作为默认值）。
- **说人话，语种统一**：界面与命令行统一使用简洁自然的中文，避免中英混杂的极客术语。错误提示说明“发生了什么”而非内部错误码（如 `"服务已断开"`、`"文字输入失败"`、`"麦克风无响应"`）。

## 架构边界（跨平台核心 + 薄接入层）

1. **核心内核（跨平台 Rust，`crates/voice-daemon`）**：
   - 会话状态机、音频缓冲与端点控制（含松键尾音排空与短按误触取消）、统一 `AsrEngine` 注册抽象（当前内置纯 Rust 豆包流式后端，仅依赖系统 `libopus.so.0`）以及 NDJSON 事件协议。
   - 保持零凭据入库：运行时自动注册的设备身份仅写入 `$XDG_DATA_HOME/lynx-voice/`（`0600` 权限），绝不读取外部 `vinput` 目录，也绝不打印、记录或提交任何密钥、Token 或个人配置。
2. **统一入口与 UI 层（`crates/lynx-voice` / `crates/lynx-voice-ui`）**：
   - 单一可执行文件 `lynx-voice`：CLI 命令与常驻 `serve` 模式共用入口；常驻进程主线程运行 UI 事件循环，后台线程运行语音服务，设置面板是同一事件循环中的第二个窗口。
   - UI 库提供悬浮胶囊与真实用户设置面板；不在 UI 层重复业务状态机或硬编码测试数据。
3. **平台接入层（尽量薄）**：
   - 只负责平台专属的音频采集、全局触发键与光标处上屏提交（Linux 侧为 PipeWire + `fcitx5-lynxvoice`）。

## GitHub 流程与 Spec 编号

- **Issue 先行**：开始新需求、bug fix 或架构调整前，先在 GitHub 仓库创建 Issue，写清背景、目标、范围与验收条件（bug 需包含复现步骤、期望/实际结果和环境）。
- **分支与 PR**：从 `main` 创建独立分支实现，通过 PR 合并；PR 正文用 `Closes #N` 或 `Fixes #N` 关联对应 Issue。除用户明确要求外，不直接向 `main` 提交或推送。
- **Spec 编号**：设计或架构说明统一放在 `docs/specs/NNNN-kebab-case.md`，编号从 `0001` 开始递增且不复用；开头注明关联 Issue，新增或修改后同步更新 `docs/specs/README.md` 索引。
- **模板**：Issue 与 PR 描述使用 `.github/` 下对应模板；跨平台改动需在 PR 中列出各平台的验证范围与未验证项。

## 开发、测试与验证规范

- **UI 测试必须隔离**：Linux GUI 检查一律通过 `scripts/run-in-isolated-wayland.sh` 或 `scripts/test-overlay-lifecycle.sh` 在无头隔离 `niri` 中运行，**禁止往用户真实桌面弹出测试窗口**。
- **验证悬浮层真实层级**：任何涉及隐藏/重显示或 `layer-shell` 的修改，必须跑 `scripts/test-overlay-lifecycle.sh`，强制断言多轮 `隐藏 → 弹出 → 隐藏 → 再弹出` 后 `niri msg layers` 始终停留在 **`Overlay layer`** 且服务日志无运行时错误；设置窗口交互跑 `scripts/test-overlay-settings.py`（经 `scripts/run-in-isolated-wayland.sh`）。
- **后台服务托管**：`lynx-voice` 默认命令拉起自身的隐藏 `serve` 模式，以独立会话运行；CLI 只通过本地 socket 与常驻进程通信。不要再新增 shell 启动脚本。
- **改完自动重启并核验**：涉及运行逻辑或配置的改动完成后，必须重新构建发布版并安装到 `~/.local/bin/lynx-voice`（或项目约定位置），执行 `lynx-voice restart`，再单独确认 `lynx-voice status` 处于运行态，且 `$XDG_RUNTIME_DIR/lynx-voice-logs/daemon.log` 无运行时错误。
- **提交边界**：不提交 `.deps/`、`target/`、`build/`、`*.sock`、`*.log` 或任何个人配置/凭据。
