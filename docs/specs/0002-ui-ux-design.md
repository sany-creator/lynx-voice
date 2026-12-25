# Spec 0002: LynxVoice UI/UX 设计

- Issue: —（历史设计文档，迁移自 `docs/design.md`）
- Status: Reference
- Platforms: Linux（历史设计记录，部分内容已被当前 UI 实现替代）

> 低延迟 Linux 语音输入工具界面规范（Wayland + niri，基于 `lynx-dioxus` + LynxEngine 渲染）。

## 1. Visual Design Language

### 1.1 Aesthetic Direction
- **Glass-feel dark capsule**: 面向开发者桌面（niri 平铺窗口管理器）的深色半透明感胶囊风格，信息密度高但视觉噪音极低。
- **Color system**:
  - 桌面模拟背板（当前 `softbuffer` 无 alpha 通道）：`#090C11`（`BACKDROP_HEX`）
  - 卡片底色：`#111620` (`SURFACE_CARD`) / 浮层：`#171D2A` (`SURFACE_ELEVATED`) / 内嵌底槽：`#0D1119` (`SURFACE_SUBTLE`)
  - 胶囊渐变：`linear-gradient(160deg, #181E2B, #10151F)` + 1px 语义化描边 + 阴影 `0 10px 26px rgba(0,0,0,0.62)`
  - 文字层级：`#F1F5F9`（主） / `#CBD5E1`（次） / `#8B97AB`（弱） / `#5C687D`（提示）
- **Semantic state accents**:
  - `idle`（就绪）：Slate `#64748B`
  - `listening`（聆听中）：Emerald `#10B981`
  - `streaming`（流式识别）：Cyan `#22D3EE`（已确认文字白色加粗，in-flight partial 柔和青色 `#67E8F9`）
  - `correcting`（二次精修）：Amber `#F59E0B`（twopass/threepass 语境纠偏高亮 `#FCD34D`）
  - `done`（已上屏）：Emerald `#10B981` + `OK` 徽章 + `尾延迟 310ms`
  - `error`（识别失败）：Crimson `#F43F5E` + 失败原因 + 内联 `重试` 按钮

### 1.2 Typography & Glyph Safety (Linux Skia)
- **Explicit font**: LynxEngine Linux SDK 禁用 Fontconfig，仅扫描 `/usr/share/fonts/`，默认 fallback 偏向拉丁字体。
- 本机已验证 `/usr/share/fonts/noto-cjk/` 完整安装 `Noto Sans CJK SC`（Regular / Bold 等 7 个字重）。
- 所有文本容器与 `span`/`p`/`button` 均显式指定 `font_family: "Noto Sans CJK SC"`，字重收敛为 `"normal"` / `"bold"`，避免依赖系统 Emoji 字体——状态图标（麦克风、音量柱、精修光条、完成与告警徽章）全部采用纯 CSS 几何图形绘制，保证零豆腐块。

### 1.3 Layout Discipline
- 所有容器使用 Flexbox + 显式 `margin_right` / `margin_bottom`（规避引擎差异，与 `examples/lynx-explorer` 一致）。
- 胶囊底部设计 3px 进度/状态轨道（`transition: width 0.25s ease`），让状态推进无需读字即可被余光感知。

---

## 2. Views

### 2.1 Overlay Pill（悬浮录音胶囊）
- 透明画布 `340 × 176`，胶囊本体 `164 × 38`、`19px` 圆角；录音时显示呼吸圆点、7 柱声波与计时，识别中最多显示三行实时文字。
- 进入与退出使用淡入/淡出与轻微上浮/下沉；鼠标悬停一秒后右侧出现设置按钮，点击会先取消当前录音再打开设置窗口。
- 错误状态显示简短提示并在自动隐藏前允许点击关闭。

### 2.2 Settings（设置面板）
- 普通可聚焦窗口，Linux 默认 `440 × 564`、macOS 默认 `440 × 520`，与胶囊共用同一 UI 事件循环。
- 支持修改快捷键、按住/点按模式、识别模式与实时文字显示；所有修改直接读写 `lynxvoice.conf`。同一时间最多存在一个设置窗口，关闭后再次打开会复用槽位。

---

## 4. 统一入口与调试

```text
lynx-voice [start|ensure|stop|restart|status|settings|logs]
```

`lynx-voice` 是统一可执行文件。默认命令在后台拉起自身隐藏的 `serve` 模式：主线程运行平台 UI 事件循环，后台线程运行语音服务和本地 IPC，设置窗口也在同一事件循环中打开。`ensure` 供 fcitx5 插件按需拉起服务，`status` 和设置打开都通过本地 socket 与常驻进程通信。CLI 不参与音频与识别流程，只作为命令客户端。`ctl` 保留录音控制、回放和事件监听，用于隔离 Wayland 回归测试。

## 5. 录音提示窗口

透明录音提示通过 `HostCapabilities` 查询 `WindowPresentation::Overlay` 支持情况。支持时通过 `WindowPresentation::Overlay(OverlayConfig { anchor })` 同时指定悬浮窗及其位置，并独立关闭边框和键盘聚焦。默认在屏幕底部向内偏移 8 个逻辑像素。设置界面是同一 UI 事件循环中的第二个普通窗口。

Linux 的原生悬浮层需要 EGL 和 Wayland Layer Shell。缺少该能力时，应用选择由系统定位的普通窗口，实际位置、层级和隐藏行为受桌面环境限制。使用 `scripts/test-overlay-lifecycle.sh` 在隔离的 niri 会话中验证原生悬浮层。

### 设置按钮与鼠标离开事件

录音时悬停一秒显示设置按钮。点击后按会话 ID 取消录音，等待服务空闲再打开设置。悬停区域、按钮和图标子节点在窗口隐藏期间保持挂载；只更新位置和透明度。会话切换时使旧的悬停计时器失效。

这个约束来自 Linux SDK `lynx-sdk-fb3beae2-1e73d636` 的两份崩溃转储。窗口隐藏时，即使鼠标没动，`PointerEvent::ToLegacyEvent` 也会把 `kRemoveEvent` 转成坐标为零的 `kCancel`。`MouseRegionManager::HandleEvent` 随后向此前命中的控件发送 `MouseLeave`。两份转储都显示，`BaseView::OnMouseEvent` 调用 `GetPointBySelf` 沿父节点递归计算坐标时，子节点已脱离界面树，父节点的虚函数表指针已失效。两组父子尺寸分别对应按钮与悬停区、图标内圆与图标容器。具体释放顺序尚未复现。调试时应同时检查命中节点和父节点的生命周期。

回归测试需要 `dbus-python` 和默认的 1280×720 隔离显示器。在仓库根目录运行：

```bash
scripts/run-in-isolated-wayland.sh --log target/settings-regression.log --delay-secs 22 -- python scripts/test-overlay-settings.py
grep 'PASS: settings cycle' target/settings-regression.log
```

确认三轮均通过。测试使用模拟录音，点击后将鼠标保持在按钮上，等待设置窗口出现再关闭。统一进程由测试直接启动，逐轮验证同一进程存活，避免自动拉起掩盖崩溃。
