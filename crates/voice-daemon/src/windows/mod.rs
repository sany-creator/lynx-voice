mod output;
use std::{
    env,
    time::{Duration, Instant},
};
use voice_daemon::asr::*;
use voice_daemon::capture::{
    is_energy_speech, rms_normalized, Capture, Control, Decision, SessionPolicy, AUDIO_SAMPLE_RATE,
};
use voice_daemon::delivery as stats;
extern "C" {
    fn lv_error() -> u32;
    fn notice(text: *const u16);
    fn control(stop: i32) -> i32;
    fn start_receiver(key: u32) -> i32;
    fn next_press() -> i32;
    fn mic_open(rate: u32) -> i32;
    fn mic_read(dst: *mut i16, capacity: usize, flush: i32) -> i32;
    fn mic_close();
    fn recording_control(toggle: i32) -> i32;
    fn publish_key(key: u32) -> i32;
    fn open_settings() -> i32;
    fn settings_requested() -> i32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn alert(s: &str) {
    unsafe { notice(wide(s).as_ptr()) }
}

use voice_config::{load_settings, TriggerMode, UserSettings};
fn hotkey(config: &UserSettings) -> u32 {
    config
        .trigger_key
        .strip_prefix('F')
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| (1..=11).contains(n))
        .unwrap_or(8)
}
fn make_engine() -> Result<doubao::DoubaoEngine, String> {
    let dir = env::var_os("LOCALAPPDATA").ok_or("无法访问用户数据目录")?;
    let config = doubao::DoubaoConfig {
        identity_path: std::path::PathBuf::from(dir).join("LynxVoice/doubao-identity.json"),
        libopus_path: Some(
            env::current_dir()
                .map_err(|_| "无法打开应用目录")?
                .join("opus.dll")
                .to_string_lossy()
                .into_owned(),
        ),
        endpoint: doubao::protocol::DEFAULT_WS_ENDPOINT.to_owned(),
        ..Default::default()
    };
    Ok(doubao::DoubaoEngine::new(config))
}
fn run(arg: &str) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    env::set_current_dir(exe.parent().unwrap()).map_err(|e| e.to_string())?;
    if arg == "settings" {
        if unsafe { open_settings() } == 0 {
            return Err("请先启动语音输入".into());
        }
        return Ok(());
    }
    if arg == "stop" || arg == "status" || arg == "restart" {
        let running = unsafe { control((arg != "status") as i32) != 0 };
        if arg == "status" && !running {
            return Err("未运行".into());
        }
        if arg != "restart" {
            return Ok(());
        }
        for _ in 0..100 {
            if unsafe { control(0) } == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if !matches!(arg, "" | "restart") {
        return Err("未知命令".to_owned());
    }
    let mut engine = make_engine()?;
    engine.warmup().map_err(|e| match e.code {
        "opus_missing" => "缺少语音编码库 opus.dll".to_owned(),
        "identity_error" => "豆包初始化失败，请检查网络连接".to_owned(),
        _ => "语音引擎初始化失败".to_owned(),
    })?;
    serve(&mut engine)
}

use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Child, Command, Stdio},
};
struct Mic;
impl Mic {
    fn open() -> Result<Self, &'static str> {
        if unsafe { mic_open(AUDIO_SAMPLE_RATE) } == 0 {
            Err("audio_read_error")
        } else {
            Ok(Self)
        }
    }
}
impl Drop for Mic {
    fn drop(&mut self) {
        unsafe { mic_close() }
    }
}
struct Ui {
    pill: Child,
    settings: Option<Child>,
    history: Vec<Value>,
    start: Instant,
    seq: u64,
}
fn launch(mode: &str) -> Result<Child, String> {
    let mut cmd = Command::new(env::current_dir().unwrap().join("lynx-voice-ui.exe"));
    cmd.args(["--mode", mode, "--ipc", "stdin"]);
    if mode == "pill" {
        cmd.arg("--transparent");
    }
    cmd.stdin(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动语音界面".into())
}
fn post(child: &mut Child, v: &Value) {
    if let Some(pipe) = child.stdin.as_mut() {
        let _ = writeln!(pipe, "{v}");
    }
}
impl Ui {
    fn send(&mut self, mut v: Value) {
        v["ts_us"] = json!(self.start.elapsed().as_micros() as u64);
        v["session_id"] = json!(self.seq.to_string());
        post(&mut self.pill, &v);
        if let Some(s) = &mut self.settings {
            post(s, &v)
        }
    }
    fn state(&mut self, state: &str) {
        self.send(json!({"ev":"state","state":state}))
    }
    fn settings(&mut self) {
        if self
            .settings
            .as_mut()
            .is_some_and(|s| matches!(s.try_wait(), Ok(None)))
        {
            return;
        }
        if let Ok(mut s) = launch("settings") {
            post(&mut s, &json!({"ev":"history","items":self.history}));
            self.settings = Some(s);
        }
    }
}
// Only the stage that failed can distinguish a protected selection at start
// from a caret move during dictation. Never replay an unconfirmed final.
fn input_error(stage: u32, hr: u32) -> &'static str {
    match hr {
        0x80040205 if stage == stats::BEGIN_FAILED => "input_selection",
        0x80040205 | 0x80040504 => "input_changed",
        0x80040209 => "input_readonly",
        0x80040509 => "input_missing",
        0x80040500 | 0x80040208 => "input_busy",
        0x800705b4 => "input_timeout",
        0x8007006d | 0x800700e8 | 0x800700e9 => "input_disconnected",
        _ if stage == stats::BEGIN_FAILED => "input_start",
        _ if stage == stats::UPDATE_FAILED => "input_update",
        _ => "commit_failed",
    }
}
fn report_failure(stage: u32, updates: u32, applied: u32) -> &'static str {
    let hr = unsafe { lv_error() };
    stats::report(stage, updates, applied, hr);
    input_error(stage, hr)
}

fn dictate(
    engine: &mut dyn AsrEngine,
    ui: &mut Ui,
    toggle: bool,
    show: bool,
) -> Result<(), &'static str> {
    stats::report(0, 0, 0, 0);
    let output = output::Output::begin().map_err(|_| report_failure(stats::BEGIN_FAILED, 0, 0))?;
    stats::report(stats::INLINE, 0, 0, 0);
    let mic = Mic::open().inspect_err(|_| stats::report(stats::MIC_FAILED, 0, 0, 0))?;
    let started = Instant::now();
    let mut capture = Capture::new(SessionPolicy::live(), AUDIO_SAMPLE_RATE);
    ui.seq += 1;
    ui.state("recording");
    let mut updates = 0u32;
    let mut applied = 0u32;

    engine
        .start_session(&ui.seq.to_string(), &SessionOptions::default())
        .inspect_err(|e| stats::recognition_error(stats::RecognitionStage::Start, e.code, 0, 0))
        .map_err(|e| e.code)?;
    let mut pcm = [0i16; 10240];
    let mut buffered = Vec::with_capacity(4096);
    loop {
        let control = match unsafe { recording_control(toggle as i32) } {
            -2 => return Err(report_failure(stats::UPDATE_FAILED, updates, applied)),
            1 => Control::Continue,
            0 => Control::Stop,
            _ => Control::Cancel,
        };
        let flush = match capture.poll(control, started.elapsed()) {
            Decision::Read => false,
            Decision::Stopped | Decision::Limit => true,
            Decision::Cancelled | Decision::TooShort => {
                stats::report(stats::CANCELLED, updates, applied, 0);
                ui.state("idle");
                return Ok(());
            }
            Decision::NoAudio => {
                stats::report(stats::MIC_FAILED, updates, applied, 0);
                return Err("mic_silent_timeout");
            }
        };
        let n = unsafe { mic_read(pcm.as_mut_ptr(), pcm.len(), flush as i32) };
        if n < 0 {
            stats::report(stats::MIC_FAILED, updates, applied, 0);
            return Err("audio_read_error");
        }
        if n > 0 {
            let chunk = &pcm[..n as usize];
            capture.record(chunk.len());
            let rms = rms_normalized(chunk);
            ui.send(json!({"ev":"audio_level","rms":rms,"vad":is_energy_speech(rms)}));
            buffered.extend_from_slice(chunk);
            if capture.minimum_reached() {
                let results = engine
                    .push_pcm(&buffered)
                    .inspect_err(|e| {
                        stats::recognition_error(
                            stats::RecognitionStage::Audio,
                            e.code,
                            updates,
                            applied,
                        )
                    })
                    .map_err(|e| e.code)?;
                buffered.clear();
                if let Some(update) = results.last() {
                    updates += results.len() as u32;
                    let clean: String = update.text.chars().filter(|c| !c.is_control()).collect();
                    if show && !clean.is_empty() {
                        output
                            .update(&clean)
                            .map_err(|_| report_failure(stats::UPDATE_FAILED, updates, applied))?;
                        applied += 1;
                    }
                    stats::report(stats::INLINE, updates, applied, 0);
                    ui.send(json!({"ev":"partial","text":update.text,"engine":engine.name()}));
                }
            }
        }
        if flush {
            break;
        }
        if n == 0 {
            std::thread::sleep(Duration::from_millis(6));
        }
    }
    drop(mic);
    ui.state("recognizing");
    let result = engine
        .finish()
        .inspect_err(|e| {
            stats::recognition_error(stats::RecognitionStage::Finish, e.code, updates, applied)
        })
        .map_err(|e| e.code)?;
    let text: String = result.text.chars().filter(|c| !c.is_control()).collect();
    if !text.trim().is_empty() {
        output
            .commit(&text)
            .map_err(|_| report_failure(stats::COMMIT_FAILED, updates, applied))?;
        stats::report(stats::INLINE_DONE, updates, applied, 0);
        ui.history.insert(
            0,
            json!({"session_id":ui.seq.to_string(),"text":text,"engine":engine.name()}),
        );
        ui.history.truncate(20);
        ui.send(json!({"ev":"final","text":text,"engine":engine.name(),"metrics":result.metrics}));
    } else {
        stats::report(stats::EMPTY, updates, applied, 0);
    }
    ui.state("idle");
    Ok(())
}
fn serve(engine: &mut dyn AsrEngine) -> Result<(), String> {
    let mut config = load_settings();
    let mut key = hotkey(&config);
    if unsafe { start_receiver(0x6f + key) } == 0 {
        return Err("语音输入已启动或无法启动".to_owned());
    }
    let mut ui = Ui {
        pill: launch("pill")?,
        settings: None,
        history: vec![],
        start: Instant::now(),
        seq: 0,
    };
    loop {
        let event = unsafe { next_press() };
        if event == 0 {
            break;
        }
        if unsafe { settings_requested() } != 0 {
            ui.settings();
        }
        if matches!(ui.pill.try_wait(), Ok(Some(_))) {
            ui.pill = launch("pill")?;
        }
        if event == 2 {
            let next = load_settings();
            if next != config {
                let k = hotkey(&next);
                if k != key {
                    if unsafe { publish_key(0x6f + k) } != 0 {
                        key = k
                    } else {
                        alert(&format!("快捷键更新失败，仍使用 F{key}"))
                    }
                }
                config = next;
            }
            continue;
        }
        let toggle = config.trigger_mode == TriggerMode::Toggle;
        let result = dictate(engine, &mut ui, toggle, config.show_live_text);
        engine.cancel();
        if let Err(code) = result {
            ui.send(json!({"ev":"error","code":code}))
        }
    }
    Ok(())
}
pub fn main() {
    let arg = env::args().nth(1).unwrap_or_default();
    if let Err(e) = run(&arg) {
        if arg.is_empty() || arg == "restart" {
            alert(&e)
        } else {
            eprintln!("{e}")
        }
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_failure_depends_on_edit_stage() {
        assert_eq!(
            input_error(stats::BEGIN_FAILED, 0x80040205),
            "input_selection"
        );
        assert_eq!(
            input_error(stats::UPDATE_FAILED, 0x80040205),
            "input_changed"
        );
        assert_eq!(
            input_error(stats::COMMIT_FAILED, 0x800705b4),
            "input_timeout"
        );
        assert_eq!(
            input_error(stats::BEGIN_FAILED, 0x80040209),
            "input_readonly"
        );
    }
    #[test]
    fn keys() {
        assert_eq!(hotkey(&UserSettings::default()), 8);
        assert_eq!(hotkey(&UserSettings::parse_ini("[TriggerKey]\n0=F9")), 9);
        assert_eq!(hotkey(&UserSettings::parse_ini("[Other]\n0=F2")), 8);
        assert_eq!(hotkey(&UserSettings::parse_ini("[TriggerKey]\n0=F12")), 8);
    }
}
