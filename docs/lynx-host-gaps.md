# `crates/lynx-host` Linux Overlay Gaps & Minimal Patch Proposal

> 以下是实现前的历史提案。现行窗口接口及平台限制见[录音提示窗口](specs/0002-ui-ux-design.md#5-录音提示窗口)。

本文件记录将 **LynxVoice Overlay Pill** 升级为真正的 **Wayland + niri 无焦点悬浮胶囊** 时，`lynx-host` 当前的最小能力缺口与建议补丁（**不修改** `lynx-rust` 源码）。

## 1. 现状定位（已核对源码）

| 缺口 | 代码位置 | 现状 |
| --- | --- | --- |
| 无 `decorations` / `transparent` 配置 | `crates/lynx-host/src/lib.rs:322-344` (`WindowConfig`), `crates/lynx-host/src/linux.rs:1470-1474` | `WindowAttributes::default()` 未调用 `.with_decorations(false)` 或 `.with_transparent(true)`；`WindowConfig` 无对应字段。 |
| `softbuffer` 丢弃 Alpha 通道 | `crates/lynx-host/src/linux.rs:890-898` (`convert_software_frame`) | `RGBA_8888` / `BGRA_8888` 写入 `softbuffer` 时均硬编码为 `0x00RRGGBB`，无法把圆角胶囊外部设为透明。*(注：`linux_egl.rs:254` 已请求 `EGL_ALPHA_SIZE = 8`，EGL 路径天生保留 alpha，只需 compositor 声明透明 surface + 清屏 alpha=0。)* |
| 缺失 `zwlr_layer_shell_v1`（overlay 层 + 非抢焦） | `crates/lynx-host/src/linux.rs:1476-1494` | `WindowPresentation::{Dialog, Sheet}` 在 Linux 仅映射为 `WindowLevel::AlwaysOnTop` 的普通 `xdg_toplevel`；niri 对普通窗口仍会参与焦点管理或平铺/浮动规则，无法做到真正的 overlay layer + `keyboard_interactivity = none`。 |
| 缺失运行期 `WindowHandle` 控制原语 | `crates/lynx-host/src/lib.rs:586-624`, `crates/lynx-host/src/linux.rs:747-760` (`HostCommand`) | `WindowHandle` 仅暴露 `replace()` / `close()` / `take_snapshot_png()`，没有 `set_visible(bool)` / `resize(w, h)` / `set_position(x, y)`，语音工具每次按键都要销毁重建 `LynxView`（破坏冷启动延迟预算）。 |
| Linux 字体管理器重复扫描 `/usr/share/fonts/` *(实测性能瓶颈)* | Prebuilt `liblynx.so` (`platform_linux.cc`, Fontconfig disabled) | `strace` + `gdb` 实测：首帧布局阶段主线程在 `__xstat64`/`munmap` 中反复扫描 `/usr/share/fonts/` 全部子目录（含 306MB `noto-cjk/*.ttc` 与 244MB `TTF/*.ttf`），与 `font_family` 名称无关（`Noto Sans CJK SC` 9.83s / `Source Han Sans CN` 10.01s / `sans-serif` 9.80s / `Noto Sans` 10.02s）。导致 `dashboard` (~65 文本节点) 首帧耗时 **~9.8s**，`pill` (~10 文本节点) **1.05s**，纯 ASCII `calculator` **0.24s**；且 `with_visible(false)` 首帧门控使短超时截图误判为白屏/卡死。 |

## 2. 最小可上游化补丁方案

建议拆为 3 个独立小 PR，保持 `lynx-host` 框架无关：

### Patch A：`WindowConfig` 透明与无边框选项 + `WindowPresentation::Overlay`
在 `crates/lynx-host/src/lib.rs` 增加向后兼容字段（默认保持旧行为）：
```rust
pub struct WindowConfig {
    // ...existing fields...
    /// Whether to draw native window decorations (desktop only; defaults to `true`).
    pub decorations: bool,
    /// Whether the window backing surface preserves per-pixel alpha (defaults to `false`).
    pub transparent: bool,
    /// Hint that the window should avoid stealing keyboard focus (e.g. voice overlay pill).
    pub focusable: bool,
}
```
在 `crates/lynx-host/src/linux.rs` 创建 `WindowAttributes` 时转发：
```rust
attrs = attrs
    .with_decorations(config.decorations)
    .with_transparent(config.transparent);
```
并可选新增 `HostCapabilities::TRANSPARENT` / `HostCapabilities::LAYER_SHELL` 以便应用在不支持时优雅回退到当前深色不透明背板模式（`#090C11`）。

### Patch B：`softbuffer` / Wayland Alpha 合成路径
- 短期（零新依赖）：在 `linux_egl.rs` 路径确认 `egl_surface` 开启透明（配合 `with_transparent(true)` 与 `with_background_color(0x0000_0000)`），使 GL 模式下圆角外像素真正透明。
- `softbuffer` 回退：`softbuffer` 0.4 的 `Buffer` 在 Wayland `wl_shm` 下固定使用 `XRGB8888`（忽略 alpha）。如需 CPU 路径真透明，可在 `linux.rs` 对 `transparent == true` 的窗口直接使用 `wl_shm::Format::Argb8888`（通过 `wayland-client`），或在 README/能力位中明确“真透明仅在 EGL 模式可用”。

### Patch C：可选 `zwlr_layer_shell_v1` 后端（`layer-shell` feature）
针对 niri / Sway / Hyprland 等 wlroots 合成器：
- 使用 `smithay-client-toolkit`（或直接绑定 `zwlr_layer_shell_v1` 协议）为 `Overlay` 窗口创建 `LayerSurface`：
  - `layer = Layer::Overlay`
  - `keyboard_interactivity = KeyboardInteractivity::None`（不打断用户正在输入的编辑器/终端）
  - `anchor = Anchor::BOTTOM` + `margin = (0, 0, 48, 0)`（支持配置屏幕底部居中或跟随光标显示器）
  - `exclusive_zone = 0`（不挤压 niri 平铺窗口布局）
- 在 `WindowConfig` 暴露最小语义结构 `OverlayAnchor`，避免把 Wayland 协议类型泄漏到跨平台 API。

### Patch D：`WindowHandle` 轻量显隐与动态尺寸调整
扩展 `HostCommand` 与 `WindowHandle`：
```rust
pub enum HostCommand {
    // ...Open, Replace, Close...
    SetVisible { id: u64, visible: bool },
    Resize { id: u64, width: f64, height: f64 },
}
```
在 `linux.rs` 分发至 `win.window.set_visible(visible)` 与 `win.window.request_inner_size(LogicalSize::new(width, height))`（并在 `LayerSurface` 路径调用 `set_size` + `wl_surface.commit`）。这样语音驻留进程只需预热一次 `LynxView`，按键唤醒仅需切换可见性（<10ms 显示延迟）。

## 3. 推荐验证方式（隔离 Headless Wayland）
不修改桌面会话，继续沿用 `docs/wayland-testing.md` 的隔离 `niri` 会话：
1. 在 `lynx-voice-ui` 增加 `--transparent` 实验开关，先以 EGL 模式验证胶囊四角透出背景壁纸颜色。
2. 用 `wlr-layer-shell` 检查窗口不出现在普通平铺列中且不抢夺测试终端的键盘焦点。
3. 通过连续 `SetVisible(false/true)` 与 `Resize(420, 104)` ↔ `Resize(420, 152)` 校验无首帧闪烁、无残影。
