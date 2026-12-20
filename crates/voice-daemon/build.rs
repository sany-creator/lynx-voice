fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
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
