//! Runtime device identity registration & cache under `$XDG_DATA_HOME/lynx-voice/`.
//!
//! No identity files are ever committed or read from external `vinput` directories.

use super::crypto::{encode_tt_encrypt, gzip_compress, random_hex, random_uuid_v4};
use super::protocol::{AID, APP_NAME, APP_VERSION};
use super::ws::https_post_bytes;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const REGISTER_URL: &str = "https://log.snssdk.com/service/2/device_register/";
const REGISTER_CONTENT_TYPE: &str = "application/octet-stream;tt-data=a";
const REGISTER_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub openudid: String,
    pub clientudid: String,
    pub cdid: String,
    pub first_install_time: u64,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub install_id: Option<String>,
}

impl DeviceIdentity {
    fn new_installation() -> Result<Self, String> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Ok(Self {
            openudid: random_hex(10)?,
            clientudid: random_uuid_v4()?,
            cdid: random_uuid_v4()?,
            first_install_time: now_ms,
            device_id: None,
            install_id: None,
        })
    }

    pub fn is_registered(&self) -> bool {
        let valid = |v: &Option<String>| {
            v.as_deref()
                .is_some_and(|s| !s.is_empty() && s != "0")
        };
        valid(&self.device_id) && valid(&self.install_id)
    }

    pub fn device_id(&self) -> &str {
        self.device_id.as_deref().unwrap_or("")
    }

    pub fn install_id(&self) -> &str {
        self.install_id.as_deref().unwrap_or("")
    }
}

/// Default identity cache path (`$XDG_DATA_HOME/lynx-voice/doubao-identity.json`).
pub fn default_identity_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(home)
                .join("Library/Application Support/LynxVoice")
                .join("doubao-identity.json");
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg)
            .join("lynx-voice")
            .join("doubao-identity.json");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join(".local/share/lynx-voice")
            .join("doubao-identity.json");
    }
    PathBuf::from("/tmp/lynx-voice-doubao-identity.json")
}

#[cfg(unix)]
fn set_file_mode_0600(file: &File) {
    use std::os::unix::fs::PermissionsExt;
    let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_file_mode_0600(_file: &File) {}

#[cfg(unix)]
fn acquire_lock(path: &Path) -> Result<File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    const LOCK_EX: i32 = 2;
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    let lock_path = path.with_extension("json.lock");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("failed to open identity lock {}: {e}", lock_path.display()))?;
    set_file_mode_0600(&file);
    loop {
        // SAFETY: valid open file descriptor.
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX) };
        if rc == 0 {
            return Ok(file);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(format!("failed to lock identity file: {err}"));
    }
}

#[cfg(not(unix))]
fn acquire_lock(path: &Path) -> Result<File, String> {
    let lock_path = path.with_extension("json.lock");
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock_path)
        .map_err(|e| format!("failed to open identity lock: {e}"))
}

fn save_atomic(path: &Path, identity: &DeviceIdentity) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "invalid identity path".to_owned())?;
    let suffix = random_hex(8).unwrap_or_else(|_| std::process::id().to_string());
    let tmp = parent.join(format!(
        ".{}.tmp.{}.{suffix}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("id"),
        std::process::id(),
    ));
    let raw = serde_json::to_vec(identity).map_err(|e| format!("serialize identity: {e}"))?;
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("write temp identity {}: {e}", tmp.display()))?;
    set_file_mode_0600(&file);
    let write_res = file
        .write_all(&raw)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("flush temp identity: {e}"));
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("replace identity {}: {e}", path.display()));
    }
    Ok(())
}

fn register_remote(state: &DeviceIdentity) -> Result<(String, String), String> {
    let request_id = random_uuid_v4()?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let aid_num: u64 = AID.parse().unwrap_or(401734);
    let body = json!({
        "magic_tag": "ss_app_log",
        "_gen_time": now_ms,
        "header": {
            "aid": aid_num,
            "app_name": APP_NAME,
            "channel": "official",
            "package": "com.bytedance.android.doubaoime",
            "app_version": APP_VERSION,
            "app_version_minor": "6",
            "version_code": 100501006,
            "update_version_code": 100501006,
            "manifest_version_code": 100501006,
            "not_request_sender": 1,
            "release_build": "",
            "custom": {},
            "device_platform": "android",
            "os": "Android",
            "os_version": "14",
            "os_api": 34,
            "device_model": "LynxVoice",
            "device_brand": "generic",
            "device_manufacturer": "generic",
            "cpu_abi": "arm64-v8a",
            "language": "zh",
            "timezone": 8,
            "tz_name": "Asia/Shanghai",
            "tz_offset": 28800,
            "access": "wifi",
            "openudid": state.openudid,
            "clientudid": state.clientudid,
            "cdid": state.cdid,
            "git_hash": "b416399",
            "sdk_version_code": 4030263,
            "sdk_target_version": 30,
            "sdk_version": "4.3.2-rc.13",
            "sdk_flavor": "cnInner",
            "guest_mode": 0,
            "req_id": request_id,
            "apk_first_install_time": state.first_install_time,
            "is_system_app": 0,
        }
    });

    let raw = serde_json::to_vec(&body).map_err(|e| format!("serialize registration: {e}"))?;
    let gz = gzip_compress(&raw).map_err(|e| format!("gzip registration: {e}"))?;
    let encrypted = encode_tt_encrypt(&gz).map_err(str::to_owned)?;
    let url = format!("{REGISTER_URL}?req_id={request_id}&tt_data=a");
    let resp_bytes = https_post_bytes(&url, REGISTER_CONTENT_TYPE, &encrypted, REGISTER_TIMEOUT)?;
    let resp: serde_json::Value =
        serde_json::from_slice(&resp_bytes).map_err(|e| format!("parse registration: {e}"))?;

    let pick_id = |str_key: &str, num_key: &str| -> String {
        resp.get(str_key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                resp.get(num_key).and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
            })
            .unwrap_or_default()
    };

    let did = pick_id("device_id_str", "device_id");
    let iid = pick_id("install_id_str", "install_id");
    if did.is_empty() || iid.is_empty() || did == "0" || iid == "0" {
        return Err("device registration returned empty or zero IDs".to_owned());
    }
    Ok((did, iid))
}

/// Load a cached registered device identity, or register one once and persist it.
pub fn ensure_identity(path: &Path) -> Result<DeviceIdentity, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create identity dir {}: {e}", parent.display()))?;
    }
    let _lock = acquire_lock(path)?;

    let mut state = if path.is_file() {
        match fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<DeviceIdentity>(&raw).ok())
        {
            Some(parsed) => parsed,
            None => {
                // Corrupt or truncated cache file: self-heal by re-initializing.
                DeviceIdentity::new_installation()?
            }
        }
    } else {
        DeviceIdentity::new_installation()?
    };

    if state.is_registered() {
        return Ok(state);
    }

    save_atomic(path, &state)?;
    let (did, iid) = register_remote(&state)?;
    state.device_id = Some(did);
    state.install_id = Some(iid);
    save_atomic(path, &state)?;
    Ok(state)
}
