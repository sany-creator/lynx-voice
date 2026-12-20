//! `voice-cli` client for `voice-daemon` Unix domain socket NDJSON IPC.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use voice_daemon::daemon::default_socket_path;
use voice_daemon::protocol::{Command, EngineKind, Event, SessionState};

fn print_usage() {
    eprintln!(
        "\
voice-cli - CLI client for voice-daemon

USAGE:
    voice-cli [--socket <path>] <COMMAND> [OPTIONS]

COMMANDS:
    start [--session-id <id>] [--engine mock|xasr|auto] [--mode ptt|vad] [--no-twopass]
    stop [--session-id <id>]
    cancel [--session-id <id>]
    status
    replay <wav> [--pace <f64>] [--engine mock|xasr|auto] [--chunk-ms <n>]
                 [--lead-ms <n>] [--trail-ms <n>] [--tail-pad-ms <n>]
                 [--session-id <id>] [--no-twopass] [--text <mock_text>]
    watch
    shutdown"
    );
}

fn connect_and_send(socket_path: &PathBuf, cmd: &Command) -> io::Result<UnixStream> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.write_all(cmd.to_ndjson_line().as_bytes())?;
    stream.flush()?;
    Ok(stream)
}

fn run() -> Result<(), String> {
    let mut socket_path = default_socket_path();
    let mut args = std::env::args().skip(1).peekable();

    while let Some(arg) = args.peek() {
        match arg.as_str() {
            "--socket" => {
                args.next();
                let val = args.next().ok_or("missing value for --socket")?;
                socket_path = PathBuf::from(val);
            }
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            _ => break,
        }
    }

    let sub = match args.next() {
        Some(s) => s,
        None => {
            print_usage();
            return Err("missing command".into());
        }
    };

    match sub.as_str() {
        "start" => {
            let mut session_id = None;
            let mut mode = "ptt".to_string();
            let mut engine = None;
            let mut allow_twopass = true;
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--session-id" => {
                        session_id = Some(args.next().ok_or("missing value for --session-id")?);
                    }
                    "--mode" => {
                        mode = args.next().ok_or("missing value for --mode")?;
                    }
                    "--engine" => {
                        let v = args.next().ok_or("missing value for --engine")?;
                        engine = Some(EngineKind::from_str(&v)?);
                    }
                    "--no-twopass" => allow_twopass = false,
                    other => return Err(format!("unknown start option: {other}")),
                }
            }
            let cmd = Command::Start {
                session_id,
                mode,
                engine,
                allow_twopass,
            };
            connect_and_send(&socket_path, &cmd)
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
        }
        "stop" => {
            let mut session_id = None;
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--session-id" => {
                        session_id = Some(args.next().ok_or("missing value for --session-id")?);
                    }
                    other => return Err(format!("unknown stop option: {other}")),
                }
            }
            connect_and_send(&socket_path, &Command::Stop { session_id })
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
        }
        "cancel" => {
            let mut session_id = None;
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--session-id" => {
                        session_id = Some(args.next().ok_or("missing value for --session-id")?);
                    }
                    other => return Err(format!("unknown cancel option: {other}")),
                }
            }
            connect_and_send(&socket_path, &Command::Cancel { session_id })
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
        }
        "status" => {
            let stream = connect_and_send(&socket_path, &Command::Status)
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("read status: {e}"))?;
            if n == 0 {
                return Err("daemon closed connection before returning status".into());
            }
            print!("{line}");
            io::stdout().flush().ok();
        }
        "replay" => {
            let wav = args.next().ok_or("missing <wav> path for replay")?;
            let mut pace = 0.0f64;
            let mut chunk_ms = 20u32;
            let mut lead_silence_ms = 0u32;
            let mut trail_silence_ms = 0u32;
            let mut tail_pad_ms = 800u32;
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

            while let Some(a) = args.next() {
                match a.as_str() {
                    "--pace" => {
                        let v = args.next().ok_or("missing value for --pace")?;
                        pace = v.parse().map_err(|_| format!("invalid --pace: {v}"))?;
                    }
                    "--chunk-ms" => {
                        let v = args.next().ok_or("missing value for --chunk-ms")?;
                        chunk_ms = v.parse().map_err(|_| format!("invalid --chunk-ms: {v}"))?;
                    }
                    "--lead-ms" => {
                        let v = args.next().ok_or("missing value for --lead-ms")?;
                        lead_silence_ms =
                            v.parse().map_err(|_| format!("invalid --lead-ms: {v}"))?;
                    }
                    "--trail-ms" => {
                        let v = args.next().ok_or("missing value for --trail-ms")?;
                        trail_silence_ms =
                            v.parse().map_err(|_| format!("invalid --trail-ms: {v}"))?;
                    }
                    "--tail-pad-ms" => {
                        let v = args.next().ok_or("missing value for --tail-pad-ms")?;
                        tail_pad_ms = v
                            .parse()
                            .map_err(|_| format!("invalid --tail-pad-ms: {v}"))?;
                    }
                    "--engine" => {
                        let v = args.next().ok_or("missing value for --engine")?;
                        engine = Some(EngineKind::from_str(&v)?);
                    }
                    "--session-id" => {
                        session_id = Some(args.next().ok_or("missing value for --session-id")?);
                    }
                    "--text" => {
                        mock_text = Some(args.next().ok_or("missing value for --text")?);
                    }
                    "--no-twopass" => allow_twopass = false,
                    other => return Err(format!("unknown replay option: {other}")),
                }
            }

            let target_sid = session_id.clone().unwrap_or_default();
            let cmd = Command::Replay {
                session_id,
                wav,
                pace,
                chunk_ms,
                lead_silence_ms,
                trail_silence_ms,
                tail_pad_ms,
                engine,
                allow_twopass,
                mock_text,
            };
            let stream = connect_and_send(&socket_path, &cmd)
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
            let reader = BufReader::new(stream);
            let stdout = io::stdout();
            let mut out = stdout.lock();

            for line_res in reader.lines() {
                let line = line_res.map_err(|e| format!("read event: {e}"))?;
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Event>(&line) else {
                    continue;
                };
                let matches_session = match &ev {
                    Event::State { session_id: s, .. }
                    | Event::AudioLevel { session_id: s, .. }
                    | Event::Error { session_id: s, .. } => s.as_deref() == Some(&target_sid),
                    Event::Partial { session_id: s, .. }
                    | Event::Final { session_id: s, .. } => s == &target_sid,
                    Event::Status { .. } => false,
                };
                if !matches_session {
                    continue;
                }
                writeln!(out, "{line}").ok();
                out.flush().ok();

                if matches!(
                    ev,
                    Event::State {
                        state: SessionState::Done | SessionState::Error,
                        ..
                    }
                ) {
                    break;
                }
            }
        }
        "watch" => {
            let stream = UnixStream::connect(&socket_path)
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
            let reader = BufReader::new(stream);
            let stdout = io::stdout();
            let mut out = stdout.lock();
            for line_res in reader.lines() {
                let line = line_res.map_err(|e| format!("read event: {e}"))?;
                writeln!(out, "{line}").ok();
                out.flush().ok();
            }
        }
        "shutdown" => {
            connect_and_send(&socket_path, &Command::Shutdown)
                .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
        }
        other => {
            print_usage();
            return Err(format!("unknown command: {other}"));
        }
    }

    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("voice-cli error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
