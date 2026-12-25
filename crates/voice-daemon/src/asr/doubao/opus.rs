//! Dynamic `libopus.so.0` encoder binding via `libloading`.

use libloading::Library;
use std::ffi::{c_int, c_void};

const SAMPLE_RATE: c_int = 16_000;
const CHANNELS: c_int = 1;
const OPUS_APPLICATION_VOIP: c_int = 2049;
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
const OPUS_SET_VBR_REQUEST: c_int = 4006;
const OPUS_SET_EXPERT_FRAME_DURATION_REQUEST: c_int = 4040;
const OPUS_FRAMESIZE_10_MS: c_int = 5003;

/// Samples per 10ms mono frame at 16 kHz.
pub const OPUS_FRAME_SAMPLES: usize = 160;
const MAX_OPUS_PACKET: usize = 1275;

type OpusCreateFn = unsafe extern "C" fn(c_int, c_int, c_int, *mut c_int) -> *mut c_void;
type OpusCtlFn = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;
type OpusEncodeFn = unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, i32) -> i32;
type OpusDestroyFn = unsafe extern "C" fn(*mut c_void);

const LIB_CANDIDATES: &[&str] = &[
    "libopus.so.0",
    "libopus.so",
    "libopus.0.dylib",
    "/opt/homebrew/lib/libopus.0.dylib",
    "/usr/local/lib/libopus.0.dylib",
    "/opt/homebrew/opt/opus/lib/libopus.0.dylib",
    "/usr/local/opt/opus/lib/libopus.0.dylib",
    "opus.dll",
];

/// Check whether a system `libopus` shared library can be loaded.
pub fn is_opus_available(custom_path: Option<&str>) -> bool {
    load_library(custom_path).is_ok()
}

fn load_library(custom_path: Option<&str>) -> Result<Library, String> {
    if let Some(path) = custom_path.filter(|p| !p.trim().is_empty()) {
        // SAFETY: loading a user-configured system libopus shared library.
        return unsafe { Library::new(path) }
            .map_err(|e| format!("failed to load libopus from '{path}': {e}"));
    }
    for name in LIB_CANDIDATES {
        // SAFETY: loading standard system libopus shared library.
        if let Ok(lib) = unsafe { Library::new(name) } {
            return Ok(lib);
        }
    }
    Err(format!(
        "system libopus not found (tried: {})",
        LIB_CANDIDATES.join(", ")
    ))
}

pub struct OpusEncoder {
    // Drop `handle` before `_lib`!
    handle: *mut c_void,
    encode_fn: OpusEncodeFn,
    destroy_fn: OpusDestroyFn,
    _lib: Library,
}

// SAFETY: `OpusEncoder` is owned exclusively by a single session thread.
unsafe impl Send for OpusEncoder {}

impl OpusEncoder {
    pub fn new(bitrate: i32, custom_path: Option<&str>) -> Result<Self, String> {
        let lib = load_library(custom_path)?;
        // SAFETY: standard libopus C API symbols and signatures.
        let (create_fn, ctl_fn, encode_fn, destroy_fn) = unsafe {
            let create: OpusCreateFn = *lib
                .get(b"opus_encoder_create\0")
                .map_err(|e| format!("missing opus_encoder_create: {e}"))?;
            let ctl: OpusCtlFn = *lib
                .get(b"opus_encoder_ctl\0")
                .map_err(|e| format!("missing opus_encoder_ctl: {e}"))?;
            let encode: OpusEncodeFn = *lib
                .get(b"opus_encode\0")
                .map_err(|e| format!("missing opus_encode: {e}"))?;
            let destroy: OpusDestroyFn = *lib
                .get(b"opus_encoder_destroy\0")
                .map_err(|e| format!("missing opus_encoder_destroy: {e}"))?;
            (create, ctl, encode, destroy)
        };

        let mut err: c_int = 0;
        // SAFETY: `err` is valid writable storage.
        let handle = unsafe { create_fn(SAMPLE_RATE, CHANNELS, OPUS_APPLICATION_VOIP, &mut err) };
        if handle.is_null() || err != 0 {
            return Err(format!("opus_encoder_create failed with code {err}"));
        }

        // SAFETY: configuring valid live encoder handle with `c_int` varargs.
        for (req, val) in [
            (OPUS_SET_VBR_REQUEST, 0),
            (OPUS_SET_BITRATE_REQUEST, bitrate),
            (OPUS_SET_EXPERT_FRAME_DURATION_REQUEST, OPUS_FRAMESIZE_10_MS),
        ] {
            let code = unsafe { ctl_fn(handle, req, val as c_int) };
            if code != 0 {
                unsafe { destroy_fn(handle) };
                return Err(format!("opus_encoder_ctl({req}) failed with code {code}"));
            }
        }

        Ok(Self {
            handle,
            encode_fn,
            destroy_fn,
            _lib: lib,
        })
    }

    /// Encode exactly one 10ms mono frame (`160` `i16` samples at 16 kHz).
    pub fn encode_frame(&mut self, pcm: &[i16]) -> Result<Vec<u8>, String> {
        if pcm.len() != OPUS_FRAME_SAMPLES {
            return Err(format!(
                "opus frame must contain {OPUS_FRAME_SAMPLES} samples, got {}",
                pcm.len()
            ));
        }
        let mut out = vec![0u8; MAX_OPUS_PACKET];
        // SAFETY: valid encoder handle, input slice has `OPUS_FRAME_SAMPLES` samples,
        // output buffer has `MAX_OPUS_PACKET` bytes.
        let len = unsafe {
            (self.encode_fn)(
                self.handle,
                pcm.as_ptr(),
                OPUS_FRAME_SAMPLES as c_int,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        if len < 0 {
            return Err(format!("opus_encode failed with code {len}"));
        }
        out.truncate(len as usize);
        Ok(out)
    }
}

impl Drop for OpusEncoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: handle was allocated by `opus_encoder_create` from `_lib`.
            unsafe { (self.destroy_fn)(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}
