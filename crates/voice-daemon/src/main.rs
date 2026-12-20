#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(unix)]
mod unix_main;
#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix_main::main()
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
fn main() {
    windows::main()
}
