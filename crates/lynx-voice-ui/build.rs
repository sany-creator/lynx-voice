use std::path::PathBuf;

fn host_cssc_rel() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "host-macos-arm64/lynx-cssc",
        ("macos", "x86_64") => "host-macos-x86_64/lynx-cssc",
        ("linux", "aarch64") => "host-linux-arm64/lynx-cssc",
        ("windows", "x86_64") => "host-windows-x64/lynx-cssc.exe",
        _ => "host-linux-x86_64/lynx-cssc",
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src/pill.css");
    println!("cargo:rerun-if-env-changed=LYNX_CSSC");
    println!("cargo:rerun-if-env-changed=LYNX_CACHE_DIR");

    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("out dir"));
    link_sibling_deps(&manifest_dir);

    if let Some(env_bin) = std::env::var_os("LYNX_CSSC").filter(|v| !v.is_empty()) {
        lynx_css_build::compile_with(
            env_bin,
            &manifest_dir,
            &out_dir,
            "src/pill.css",
            "lynx-pill",
            "pill.lynx.css",
        )
        .expect("compile src/pill.css via LYNX_CSSC");
        return;
    }

    let sibling = manifest_dir
        .join("../../../lynx-rust/.deps/lynx-sdk/current")
        .join(host_cssc_rel());
    if sibling.is_file() {
        lynx_css_build::compile_with(
            sibling,
            &manifest_dir,
            &out_dir,
            "src/pill.css",
            "lynx-pill",
            "pill.lynx.css",
        )
        .expect("compile src/pill.css via sibling lynx-rust lynx-cssc");
        return;
    }

    lynx_css_build::compile("src/pill.css", "lynx-pill", "pill.lynx.css")
        .expect("compile src/pill.css via lynx-cssc");
}

#[cfg(unix)]
fn link_sibling_deps(manifest_dir: &std::path::Path) {
    let sibling = manifest_dir.join("../../../lynx-rust/.deps");
    if !sibling.exists() {
        return;
    }
    let local = manifest_dir.join("../../.deps");
    if local.symlink_metadata().is_ok() {
        return;
    }
    let _ = std::os::unix::fs::symlink("../lynx-rust/.deps", &local);
}

#[cfg(not(unix))]
fn link_sibling_deps(_manifest_dir: &std::path::Path) {}
