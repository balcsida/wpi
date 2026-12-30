//! The macOS app on the phones that are plugged in: its tour is a test in
//! Swift, which presses the buttons of the window through the Accessibility
//! API. This only starts it for each phone, so that `cargo test -- --ignored`
//! covers the app too.
#![cfg(target_os = "macos")]

use std::fs;
use std::path::Path;
use std::process::Command;

use wpi_phone_report::{PluggedIn, Report, each_phone};

#[test]
#[ignore = "needs a phone on USB"]
fn the_mac_app_tours_the_phone() {
    each_phone(tour);
}

fn tour(phone: &PluggedIn) {
    let results = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-tests");
    let folder = phone.folder(&results);
    let log = folder.join("mac.log");
    // One of an earlier run would say nothing about this one.
    let _ = fs::remove_file(&log);
    let report = Report::start(&results, "macos-app", false).on(phone);
    let status = Command::new("swift")
        .args(["test", "--filter", "AppTourTests"])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../macos"))
        .env("WPI_APP_TOUR", "phone")
        .env("WPI_APP_TOUR_SOCKET", &phone.socket)
        .env("WPI_TEST_BACKEND", env!("CARGO_BIN_EXE_wpi-backend"))
        .env("WPI_PHONE_TESTS_DIR", &folder)
        .status()
        .expect("swift starts");
    let log = fs::read_to_string(&log).unwrap_or_default();
    report.follow(&log);
    report.learn(&log);
    // Swift also succeeds when it finds no test to run.
    assert!(
        status.success() && !log.is_empty(),
        "the tour of the app failed: {status}"
    );
    report.passed();
}
