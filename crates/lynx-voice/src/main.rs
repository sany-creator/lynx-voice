#[cfg(unix)]
mod unix;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix::main()
}

#[cfg(windows)]
fn main() {
    eprintln!("请使用 LynxVoice.exe");
    std::process::exit(1);
}
