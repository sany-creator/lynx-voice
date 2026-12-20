//! Real `libsherpa-onnx-c-api.so` (1.13.8) runtime bindings for resident `x-asr-960ms`.
//!
//! Every `#[repr(C)]` struct layout and field offset below is verified against
//! `asr-bench/sherpa-c-api-1.13.8.h` (matching installed `1.13.8`, `sha1=11afbd00`)
//! with compile-time `size_of` and `offset_of!` assertions.
//!
//! # Critical Tail-Pad Fix
//! `x-asr-960ms` operates on fixed 960ms chunks and truncates 1–4 trailing words when
//! `SherpaOnnxOnlineStreamInputFinished()` is called with 0ms trailing silence.
//! [`XasrEngine::finish`] **always** appends `tail_pad_ms` (default **800ms = 12,800 zero
//! `f32` samples**) before flushing so final words are never dropped.

use super::{
    AsrEngine, AsrError, FinalResult, PartialUpdate, SessionOptions, SessionStartInfo,
    DEFAULT_XASR_TAIL_PAD_MS,
};
use crate::protocol::FinalMetrics;
use libloading::{Library, Symbol};
use std::ffi::{c_char, c_void, CStr, CString};
use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

pub const DEFAULT_SHERPA_LIB: &str = "/usr/lib/fcitx5-vinput/libsherpa-onnx-c-api.so";
pub const DEFAULT_XASR_MODEL_DIR: &str =
    "~/.local/share/vinput/models/sherpa-onnx/x-asr-960ms-streaming-zipformer-transducer-zh-en-punct-int8";

// ---------------------------------------------------------------------------
// Exact sherpa-onnx 1.13.8 C ABI structs (`sherpa-c-api-1.13.8.h`)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineTransducerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    joiner: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineParaformerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineZipformer2CtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineNemoCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineToneCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineModelConfig {
    transducer: SherpaOnnxOnlineTransducerModelConfig,
    paraformer: SherpaOnnxOnlineParaformerModelConfig,
    zipformer2_ctc: SherpaOnnxOnlineZipformer2CtcModelConfig,
    tokens: *const c_char,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    tokens_buf: *const c_char,
    tokens_buf_size: i32,
    nemo_ctc: SherpaOnnxOnlineNemoCtcModelConfig,
    t_one_ctc: SherpaOnnxOnlineToneCtcModelConfig,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxFeatureConfig {
    sample_rate: i32,
    feature_dim: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineCtcFstDecoderConfig {
    graph: *const c_char,
    max_active: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxHomophoneReplacerConfig {
    dict_dir: *const c_char,
    lexicon: *const c_char,
    rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct SherpaOnnxOnlineRecognizerConfig {
    feat_config: SherpaOnnxFeatureConfig,
    model_config: SherpaOnnxOnlineModelConfig,
    decoding_method: *const c_char,
    max_active_paths: i32,
    enable_endpoint: i32,
    rule1_min_trailing_silence: f32,
    rule2_min_trailing_silence: f32,
    rule3_min_utterance_length: f32,
    hotwords_file: *const c_char,
    hotwords_score: f32,
    ctc_fst_decoder_config: SherpaOnnxOnlineCtcFstDecoderConfig,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: f32,
    hotwords_buf: *const c_char,
    hotwords_buf_size: i32,
    hr: SherpaOnnxHomophoneReplacerConfig,
}

#[repr(C)]
struct SherpaOnnxOnlineRecognizerResult {
    text: *const c_char,
    tokens: *const c_char,
    tokens_arr: *const *const c_char,
    timestamps: *mut f32,
    count: i32,
    json: *const c_char,
}

// Compile-time ABI checks verified against `gcc` probe of `sherpa-c-api-1.13.8.h` (x86_64 LP64).
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<SherpaOnnxOnlineTransducerModelConfig>() == 24);
    assert!(size_of::<SherpaOnnxOnlineParaformerModelConfig>() == 16);
    assert!(size_of::<SherpaOnnxOnlineZipformer2CtcModelConfig>() == 8);
    assert!(size_of::<SherpaOnnxOnlineNemoCtcModelConfig>() == 8);
    assert!(size_of::<SherpaOnnxOnlineToneCtcModelConfig>() == 8);
    assert!(size_of::<SherpaOnnxOnlineModelConfig>() == 136);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, transducer) == 0);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, paraformer) == 24);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, zipformer2_ctc) == 40);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, tokens) == 48);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, num_threads) == 56);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, provider) == 64);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, debug) == 72);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, model_type) == 80);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, modeling_unit) == 88);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, bpe_vocab) == 96);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, tokens_buf) == 104);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, tokens_buf_size) == 112);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, nemo_ctc) == 120);
    assert!(offset_of!(SherpaOnnxOnlineModelConfig, t_one_ctc) == 128);

    assert!(size_of::<SherpaOnnxFeatureConfig>() == 8);
    assert!(size_of::<SherpaOnnxOnlineCtcFstDecoderConfig>() == 16);
    assert!(size_of::<SherpaOnnxHomophoneReplacerConfig>() == 24);
    assert!(size_of::<SherpaOnnxOnlineRecognizerConfig>() == 272);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, feat_config) == 0);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, model_config) == 8);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, decoding_method) == 144);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, max_active_paths) == 152);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, enable_endpoint) == 156);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, rule1_min_trailing_silence) == 160);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, rule2_min_trailing_silence) == 164);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, rule3_min_utterance_length) == 168);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, hotwords_file) == 176);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, hotwords_score) == 184);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, ctc_fst_decoder_config) == 192);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, rule_fsts) == 208);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, rule_fars) == 216);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, blank_penalty) == 224);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, hotwords_buf) == 232);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, hotwords_buf_size) == 240);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerConfig, hr) == 248);

    assert!(size_of::<SherpaOnnxOnlineRecognizerResult>() == 48);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, text) == 0);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, tokens) == 8);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, tokens_arr) == 16);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, timestamps) == 24);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, count) == 32);
    assert!(offset_of!(SherpaOnnxOnlineRecognizerResult, json) == 40);
};

// ---------------------------------------------------------------------------
// Dynamic symbol table
// ---------------------------------------------------------------------------

type FnGetStr = unsafe extern "C" fn() -> *const c_char;
type FnCreateRecognizer =
    unsafe extern "C" fn(config: *const SherpaOnnxOnlineRecognizerConfig) -> *const c_void;
type FnDestroyRecognizer = unsafe extern "C" fn(recognizer: *const c_void);
type FnCreateStream = unsafe extern "C" fn(recognizer: *const c_void) -> *const c_void;
type FnDestroyStream = unsafe extern "C" fn(stream: *const c_void);
type FnAcceptWaveform =
    unsafe extern "C" fn(stream: *const c_void, sample_rate: i32, samples: *const f32, n: i32);
type FnIsStreamReady =
    unsafe extern "C" fn(recognizer: *const c_void, stream: *const c_void) -> i32;
type FnDecodeStream = unsafe extern "C" fn(recognizer: *const c_void, stream: *const c_void);
type FnGetResult = unsafe extern "C" fn(
    recognizer: *const c_void,
    stream: *const c_void,
) -> *const SherpaOnnxOnlineRecognizerResult;
type FnDestroyResult = unsafe extern "C" fn(result: *const SherpaOnnxOnlineRecognizerResult);
type FnInputFinished = unsafe extern "C" fn(stream: *const c_void);

struct SherpaApi {
    // Dropped after recognizer/stream pointers are destroyed.
    _lib: Library,
    version: String,
    git_sha1: String,
    create_recognizer: FnCreateRecognizer,
    destroy_recognizer: FnDestroyRecognizer,
    create_stream: FnCreateStream,
    destroy_stream: FnDestroyStream,
    accept_waveform: FnAcceptWaveform,
    is_stream_ready: FnIsStreamReady,
    decode_stream: FnDecodeStream,
    get_result: FnGetResult,
    destroy_result: FnDestroyResult,
    input_finished: FnInputFinished,
}

impl SherpaApi {
    fn load(lib_path: &Path) -> Result<Self, AsrError> {
        let lib = unsafe { Library::new(lib_path) }.map_err(|e| {
            AsrError::new(
                "sherpa_load_failed",
                format!("failed to dlopen {}: {e}", lib_path.display()),
            )
        })?;

        unsafe {
            let load_sym = |name: &[u8]| -> Result<*mut c_void, AsrError> {
                let sym: Symbol<*mut c_void> = lib.get(name).map_err(|e| {
                    AsrError::new(
                        "sherpa_symbol_missing",
                        format!(
                            "missing symbol {} in {}: {e}",
                            String::from_utf8_lossy(name),
                            lib_path.display()
                        ),
                    )
                })?;
                Ok(*sym)
            };

            let get_ver: Symbol<FnGetStr> = lib.get(b"SherpaOnnxGetVersionStr\0").map_err(|e| {
                AsrError::new("sherpa_symbol_missing", format!("SherpaOnnxGetVersionStr: {e}"))
            })?;
            let get_sha: Symbol<FnGetStr> = lib.get(b"SherpaOnnxGetGitSha1\0").map_err(|e| {
                AsrError::new("sherpa_symbol_missing", format!("SherpaOnnxGetGitSha1: {e}"))
            })?;

            let version = cstr_to_string(get_ver());
            let git_sha1 = cstr_to_string(get_sha());

            let create_recognizer: FnCreateRecognizer =
                std::mem::transmute(load_sym(b"SherpaOnnxCreateOnlineRecognizer\0")?);
            let destroy_recognizer: FnDestroyRecognizer =
                std::mem::transmute(load_sym(b"SherpaOnnxDestroyOnlineRecognizer\0")?);
            let create_stream: FnCreateStream =
                std::mem::transmute(load_sym(b"SherpaOnnxCreateOnlineStream\0")?);
            let destroy_stream: FnDestroyStream =
                std::mem::transmute(load_sym(b"SherpaOnnxDestroyOnlineStream\0")?);
            let accept_waveform: FnAcceptWaveform =
                std::mem::transmute(load_sym(b"SherpaOnnxOnlineStreamAcceptWaveform\0")?);
            let is_stream_ready: FnIsStreamReady =
                std::mem::transmute(load_sym(b"SherpaOnnxIsOnlineStreamReady\0")?);
            let decode_stream: FnDecodeStream =
                std::mem::transmute(load_sym(b"SherpaOnnxDecodeOnlineStream\0")?);
            let get_result: FnGetResult =
                std::mem::transmute(load_sym(b"SherpaOnnxGetOnlineStreamResult\0")?);
            let destroy_result: FnDestroyResult =
                std::mem::transmute(load_sym(b"SherpaOnnxDestroyOnlineRecognizerResult\0")?);
            let input_finished: FnInputFinished =
                std::mem::transmute(load_sym(b"SherpaOnnxOnlineStreamInputFinished\0")?);

            Ok(Self {
                _lib: lib,
                version,
                git_sha1,
                create_recognizer,
                destroy_recognizer,
                create_stream,
                destroy_stream,
                accept_waveform,
                is_stream_ready,
                decode_stream,
                get_result,
                destroy_result,
                input_finished,
            })
        }
    }
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn path_to_cstring(path: &Path) -> Result<CString, AsrError> {
    let s = path.to_str().ok_or_else(|| {
        AsrError::new(
            "invalid_path",
            format!("non-UTF-8 path: {}", path.display()),
        )
    })?;
    CString::new(s)
        .map_err(|e| AsrError::new("invalid_path", format!("NUL byte in path: {e}")))
}

/// Configuration for [`XasrEngine`].
#[derive(Debug, Clone)]
pub struct XasrConfig {
    pub sherpa_lib: PathBuf,
    pub model_dir: PathBuf,
    pub num_threads: i32,
    pub tail_pad_ms: u32,
}

impl Default for XasrConfig {
    fn default() -> Self {
        Self {
            sherpa_lib: PathBuf::from(DEFAULT_SHERPA_LIB),
            model_dir: PathBuf::from(DEFAULT_XASR_MODEL_DIR),
            num_threads: 2,
            tail_pad_ms: DEFAULT_XASR_TAIL_PAD_MS,
        }
    }
}

struct ActiveXasrSession {
    stream: *const c_void,
    sample_rate: u32,
    tail_pad_ms: u32,
    samples_fed: usize,
    last_text: String,
    cold_start_ms: f64,
    first_audio_at: Option<Instant>,
    ttfp_ms: Option<f64>,
    decode_time: Duration,
}

/// Resident `sherpa-onnx` streaming zipformer engine (`x-asr-960ms`).
pub struct XasrEngine {
    cfg: XasrConfig,
    api: Option<SherpaApi>,
    recognizer: *const c_void,
    active: Option<ActiveXasrSession>,
    pcm_f32_scratch: Vec<f32>,
    tail_pad_zeros: Vec<f32>,
}

// SAFETY: `XasrEngine` is owned exclusively by the daemon's single ASR worker thread
// and never invokes sherpa-onnx handles concurrently.
unsafe impl Send for XasrEngine {}

impl XasrEngine {
    pub fn new(cfg: XasrConfig) -> Self {
        Self {
            cfg,
            api: None,
            recognizer: ptr::null(),
            active: None,
            pcm_f32_scratch: Vec::with_capacity(4096),
            tail_pad_zeros: Vec::new(),
        }
    }

    pub fn is_resident(&self) -> bool {
        !self.recognizer.is_null() && self.api.is_some()
    }

    pub fn runtime_info(&self) -> Option<(&str, &str)> {
        self.api
            .as_ref()
            .map(|a| (a.version.as_str(), a.git_sha1.as_str()))
    }

    fn ensure_loaded(&mut self) -> Result<bool, AsrError> {
        if self.is_resident() {
            return Ok(true);
        }

        let api = SherpaApi::load(&self.cfg.sherpa_lib)?;
        let dir = &self.cfg.model_dir;
        let encoder = dir.join("encoder.int8.onnx");
        let decoder = dir.join("decoder.onnx");
        let joiner = dir.join("joiner.int8.onnx");
        let tokens = dir.join("tokens.txt");
        let bpe_vocab = dir.join("bpe.vocab");

        for req in [&encoder, &decoder, &joiner, &tokens] {
            if !req.is_file() {
                return Err(AsrError::new(
                    "model_missing",
                    format!("required model file not found: {}", req.display()),
                ));
            }
        }

        let c_enc = path_to_cstring(&encoder)?;
        let c_dec = path_to_cstring(&decoder)?;
        let c_join = path_to_cstring(&joiner)?;
        let c_tok = path_to_cstring(&tokens)?;
        let c_provider = CString::new("cpu").unwrap();
        let c_decoding = CString::new("greedy_search").unwrap();
        let c_modeling_unit = CString::new("bpe").unwrap();
        let c_bpe_vocab = if bpe_vocab.is_file() {
            Some(path_to_cstring(&bpe_vocab)?)
        } else {
            None
        };

        let mut cfg: SherpaOnnxOnlineRecognizerConfig = unsafe { std::mem::zeroed() };
        cfg.feat_config.sample_rate = 16_000;
        cfg.feat_config.feature_dim = 80;
        cfg.model_config.transducer.encoder = c_enc.as_ptr();
        cfg.model_config.transducer.decoder = c_dec.as_ptr();
        cfg.model_config.transducer.joiner = c_join.as_ptr();
        cfg.model_config.tokens = c_tok.as_ptr();
        cfg.model_config.num_threads = self.cfg.num_threads.max(1);
        cfg.model_config.provider = c_provider.as_ptr();
        cfg.model_config.debug = 0;
        if let Some(ref vocab) = c_bpe_vocab {
            cfg.model_config.modeling_unit = c_modeling_unit.as_ptr();
            cfg.model_config.bpe_vocab = vocab.as_ptr();
        }
        cfg.decoding_method = c_decoding.as_ptr();
        cfg.max_active_paths = 4;
        cfg.enable_endpoint = 0;
        cfg.rule1_min_trailing_silence = 2.4;
        cfg.rule2_min_trailing_silence = 1.2;
        cfg.rule3_min_utterance_length = 20.0;

        let recognizer = unsafe { (api.create_recognizer)(&cfg) };
        if recognizer.is_null() {
            return Err(AsrError::new(
                "recognizer_init_failed",
                format!(
                    "SherpaOnnxCreateOnlineRecognizer returned NULL (lib={} {}, model={})",
                    api.version,
                    api.git_sha1,
                    dir.display()
                ),
            ));
        }

        eprintln!(
            "[xasr] loaded resident recognizer: sherpa-onnx {} (sha1={}), threads={}, default_tail_pad={}ms",
            api.version, api.git_sha1, self.cfg.num_threads.max(1), self.cfg.tail_pad_ms
        );

        self.api = Some(api);
        self.recognizer = recognizer;
        Ok(false)
    }

    fn read_result_text(api: &SherpaApi, recognizer: *const c_void, stream: *const c_void) -> String {
        unsafe {
            let res = (api.get_result)(recognizer, stream);
            if res.is_null() {
                return String::new();
            }
            let text = cstr_to_string((*res).text);
            (api.destroy_result)(res);
            text
        }
    }

    fn destroy_active_stream(&mut self) {
        if let Some(active) = self.active.take() {
            if let Some(ref api) = self.api {
                unsafe {
                    (api.destroy_stream)(active.stream);
                }
            }
        }
    }
}

impl Drop for XasrEngine {
    fn drop(&mut self) {
        self.destroy_active_stream();
        if !self.recognizer.is_null() {
            if let Some(ref api) = self.api {
                unsafe {
                    (api.destroy_recognizer)(self.recognizer);
                }
            }
            self.recognizer = ptr::null();
        }
        // `self.api` drops last, unloading `libsherpa-onnx-c-api.so`.
    }
}

impl AsrEngine for XasrEngine {
    fn name(&self) -> &'static str {
        "xasr"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["x-asr", "local"]
    }

    fn is_available(&self) -> bool {
        self.cfg.sherpa_lib.is_file() && self.cfg.model_dir.is_dir()
    }

    fn is_resident(&self) -> bool {
        XasrEngine::is_resident(self)
    }

    fn warmup(&mut self) -> Result<Duration, AsrError> {
        let t0 = Instant::now();
        self.ensure_loaded()?;
        Ok(t0.elapsed())
    }

    fn start_session(
        &mut self,
        _session_id: &str,
        opts: &SessionOptions,
    ) -> Result<SessionStartInfo, AsrError> {
        // Ensure any leftover stream is freed before creating a new one.
        self.destroy_active_stream();

        let t0 = Instant::now();
        let reused_resident = self.ensure_loaded()?;
        let api = self.api.as_ref().expect("api loaded");
        let stream = unsafe { (api.create_stream)(self.recognizer) };
        if stream.is_null() {
            return Err(AsrError::new(
                "stream_create_failed",
                "SherpaOnnxCreateOnlineStream returned NULL",
            ));
        }
        let cold_start_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let tail_pad_ms = if opts.tail_pad_ms > 0 {
            opts.tail_pad_ms
        } else {
            self.cfg.tail_pad_ms
        };

        self.active = Some(ActiveXasrSession {
            stream,
            sample_rate: opts.sample_rate.max(1),
            tail_pad_ms,
            samples_fed: 0,
            last_text: String::new(),
            cold_start_ms,
            first_audio_at: None,
            ttfp_ms: None,
            decode_time: Duration::ZERO,
        });

        Ok(SessionStartInfo {
            engine: "xasr",
            cold_start_ms,
            reused_resident,
        })
    }

    fn push_pcm(&mut self, samples: &[i16]) -> Result<Vec<PartialUpdate>, AsrError> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        let api = self
            .api
            .as_ref()
            .ok_or_else(|| AsrError::new("not_loaded", "xasr recognizer not initialized"))?;
        let session = self
            .active
            .as_mut()
            .ok_or_else(|| AsrError::new("no_session", "xasr session not started"))?;

        let first_at = *session.first_audio_at.get_or_insert_with(Instant::now);

        self.pcm_f32_scratch.clear();
        self.pcm_f32_scratch.reserve(samples.len());
        self.pcm_f32_scratch
            .extend(samples.iter().map(|&s| s as f32 / 32_768.0));

        unsafe {
            (api.accept_waveform)(
                session.stream,
                session.sample_rate as i32,
                self.pcm_f32_scratch.as_ptr(),
                self.pcm_f32_scratch.len() as i32,
            );
        }
        session.samples_fed += samples.len();

        let mut updates = Vec::new();
        while unsafe { (api.is_stream_ready)(self.recognizer, session.stream) } != 0 {
            let td = Instant::now();
            unsafe {
                (api.decode_stream)(self.recognizer, session.stream);
            }
            session.decode_time += td.elapsed();

            let text = Self::read_result_text(api, self.recognizer, session.stream);
            if !text.is_empty() && text != session.last_text {
                if session.ttfp_ms.is_none() {
                    session.ttfp_ms = Some(first_at.elapsed().as_secs_f64() * 1000.0);
                }
                session.last_text = text.clone();
                updates.push(PartialUpdate { pass: 1, text });
            }
        }
        Ok(updates)
    }

    fn finish(&mut self) -> Result<FinalResult, AsrError> {
        let t_finish = Instant::now();
        let api = self
            .api
            .as_ref()
            .ok_or_else(|| AsrError::new("not_loaded", "xasr recognizer not initialized"))?;
        let mut session = self
            .active
            .take()
            .ok_or_else(|| AsrError::new("no_session", "xasr session not started"))?;

        // CRITICAL: Always append trailing zero silence (default 800ms = 12,800 samples)
        // before calling InputFinished() so x-asr-960ms never truncates trailing words.
        let pad_samples = (session.sample_rate as usize * session.tail_pad_ms as usize) / 1000;
        if pad_samples > 0 {
            if self.tail_pad_zeros.len() < pad_samples {
                self.tail_pad_zeros.resize(pad_samples, 0.0);
            }
            unsafe {
                (api.accept_waveform)(
                    session.stream,
                    session.sample_rate as i32,
                    self.tail_pad_zeros.as_ptr(),
                    pad_samples as i32,
                );
            }
        }

        unsafe {
            (api.input_finished)(session.stream);
        }

        let td = Instant::now();
        while unsafe { (api.is_stream_ready)(self.recognizer, session.stream) } != 0 {
            unsafe {
                (api.decode_stream)(self.recognizer, session.stream);
            }
        }
        session.decode_time += td.elapsed();

        let text = Self::read_result_text(api, self.recognizer, session.stream);
        unsafe {
            (api.destroy_stream)(session.stream);
        }

        let end_to_final_ms = t_finish.elapsed().as_secs_f64() * 1000.0;
        let audio_dur_ms = session.samples_fed as f64 * 1000.0 / session.sample_rate as f64;
        let rtf = if audio_dur_ms > 0.0 {
            session.decode_time.as_secs_f64() * 1000.0 / audio_dur_ms
        } else {
            0.0
        };

        Ok(FinalResult {
            engine: "xasr",
            pass: 1,
            text,
            metrics: FinalMetrics {
                cold_start_ms: session.cold_start_ms,
                ttfp_ms: session.ttfp_ms.unwrap_or(end_to_final_ms),
                end_to_final_ms,
                audio_dur_ms,
                rtf: Some(rtf),
                tail_pad_ms: Some(session.tail_pad_ms),
            },
        })
    }

    fn cancel(&mut self) {
        self.destroy_active_stream();
    }
}
