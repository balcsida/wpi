//! Embeds the manifest of the exe: version 6 of the common controls, so that
//! the controls have the look of the current Windows, per-monitor DPI
//! awareness version 2, `asInvoker`, and Windows 10 and 11 as the supported
//! systems (Windows 11 has the id of Windows 10).
//!
//! On MSVC the linker embeds the file itself, so no `rc.exe` is needed.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    use embed_manifest::manifest::{DpiAwareness, ExecutionLevel, SupportedOS};
    use embed_manifest::{embed_manifest, new_manifest};

    let manifest = new_manifest("WPInternals.Win32")
        .supported_os(SupportedOS::Windows10..=SupportedOS::Windows10)
        .dpi_awareness(DpiAwareness::PerMonitorV2Only)
        .requested_execution_level(ExecutionLevel::AsInvoker);
    embed_manifest(manifest).expect("the manifest is embedded");

    // The window tests make the same controls as the program, so they get
    // the same manifest: without it Windows gives them version 5 of the
    // common controls, which has no task dialogs and no cue banners.
    let msvc = std::env::var("TARGET").is_ok_and(|target| target.ends_with("windows-msvc"));
    if msvc && let Some(out) = std::env::var_os("OUT_DIR") {
        let file = std::path::Path::new(&out).join("manifest.xml");
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-tests=/MANIFESTINPUT:{}",
            file.display()
        );
        println!("cargo:rustc-link-arg-tests=/MANIFESTUAC:NO");
    }
}
