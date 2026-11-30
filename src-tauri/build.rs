fn main() {
    // Windows hosts (CI tests, release builds): the application manifest (Common Controls v6, which
    // Tauri's dialogs need) is embedded by the linker into EVERY binary, the unit-test executable
    // included. With Tauri's default (manifest as a resource of the app binary only), `cargo test`
    // on Windows cannot even start: STATUS_ENTRYPOINT_NOT_FOUND (TaskDialogIndirect is missing from
    // the old comctl32). This is the setup tauri-build documents for `new_without_app_manifest`.
    // Cross builds from Linux (cargo-xwin, scripts/build-in-docker.sh) keep the default.
    let mut windows = tauri_build::WindowsAttributes::new();
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if cfg!(windows) && msvc {
        windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let manifest = std::path::Path::new(&dir).join("windows-app-manifest.xml");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    }
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("tauri-build failed");
}
