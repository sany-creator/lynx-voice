#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lynx_host::HostApp;
use voice_daemon::daemon::{DaemonConfig, DaemonHooks, default_socket_path, run_daemon_with_hooks};
use voice_daemon::protocol::{Command as DaemonCommand, CommitMode, Event, SessionState};

fn default_commit_mode() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else {
        "dry-run"
    }
}

fn log_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("lynx-voice-logs")
}

fn daemon_log_path() -> PathBuf {
    log_dir().join("daemon.log")
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    if let Some(index) = args.iter().position(|arg| arg == name) {
        args.remove(index);
        true
    } else {
        false
    }
}

fn parse_socket_argument(args: &mut Vec<String>) -> Result<PathBuf, String> {
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--socket" {
            if index + 1 >= args.len() {
                return Err("missing value for --socket".to_owned());
            }
            let value = args.remove(index + 1);
            args.remove(index);
            if value.is_empty() {
                return Err("missing value for --socket".to_owned());
            }
            return Ok(PathBuf::from(value));
        }
        if let Some(value) = args[index].strip_prefix("--socket=") {
            let value = value.to_owned();
            args.remove(index);
            if value.is_empty() {
                return Err("missing value for --socket".to_owned());
            }
            return Ok(PathBuf::from(value));
        }
        index += 1;
    }
    Ok(default_socket_path())
}

fn pid_file_path(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_os_string();
    path.push(".pid");
    PathBuf::from(path)
}

fn read_pid_file(socket: &Path) -> Option<u32> {
    fs::read_to_string(pid_file_path(socket))
        .ok()
        .and_then(|value| value.trim().parse().ok())
}

fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some((_, rest)) = stat.rsplit_once(')')
            && rest.trim_start().starts_with('Z')
        {
            return false;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if let Ok(output) = ProcessCommand::new("ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            && String::from_utf8_lossy(&output.stdout)
                .trim_start()
                .starts_with('Z')
        {
            return false;
        }
    }
    // SAFETY: kill with signal 0 only checks process existence/permission.
    unsafe {
        if libc::kill(pid as i32, 0) == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

fn process_is_our_binary(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) else {
            return false;
        };
        let own = std::env::current_exe().ok();
        if own.as_ref().and_then(|own| fs::canonicalize(own).ok()) == fs::canonicalize(&exe).ok() {
            return true;
        }
        exe.file_name().and_then(|name| name.to_str()) == Some("lynx-voice")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(output) = ProcessCommand::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
        else {
            return false;
        };
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .ends_with("lynx-voice")
    }
}

enum PidClaim {
    Acquired,
    AlreadyRunning,
}

fn claim_pid_file(socket: &Path) -> Result<PidClaim, String> {
    if let Some(parent) = socket.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建运行目录：{e}"))?;
    }
    let path = pid_file_path(socket);
    let temp = path.with_extension(format!("pid.{}", std::process::id()));
    let write_temp = || -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .map_err(|e| format!("无法创建服务进程文件：{e}"))?;
        write!(file, "{}", std::process::id()).map_err(|e| format!("无法写入服务进程编号：{e}"))?;
        Ok(())
    };
    for _ in 0..3 {
        write_temp()?;
        match fs::hard_link(&temp, &path) {
            Ok(()) => {
                let _ = fs::remove_file(&temp);
                return Ok(PidClaim::Acquired);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(pid) = read_pid_file(socket)
                    && pid != std::process::id()
                    && pid_is_alive(pid)
                    && process_is_our_binary(pid)
                {
                    let _ = fs::remove_file(&temp);
                    return Ok(PidClaim::AlreadyRunning);
                }
                let _ = fs::remove_file(&path);
            }
            Err(err) => {
                let _ = fs::remove_file(&temp);
                return Err(format!("无法创建服务进程文件：{err}"));
            }
        }
    }
    let _ = fs::remove_file(&temp);
    Err("无法获取服务进程锁".to_owned())
}

fn release_pid_file(socket: &Path) {
    if read_pid_file(socket) == Some(std::process::id()) {
        let _ = fs::remove_file(pid_file_path(socket));
    }
}

fn take_required_value(args: &mut Vec<String>, option: &str) -> Result<String, String> {
    if args.is_empty() {
        return Err(format!("missing value for {option}"));
    }
    Ok(args.remove(0))
}

fn exit_with(message: impl Into<String>) -> ExitCode {
    eprintln!("{}", message.into());
    ExitCode::FAILURE
}

fn connect(socket: &Path) -> std::io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(socket)
}

fn send_command(socket: &Path, command: &DaemonCommand) -> std::io::Result<()> {
    let mut stream = connect(socket)?;
    stream.write_all(command.to_ndjson_line().as_bytes())?;
    stream.flush()
}

fn query_status(socket: &Path) -> Option<serde_json::Value> {
    let mut stream = connect(socket).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(350)))
        .ok()?;
    stream.write_all(b"{\"cmd\":\"status\"}\n").ok()?;
    stream.flush().ok()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

fn is_running(socket: &Path) -> bool {
    query_status(socket).is_some()
}

#[cfg(target_os = "macos")]
fn macos_app_bundle(exe: &Path) -> Option<PathBuf> {
    for ancestor in exe.ancestors() {
        if ancestor.extension().and_then(|value| value.to_str()) == Some("app") && ancestor.is_dir()
        {
            return Some(ancestor.to_path_buf());
        }
    }
    for ancestor in exe.ancestors() {
        let candidate = ancestor.join("build/LynxVoice.app");
        if candidate.is_dir() {
            return Some(candidate);
        }
        if let Some(parent) = ancestor.parent() {
            let candidate = parent.join("build/LynxVoice.app");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
}

fn spawn_serve(socket: &Path) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位程序自身：{e}"))?;
    let log_path = daemon_log_path();
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建日志目录：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        let Some(bundle) = macos_app_bundle(&exe) else {
            return Err("未找到 LynxVoice.app，请先运行 scripts/build-macos-app.sh".to_owned());
        };
        let mut command = ProcessCommand::new("open");
        command
            .arg("-n")
            .arg("-g")
            .arg("--stdout")
            .arg(&log_path)
            .arg("--stderr")
            .arg(&log_path)
            .arg(&bundle)
            .arg("--args")
            .arg("serve")
            .args(["--engine", "doubao", "--commit", default_commit_mode()])
            .arg("--socket")
            .arg(socket)
            .stdin(Stdio::null());
        return command
            .spawn()
            .map_err(|e| format!("无法启动语音服务：{e}"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("无法打开日志：{e}"))?;
        let err_log = log
            .try_clone()
            .map_err(|e| format!("无法复制日志句柄：{e}"))?;
        let mut command = ProcessCommand::new(exe);
        command
            .arg("serve")
            .args(["--engine", "doubao", "--commit", default_commit_mode()])
            .arg("--socket")
            .arg(socket)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(err_log));
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid is async-signal-safe and runs before exec in the child.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        command
            .spawn()
            .map_err(|e| format!("无法启动语音服务：{e}"))
    }
}

fn ensure_started(socket: &Path) -> Result<(), String> {
    if is_running(socket) {
        return Ok(());
    }
    if let Some(parent) = socket.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建运行目录：{e}"))?;
    }
    let already_starting = read_pid_file(socket).is_some_and(|pid| {
        pid != std::process::id() && pid_is_alive(pid) && process_is_our_binary(pid)
    });
    let mut child = if already_starting {
        None
    } else {
        Some(spawn_serve(socket)?)
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut child_error = None;
    while Instant::now() < deadline {
        if is_running(socket) {
            return Ok(());
        }
        if let Some(process) = child.as_mut()
            && let Ok(Some(status)) = process.try_wait()
        {
            child = None;
            if !status.success() {
                child_error = Some(format!("语音服务启动失败（{status}）"));
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if is_running(socket) {
        return Ok(());
    }
    Err(child_error.unwrap_or_else(|| "语音服务启动超时".to_owned()))
}

fn stop_service(socket: &Path) -> Result<(), String> {
    let pid = read_pid_file(socket).filter(|pid| pid_is_alive(*pid) && process_is_our_binary(*pid));
    let running = is_running(socket);
    if !running && pid.is_none() {
        let _ = fs::remove_file(socket);
        if read_pid_file(socket).is_some_and(|pid| !pid_is_alive(pid)) {
            let _ = fs::remove_file(pid_file_path(socket));
        }
        return Ok(());
    }
    let deadline = if running {
        let _ = send_command(socket, &DaemonCommand::Shutdown);
        Instant::now() + Duration::from_secs(3)
    } else {
        Instant::now()
    };
    while Instant::now() < deadline {
        let socket_stopped = !socket.exists() && !is_running(socket);
        let process_stopped = pid.is_none_or(|pid| !pid_is_alive(pid));
        if socket_stopped && process_stopped {
            let _ = fs::remove_file(pid_file_path(socket));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if let Some(pid) = pid {
        // SAFETY: pid was verified to belong to this executable.
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        let grace = Instant::now() + Duration::from_secs(2);
        while Instant::now() < grace && pid_is_alive(pid) {
            std::thread::sleep(Duration::from_millis(40));
        }
        if pid_is_alive(pid) {
            // SAFETY: same verified service process after graceful timeout.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
            let kill_deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < kill_deadline && pid_is_alive(pid) {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        if pid_is_alive(pid) {
            return Err("语音服务停止超时".to_owned());
        }
        let _ = fs::remove_file(socket);
        let _ = fs::remove_file(pid_file_path(socket));
        return Ok(());
    }
    Err("语音服务停止超时".to_owned())
}

fn startup_message() {
    let settings = voice_config::load_settings();
    eprintln!(
        "LynxVoice 已启动，按 {} 开始说话。",
        lynx_voice_ui::config::display_hotkey(&settings.trigger_key)
    );
}

fn parse_serve_config(socket: PathBuf, mut args: Vec<String>) -> Result<DaemonConfig, String> {
    let mut cfg = DaemonConfig {
        socket_path: socket,
        default_engine: "doubao".to_owned(),
        ..DaemonConfig::default()
    };
    let mut commit_specified = false;
    while let Some(arg) = args.first().cloned() {
        args.remove(0);
        match arg.as_str() {
            "--engine" => {
                cfg.default_engine = take_required_value(&mut args, "--engine")?;
            }
            "--commit" => {
                let value = take_required_value(&mut args, "--commit")?;
                let mode: CommitMode = value.parse()?;
                cfg.commit_mode = mode;
                commit_specified = true;
            }
            "--doubao-endpoint" => {
                cfg.doubao.endpoint = take_required_value(&mut args, "--doubao-endpoint")?;
            }
            "--doubao-identity" => {
                cfg.doubao.identity_path =
                    PathBuf::from(take_required_value(&mut args, "--doubao-identity")?);
            }
            "--libopus" => {
                cfg.doubao.libopus_path = Some(take_required_value(&mut args, "--libopus")?);
            }
            "--cloud-timeout-ms" => {
                let value = take_required_value(&mut args, "--cloud-timeout-ms")?;
                let ms: u64 = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --cloud-timeout-ms value: {value}"))?
                    .max(100);
                cfg.doubao.connect_timeout = Duration::from_millis(ms);
            }
            "--no-hotkey" => cfg.hotkey_enabled = false,
            "--no-warmup" => cfg.warmup_on_start = false,
            "-h" | "--help" => {
                eprintln!(
                    "Usage: lynx-voice serve [--engine doubao|mock] [--commit dry-run|mac] [--socket <path>]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if cfg!(target_os = "macos") && !commit_specified {
        cfg.commit_mode = CommitMode::Mac;
    }
    Ok(cfg)
}

fn run_serve(socket: PathBuf, args: Vec<String>) -> ExitCode {
    let cfg = match parse_serve_config(socket, args) {
        Ok(cfg) => cfg,
        Err(err) => return exit_with(format!("error: {err}")),
    };
    match claim_pid_file(&cfg.socket_path) {
        Ok(PidClaim::Acquired) => {}
        Ok(PidClaim::AlreadyRunning) => return ExitCode::SUCCESS,
        Err(err) => return exit_with(err),
    }

    let host_slot: Arc<Mutex<Option<HostApp>>> = Arc::new(Mutex::new(None));
    let hook_slot = Arc::clone(&host_slot);
    let hooks = DaemonHooks {
        on_settings: Some(Arc::new(move || {
            let host = hook_slot
                .lock()
                .map_err(|_| "设置窗口状态不可用".to_owned())?
                .clone()
                .ok_or_else(|| "设置窗口尚未就绪".to_owned())?;
            lynx_voice_ui::open_settings_window(&host)
        })),
    };
    let ready_slot = Arc::clone(&host_slot);
    lynx_voice_ui::run_pill_ui(cfg.socket_path.clone(), move |app| {
        if let Ok(mut guard) = ready_slot.lock() {
            *guard = Some(app);
        }
        let cfg = cfg.clone();
        let hooks = hooks.clone();
        let socket_path = cfg.socket_path.clone();
        let cleanup_socket = socket_path.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("voice-daemon".to_owned())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| run_daemon_with_hooks(cfg, hooks)));
                let exit_code = match outcome {
                    Ok(Ok(())) => 0,
                    Ok(Err(err)) => {
                        eprintln!("[lynx-voice] voice runtime stopped: {err}");
                        1
                    }
                    Err(_) => {
                        eprintln!("[lynx-voice] voice runtime panicked");
                        1
                    }
                };
                release_pid_file(&socket_path);
                if exit_code == 0 {
                    lynx_voice_ui::close_all_windows();
                } else {
                    let _ = fs::remove_file(&socket_path);
                    lynx_voice_ui::close_all_windows();
                    std::process::exit(exit_code);
                }
            })
        {
            eprintln!("[lynx-voice] failed to start voice runtime: {err}");
            release_pid_file(&cleanup_socket);
            lynx_voice_ui::close_all_windows();
            std::process::exit(1);
        }
    })
}

fn run_ctl(socket: &Path, mut args: Vec<String>) -> ExitCode {
    let Some(sub) = args.first().cloned() else {
        return exit_with("usage: lynx-voice ctl <start|stop|cancel|status|replay|watch|shutdown>");
    };
    args.remove(0);
    match sub.as_str() {
        "start" => {
            let mut session_id = None;
            let mut mode = "ptt".to_owned();
            let mut engine = None;
            let mut allow_twopass = true;
            while !args.is_empty() {
                let arg = args.remove(0);
                match arg.as_str() {
                    "--session-id" => match take_required_value(&mut args, "--session-id") {
                        Ok(value) => session_id = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    "--mode" => match take_required_value(&mut args, "--mode") {
                        Ok(value) => mode = value,
                        Err(err) => return exit_with(err),
                    },
                    "--engine" => match take_required_value(&mut args, "--engine") {
                        Ok(value) => engine = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    "--no-twopass" => allow_twopass = false,
                    other => return exit_with(format!("unknown start option: {other}")),
                }
            }
            let command = DaemonCommand::Start {
                session_id,
                mode,
                engine,
                allow_twopass,
            };
            match send_command(socket, &command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => exit_with(format!("无法连接到语音服务：{err}")),
            }
        }
        "stop" | "cancel" => {
            let mut session_id = None;
            while !args.is_empty() {
                let arg = args.remove(0);
                match arg.as_str() {
                    "--session-id" => match take_required_value(&mut args, "--session-id") {
                        Ok(value) => session_id = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    other => return exit_with(format!("unknown option: {other}")),
                }
            }
            let command = if sub == "stop" {
                DaemonCommand::Stop { session_id }
            } else {
                DaemonCommand::Cancel { session_id }
            };
            match send_command(socket, &command) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => exit_with(format!("无法连接到语音服务：{err}")),
            }
        }
        "status" => match query_status(socket) {
            Some(value) => {
                println!("{value}");
                ExitCode::SUCCESS
            }
            None => exit_with("无法连接到语音服务"),
        },
        "shutdown" => match send_command(socket, &DaemonCommand::Shutdown) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => exit_with(format!("无法连接到语音服务：{err}")),
        },
        "replay" => {
            if args.is_empty() {
                return exit_with("missing <wav> path for replay");
            }
            let wav = args.remove(0);
            let mut pace = 0.0f64;
            let mut chunk_ms = 20u32;
            let mut lead_silence_ms = 0u32;
            let mut trail_silence_ms = 0u32;
            let mut engine = None;
            let mut allow_twopass = true;
            let mut mock_text = None;
            let mut session_id = Some(format!(
                "r-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_micros())
                    .unwrap_or(0)
            ));
            while !args.is_empty() {
                let arg = args.remove(0);
                match arg.as_str() {
                    "--pace" => {
                        let value = match take_required_value(&mut args, "--pace") {
                            Ok(value) => value,
                            Err(err) => return exit_with(err),
                        };
                        pace = match value.parse::<f64>() {
                            Ok(value) => value,
                            Err(_) => return exit_with(format!("invalid --pace: {value}")),
                        };
                    }
                    "--chunk-ms" => {
                        let value = match take_required_value(&mut args, "--chunk-ms") {
                            Ok(value) => value,
                            Err(err) => return exit_with(err),
                        };
                        chunk_ms = match value.parse::<u32>() {
                            Ok(value) => value,
                            Err(_) => return exit_with(format!("invalid --chunk-ms: {value}")),
                        };
                    }
                    "--lead-ms" => {
                        let value = match take_required_value(&mut args, "--lead-ms") {
                            Ok(value) => value,
                            Err(err) => return exit_with(err),
                        };
                        lead_silence_ms = match value.parse::<u32>() {
                            Ok(value) => value,
                            Err(_) => return exit_with(format!("invalid --lead-ms: {value}")),
                        };
                    }
                    "--trail-ms" => {
                        let value = match take_required_value(&mut args, "--trail-ms") {
                            Ok(value) => value,
                            Err(err) => return exit_with(err),
                        };
                        trail_silence_ms = match value.parse::<u32>() {
                            Ok(value) => value,
                            Err(_) => return exit_with(format!("invalid --trail-ms: {value}")),
                        };
                    }
                    "--engine" => match take_required_value(&mut args, "--engine") {
                        Ok(value) => engine = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    "--session-id" => match take_required_value(&mut args, "--session-id") {
                        Ok(value) => session_id = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    "--text" => match take_required_value(&mut args, "--text") {
                        Ok(value) => mock_text = Some(value),
                        Err(err) => return exit_with(err),
                    },
                    "--no-twopass" => allow_twopass = false,
                    other => return exit_with(format!("unknown replay option: {other}")),
                }
            }
            let target_sid = session_id.clone().unwrap_or_default();
            let command = DaemonCommand::Replay {
                session_id,
                wav,
                pace,
                chunk_ms,
                lead_silence_ms,
                trail_silence_ms,
                engine,
                allow_twopass,
                mock_text,
            };
            let mut stream = match connect(socket) {
                Ok(stream) => stream,
                Err(err) => return exit_with(format!("无法连接到语音服务：{err}")),
            };
            if let Err(err) = stream
                .write_all(command.to_ndjson_line().as_bytes())
                .and_then(|_| stream.flush())
            {
                return exit_with(format!("无法发送回放命令：{err}"));
            }
            let reader = BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                let Ok(event) = serde_json::from_str::<Event>(&line) else {
                    continue;
                };
                let matches_session = match &event {
                    Event::State { session_id: s, .. }
                    | Event::AudioLevel { session_id: s, .. }
                    | Event::Error { session_id: s, .. } => {
                        s.as_deref() == Some(target_sid.as_str())
                    }
                    Event::Partial { session_id: s, .. } | Event::Final { session_id: s, .. } => {
                        s == &target_sid
                    }
                    Event::Status { .. } | Event::History { .. } => false,
                };
                if !matches_session {
                    continue;
                }
                println!("{line}");
                if matches!(
                    &event,
                    Event::State {
                        state: SessionState::Done | SessionState::Error,
                        ..
                    }
                ) {
                    break;
                }
            }
            ExitCode::SUCCESS
        }
        "watch" => {
            let stream = match connect(socket) {
                Ok(stream) => stream,
                Err(err) => return exit_with(format!("无法连接到语音服务：{err}")),
            };
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        other => exit_with(format!("unknown ctl command: {other}")),
    }
}

fn print_help() {
    println!(
        "\
用法：lynx-voice [全局选项] [命令]

全局选项：
  --socket <路径>   指定服务 socket（默认 $XDG_RUNTIME_DIR/lynx-voice.sock）

命令：
  start (默认)   启动语音输入
  ensure         未运行时拉起后台服务
  stop           停止语音输入
  restart        重启服务
  status         查看运行状态
  settings       打开设置面板
  logs           查看运行日志
  --help         显示帮助"
    );
}

fn run_logs() -> ExitCode {
    let path = daemon_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if !path.exists() {
        let _ = OpenOptions::new().create(true).append(true).open(&path);
    }
    let status = ProcessCommand::new("tail")
        .args(["-n", "40", "-f"])
        .arg(&path)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => exit_with(format!("无法查看日志：{err}")),
    }
}

pub fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(OsString::into_string)
        .map(|item| item.unwrap_or_default())
        .collect();

    if args
        .first()
        .is_some_and(|arg| arg == "-h" || arg == "--help")
    {
        print_help();
        return ExitCode::SUCCESS;
    }
    let socket = match parse_socket_argument(&mut args) {
        Ok(socket) => socket,
        Err(err) => return exit_with(err),
    };
    let command = if args.is_empty() {
        "start".to_owned()
    } else {
        args.remove(0)
    };

    match command.as_str() {
        "serve" => run_serve(socket, args),
        "-h" | "--help" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "start" | "up" => match ensure_started(&socket) {
            Ok(()) => {
                startup_message();
                ExitCode::SUCCESS
            }
            Err(err) => exit_with(err),
        },
        "ensure" => match ensure_started(&socket) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => exit_with(err),
        },
        "stop" | "down" => match stop_service(&socket) {
            Ok(()) => {
                println!("LynxVoice 已停止");
                ExitCode::SUCCESS
            }
            Err(err) => exit_with(err),
        },
        "restart" => match stop_service(&socket).and_then(|_| ensure_started(&socket)) {
            Ok(()) => {
                startup_message();
                ExitCode::SUCCESS
            }
            Err(err) => exit_with(err),
        },
        "status" => {
            let raw = take_flag(&mut args, "--raw");
            if let Some(status) = query_status(&socket) {
                let state = status["state"].as_str().unwrap_or("unknown");
                if raw {
                    println!("{status}");
                } else {
                    let settings = voice_config::load_settings();
                    println!(
                        "LynxVoice 运行中（快捷键：{}）{}",
                        lynx_voice_ui::config::display_hotkey(&settings.trigger_key),
                        if state == "idle" { "" } else { " · 处理中" }
                    );
                }
            } else if raw {
                println!("{{\"running\":false}}");
            } else {
                println!("LynxVoice 未运行");
            }
            ExitCode::SUCCESS
        }
        "settings" | "config" | "dashboard" | "dash" | "ui" => {
            if let Err(err) = ensure_started(&socket) {
                return exit_with(err);
            }
            match lynx_voice_ui::ipc::request_settings(socket, None) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => exit_with(format!("无法打开设置：{err}")),
            }
        }
        "logs" | "log" => run_logs(),
        "ctl" => run_ctl(&socket, args),
        other => exit_with(format!(
            "未知命令：{other}（运行 lynx-voice --help 查看用法）"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_parses_runtime_options_without_local_dependency() {
        let cfg = parse_serve_config(
            PathBuf::from("/tmp/test.sock"),
            [
                "--engine",
                "mock",
                "--commit",
                "dry-run",
                "--no-warmup",
                "--no-hotkey",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        )
        .unwrap();
        assert_eq!(cfg.default_engine, "mock");
        assert_eq!(cfg.commit_mode, CommitMode::DryRun);
        assert!(!cfg.warmup_on_start);
        assert!(!cfg.hotkey_enabled);
    }

    #[test]
    fn missing_option_values_return_errors_instead_of_panicking() {
        let args = vec!["--engine".to_owned()];
        assert_eq!(
            parse_serve_config(PathBuf::from("/tmp/test.sock"), args).unwrap_err(),
            "missing value for --engine"
        );
        let mut value_args = vec!["mock".to_owned()];
        assert_eq!(
            take_required_value(&mut value_args, "--engine").unwrap(),
            "mock"
        );
        assert_eq!(
            take_required_value(&mut Vec::new(), "--mode").unwrap_err(),
            "missing value for --mode"
        );
        let mut socket_args = vec!["--socket".to_owned()];
        assert_eq!(
            parse_socket_argument(&mut socket_args).unwrap_err(),
            "missing value for --socket"
        );
    }
}
