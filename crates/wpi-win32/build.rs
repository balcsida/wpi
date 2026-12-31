//! Embeds the manifest of the exe: version 6 of the common controls, so that
//! the controls have the look of the current Windows, per-monitor DPI
//! awareness version 2, `asInvoker`, and Windows 10 and 11 as the supported
//! systems (Windows 11 has the id of Windows 10).
//!
//! On MSVC the linker embeds the file itself, so no `rc.exe` is needed.
//!
//! It also gives the exe its icon, `icon.res`, which `tools/app_icons.py`
//! makes from the logo. That is a compiled resource file, and the linker of
//! MSVC takes it as it is.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=icon.res");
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
    // shortcut: no icon with the GNU toolchain, whose linker reads no .res
    // file; convert it with windres when a release is built that way.
    if msvc && let Some(here) = std::env::var_os("CARGO_MANIFEST_DIR") {
        let icon = std::path::Path::new(&here).join("icon.res");
        println!("cargo:rustc-link-arg-bins={}", icon.display());
    }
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
