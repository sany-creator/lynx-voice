# LynxVoice UI/UX Design Spec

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
- **尺寸**：逻辑像素 `420 × 104`（外边距 `9px 10px`，胶囊本体 `400 × 86`，圆角 `22px`）。
- **结构**：
  1. **顶栏状态条（19px）**：左侧 `状态圆点 + 中文状态 + 引擎短标签`；右侧 `快捷键 / TTFP / 尾延迟 / 错误码` 徽章。
  2. **主体内容区（39px）**：左侧 `34×34` 几何图标槽；右侧文字/按钮槽。
  3. **底部状态轨（3px）**：随录音 → 流式 → 精修 → 完成推进至 100%。
- **6 个确定性状态（支持 `--state` 直接渲染验证）**：

| State | Visual Accent | Leading Glyph | Primary Content | Metric Badge |
| --- | --- | --- | --- | --- |
| `idle` | Slate `#64748B` | CSS 麦克风圆标 | `按住快捷键开始语音输入` | `Alt+Space` |
| `listening` | Emerald `#10B981` | 5 柱动态电平条 | `正在收音，请直接说话…` | `00.8s · -42 dB` |
| `streaming` | Cyan `#22D3EE` | 5 柱流式电平条 | **已确认白字** + *青色 partial* `"就是平凡的啊..."` | `TTFP 184ms · 01.9s` |
| `correcting` | Amber `#F59E0B` | 三阶精修光条 | 灰白前文 + 琥珀色纠偏段 | `2-pass 精修中` |
| `done` | Emerald `#10B981` | `OK` 徽章 | `"这个是频繁的啊，不认识记下来，frequently，频繁的。"` | `尾延迟 310ms` |
| `error` | Crimson `#F43F5E` | `!` 告警圆标 | `连接超时，请重试或切换本地 x-asr` + `重试` 按钮 | `WS 1006 断开` |

### 2.2 Dashboard（控制台 / 设置与基准视图）
- **尺寸**：逻辑像素 `720 × 560`（最小 `680 × 520`）。
- **四区布局**：
  1. **顶部标题栏（40px）**：`LV` 渐变徽标、当前状态 pill、`模拟回放 2.wav` 主操作按钮。
  2. **悬浮胶囊实时预览区（124px）**：内嵌复用 `OverlayPillCard`，右侧 6 个状态快捷切换按钮（`就绪 / 收音 / 流式 / 精修 / 完成 / 异常`）。
  3. **中层双栏配置（162px）**：
     - 左：**ASR 识别引擎**（`Doubao 长连接` / `本地 x-asr (960ms)` / `混合模式`），切换时实时联动延迟预算图。
     - 右：**上屏提交策略**（`剪贴板 + 粘贴` / `wtype` / `Fcitx5 桥接规划`）。
  4. **底层双栏分析与历史（弹性填充 ≥176px）**：
     - 左：**延迟预算拆解条形图**（总览堆叠条 + `冷启动` / `TTFP 首字` / `流式抖动` / `尾延迟` 四项独立横向条）。
     - 右：**近期转写记录**（可滚动列表，每条显示时间、引擎、pass 数、TTFP/尾延迟与完整转写文本）。

---

## 3. Real `2.wav` Replay Timeline (`--simulate-replay`)

采用纯 `std::thread` + `LynxBridge::post_with_context` + generation counter（零 tokio 依赖，重复点击可安全抢占旧任务）：

| Elapsed | State | Transcript Progression | Badge |
| ---: | --- | --- | --- |
| 0 ms | `listening` | *(收音起始)* | `00.0s · 收音` |
| 420 ms | `listening` | *(语音能量抬升)* | `00.4s · 收音` |
| 980 ms | `streaming` | *(partial)* `就是平凡的啊...` | `TTFP 184ms` |
| 1800 ms | `streaming` | **这个是频繁的啊，** + *不认识记下来* | `01.8s · 流式` |
| 2650 ms | `streaming` | **这个是频繁的啊，不认识记下来，** + *frequently 频繁的* | `02.7s · 流式` |
| 3330 ms | `correcting` | 这个是频繁的啊，不认识记下来，**frequently，频繁的。** | `2-pass 精修中` |
| 3640 ms | `done` | `这个是频繁的啊，不认识记下来，frequently，频繁的。` | `尾延迟 310ms` |

完成后自动将该次会话置顶写入“近期转写记录”列表。

---

## 4. CLI Verification Flags

```text
lynx-voice-ui [--mode pill|dashboard] [--state idle|listening|streaming|correcting|done|error] [--simulate-replay]
```
- `--mode`: 默认 `dashboard`；`pill` 打开 `340×104` 胶囊视图。
- `--state`: 立即以确定性静态状态渲染（不启动后台定时线程），便于无头 Wayland 截图回归。
- `--simulate-replay`: 启动时自动触发 `2.wav` 全链路时序回放。

## 5. 录音提示窗口

透明录音提示通过 `HostCapabilities` 查询 `WindowPresentation::Overlay` 支持情况。支持时通过 `WindowPresentation::Overlay(OverlayConfig { anchor })` 同时指定悬浮窗及其位置，并独立关闭边框和键盘聚焦。默认在屏幕底部向内偏移 8 个逻辑像素。设置界面和非透明预览保持普通窗口。

Linux 的原生悬浮层需要 EGL 和 Wayland Layer Shell。缺少该能力时，应用选择由系统定位的普通窗口，实际位置、层级和隐藏行为受桌面环境限制。使用 `scripts/test-overlay-lifecycle.sh` 在隔离的 niri 会话中验证原生悬浮层。

### 设置按钮与鼠标离开事件

录音时悬停一秒显示设置按钮。点击后按会话 ID 取消录音，等待服务空闲再打开设置。悬停区域、按钮和图标子节点在窗口隐藏期间保持挂载；只更新位置和透明度。会话切换时使旧的悬停计时器失效。

这个约束来自 Linux SDK `lynx-sdk-fb3beae2-1e73d636` 的两份崩溃转储。窗口隐藏时，即使鼠标没动，`PointerEvent::ToLegacyEvent` 也会把 `kRemoveEvent` 转成坐标为零的 `kCancel`。`MouseRegionManager::HandleEvent` 随后向此前命中的控件发送 `MouseLeave`。两份转储都显示，`BaseView::OnMouseEvent` 调用 `GetPointBySelf` 沿父节点递归计算坐标时，子节点已脱离界面树，父节点的虚函数表指针已失效。两组父子尺寸分别对应按钮与悬停区、图标内圆与图标容器。具体释放顺序尚未复现。调试时应同时检查命中节点和父节点的生命周期。

回归测试需要 `dbus-python` 和默认的 1280×720 隔离显示器。在仓库根目录运行：

```bash
scripts/run-in-isolated-wayland.sh --log target/settings-regression.log --delay-secs 16 -- python scripts/test-overlay-settings.py
grep 'PASS: settings cycle' target/settings-regression.log
```

确认三轮均通过。测试使用模拟录音，点击后将鼠标保持在按钮上，等待设置窗口出现再关闭。悬浮窗由测试单独启动，逐轮验证同一进程存活，避免自动拉起掩盖崩溃。
