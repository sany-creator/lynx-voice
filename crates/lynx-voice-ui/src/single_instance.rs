//! Per-service single-instance lock for the Settings window.
//!
//! Uses a kernel-managed Unix socket keyed by the target daemon IPC socket path
//! so at most one Settings panel can be open per running service, with automatic
//! release on normal exit, crash, or `SIGKILL` (no stale PID/lock files on Linux).

use std::path::Path;

/// Holds the single-instance lock until dropped when the Settings window exits.
pub struct InstanceGuard {
    #[cfg(windows)]
    _file: std::fs::File,
    #[cfg(unix)]
    _listener: Option<std::os::unix::net::UnixListener>,
    #[cfg(all(unix, not(target_os = "linux")))]
    socket_path: Option<std::path::PathBuf>,
}

#[cfg(all(unix, not(target_os = "linux")))]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if let Some(ref path) = self.socket_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn service_lock_id(service_socket: &Path) -> u64 {
    let normalized =
        std::fs::canonicalize(service_socket).unwrap_or_else(|_| service_socket.to_path_buf());
    // Deterministic 64-bit FNV-1a hash of the service socket path.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Attempts to claim the Settings single-instance lock for `service_socket`.
///
/// Returns `None` if another live Settings window is already open for the same
/// service.
pub fn try_acquire(service_socket: &Path) -> Option<InstanceGuard> {
    #[cfg(target_os = "linux")]
    {
        use std::io::ErrorKind;
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixListener};

        let id = service_lock_id(service_socket);
        let name = format!("lynx-voice-settings-{id:016x}");
        let Ok(addr) = SocketAddr::from_abstract_name(name.as_bytes()) else {
            return Some(InstanceGuard { _listener: None });
        };
        match UnixListener::bind_addr(&addr) {
            Ok(listener) => Some(InstanceGuard {
                _listener: Some(listener),
            }),
            Err(err) if err.kind() == ErrorKind::AddrInUse => None,
            Err(err) => {
                eprintln!("[lynx-voice-ui] single-instance lock error: {err}");
                Some(InstanceGuard { _listener: None })
            }
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::io::ErrorKind;
        use std::os::unix::net::{UnixListener, UnixStream};

        let id = service_lock_id(service_socket);
        let dir = service_socket
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("/tmp"));
        let socket_path = dir.join(format!("lynx-voice-settings-{id:016x}.sock"));

        for attempt in 0..2 {
            match UnixListener::bind(&socket_path) {
                Ok(listener) => {
                    return Some(InstanceGuard {
                        _listener: Some(listener),
                        socket_path: Some(socket_path),
                    });
                }
                Err(err) if err.kind() == ErrorKind::AddrInUse && attempt == 0 => {
                    match UnixStream::connect(&socket_path) {
                        Ok(_) => return None,
                        Err(conn_err)
                            if matches!(
                                conn_err.kind(),
                                ErrorKind::ConnectionRefused | ErrorKind::NotFound
                            ) =>
                        {
                            let _ = std::fs::remove_file(&socket_path);
                        }
                        Err(_) => return None,
                    }
                }
                Err(err) if err.kind() == ErrorKind::AddrInUse => return None,
                Err(err) => {
                    eprintln!("[lynx-voice-ui] single-instance lock error: {err}");
                    return Some(InstanceGuard {
                        _listener: None,
                        socket_path: None,
                    });
                }
            }
        }
        None
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!(
            "lynx-settings-{:x}.lock",
            service_lock_id(service_socket)
        ));
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .share_mode(0)
            .custom_flags(0x04000000)
            .open(path)
            .ok()
            .map(|_file| InstanceGuard { _file })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = service_socket;
        Some(InstanceGuard {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn enforces_single_instance_per_service_and_releases_on_drop() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id();
        let svc_a = PathBuf::from(format!("/tmp/lv-test-a-{pid}-{nonce}.sock"));
        let svc_b = PathBuf::from(format!("/tmp/lv-test-b-{pid}-{nonce}.sock"));

        let guard_a = try_acquire(&svc_a).expect("first instance for svc_a should succeed");
        assert!(
            try_acquire(&svc_a).is_none(),
            "second instance for svc_a must be rejected"
        );

        let _guard_b = try_acquire(&svc_b).expect("different service socket should be allowed");

        drop(guard_a);
        let _guard_a2 = try_acquire(&svc_a).expect("lock should release immediately on drop");
    }
}
