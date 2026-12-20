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
    --socket <path>        Unix domain socket path (default: $XDG_RUNTIME_DIR/lynx-voice.sock)
    --engine <id>          Default registered engine (e.g. doubao | xasr | mock; default: doubao)
    --cloud-provider <p>   External stdio JSON cloud ASR provider path
    --cloud-timeout-ms <n> Cloud session_started timeout (default: 2500)
    --commit <mode>        Commit router: dry-run | wl-copy | wtype (default: dry-run)
    --model-dir <path>     Path to x-asr-960ms sherpa-onnx model directory
    --sherpa-lib <path>    Path to libsherpa-onnx-c-api.so
    --threads <n>          ONNX Runtime thread count for x-asr (default: 2)
    --tail-pad-ms <ms>     Zero-silence tail pad appended before InputFinished() (default: 800)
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
            "--cloud-provider" => {
                let val = args.next().ok_or("missing value for --cloud-provider")?;
                cfg.doubao.provider_path = PathBuf::from(val);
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
            "--model-dir" => {
                let val = args.next().ok_or("missing value for --model-dir")?;
                cfg.xasr.model_dir = PathBuf::from(val);
            }
            "--sherpa-lib" => {
                let val = args.next().ok_or("missing value for --sherpa-lib")?;
                cfg.xasr.sherpa_lib = PathBuf::from(val);
            }
            "--threads" => {
                let val = args.next().ok_or("missing value for --threads")?;
                cfg.xasr.num_threads = val
                    .parse::<i32>()
                    .map_err(|_| format!("invalid --threads value: {val}"))?
                    .max(1);
            }
            "--tail-pad-ms" => {
                let val = args.next().ok_or("missing value for --tail-pad-ms")?;
                cfg.xasr.tail_pad_ms = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --tail-pad-ms value: {val}"))?;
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

fn main() -> ExitCode {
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
