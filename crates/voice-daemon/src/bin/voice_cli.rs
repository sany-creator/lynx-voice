#[cfg(unix)]
#[path = "../unix_cli.rs"]
mod unix_cli;
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix_cli::main()
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::{
        env,
        process::{Command, ExitCode},
    };
    let arg = env::args().nth(1).unwrap_or_else(|| "status".into());
    if arg == "errors" {
        match voice_daemon::delivery::failures() {
            Ok(rows) if rows.is_empty() => println!("本次运行尚无失败记录"),
            Ok(rows) => {
                for row in rows {
                    println!("{row}");
                }
            }
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }
    if arg == "last" {
        match voice_daemon::delivery::last() {
            Some(row) => println!("{row}"),
            None => println!("本次运行尚无识别记录"),
        }
        return ExitCode::SUCCESS;
    }
    if !matches!(
        arg.as_str(),
        "status" | "stop" | "settings" | "restart" | "start"
    ) {
        eprintln!("用法：voice-cli start | restart | status | stop | settings | last | errors");
        return ExitCode::FAILURE;
    }
    let mut exe = env::current_exe().unwrap().with_file_name("LynxVoice.exe");
    if !exe.exists() {
        exe.set_file_name("voice-daemon.exe");
    }
    let mut cmd = Command::new(exe);
    if arg == "start" || arg == "restart" {
        if arg == "restart" {
            cmd.arg(arg);
        }
        return if cmd.spawn().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let ok = cmd.arg(&arg).status().is_ok_and(|s| s.success());
    if arg == "status" {
        println!(
            "{}",
            if ok {
                "语音输入正在运行"
            } else {
                "语音输入未运行"
            }
        );
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
