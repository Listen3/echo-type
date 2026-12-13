fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        for name in ["macos_native.h", "macos_native.m", "macos_overlay.m"] {
            println!("cargo:rerun-if-changed=src/platform/{name}");
        }
        println!("cargo:rerun-if-changed=src/screenshot/macos.m");
        cc::Build::new()
            .files([
                "src/platform/macos_native.m",
                "src/platform/macos_overlay.m",
                "src/screenshot/macos.m",
            ])
            .flag("-fobjc-arc")
            .compile("echotype_macos");
        for framework in ["AppKit", "ApplicationServices", "Carbon", "CoreGraphics", "Vision"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    tauri_build::build()
}
