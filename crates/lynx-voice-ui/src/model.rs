//! Domain model, CLI configuration, engine presets, and real `2.wav` replay script.

use std::path::PathBuf;

use crate::ipc::{DaemonEvent, WAVE_BAR_COUNT, WaveformFilter, human_error_message, map_engine_tag};

/// Window visibility side-effect requested by a live state transition in Pill mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PillAction {
    None,
    Show,
    HideNow,
    HideAfter(u64),
}

/// Auto-hide duration (ms) for fatal error pill.
pub const ERROR_AUTO_HIDE_MS: u64 = 2200;

/// Formats elapsed milliseconds as subtle `M:SS` timer text (e.g., `0:04`).
pub fn format_elapsed(ms: u32) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

/// Maps normalized waveform level (`0..=100`) to pill bar height (`4..=20` px).
#[cfg(test)]
pub fn bar_height_px(level: u8) -> u32 {
    let clamped = (level as f32).clamp(0.0, 100.0);
    (4.0 + (clamped / 100.0) * 16.0).round().clamp(4.0, 20.0) as u32
}

/// Maps continuous waveform level (`0.0..=100.0`) to smooth sub-pixel bar height (`4.0..=20.0` px).
pub fn bar_height_px_f32(level: f32) -> f32 {
    let clamped = level.clamp(0.0, 100.0);
    (4.0 + (clamped / 100.0) * 16.0).clamp(4.0, 20.0)
}

/// Computes opacity (`0.30..=1.0`) for dot `idx` in the 3-dot wave loader.
pub fn dot_opacity(phase: u8, idx: usize) -> f32 {
    let dist = ((idx as i32) - (phase as i32 % 3)).rem_euclid(3);
    match dist {
        0 => 1.0,
        1 => 0.55,
        _ => 0.30,
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ViewMode {
    Pill,
    #[default]
    Dashboard,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VoiceState {
    #[default]
    Idle,
    Listening,
    Streaming,
    Correcting,
    Done,
    Error,
}

#[allow(dead_code)]
impl VoiceState {
    pub const fn as_arg(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Listening => "listening",
            Self::Streaming => "streaming",
            Self::Correcting => "correcting",
            Self::Done => "done",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AsrEngine {
    #[default]
    DoubaoLongConn,
    LocalXAsr960,
    Hybrid,
}

#[allow(dead_code)]
impl AsrEngine {
    pub const ALL: [Self; 3] = [Self::DoubaoLongConn, Self::LocalXAsr960, Self::Hybrid];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DoubaoLongConn => "Doubao 长连接",
            Self::LocalXAsr960 => "本地 x-asr (960ms)",
            Self::Hybrid => "混合模式",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::DoubaoLongConn => "Doubao",
            Self::LocalXAsr960 => "x-asr",
            Self::Hybrid => "混合",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::DoubaoLongConn => "云端保活 WebSocket · 语义标点最优",
            Self::LocalXAsr960 => "离线 960ms Chunk · 零网络依赖",
            Self::Hybrid => "本地首字抢跑 · 云端二遍精修回填",
        }
    }

    pub const fn budget(self) -> LatencyBudget {
        match self {
            Self::DoubaoLongConn => LatencyBudget {
                cold_label: "冷启动中位",
                ttfp_label: "TTFP (VAD)",
                jitter_label: "Pass-1 刷新",
                tail_label: "Pass-2/3 尾",
                cold_start_ms: 276,
                ttfp_ms: 794,
                jitter_ms: 79,
                tail_ms: 361,
                max_total_ms: 1600,
                note: "n=13 实测：冷启含 Python 67ms + 网络 209ms；100% 触发二遍改写。",
            },
            Self::LocalXAsr960 => LatencyBudget {
                cold_label: "常驻唤醒",
                ttfp_label: "TTFP (VAD)",
                jitter_label: "960ms 步进",
                tail_label: "尾补零冲洗",
                cold_start_ms: 2,
                ttfp_ms: 1068,
                jitter_ms: 31,
                tail_ms: 73,
                max_total_ms: 1600,
                note: "2T RTF=0.035 (RSS 274MB)；冷加载 3.56s；须补 800ms 尾静音防截断。",
            },
            Self::Hybrid => LatencyBudget {
                cold_label: "保活池目标",
                ttfp_label: "TTFP 目标",
                jitter_label: "Pass-1 预览",
                tail_label: "Final 目标",
                cold_start_ms: 5,
                ttfp_ms: 550,
                jitter_ms: 79,
                tail_ms: 350,
                max_total_ms: 1600,
                note: "voice-daemon 架构目标：暖 WS + 预卷缓冲 + 本地 x-asr 离线兜底。",
            },
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CommitStrategy {
    #[default]
    Fcitx5Bridge,
    ClipboardPaste,
    Wtype,
}

#[allow(dead_code)]
impl CommitStrategy {
    pub const ALL: [Self; 3] = [Self::Fcitx5Bridge, Self::ClipboardPaste, Self::Wtype];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fcitx5Bridge => "Fcitx5 原生桥接",
            Self::ClipboardPaste => "剪贴板 + 粘贴",
            Self::Wtype => "wtype",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Fcitx5Bridge => "fcitx5-lynxvoice · 按住 F8 · 光标处 Preedit",
            Self::ClipboardPaste => "wl-copy + Ctrl+V · 兼容 Electron 与终端",
            Self::Wtype => "Wayland 虚拟键盘 · 无剪贴板污染",
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct LatencyBudget {
    pub cold_label: &'static str,
    pub ttfp_label: &'static str,
    pub jitter_label: &'static str,
    pub tail_label: &'static str,
    pub cold_start_ms: u32,
    pub ttfp_ms: u32,
    pub jitter_ms: u32,
    pub tail_ms: u32,
    pub max_total_ms: u32,
    pub note: &'static str,
}

#[allow(dead_code)]
impl LatencyBudget {
    pub const fn total_ms(self) -> u32 {
        self.cold_start_ms + self.ttfp_ms + self.jitter_ms + self.tail_ms
    }

    pub fn bar_width_pct(self, value_ms: u32) -> u32 {
        let denom = self.max_total_ms.max(1);
        ((value_ms as u64 * 100) / denom as u64).clamp(4, 100) as u32
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UtteranceRecord {
    pub id: String,
    pub time_label: String,
    pub text: String,
    pub engine: AsrEngine,
    pub ttfp_ms: u32,
    pub tail_ms: u32,
    pub pass_label: String,
}

#[derive(Clone, Debug)]
pub struct ReplayStep {
    pub delay_ms: u64,
    pub state: VoiceState,
    pub committed_text: &'static str,
    pub partial_text: &'static str,
    pub badge_text: &'static str,
    pub elapsed_ms: u32,
    pub ttfp_ms: Option<u32>,
    pub tail_ms: Option<u32>,
    pub rms: f32,
    pub vad: bool,
}

/// Smooth `2.wav` voice session replay script cycling through:
/// `Listening` (with live EMA 7-bar waveform) -> `Correcting` (3-dot pulse) -> `Done`.
pub const REPLAY_2WAV_STEPS: &[ReplayStep] = &[
    ReplayStep {
        delay_ms: 0,
        state: VoiceState::Listening,
        committed_text: "",
        partial_text: "",
        badge_text: "0:00",
        elapsed_ms: 0,
        ttfp_ms: None,
        tail_ms: None,
        rms: 0.01,
        vad: false,
    },
    ReplayStep {
        delay_ms: 160,
        state: VoiceState::Listening,
        committed_text: "",
        partial_text: "",
        badge_text: "0:00",
        elapsed_ms: 200,
        ttfp_ms: None,
        tail_ms: None,
        rms: 0.08,
        vad: true,
    },
    ReplayStep {
        delay_ms: 180,
        state: VoiceState::Listening,
        committed_text: "",
        partial_text: "",
        badge_text: "0:00",
        elapsed_ms: 400,
        ttfp_ms: None,
        tail_ms: None,
        rms: 0.16,
        vad: true,
    },
    ReplayStep {
        delay_ms: 180,
        state: VoiceState::Listening,
        committed_text: "",
        partial_text: "",
        badge_text: "0:00",
        elapsed_ms: 600,
        ttfp_ms: None,
        tail_ms: None,
        rms: 0.22,
        vad: true,
    },
    ReplayStep {
        delay_ms: 200,
        state: VoiceState::Listening,
        committed_text: "",
        partial_text: "就是平凡的啊...",
        badge_text: "0:01",
        elapsed_ms: 1000,
        ttfp_ms: Some(794),
        tail_ms: None,
        rms: 0.14,
        vad: true,
    },
    ReplayStep {
        delay_ms: 220,
        state: VoiceState::Listening,
        committed_text: "这个是频繁的啊，",
        partial_text: "不认识记下来",
        badge_text: "0:01",
        elapsed_ms: 1400,
        ttfp_ms: Some(794),
        tail_ms: None,
        rms: 0.19,
        vad: true,
    },
    ReplayStep {
        delay_ms: 240,
        state: VoiceState::Listening,
        committed_text: "这个是频繁的啊，不认识记下来，",
        partial_text: "frequently 频繁的",
        badge_text: "0:02",
        elapsed_ms: 2000,
        ttfp_ms: Some(794),
        tail_ms: None,
        rms: 0.09,
        vad: true,
    },
    ReplayStep {
        delay_ms: 220,
        state: VoiceState::Listening,
        committed_text: "这个是频繁的啊，不认识记下来，",
        partial_text: "frequently 频繁的",
        badge_text: "0:02",
        elapsed_ms: 2400,
        ttfp_ms: Some(794),
        tail_ms: None,
        rms: 0.02,
        vad: false,
    },
    ReplayStep {
        delay_ms: 200,
        state: VoiceState::Correcting,
        committed_text: "这个是频繁的啊，不认识记下来，",
        partial_text: "frequently，频繁的。",
        badge_text: "处理中",
        elapsed_ms: 2600,
        ttfp_ms: Some(794),
        tail_ms: None,
        rms: 0.0,
        vad: false,
    },
    ReplayStep {
        delay_ms: 720,
        state: VoiceState::Done,
        committed_text: "这个是频繁的啊，不认识记下来，frequently，频繁的。",
        partial_text: "",
        badge_text: "已输入",
        elapsed_ms: 3320,
        ttfp_ms: Some(794),
        tail_ms: Some(382),
        rms: 0.0,
        vad: false,
    },
];

pub const DONE_TRANSCRIPT_2WAV: &str = "这个是频繁的啊，不认识记下来，frequently，频繁的。";

#[derive(Clone, Debug, PartialEq)]
pub struct AppState {
    pub view_mode: ViewMode,
    pub transparent: bool,
    pub soft_shadow: bool,
    pub voice_state: VoiceState,
    pub engine: AsrEngine,
    pub engine_tag_override: Option<String>,
    pub commit_strategy: CommitStrategy,
    pub committed_text: String,
    pub partial_text: String,
    pub badge_text: String,
    pub error_message: String,
    pub elapsed_ms: u32,
    pub ttfp_ms: u32,
    pub tail_ms: u32,
    pub levels: [u8; WAVE_BAR_COUNT],
    pub display_levels: [f32; WAVE_BAR_COUNT],
    pub vad_active: bool,
    pub breath_tick: u32,
    pub breath_phase: f32,
    pub wave_phase: u8,
    pub active_session_id: Option<String>,
    pub session_start_ts_us: Option<u64>,
    pub session_ttfp_recorded: bool,
    pub replay_active: bool,
    pub replay_gen: u64,
    pub hide_gen: u64,
    pub wave_gen: u64,
    pub anim_running: bool,
    pub waveform: WaveformFilter,
    pub history: Vec<UtteranceRecord>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::for_state(ViewMode::Dashboard, VoiceState::Idle)
    }
}

impl AppState {
    pub fn for_state(view_mode: ViewMode, voice_state: VoiceState) -> Self {
        let mut s = Self {
            view_mode,
            transparent: false,
            soft_shadow: true,
            voice_state,
            engine: AsrEngine::DoubaoLongConn,
            engine_tag_override: None,
            commit_strategy: CommitStrategy::default(),
            committed_text: String::new(),
            partial_text: String::new(),
            badge_text: String::new(),
            error_message: String::new(),
            elapsed_ms: 0,
            ttfp_ms: 794,
            tail_ms: 382,
            levels: [0; WAVE_BAR_COUNT],
            display_levels: [0.0; WAVE_BAR_COUNT],
            vad_active: false,
            breath_tick: 0,
            breath_phase: 0.5,
            wave_phase: 1,
            active_session_id: None,
            session_start_ts_us: None,
            session_ttfp_recorded: false,
            replay_active: false,
            replay_gen: 0,
            hide_gen: 0,
            wave_gen: 0,
            anim_running: false,
            waveform: WaveformFilter::new(),
            history: seed_history(),
        };
        s.apply_static_preset(voice_state);
        s
    }

    pub fn apply_static_preset(&mut self, state: VoiceState) {
        self.voice_state = state;
        self.replay_active = false;
        self.waveform.reset();
        match state {
            VoiceState::Idle => {
                self.committed_text.clear();
                self.partial_text.clear();
                self.badge_text.clear();
                self.error_message.clear();
                self.elapsed_ms = 0;
                self.levels = [0; WAVE_BAR_COUNT];
                self.vad_active = false;
                self.breath_tick = 0;
                self.wave_phase = 0;
            }
            VoiceState::Listening => {
                self.committed_text.clear();
                self.partial_text.clear();
                self.badge_text = "0:04".to_owned();
                self.error_message.clear();
                self.elapsed_ms = 4000;
                self.levels = [28, 56, 82, 96, 82, 56, 28];
                self.display_levels = self.levels.map(|v| v as f32);
                self.vad_active = true;
                self.breath_tick = 2;
                self.breath_phase = 0.72;
            }
            VoiceState::Streaming => {
                self.committed_text = "这个是频繁的啊，".to_owned();
                self.partial_text = "就是平凡的啊...".to_owned();
                self.badge_text = "0:04".to_owned();
                self.error_message.clear();
                self.elapsed_ms = 4000;
                self.ttfp_ms = 794;
                self.levels = [32, 62, 86, 100, 86, 62, 32];
                self.display_levels = self.levels.map(|v| v as f32);
                self.vad_active = true;
                self.breath_tick = 4;
                self.breath_phase = 0.85;
            }
            VoiceState::Correcting => {
                self.committed_text = "这个是频繁的啊，不认识记下来，".to_owned();
                self.partial_text = "frequently，频繁的。".to_owned();
                self.badge_text = "处理中".to_owned();
                self.error_message.clear();
                self.elapsed_ms = 3330;
                self.ttfp_ms = 794;
                self.levels = [0; WAVE_BAR_COUNT];
                self.vad_active = false;
                self.wave_phase = 1;
            }
            VoiceState::Done => {
                self.committed_text = DONE_TRANSCRIPT_2WAV.to_owned();
                self.partial_text.clear();
                self.badge_text = "已输入".to_owned();
                self.error_message.clear();
                self.elapsed_ms = 3712;
                self.ttfp_ms = 794;
                self.tail_ms = 382;
                self.levels = [0; WAVE_BAR_COUNT];
                self.vad_active = false;
            }
            VoiceState::Error => {
                self.committed_text.clear();
                self.partial_text.clear();
                self.badge_text = "cloud_timeout".to_owned();
                self.error_message = "网络识别超时".to_owned();
                self.elapsed_ms = 0;
                self.levels = [0; WAVE_BAR_COUNT];
                self.vad_active = false;
            }
        }
    }

    pub fn apply_replay_step(&mut self, step: &ReplayStep) -> PillAction {
        let prev = self.voice_state;
        self.voice_state = step.state;
        self.committed_text = step.committed_text.to_owned();
        self.partial_text = step.partial_text.to_owned();
        self.badge_text = step.badge_text.to_owned();
        self.error_message.clear();
        self.elapsed_ms = step.elapsed_ms;
        if let Some(ttfp) = step.ttfp_ms {
            self.ttfp_ms = ttfp;
        }
        if let Some(tail) = step.tail_ms {
            self.tail_ms = tail;
        }
        if matches!(step.state, VoiceState::Listening | VoiceState::Streaming) {
            self.levels = self.waveform.update(step.rms);
            self.vad_active = step.vad;
            self.breath_tick = self.breath_tick.wrapping_add(1);
        } else {
            self.waveform.reset();
            self.levels = [0; WAVE_BAR_COUNT];
            self.vad_active = false;
        }

        if step.state == VoiceState::Done {
            self.replay_active = false;
            if self.history.first().map(|r| r.id.as_str()) != Some("2wav-live") {
                self.history.insert(
                    0,
                    UtteranceRecord {
                        id: "2wav-live".to_owned(),
                        time_label: "刚刚".to_owned(),
                        text: step.committed_text.to_owned(),
                        engine: self.engine,
                        ttfp_ms: self.ttfp_ms,
                        tail_ms: self.tail_ms,
                        pass_label: "2-pass".to_owned(),
                    },
                );
                if self.history.len() > 6 {
                    self.history.truncate(6);
                }
            }
            if step.committed_text.trim().is_empty() {
                self.committed_text.clear();
            }
            self.voice_state = VoiceState::Idle;
            PillAction::HideNow
        } else if prev == VoiceState::Idle || prev == VoiceState::Done || prev == VoiceState::Error
        {
            PillAction::Show
        } else {
            PillAction::None
        }
    }

    /// Advances the continuous 60fps pill breathing dot and interpolated waveform bars.
    pub fn step_pill_animation(&mut self, elapsed_secs: f32, dt_secs: f32) {
        let dt = dt_secs.clamp(0.001, 0.10);
        // Smooth 1.6s cosine breathing cycle independent of IPC audio chunk cadence.
        self.breath_phase = 0.5 - 0.5 * (elapsed_secs * std::f32::consts::TAU / 1.6).cos();

        let attack_alpha = 1.0 - (-dt / 0.036).exp();
        let release_alpha = 1.0 - (-dt / 0.095).exp();
        for i in 0..WAVE_BAR_COUNT {
            let mut target = self.levels[i] as f32;
            if !self.vad_active && target < 6.0 {
                // Gentle quiet micro-ripple so the listening capsule feels alive at 60fps.
                let phase = elapsed_secs * 3.4 - (i as f32 - 3.0).abs() * 0.55;
                let ripple = 0.5 + 0.5 * phase.sin();
                let center_weight = 1.0 - (i as f32 - 3.0).abs() * 0.22;
                target = target.max(ripple * 7.5 * center_weight);
            }
            let cur = self.display_levels[i];
            let alpha = if target > cur {
                attack_alpha
            } else {
                release_alpha
            };
            self.display_levels[i] = (cur + (target - cur) * alpha).clamp(0.0, 100.0);
        }
    }

    pub fn apply_daemon_event(&mut self, ev: DaemonEvent) -> PillAction {
        self.replay_active = false;
        match ev {
            DaemonEvent::State {
                state,
                session_id,
                ts_us,
            } => {
                let new_session = session_id.is_some() && session_id != self.active_session_id;
                if new_session {
                    self.active_session_id = session_id;
                    self.committed_text.clear();
                    self.partial_text.clear();
                    self.error_message.clear();
                    self.session_start_ts_us = Some(ts_us);
                    self.session_ttfp_recorded = false;
                    self.elapsed_ms = 0;
                    self.vad_active = false;
                    self.waveform.reset();
                    self.levels = [0; WAVE_BAR_COUNT];
                    self.display_levels = [0.0; WAVE_BAR_COUNT];
                }
                if state == VoiceState::Idle {
                    if matches!(self.voice_state, VoiceState::Done | VoiceState::Error) {
                        // Preserve active auto-hide celebration / error toast timer.
                        return PillAction::None;
                    }
                    self.voice_state = VoiceState::Idle;
                    self.vad_active = false;
                    self.waveform.reset();
                    self.levels = [0; WAVE_BAR_COUNT];
                    self.display_levels = [0.0; WAVE_BAR_COUNT];
                    self.badge_text.clear();
                    return PillAction::HideNow;
                }
                match state {
                    VoiceState::Listening => {
                        self.voice_state = VoiceState::Listening;
                        if self.session_start_ts_us.is_none() || new_session {
                            self.session_start_ts_us = Some(ts_us);
                        }
                        self.badge_text = format_elapsed(self.elapsed_ms);
                        PillAction::Show
                    }
                    VoiceState::Streaming => {
                        self.voice_state = VoiceState::Streaming;
                        PillAction::Show
                    }
                    VoiceState::Correcting => {
                        // Stay silently in the calm listening capsule without flashing "处理中".
                        self.voice_state = VoiceState::Listening;
                        self.vad_active = false;
                        self.waveform.reset();
                        self.levels = [0; WAVE_BAR_COUNT];
                        PillAction::Show
                    }
                    VoiceState::Done => {
                        // High-frequency dictation: hide immediately instead of flashing "已输入".
                        self.voice_state = VoiceState::Idle;
                        self.vad_active = false;
                        self.waveform.reset();
                        self.levels = [0; WAVE_BAR_COUNT];
                        PillAction::HideNow
                    }
                    VoiceState::Error => {
                        self.voice_state = VoiceState::Error;
                        self.vad_active = false;
                        self.waveform.reset();
                        self.levels = [0; WAVE_BAR_COUNT];
                        if self.error_message.is_empty() {
                            self.error_message = "识别失败，请重试".to_owned();
                        }
                        PillAction::HideAfter(ERROR_AUTO_HIDE_MS)
                    }
                    VoiceState::Idle => PillAction::HideNow,
                }
            }
            DaemonEvent::AudioLevel {
                session_id,
                rms,
                vad,
                ts_us,
            } => {
                if session_id.is_some() && self.active_session_id.is_none() {
                    self.active_session_id = session_id;
                }
                self.levels = self.waveform.update(rms);
                self.vad_active = vad;
                self.breath_tick = self.breath_tick.wrapping_add(1);
                if let Some(start) = self.session_start_ts_us
                    && ts_us >= start
                {
                    self.elapsed_ms = ((ts_us - start) / 1_000) as u32;
                }
                if matches!(self.voice_state, VoiceState::Listening | VoiceState::Streaming) {
                    self.badge_text = format_elapsed(self.elapsed_ms);
                }
                PillAction::None
            }
            DaemonEvent::Partial {
                session_id,
                engine,
                pass,
                text,
                ts_us,
            } => {
                let (eng, tag) = map_engine_tag(&engine);
                self.engine = eng;
                self.engine_tag_override = Some(tag.to_owned());
                if self.active_session_id.as_deref() != Some(session_id.as_str()) {
                    self.active_session_id = Some(session_id);
                    self.committed_text.clear();
                    self.session_start_ts_us = Some(ts_us);
                    self.session_ttfp_recorded = false;
                }
                if !self.session_ttfp_recorded
                    && let Some(start) = self.session_start_ts_us
                    && ts_us >= start
                {
                    self.ttfp_ms = ((ts_us - start) / 1_000) as u32;
                    self.session_ttfp_recorded = true;
                }
                self.partial_text = text;
                self.error_message.clear();
                if pass >= 2 {
                    self.voice_state = VoiceState::Listening;
                    self.vad_active = false;
                } else {
                    self.voice_state = VoiceState::Streaming;
                    self.badge_text = format_elapsed(self.elapsed_ms);
                }
                PillAction::Show
            }
            DaemonEvent::Final {
                session_id,
                engine,
                pass,
                text,
                ttfp_ms,
                end_to_final_ms,
                audio_dur_ms,
                ..
            } => {
                let (eng, tag) = map_engine_tag(&engine);
                self.engine = eng;
                self.engine_tag_override = Some(tag.to_owned());
                self.active_session_id = Some(session_id.clone());
                self.partial_text.clear();
                self.error_message.clear();
                self.ttfp_ms = ttfp_ms;
                self.tail_ms = end_to_final_ms;
                self.elapsed_ms = audio_dur_ms;
                self.vad_active = false;
                self.waveform.reset();
                self.levels = [0; WAVE_BAR_COUNT];
                self.display_levels = [0.0; WAVE_BAR_COUNT];

                if text.trim().is_empty() {
                    self.committed_text.clear();
                    self.voice_state = VoiceState::Idle;
                    self.badge_text.clear();
                    return PillAction::HideNow;
                }

                self.voice_state = VoiceState::Idle;
                self.committed_text = text.clone();
                if self.history.first().map(|r| r.id.as_str()) != Some(session_id.as_str()) {
                    self.history.insert(
                        0,
                        UtteranceRecord {
                            id: session_id,
                            time_label: "实时".to_owned(),
                            text,
                            engine: eng,
                            ttfp_ms,
                            tail_ms: end_to_final_ms,
                            pass_label: format!("{pass}-pass"),
                        },
                    );
                    if self.history.len() > 20 {
                        self.history.truncate(20);
                    }
                }
                PillAction::HideNow
            }
            DaemonEvent::Error {
                code,
                message: _,
                fallback,
            } => {
                // Ignore non-fatal fallback errors silently on the pill.
                if fallback.is_some() {
                    return PillAction::None;
                }
                self.voice_state = VoiceState::Error;
                self.badge_text = code.clone();
                self.error_message = human_error_message(&code).to_owned();
                self.vad_active = false;
                self.waveform.reset();
                self.levels = [0; WAVE_BAR_COUNT];
                PillAction::HideAfter(ERROR_AUTO_HIDE_MS)
            }
            DaemonEvent::Status { state, engine } => {
                if let Some(raw_eng) = engine {
                    let (eng, tag) = map_engine_tag(&raw_eng);
                    self.engine = eng;
                    self.engine_tag_override = Some(tag.to_owned());
                }
                if self.voice_state == VoiceState::Idle && state != VoiceState::Idle {
                    self.voice_state = state;
                    PillAction::Show
                } else {
                    PillAction::None
                }
            }
            DaemonEvent::History { items } => {
                let mut merged = Vec::with_capacity(items.len() + self.history.len());
                for existing in &self.history {
                    if !items.iter().any(|(id, _)| id == &existing.id) {
                        merged.push(existing.clone());
                    }
                }
                for (id, text) in items {
                    if let Some(existing) = self.history.iter().find(|r| r.id == id) {
                        merged.push(existing.clone());
                    } else {
                        merged.push(UtteranceRecord {
                            id,
                            time_label: "本次".to_owned(),
                            text,
                            engine: self.engine,
                            ttfp_ms: 0,
                            tail_ms: 0,
                            pass_label: String::new(),
                        });
                    }
                }
                merged.truncate(20);
                self.history = merged;
                PillAction::None
            }
        }
    }
}

fn seed_history() -> Vec<UtteranceRecord> {
    Vec::new()
}

#[derive(Clone, Debug)]
pub struct CliConfig {
    pub mode: ViewMode,
    pub initial_state: VoiceState,
    pub simulate_replay: bool,
    pub transparent: bool,
    pub soft_shadow: bool,
    pub anchor: lynx_host::ScreenAnchor,
    pub ipc_socket: Option<PathBuf>,
}

fn parse_anchor(val: &str) -> Option<lynx_host::ScreenAnchor> {
    use lynx_host::ScreenAnchor;
    match val {
        "top-left" => Some(ScreenAnchor::TopLeft),
        "top" => Some(ScreenAnchor::Top),
        "top-right" => Some(ScreenAnchor::TopRight),
        "left" => Some(ScreenAnchor::Left),
        "center" => Some(ScreenAnchor::Center),
        "right" => Some(ScreenAnchor::Right),
        "bottom-left" => Some(ScreenAnchor::BottomLeft),
        "bottom" => Some(ScreenAnchor::Bottom),
        "bottom-right" => Some(ScreenAnchor::BottomRight),
        _ => None,
    }
}

pub fn resolve_default_ipc_socket(xdg_runtime_dir: Option<&str>) -> PathBuf {
    match xdg_runtime_dir {
        Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir).join("lynx-voice.sock"),
        _ => PathBuf::from("/tmp/lynx-voice.sock"),
    }
}

pub fn default_ipc_socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").ok();
    resolve_default_ipc_socket(dir.as_deref())
}

impl CliConfig {
    pub fn parse_from_args(args: impl IntoIterator<Item = String>) -> Self {
        let mut mode = ViewMode::Dashboard;
        let mut initial_state = VoiceState::Idle;
        let mut simulate_replay = false;
        let mut transparent = false;
        let mut soft_shadow = true;
        let mut anchor = lynx_host::ScreenAnchor::Bottom;
        let mut ipc_socket = None;

        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--mode" => {
                    if let Some(val) = iter.next() {
                        mode = match val.as_str() {
                            "pill" => ViewMode::Pill,
                            "dashboard" | "settings" => ViewMode::Dashboard,
                            other => {
                                eprintln!("[lynx-voice-ui] unknown --mode `{other}`, using dashboard");
                                ViewMode::Dashboard
                            }
                        };
                    }
                }
                "--state" => {
                    if let Some(val) = iter.next() {
                        initial_state = match val.as_str() {
                            "idle" => VoiceState::Idle,
                            "listening" => VoiceState::Listening,
                            "streaming" => VoiceState::Streaming,
                            "recognizing" | "correcting" => VoiceState::Correcting,
                            "done" => VoiceState::Done,
                            "error" => VoiceState::Error,
                            other => {
                                eprintln!("[lynx-voice-ui] unknown --state `{other}`, using idle");
                                VoiceState::Idle
                            }
                        };
                    }
                }
                "--simulate-replay" => {
                    simulate_replay = true;
                }
                "--transparent" => {
                    transparent = true;
                }
                "--soft-shadow" => {
                    soft_shadow = true;
                }
                "--no-shadow" => {
                    soft_shadow = false;
                }
                "--anchor" => {
                    if let Some(val) = iter.next() {
                        match parse_anchor(&val) {
                            Some(parsed) => anchor = parsed,
                            None => eprintln!(
                                "[lynx-voice-ui] unknown --anchor `{val}`, using bottom"
                            ),
                        }
                    }
                }
                "--ipc" => {
                    if let Some(val) = iter.next()
                        && !val.is_empty()
                    {
                        ipc_socket = Some(PathBuf::from(val));
                    }
                }
                "-h" | "--help" => {
                    eprintln!(
                        "Usage: lynx-voice-ui [--mode pill|dashboard] [--state idle|listening|streaming|recognizing|correcting|done|error] [--simulate-replay] [--transparent] [--anchor top-left|top|top-right|left|center|right|bottom-left|bottom|bottom-right] [--ipc <socket-path>]"
                    );
                    std::process::exit(0);
                }
                _ => {
                    if let Some(val) = arg.strip_prefix("--mode=") {
                        mode = if val == "pill" {
                            ViewMode::Pill
                        } else {
                            ViewMode::Dashboard
                        };
                    } else if let Some(val) = arg.strip_prefix("--state=") {
                        initial_state = match val {
                            "idle" => VoiceState::Idle,
                            "listening" => VoiceState::Listening,
                            "streaming" => VoiceState::Streaming,
                            "recognizing" | "correcting" => VoiceState::Correcting,
                            "done" => VoiceState::Done,
                            "error" => VoiceState::Error,
                            _ => VoiceState::Idle,
                        };
                    } else if let Some(val) = arg.strip_prefix("--anchor=") {
                        if let Some(parsed) = parse_anchor(val) {
                            anchor = parsed;
                        }
                    } else if let Some(val) = arg.strip_prefix("--ipc=")
                        && !val.is_empty()
                    {
                        ipc_socket = Some(PathBuf::from(val));
                    }
                }
            }
        }

        if simulate_replay && initial_state == VoiceState::Idle {
            initial_state = VoiceState::Listening;
        }

        if mode == ViewMode::Pill
            && ipc_socket.is_none()
            && !simulate_replay
            && initial_state == VoiceState::Idle
        {
            ipc_socket = Some(default_ipc_socket_path());
        }

        Self {
            mode,
            initial_state,
            simulate_replay,
            transparent,
            soft_shadow,
            anchor,
            ipc_socket,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_mode_state_and_replay() {
        let cfg = CliConfig::parse_from_args(
            ["--mode", "pill", "--state", "streaming"]
                .into_iter()
                .map(str::to_owned),
        );
        assert_eq!(cfg.mode, ViewMode::Pill);
        assert_eq!(cfg.initial_state, VoiceState::Streaming);
        assert!(!cfg.simulate_replay);
        assert!(!cfg.transparent);
        assert_eq!(cfg.anchor, lynx_host::ScreenAnchor::Bottom);
        assert!(cfg.ipc_socket.is_none());

        let cfg_rec = CliConfig::parse_from_args(
            ["--mode", "pill", "--state", "recognizing"]
                .into_iter()
                .map(str::to_owned),
        );
        assert_eq!(cfg_rec.initial_state, VoiceState::Correcting);
        assert!(cfg_rec.ipc_socket.is_none());

        let cfg_resident = CliConfig::parse_from_args(
            ["--mode", "pill", "--transparent"]
                .into_iter()
                .map(str::to_owned),
        );
        assert_eq!(cfg_resident.initial_state, VoiceState::Idle);
        assert!(cfg_resident.ipc_socket.is_some());

        let cfg2 = CliConfig::parse_from_args(
            [
                "--mode=pill",
                "--simulate-replay",
                "--transparent",
                "--anchor",
                "top-right",
                "--ipc",
                "/run/user/1000/voice-daemon.sock",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        assert_eq!(cfg2.mode, ViewMode::Pill);
        assert_eq!(cfg2.initial_state, VoiceState::Listening);
        assert!(cfg2.simulate_replay);
        assert!(cfg2.transparent);
        assert_eq!(
            cfg2.ipc_socket,
            Some(PathBuf::from("/run/user/1000/voice-daemon.sock"))
        );
    }

    #[test]
    fn default_ipc_socket_falls_back_to_tmp() {
        assert_eq!(
            resolve_default_ipc_socket(Some("/run/user/1000")),
            PathBuf::from("/run/user/1000/lynx-voice.sock")
        );
        assert_eq!(
            resolve_default_ipc_socket(Some("")),
            PathBuf::from("/tmp/lynx-voice.sock")
        );
        assert_eq!(
            resolve_default_ipc_socket(None),
            PathBuf::from("/tmp/lynx-voice.sock")
        );
    }

    #[test]
    fn non_fatal_fallback_error_is_ignored() {
        let mut s = AppState::for_state(ViewMode::Pill, VoiceState::Listening);
        let action = s.apply_daemon_event(DaemonEvent::Error {
            code: "cloud_timeout".to_owned(),
            message: Some("retrying".to_owned()),
            fallback: Some("local_xasr".to_owned()),
        });
        assert_eq!(action, PillAction::None);
        assert_eq!(s.voice_state, VoiceState::Listening);
        assert!(s.error_message.is_empty());
    }

    #[test]
    fn fatal_error_maps_human_copy_and_schedules_dismiss() {
        let mut s = AppState::for_state(ViewMode::Pill, VoiceState::Listening);
        let action = s.apply_daemon_event(DaemonEvent::Error {
            code: "pipewire_start_failed".to_owned(),
            message: Some("raw technical detail".to_owned()),
            fallback: None,
        });
        assert_eq!(action, PillAction::HideAfter(ERROR_AUTO_HIDE_MS));
        assert_eq!(s.voice_state, VoiceState::Error);
        assert_eq!(s.error_message, "麦克风无响应");
    }

    #[test]
    fn final_empty_text_skips_done_and_hides_immediately() {
        let mut s = AppState::for_state(ViewMode::Pill, VoiceState::Correcting);
        let action = s.apply_daemon_event(DaemonEvent::Final {
            session_id: "u1".to_owned(),
            engine: "cloud".to_owned(),
            pass: 1,
            text: "   ".to_owned(),
            cold_start_ms: 0,
            ttfp_ms: 100,
            end_to_final_ms: 200,
            audio_dur_ms: 500,
            ts_us: 1000,
        });
        assert_eq!(action, PillAction::HideNow);
        assert_eq!(s.voice_state, VoiceState::Idle);
        assert!(s.committed_text.is_empty());
    }

    #[test]
    fn final_non_empty_text_records_history_and_hides_immediately() {
        let mut s = AppState::for_state(ViewMode::Pill, VoiceState::Listening);
        let action = s.apply_daemon_event(DaemonEvent::Final {
            session_id: "u2".to_owned(),
            engine: "cloud".to_owned(),
            pass: 2,
            text: "你好世界".to_owned(),
            cold_start_ms: 0,
            ttfp_ms: 420,
            end_to_final_ms: 180,
            audio_dur_ms: 1600,
            ts_us: 2000,
        });
        assert_eq!(action, PillAction::HideNow);
        assert_eq!(s.voice_state, VoiceState::Idle);
        assert_eq!(s.committed_text, "你好世界");
        assert_eq!(s.history.first().map(|r| r.text.as_str()), Some("你好世界"));

        // Correcting state stays calmly in Listening without flashing "处理中".
        let corr = s.apply_daemon_event(DaemonEvent::State {
            state: VoiceState::Correcting,
            session_id: Some("u3".to_owned()),
            ts_us: 2200,
        });
        assert_eq!(corr, PillAction::Show);
        assert_eq!(s.voice_state, VoiceState::Listening);
    }

    #[test]
    fn history_event_hydrates_and_deduplicates_without_showing_pill() {
        let mut s = AppState::for_state(ViewMode::Dashboard, VoiceState::Idle);
        let live = s.apply_daemon_event(DaemonEvent::Final {
            session_id: "s3".to_owned(),
            engine: "cloud".to_owned(),
            pass: 1,
            text: "最新一句".to_owned(),
            cold_start_ms: 0,
            ttfp_ms: 210,
            end_to_final_ms: 90,
            audio_dur_ms: 800,
            ts_us: 3000,
        });
        assert_eq!(live, PillAction::HideNow);

        let action = s.apply_daemon_event(DaemonEvent::History {
            items: vec![
                ("s2".to_owned(), "第二句".to_owned()),
                ("s1".to_owned(), "第一句".to_owned()),
                ("s3".to_owned(), "最新一句".to_owned()),
            ],
        });
        assert_eq!(action, PillAction::None);
        let ids: Vec<&str> = s.history.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["s2", "s1", "s3"]);
        // Live metadata for s3 is preserved when deduplicating.
        assert_eq!(s.history[2].ttfp_ms, 210);
        assert_eq!(s.history[0].time_label, "本次");
    }

    #[test]
    fn formatting_and_waveform_helpers() {
        assert_eq!(format_elapsed(0), "0:00");
        assert_eq!(format_elapsed(4_200), "0:04");
        assert_eq!(format_elapsed(65_900), "1:05");
        assert_eq!(bar_height_px(0), 4);
        assert_eq!(bar_height_px(100), 20);
        assert!((dot_opacity(1, 1) - 1.0).abs() < f32::EPSILON);
        assert!(dot_opacity(1, 0) < 1.0);
    }

    #[test]
    fn pill_animation_interpolates_breath_and_bars_smoothly() {
        let mut s = AppState::for_state(ViewMode::Pill, VoiceState::Listening);
        s.levels = [0, 20, 60, 100, 60, 20, 0];
        s.display_levels = [0.0; WAVE_BAR_COUNT];
        s.step_pill_animation(0.0, 0.016);
        assert!(s.breath_phase < 0.01);
        let first_center = s.display_levels[3];
        assert!(first_center > 10.0 && first_center < 60.0);

        s.step_pill_animation(0.8, 0.016);
        assert!(s.breath_phase > 0.99);
        assert!(s.display_levels[3] > first_center);
        assert!((bar_height_px_f32(50.0) - 12.0).abs() < 0.01);
    }

    #[test]
    fn replay_script_ends_with_exact_2wav_transcript() {
        let last = REPLAY_2WAV_STEPS.last().expect("replay steps non-empty");
        assert_eq!(last.state, VoiceState::Done);
        assert_eq!(last.committed_text, DONE_TRANSCRIPT_2WAV);
        assert_eq!(last.tail_ms, Some(382));
    }

    #[test]
    fn latency_budgets_sum_and_scale() {
        for engine in AsrEngine::ALL {
            let b = engine.budget();
            assert!(b.total_ms() > 0);
            assert!(b.total_ms() <= b.max_total_ms);
            assert!(b.bar_width_pct(b.ttfp_ms) >= 4);
        }
    }
}
