//! `voice-daemon` binary entrypoint.

use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use voice_daemon::daemon::{run_daemon, DaemonConfig};
use voice_daemon::protocol::CommitMode;

fn print_usage() {
    eprintln!(
        "\
voice-daemon - low-latency streaming voice input daemon

USAGE:
    voice-daemon [OPTIONS]

OPTIONS:
    --socket <path>        Unix domain socket path (default: $XDG_RUNTIME_DIR or /tmp)
    --engine <id>          Default registered engine (e.g. doubao | mock; default: doubao)
    --doubao-endpoint <u>  Override built-in Doubao WebSocket endpoint URL
    --doubao-identity <p>  Override device identity cache path
    --libopus <path>       Explicit path to system libopus library
    --cloud-timeout-ms <n> WebSocket connect timeout (default: 4000)
    --commit <mode>        Commit router: dry-run | wl-copy | wtype | mac (default: dry-run)
    --ui-bin <path>        Explicit path to lynx-voice-ui binary (defaults to sibling)
    --no-ui                Do not spawn the floating pill UI subprocess
    --no-hotkey            Do not listen for the global trigger key (macOS)
    --no-warmup            Skip pre-warming default ASR engine at startup
    -h, --help             Show this help message"
    );
}

fn parse_args() -> Result<Option<DaemonConfig>, String> {
    let mut cfg = DaemonConfig::default();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "--socket" => {
                let val = args.next().ok_or("missing value for --socket")?;
                cfg.socket_path = PathBuf::from(val);
            }
            "--engine" => {
                let val = args.next().ok_or("missing value for --engine")?;
                cfg.default_engine = val;
            }
            "--doubao-endpoint" => {
                let val = args.next().ok_or("missing value for --doubao-endpoint")?;
                cfg.doubao.endpoint = val;
            }
            "--doubao-identity" => {
                let val = args.next().ok_or("missing value for --doubao-identity")?;
                cfg.doubao.identity_path = PathBuf::from(val);
            }
            "--libopus" => {
                let val = args.next().ok_or("missing value for --libopus")?;
                cfg.doubao.libopus_path = Some(val);
            }
            "--cloud-timeout-ms" => {
                let val = args.next().ok_or("missing value for --cloud-timeout-ms")?;
                let ms = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --cloud-timeout-ms value: {val}"))?
                    .max(100);
                cfg.doubao.connect_timeout = std::time::Duration::from_millis(ms);
            }
            "--commit" => {
                let val = args.next().ok_or("missing value for --commit")?;
                cfg.commit_mode = CommitMode::from_str(&val)?;
            }
            "--ui-bin" => {
                let val = args.next().ok_or("missing value for --ui-bin")?;
                cfg.ui_bin = Some(PathBuf::from(val));
            }
            "--no-ui" => {
                cfg.spawn_ui = false;
            }
            "--no-hotkey" => {
                cfg.hotkey_enabled = false;
            }
            "--no-warmup" => {
                cfg.warmup_on_start = false;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    Ok(Some(cfg))
}

pub fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            print_usage();
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = run_daemon(cfg) {
        eprintln!("voice-daemon fatal: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
