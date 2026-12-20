//! Process-lifetime delivery diagnostics shared with voice-cli. No text or audio.
#[repr(C)]
#[derive(Default, Copy, Clone)]
struct Failure {
    word: u64,
    // SYSTEMTIME in local time: year, month, weekday, day, hour, minute, second, ms.
    local: [u16; 8],
    elapsed_ms: u32,
    operation: u32,
    reason: u32,
    sequence: u32,
}
extern "C" {
    fn delivery_write(word: u64, failed: i32, operation: u32, reason: u32);
    fn delivery_failures(out: *mut Failure, capacity: u32) -> i32;
    fn lv_operation() -> u32;
    fn lv_reason() -> u32;
    fn delivery_read() -> u64;
}

pub const INLINE: u32 = 1;
pub const FINAL_ONLY: u32 = 2;
pub const BEGIN_FAILED: u32 = 3;
pub const UPDATE_FAILED: u32 = 4;
pub const COMMIT_FAILED: u32 = 5;
pub const RECOGNITION_FAILED: u32 = 6;
pub const CANCELLED: u32 = 7;
pub const INLINE_DONE: u32 = 8;
pub const FINAL_ONLY_DONE: u32 = 9;
pub const EMPTY: u32 = 10;
pub const MIC_FAILED: u32 = 11;

fn pack(route: u32, updates: u32, applied: u32, error: u32) -> u64 {
    ((error as u64) << 32)
        | (((route & 15) << 28) | (updates.min(16383) << 14) | applied.min(16383)) as u64
}
fn unpack(word: u64) -> (u32, u32, u32, u32) {
    let low = word as u32;
    (
        low >> 28,
        (low >> 14) & 16383,
        low & 16383,
        (word >> 32) as u32,
    )
}
pub fn report(route: u32, updates: u32, applied: u32, error: u32) {
    let input = matches!(route, BEGIN_FAILED | UPDATE_FAILED | COMMIT_FAILED);
    let failed = input || matches!(route, RECOGNITION_FAILED | MIC_FAILED);
    let (op, reason) = if input {
        unsafe { (lv_operation(), lv_reason()) }
    } else {
        (0, 0)
    };
    unsafe {
        delivery_write(
            pack(route, updates, applied, error),
            i32::from(failed),
            op,
            reason,
        )
    }
}
// Never store the free-form error message: it may contain network payloads,
// endpoint URLs or device identifiers. Only fixed local codes cross processes.
#[repr(u32)]
pub enum RecognitionStage {
    Start = 1,
    Audio,
    Finish,
}
const RECOGNITION_CODES: &[&str] = &[
    "unknown",
    "cloud_connect_failed",
    "cloud_send_failed",
    "cloud_stream_failed",
    "cloud_read_failed",
    "cloud_closed",
    "cloud_upstream_error",
    "cloud_finish_failed",
    "cloud_timeout",
    "identity_error",
    "opus_missing",
    "opus_error",
    "rng_error",
    "no_session",
    "cloud_thread_failed",
    "unsupported_sample_rate",
];

fn recognition_id(code: &str) -> u32 {
    RECOGNITION_CODES
        .iter()
        .position(|&candidate| candidate == code)
        .unwrap_or(0) as u32
}
pub fn recognition_error(stage: RecognitionStage, code: &str, updates: u32, applied: u32) {
    unsafe {
        delivery_write(
            pack(RECOGNITION_FAILED, updates, applied, 0),
            1,
            stage as u32,
            recognition_id(code),
        );
    }
}
fn summary(word: u64) -> String {
    let (route, partials, applied, error) = unpack(word);
    let mode = match route {
        INLINE => "行内输入中",
        FINAL_ONLY => "等待最终上屏",
        BEGIN_FAILED => "开始输入失败",
        UPDATE_FAILED => "行内更新失败",
        COMMIT_FAILED => "最终提交失败",
        RECOGNITION_FAILED => "语音识别失败",
        CANCELLED => "已取消或焦点已切换",
        INLINE_DONE => "行内输入完成",
        FINAL_ONLY_DONE => "仅最终上屏",
        EMPTY => "没有识别到文字",
        MIC_FAILED => "录音失败",
        _ => "尚未建立会话",
    };
    let detail = if error == 0 {
        String::new()
    } else {
        format!("，错误 0x{error:08X}")
    };
    format!("{mode}，中间结果 {partials} 次，行内更新 {applied} 次{detail}")
}

pub fn last() -> Option<String> {
    let word = unsafe { delivery_read() };
    (word != 0).then(|| summary(word))
}

// LVOperation and LVReason in tsf-lynxvoice/src/diagnostics.h.
// A broken pipe without a report from the host cannot be attributed to focus.
impl Failure {
    fn describe(self) -> String {
        let [year, month, _, day, hour, minute, sec, ms] = self.local;
        let mut line = format!(
            "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{sec:02}.{ms:03}  #{}  {} ms  {}",
            self.sequence,
            self.elapsed_ms,
            summary(self.word)
        );
        let (route, _, _, hr) = unpack(self.word);
        if route == RECOGNITION_FAILED {
            let phase = match self.operation {
                1 => "创建会话",
                2 => "推送音频",
                3 => "获取最终结果",
                _ => "未知阶段",
            };
            let code = RECOGNITION_CODES
                .get(self.reason as usize)
                .unwrap_or(&"unknown");
            line.push_str(&format!("  {phase} · {code}"));
            return line;
        }
        if !matches!(route, BEGIN_FAILED | UPDATE_FAILED | COMMIT_FAILED) {
            return line;
        }
        let op = match self.operation {
            1 => "连接编辑器",
            2 => "发送请求",
            3 => "等待回复",
            4 => "读取回复",
            5 => "编辑器返回",
            6 => "等待超时",
            _ => "本地输入检查",
        };
        let reason = match self.reason & 255 {
            2 => "编辑线程失去焦点",
            3 => "无法获取编辑上下文",
            4 => "编辑上下文已切换",
            5 => "预输入终止回调",
            6 => "连接空闲超时",
            7 => "编辑器读取管道失败",
            8 => "消息格式错误",
            9 => "编辑器回复失败",
            10 => "文本服务已停用",
            _ => match hr {
                0x80040205 if route == BEGIN_FAILED => "已有选区或无法获取光标",
                0x80040205 => "光标或选区已变化",
                0x80040504 => "编辑会话已失效",
                0x80040209 => "输入区不可写",
                0x80040509 => "缺少编辑上下文",
                0x80040500 | 0x80040208 => "编辑器忙或已有预输入",
                0x800705b4 => "未在规定时间内收到确认",
                0x8007006d | 0x800700e8 | 0x800700e9 => "管道断开，未收到编辑端原因",
                _ => "无进一步信息",
            },
        };
        line.push_str(&format!("  {op} · {reason}"));
        if (self.reason & 255) == 5 && self.reason > 255 {
            line.push_str(&termination_details(self.reason));
        }
        line
    }
}

// See diagnostics.h. A caller category describes an observed stack boundary,
// not the identity of the user action or script responsible for the callback.
fn termination_details(bits: u32) -> String {
    let source = |value: u32| {
        [
            "未知",
            "宿主",
            "Chromium",
            "RichEdit",
            "Windows",
            "输入法",
            "其他",
            "Lynx",
        ][(value & 7) as usize]
    };
    let phase = [
        "未知",
        "编辑会话外",
        "编辑锁内外切换",
        "创建组合",
        "替换文字",
        "设置光标",
        "结束组合",
        "检查范围",
    ][((bits >> 11) & 7) as usize];
    let range = [
        "未验证",
        "首帧光标在组合末尾",
        "首帧组合为空",
        "首帧光标偏离",
    ][((bits >> 14) & 3) as usize];
    let focus =
        ["焦点和前台均变化", "前台变化", "焦点变化", "焦点及前台相同"][((bits >> 27) & 3) as usize];
    let delay = (bits >> 16) & 2047;
    let elapsed = if delay == 2047 {
        "间隔未知或超过 2 秒".into()
    } else {
        format!("距上次写入 {delay} ms")
    };
    let mut callers = source(bits >> 8).to_string();
    if bits >> 29 != 0 {
        callers = format!("{} → TSF → {callers}", source(bits >> 29));
    }
    format!("  {callers} → TSF · {phase} · {range} · {focus} · {elapsed}")
}
pub fn failures() -> Result<Vec<String>, &'static str> {
    let mut entries = [Failure::default(); 16];
    // SAFETY: the reader copies at most capacity fixed-size records, by value.
    let n = unsafe { delivery_failures(entries.as_mut_ptr(), entries.len() as u32) };
    let rows = entries.get(..n as usize).ok_or("记录正在更新，请重试")?;
    Ok(rows.iter().map(|entry| entry.describe()).collect())
}

#[test]
fn error_detail_distinguishes_observed_and_unknown_disconnects() {
    assert_eq!(std::mem::size_of::<Failure>(), 40);
    let mut entry = Failure {
        word: pack(UPDATE_FAILED, 3, 2, 0x8007006d),
        operation: 3,
        local: [2026, 12, 1, 21, 2, 4, 9, 8],
        sequence: 7,
        elapsed_ms: 514,
        ..Default::default()
    };
    let unknown = entry.describe();
    assert!(unknown.contains("未收到编辑端原因") && !unknown.contains("失去焦点"));
    entry.reason = 2;
    let known = entry.describe();
    for field in [
        "02:04:09.008",
        "#7",
        "514 ms",
        "行内更新失败",
        "0x8007006D",
        "等待回复",
        "失去焦点",
    ] {
        assert!(known.contains(field), "{known}");
    }
}

#[test]
fn termination_preserves_callers_and_millisecond_offset() {
    let details = termination_details(
        5 | (2 << 8) | (1 << 11) | (1 << 14) | (58 << 16) | (3 << 27) | (7 << 29),
    );
    assert!(details.contains("Lynx → TSF → Chromium → TSF"));
    assert!(
        details.contains("58 ms")
            && details.contains("焦点及前台相同")
            && details.contains("首帧光标在组合末尾")
    );
}
#[test]
fn recognition_history_uses_only_known_codes() {
    let entry = Failure {
        word: pack(RECOGNITION_FAILED, 12, 12, 0),
        operation: RecognitionStage::Audio as u32,
        reason: recognition_id("cloud_read_failed"),
        ..Default::default()
    };
    assert!(entry.describe().contains("推送音频 · cloud_read_failed"));
    assert_eq!(recognition_id("untrusted error detail"), 0);
}

#[test]
fn counters_do_not_overlap() {
    assert_eq!(unpack(pack(5, 13, 11, 0x80040504)), (5, 13, 11, 0x80040504));
    assert_eq!(unpack(pack(9, 65536, 0, 0)), (9, 16383, 0, 0));
}
