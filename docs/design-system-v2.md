# LynxVoice 设计系统 v2（macOS HIG 风格）

> 目标：去除“Tailwind 暗色仪表盘”与霓虹描边味，转向 **macOS Sequoia 系统设置 + 听写/灵动岛** 的纯中性、克制、低噪音原生体验。严格适配 LynxEngine Linux 渲染约束（`Noto Sans CJK SC` 仅 `normal`/`bold`、纯 Flexbox `margin_right`/`margin_bottom`、无 `backdrop-filter: blur`、无系统 Emoji）。

## 1. 设计原则

1. **纯中性材质**：画布、分组与控件槽位全部收敛到无蓝青色偏的中性灰阶，仅靠明度层级与极淡白透边缘（`rgba(255,255,255,0.07–0.12)`）建立质感。
2. **细线分隔，拒绝套娃边框**：采用 Grouped Inset 范式——分组内部仅用 `1px` 缩进细分割线区隔，取消子控件与列表项的多余外框。
3. **单一克制强调色**：全局交互强调色只保留 macOS 系统蓝 `#0A84FF`（Switch 开启态与轻提示）；分段控件选中态使用中性浅灰提亮 `#3A3A3D`；录音与错误使用系统红 `#FF453A`。
4. **字重减负，触感优先**：正文与行标签全部回归 `normal`，仅标题与必要选中态用 `bold`；使用物理凹槽分段条、轻键帽与蓝轨白钮 Switch。

## 2. 调色板 Tokens

| Token | Value | 用途 |
|---|---|---|
| `CANVAS_BG` | `#1C1C1E` (`0xFF1C_1C1E`) | 窗口画布底色 |
| `GROUP_BG` | `#262629` | Grouped Inset 分组底色 |
| `GROUP_BORDER` | `rgba(255,255,255,0.07)` | 分组 `1px` 轮廓 |
| `HAIRLINE` | `rgba(255,255,255,0.08)` | 组内行间 `1px` 分割线 |
| `CONTROL_WELL_BG` | `#1A1A1C` | 分段控件 / 快捷键预设凹槽 |
| `CONTROL_ACTIVE_BG` | `#3A3A3D` | 分段控件选中滑块 |
| `CONTROL_ACTIVE_BORDER` | `rgba(255,255,255,0.12)` | 选中滑块极轻边沿反光 |
| `KEYCAP_BG` | `#323236` | 当前快捷键键帽填充 |
| `KEYCAP_BORDER` | `rgba(255,255,255,0.14)` | 键帽 `1px` 轮廓 |
| `TEXT_PRIMARY` | `#F5F5F7` | 主标题、行标签、转写正文 |
| `TEXT_SECONDARY` | `#98989D` | 分组标题、说明文案、未选中项 |
| `TEXT_TERTIARY` | `#636366` | 空状态占位、“点击复制” |
| `ACCENT_PRIMARY` | `#0A84FF` | Switch 开启态、“已复制”轻提示 |
| `SWITCH_OFF_BG` | `#39393D` | Switch 关闭态轨道 |
| `SWITCH_KNOB` | `#FFFFFF` | Switch 圆形白滑块 |
| `INDICATOR_RECORDING` | `#FF453A` | 录音指示红点与光晕 |
| `SEMANTIC_ERROR` | `#FF6961` | 错误徽章前景 |
| `SEMANTIC_ERROR_BG` | `rgba(255,69,58,0.15)` | 错误徽章底色 |
| `SEMANTIC_ERROR_BORDER` | `rgba(255,69,58,0.36)` | 错误胶囊克制描边 |

## 3. 字体、圆角与间距

- **窗口**：Settings `440 × 520 px`（macOS，最小 `420 × 480 px`）/ `440 × 564 px`（Linux/Windows，最小 `420 × 520 px`）；Pill 画布 `340 × 176 px`（下方预留最多三行实时字幕），胶囊本体仍为 `164 × 38 px`（圆角 `19px`）。
- **字阶**：标题 `15px bold`、分组标题 `11px bold`、行标签 `13px normal`、副文案 `11px normal`、控件文字 `12px`（选中 `bold`）、转写正文 `12px normal / 18px line-height`、微提示 `11px normal`。
- **间距**：窗口 padding `18px 20px 20px 20px`；分组圆角 `10px`，组间距 `16px`；单行高度 `44px`、带副文案 `min_height: 54px`、左右 padding `14px`；组内分割线左右缩进 `14px`。
- **Switch**：轨道 `38 × 22 px`（圆角 `11px`，padding `2px`），圆钮 `18 × 18 px`（圆角 `9px`）。

## 4. Live Pill（深石墨 + 系统红点 + 银白声波）

- 表面渐变：`linear-gradient(180deg, #222225, #161619)`
- 投影：`0 10px 28px rgba(0,0,0,0.48)`
- **Listening**：描边 `1px solid rgba(255,255,255,0.12)`；左圈 `16×16` `rgba(255,69,58, 0.10–0.24)` + 核心 `7×7` `rgba(255,69,58, 0.78–1.00)`；7 柱声波宽 `2px` 圆角 `1px`（静音 `rgba(255,255,255,0.28)` / 侧柱 `rgba(255,255,255,0.68)` / 中柱 `#F5F5F7`）；计时器 `11px #8E8E93`。
- **Error**：描边 `1px solid rgba(255,69,58,0.36)`；`18×18` 徽章底 `rgba(255,69,58,0.15)` + `#FF6961` 感叹号；文案 `12px normal #F5F5F7`。

### 4.1 Live Caption（悬浮窗实时文字）

- **开关**：`ShowPillText`（设置面板“悬浮窗显示实时文字”）。macOS 默认开启，Linux/Windows 因输入法自带预编辑默认关闭。
- **位置**：独立字幕条位于胶囊正下方，间距 `8px`；宽度 `300px`，圆角 `16px`，沿用同一石墨渐变、`1px` 淡白描边和投影。画布底部锚定，字幕展开时胶囊平滑上移，底部边缘保持稳定。
- **行高**：`12px / 18px`，最多 3 行（含 `1px` 描边与上下 `6px / 8px` padding，高度分别为 `34 / 52 / 70px`）；超出时保留最新三行，顶部 `14px` 渐隐。
- **动效**：首次展开高度 `190ms`（ease-out）且透明度 `140ms` 淡入；行数变化时高度 `170ms` 过渡，内容即时替换不整段闪烁；收起 `120ms`（ease-in）。识别完成直接收起并隐藏，不展示“已输入”状态。
