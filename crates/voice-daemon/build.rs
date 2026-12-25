fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        build_windows_native();
    } else if target_os == "macos" {
        build_macos_native();
    }
}

fn build_windows_native() {
    let mut native = cc::Build::new();
    let tsf = "../../tsf-lynxvoice/src";
    native
        .include(tsf)
        .file(format!("{tsf}/client.c"))
        .file("src/windows/delivery.c")
        .file("src/windows/native.c");
    native.flag_if_supported("/std:c11");
    println!("cargo:rerun-if-changed=src/windows");
    for header in ["client.c", "client.h", "protocol.h", "diagnostics.h"] {
        println!("cargo:rerun-if-changed={tsf}/{header}");
    }
    native.compile("lynxvoice_native");
    for lib in ["winmm", "user32", "ole32"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}

fn build_macos_native() {
    println!("cargo:rerun-if-changed=src/macos/native.m");
    println!("cargo:rerun-if-changed=src/macos/Info.plist");

    cc::Build::new()
        .file("src/macos/native.m")
        .flag("-fobjc-arc")
        .flag("-Wall")
        .flag("-Wno-deprecated-declarations")
        .compile("lynxvoice_macos");

    for framework in [
        "Foundation",
        "AVFoundation",
        "AudioToolbox",
        "CoreAudio",
        "CoreGraphics",
        "ApplicationServices",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }

    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let plist = std::path::Path::new(&manifest_dir).join("src/macos/Info.plist");
        if plist.is_file() {
            println!(
                "cargo:rustc-link-arg-bin=voice-daemon=-Wl,-sectcreate,__TEXT,__info_plist,{}",
                plist.display()
            );
        }
    }
}
