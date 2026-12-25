//! Global push-to-talk hotkey listener and pure key-state mapping.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use voice_config::TriggerMode;

const CG_EVENT_FLAG_MASK_SHIFT: u64 = 1 << 17;
const CG_EVENT_FLAG_MASK_CONTROL: u64 = 1 << 18;
const CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 1 << 19;
const CG_EVENT_FLAG_MASK_COMMAND: u64 = 1 << 20;

const KEY_ESCAPE: u16 = 0x35;
const KEY_F7: u16 = 0x62;
const KEY_F8: u16 = 0x64;
const KEY_F9: u16 = 0x65;
const KEY_F10: u16 = 0x6d;
const KEY_F11: u16 = 0x67;
const KEY_F12: u16 = 0x6f;
const KEY_F13: u16 = 0x69;
const KEY_F14: u16 = 0x6b;
const KEY_F15: u16 = 0x71;

const KEY_LEFT_COMMAND: u16 = 0x37;
const KEY_RIGHT_COMMAND: u16 = 0x36;
const KEY_LEFT_SHIFT: u16 = 0x38;
const KEY_RIGHT_SHIFT: u16 = 0x3c;
const KEY_LEFT_OPTION: u16 = 0x3a;
const KEY_RIGHT_OPTION: u16 = 0x3d;
const KEY_LEFT_CONTROL: u16 = 0x3b;
const KEY_RIGHT_CONTROL: u16 = 0x3e;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyKind {
    Down,
    Up,
    FlagsChanged,
    Other,
}

impl KeyKind {
    fn from_raw(value: i32) -> Self {
        match value {
            0 => Self::Down,
            1 => Self::Up,
            2 => Self::FlagsChanged,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacKeyEvent {
    pub kind: KeyKind,
    pub keycode: u16,
    pub flags: u64,
    pub autorepeat: bool,
    /// PID of the application the event was being delivered to. Used to query
    /// the focused accessibility element without relying on cached workspace
    /// frontmost state.
    pub target_pid: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Binding {
    Key { keycode: u16 },
    Modifier { keycode: u16, flag: u64 },
}

impl Binding {
    pub fn keycode(self) -> u16 {
        match self {
            Self::Key { keycode } | Self::Modifier { keycode, .. } => keycode,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotkeyIntent {
    Start,
    Stop,
    Cancel,
}

/// Maps Linux/Fcitx key names from `lynxvoice.conf` onto macOS virtual keys.
pub fn binding_for_name(name: &str) -> Option<Binding> {
    let trimmed = name.trim();
    let key = |keycode| Some(Binding::Key { keycode });
    let modifier = |keycode, flag| Some(Binding::Modifier { keycode, flag });
    match trimmed {
        "F7" => key(KEY_F7),
        "F8" => key(KEY_F8),
        "F9" => key(KEY_F9),
        "F10" => key(KEY_F10),
        "F11" => key(KEY_F11),
        "F12" => key(KEY_F12),
        "F13" => key(KEY_F13),
        "F14" => key(KEY_F14),
        "F15" => key(KEY_F15),
        "Control_R" => modifier(KEY_RIGHT_CONTROL, CG_EVENT_FLAG_MASK_CONTROL),
        "Control_L" => modifier(KEY_LEFT_CONTROL, CG_EVENT_FLAG_MASK_CONTROL),
        "Alt_R" => modifier(KEY_RIGHT_OPTION, CG_EVENT_FLAG_MASK_ALTERNATE),
        "Alt_L" => modifier(KEY_LEFT_OPTION, CG_EVENT_FLAG_MASK_ALTERNATE),
        "Super_R" => modifier(KEY_RIGHT_COMMAND, CG_EVENT_FLAG_MASK_COMMAND),
        "Super_L" => modifier(KEY_LEFT_COMMAND, CG_EVENT_FLAG_MASK_COMMAND),
        "Shift_R" => modifier(KEY_RIGHT_SHIFT, CG_EVENT_FLAG_MASK_SHIFT),
        "Shift_L" => modifier(KEY_LEFT_SHIFT, CG_EVENT_FLAG_MASK_SHIFT),
        _ => None,
    }
}

fn is_down_transition(binding: Binding, event: MacKeyEvent) -> bool {
    match binding {
        Binding::Key { .. } => event.kind == KeyKind::Down && !event.autorepeat,
        Binding::Modifier { flag, .. } => match event.kind {
            KeyKind::FlagsChanged => (event.flags & flag) != 0,
            KeyKind::Down => true,
            KeyKind::Up | KeyKind::Other => false,
        },
    }
}

fn is_up_transition(binding: Binding, event: MacKeyEvent) -> bool {
    match binding {
        Binding::Key { .. } => event.kind == KeyKind::Up,
        Binding::Modifier { flag, .. } => match event.kind {
            KeyKind::FlagsChanged => (event.flags & flag) == 0,
            KeyKind::Up => true,
            KeyKind::Down | KeyKind::Other => false,
        },
    }
}

/// Stateful translator from raw key events to start/stop/cancel intents.
#[derive(Default)]
pub struct HotkeyState {
    pressed: Option<Binding>,
    started_session: bool,
}

impl HotkeyState {
    pub fn on_event(
        &mut self,
        event: MacKeyEvent,
        trigger_key: &str,
        mode: TriggerMode,
        session_active: bool,
    ) -> Option<HotkeyIntent> {
        if event.kind == KeyKind::Down && !event.autorepeat && event.keycode == KEY_ESCAPE {
            if session_active {
                return Some(HotkeyIntent::Cancel);
            }
            return None;
        }

        if let Some(pressed) = self.pressed {
            if event.keycode == pressed.keycode() && is_up_transition(pressed, event) {
                self.pressed = None;
                if mode == TriggerMode::Hold && self.started_session {
                    self.started_session = false;
                    if session_active {
                        return Some(HotkeyIntent::Stop);
                    }
                }
                if mode == TriggerMode::Toggle {
                    self.started_session = false;
                }
                return None;
            }
        }

        let binding = binding_for_name(trigger_key)?;
        if event.keycode != binding.keycode() || !is_down_transition(binding, event) {
            return None;
        }
        if self.pressed.is_some() {
            return None;
        }
        self.pressed = Some(binding);
        match mode {
            TriggerMode::Hold => {
                if session_active {
                    self.started_session = false;
                    None
                } else {
                    self.started_session = true;
                    Some(HotkeyIntent::Start)
                }
            }
            TriggerMode::Toggle => {
                self.started_session = !session_active;
                if session_active {
                    Some(HotkeyIntent::Stop)
                } else {
                    Some(HotkeyIntent::Start)
                }
            }
        }
    }
}

type NativeKeyCallback = extern "C" fn(*mut c_void, i32, u16, u64, i32, i32) -> i32;

unsafe extern "C" {
    fn lynx_macos_hotkey_run_once(callback: NativeKeyCallback, ctx: *mut c_void) -> i32;
}

/// Tracks the currently configured trigger key so the event tap can swallow
/// that key's events instead of leaking them into the focused application.
#[derive(Default)]
pub struct HotkeyFilter {
    packed: AtomicU64,
}

impl HotkeyFilter {
    const KIND_SHIFT: u32 = 16;
    const KEYCODE_MASK: u64 = 0xffff;

    pub fn set(&self, binding: Option<Binding>) {
        let packed = match binding {
            Some(Binding::Key { keycode }) => (1u64 << Self::KIND_SHIFT) | u64::from(keycode),
            Some(Binding::Modifier { keycode, .. }) => {
                (2u64 << Self::KIND_SHIFT) | u64::from(keycode)
            }
            None => 0,
        };
        self.packed.store(packed, Ordering::Release);
    }

    fn should_consume(&self, event: MacKeyEvent) -> bool {
        let packed = self.packed.load(Ordering::Acquire);
        let kind = packed >> Self::KIND_SHIFT;
        let keycode = (packed & Self::KEYCODE_MASK) as u16;
        kind != 0 && event.keycode == keycode
    }
}

struct CallbackContext {
    tx: mpsc::Sender<MacKeyEvent>,
    filter: Arc<HotkeyFilter>,
}

extern "C" fn key_callback(
    ctx: *mut c_void,
    kind: i32,
    keycode: u16,
    flags: u64,
    autorepeat: i32,
    target_pid: i32,
) -> i32 {
    if ctx.is_null() {
        return 0;
    }
    // SAFETY: `ctx` points to the live `CallbackContext` owned by the listener
    // thread for the entire duration of `lynx_macos_hotkey_run_once`.
    let context = unsafe { &*(ctx.cast::<CallbackContext>()) };
    let event = MacKeyEvent {
        kind: KeyKind::from_raw(kind),
        keycode,
        flags,
        autorepeat: autorepeat != 0,
        target_pid,
    };
    let consume = context.filter.should_consume(event);
    let _ = context.tx.send(event);
    i32::from(consume)
}

/// Spawns the event-tap thread, waiting for Accessibility permission if needed.
pub fn spawn_listener(tx: mpsc::Sender<MacKeyEvent>, filter: Arc<HotkeyFilter>) {
    let _ = thread::Builder::new()
        .name("lynx-voice-hotkey".to_owned())
        .spawn(move || {
            let context = CallbackContext { tx, filter };
            let ctx_ptr = (&context as *const CallbackContext)
                .cast::<c_void>()
                .cast_mut();
            let mut announced = false;
            loop {
                if !crate::macos::input::accessibility_trusted(false) {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }
                if !announced {
                    announced = true;
                    eprintln!("[hotkey] 全局快捷键已就绪");
                }
                // SAFETY: callback and context stay valid for this blocking call.
                let rc = unsafe { lynx_macos_hotkey_run_once(key_callback, ctx_ptr) };
                if rc == 0 {
                    continue;
                }
                thread::sleep(Duration::from_millis(500));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_event(kind: KeyKind, keycode: u16) -> MacKeyEvent {
        MacKeyEvent {
            kind,
            keycode,
            flags: 0,
            autorepeat: false,
            target_pid: 0,
        }
    }

    fn modifier_event(keycode: u16, flag: u64, down: bool) -> MacKeyEvent {
        MacKeyEvent {
            kind: KeyKind::FlagsChanged,
            keycode,
            flags: if down { flag } else { 0 },
            autorepeat: false,
            target_pid: 0,
        }
    }

    #[test]
    fn maps_config_key_names_to_mac_virtual_keys() {
        assert_eq!(
            binding_for_name("F8"),
            Some(Binding::Key { keycode: KEY_F8 })
        );
        assert_eq!(
            binding_for_name("Control_R"),
            Some(Binding::Modifier {
                keycode: KEY_RIGHT_CONTROL,
                flag: CG_EVENT_FLAG_MASK_CONTROL,
            })
        );
        assert_eq!(
            binding_for_name("Alt_R"),
            Some(Binding::Modifier {
                keycode: KEY_RIGHT_OPTION,
                flag: CG_EVENT_FLAG_MASK_ALTERNATE,
            })
        );
        assert_eq!(binding_for_name("Pause"), None);
        assert_eq!(binding_for_name(""), None);
    }

    #[test]
    fn hold_mode_starts_on_key_down_and_stops_on_key_up() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_F8),
                "F8",
                TriggerMode::Hold,
                false
            ),
            Some(HotkeyIntent::Start)
        );
        assert_eq!(
            state.on_event(
                MacKeyEvent {
                    autorepeat: true,
                    ..key_event(KeyKind::Down, KEY_F8)
                },
                "F8",
                TriggerMode::Hold,
                true
            ),
            None
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Up, KEY_F8),
                "F8",
                TriggerMode::Hold,
                true
            ),
            Some(HotkeyIntent::Stop)
        );
    }

    #[test]
    fn hold_mode_ignores_sessions_not_started_by_the_hotkey() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_F8),
                "F8",
                TriggerMode::Hold,
                true
            ),
            None
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Up, KEY_F8),
                "F8",
                TriggerMode::Hold,
                true
            ),
            None
        );
    }

    #[test]
    fn toggle_mode_alternates_start_and_stop() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_F9),
                "F9",
                TriggerMode::Toggle,
                false
            ),
            Some(HotkeyIntent::Start)
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Up, KEY_F9),
                "F9",
                TriggerMode::Toggle,
                true
            ),
            None
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_F9),
                "F9",
                TriggerMode::Toggle,
                true
            ),
            Some(HotkeyIntent::Stop)
        );
    }

    #[test]
    fn modifier_flags_track_press_and_release() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                modifier_event(KEY_RIGHT_CONTROL, CG_EVENT_FLAG_MASK_CONTROL, true),
                "Control_R",
                TriggerMode::Hold,
                false
            ),
            Some(HotkeyIntent::Start)
        );
        assert_eq!(
            state.on_event(
                modifier_event(KEY_RIGHT_CONTROL, CG_EVENT_FLAG_MASK_CONTROL, false),
                "Control_R",
                TriggerMode::Hold,
                true
            ),
            Some(HotkeyIntent::Stop)
        );
    }

    #[test]
    fn escape_cancels_only_when_a_session_is_active() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_ESCAPE),
                "F8",
                TriggerMode::Hold,
                false
            ),
            None
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_ESCAPE),
                "F8",
                TriggerMode::Hold,
                true
            ),
            Some(HotkeyIntent::Cancel)
        );
    }

    #[test]
    fn release_still_matches_after_config_changes() {
        let mut state = HotkeyState::default();
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Down, KEY_F8),
                "F8",
                TriggerMode::Hold,
                false
            ),
            Some(HotkeyIntent::Start)
        );
        assert_eq!(
            state.on_event(
                key_event(KeyKind::Up, KEY_F8),
                "F9",
                TriggerMode::Hold,
                true
            ),
            Some(HotkeyIntent::Stop)
        );
    }

    #[test]
    fn filter_only_consumes_the_configured_trigger_key() {
        let filter = HotkeyFilter::default();
        let f8 = MacKeyEvent {
            kind: KeyKind::Down,
            keycode: KEY_F8,
            flags: 0,
            autorepeat: false,
            target_pid: 0,
        };
        assert!(!filter.should_consume(f8));

        filter.set(Some(Binding::Key { keycode: KEY_F8 }));
        assert!(filter.should_consume(f8));
        assert!(!filter.should_consume(MacKeyEvent {
            keycode: KEY_F9,
            ..f8
        }));

        filter.set(Some(Binding::Modifier {
            keycode: KEY_RIGHT_OPTION,
            flag: CG_EVENT_FLAG_MASK_ALTERNATE,
        }));
        assert!(!filter.should_consume(f8));
        assert!(filter.should_consume(modifier_event(
            KEY_RIGHT_OPTION,
            CG_EVENT_FLAG_MASK_ALTERNATE,
            true
        )));

        filter.set(None);
        assert!(!filter.should_consume(f8));
    }
}
