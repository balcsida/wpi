//! The macOS app on the phone that is plugged in: its tour is a test in
//! Swift, which presses the buttons of the window through the Accessibility
//! API. This only starts it, so that `cargo test -- --ignored` covers the
//! app too.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "needs a phone on USB"]
fn the_mac_app_tours_the_phone() {
    let status = Command::new("swift")
        .args(["test", "--filter", "AppTourTests"])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../macos"))
        .env("WPI_APP_TOUR", "phone")
        .env("WPI_TEST_BACKEND", env!("CARGO_BIN_EXE_wpi-backend"))
        .env(
            "WPI_PHONE_TESTS_DIR",
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-tests"),
        )
        .status()
        .expect("swift starts");
    assert!(status.success(), "the tour of the app failed: {status}");
}
