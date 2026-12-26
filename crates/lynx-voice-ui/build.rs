use std::env;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DEFAULT_SDK_REPO: &str = "sany-creator/lynx-rust";
const DEFAULT_SDK_TAG: &str = "lynx-sdk-fb3beae2-78cae6b4";

fn host_target() -> Option<(&'static str, &'static str)> {
    match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => Some(("linux-x86_64", "lynx-cssc")),
        ("linux", "aarch64") => Some(("linux-arm64", "lynx-cssc")),
        ("macos", "aarch64") => Some(("macos-arm64", "lynx-cssc")),
        ("macos", "x86_64") => Some(("macos-x86_64", "lynx-cssc")),
        ("windows", "x86_64") => Some(("windows-x64", "lynx-cssc.exe")),
        _ => None,
    }
}

fn cached_compiler(root: &Path, platform: &str, binary: &str) -> Option<PathBuf> {
    let candidate = root
        .join("lynx-sdk")
        .join("current")
        .join(format!("host-{platform}"))
        .join(binary);
    candidate.is_file().then_some(candidate)
}

fn fetch_compiler(out_dir: &Path, platform: &str, binary: &str) -> Result<PathBuf, String> {
    let tag = env::var("LYNX_SDK_TAG")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SDK_TAG.to_owned());
    let repo = env::var("LYNX_SDK_REPO")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SDK_REPO.to_owned());
    let stage = out_dir.join("lynx-cssc").join(format!("host-{platform}"));
    let compiler = stage.join(binary);
    if compiler.is_file() {
        return Ok(compiler);
    }
    let archive = out_dir.join(format!("lynx-cssc-{platform}.tar.gz"));
    let url =
        format!("https://github.com/{repo}/releases/download/{tag}/lynx-cssc-{platform}.tar.gz");
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let status = Command::new(curl)
        .args([
            "--fail",
            "--location",
            "--retry",
            "3",
            "--silent",
            "--show-error",
        ])
        .arg("--output")
        .arg(&archive)
        .arg(&url)
        .status()
        .map_err(|err| format!("failed to run {curl}: {err}"))?;
    if !status.success() {
        return Err(format!("failed to download {url} ({status})"));
    }
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage)
        .map_err(|err| format!("failed to create {}: {err}", stage.display()))?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .status()
        .map_err(|err| format!("failed to run tar: {err}"))?;
    let _ = fs::remove_file(&archive);
    if !status.success() || !compiler.is_file() {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("failed to unpack lynx-cssc for {platform}"));
    }
    #[cfg(unix)]
    {
        let mut permissions = fs::metadata(&compiler)
            .map_err(|err| format!("failed to stat {}: {err}", compiler.display()))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&compiler, permissions)
            .map_err(|err| format!("failed to chmod {}: {err}", compiler.display()))?;
    }
    Ok(compiler)
}

fn main() {
    println!("cargo:rerun-if-changed=src/pill.css");
    println!("cargo:rerun-if-env-changed=LYNX_CSSC");
    println!("cargo:rerun-if-env-changed=LYNX_CACHE_DIR");
    println!("cargo:rerun-if-env-changed=LYNX_SDK_REPO");
    println!("cargo:rerun-if-env-changed=LYNX_SDK_TAG");

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("out dir"));
    if let Some(compiler) = env::var_os("LYNX_CSSC").filter(|value| !value.is_empty()) {
        lynx_css_build::compile_with(
            PathBuf::from(compiler),
            &manifest_dir,
            &out_dir,
            "src/pill.css",
            "lynx-pill",
            "pill.lynx.css",
        )
        .expect("compile src/pill.css via LYNX_CSSC");
        return;
    }
    let Some((platform, binary)) = host_target() else {
        lynx_css_build::compile("src/pill.css", "lynx-pill", "pill.lynx.css")
            .expect("compile src/pill.css via lynx-cssc");
        return;
    };
    let compiler = env::var_os("LYNX_CACHE_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .and_then(|root| cached_compiler(&root, platform, binary))
        .or_else(|| cached_compiler(&out_dir, platform, binary))
        .or_else(|| fetch_compiler(&out_dir, platform, binary).ok());
    if let Some(compiler) = compiler {
        lynx_css_build::compile_with(
            compiler,
            &manifest_dir,
            &out_dir,
            "src/pill.css",
            "lynx-pill",
            "pill.lynx.css",
        )
        .expect("compile src/pill.css via fetched lynx-cssc");
        return;
    }
    lynx_css_build::compile("src/pill.css", "lynx-pill", "pill.lynx.css")
        .expect("compile src/pill.css via lynx-cssc");
}
