//! Real frames of the demo as JSON files in `tests/fixtures/`, for the
//! tests of front ends in other languages: each file holds one
//! [`Frame`], the thing that a `frame` line of `wpi-backend` carries.
//!
//! The files are made from the scenes of the demo. This test fails when
//! one of them is out of date, and writes them again when it runs with
//! `WPI_UPDATE_FIXTURES=1`.

use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::Value;
use wpi_app::demo::scenes;
use wpi_app::model::guide::connect_help;
use wpi_app::ui::{self, Frame, OverlayKind};

/// The files, and the scene each one shows.
const FIXTURES: [(&str, &str); 9] = [
    ("disclaimer", "disclaimer"),
    ("home-no-phone", "home"),
    ("home-phone", "home-phone"),
    ("unlock-assistant-check", "assistant-check"),
    ("download-running", "download-running"),
    ("confirmation", "flash-confirm"),
    ("operation", "operation"),
    ("operation-restart", "assistant-working-reset"),
    ("result", "result"),
];

/// The folder of the files. With `WPI_UPDATE_FIXTURES=1` the files are
/// written first, once, before any test reads them.
fn folder() -> PathBuf {
    static WRITTEN: OnceLock<()> = OnceLock::new();
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    WRITTEN.get_or_init(|| {
        if std::env::var_os("WPI_UPDATE_FIXTURES").is_some_and(|value| value == "1") {
            std::fs::create_dir_all(&folder).expect("the folder can be made");
            for (name, scene) in FIXTURES {
                std::fs::write(folder.join(format!("{name}.json")), text_of(scene))
                    .expect("the file can be written");
            }
        }
    });
    folder
}

/// What the help about connecting says about Windows. The files hold this
/// wording on every system, so that they are the same everywhere.
const ON_WINDOWS: &str = "Windows needs the Lumia USB driver for the phone. It is installed with \
                          the original Windows Phone Internals or with the Windows Device \
                          Recovery Tool.";

/// The lines of the help about connecting that every system has.
const EVERYWHERE: [&str; 3] = [
    "Connect the phone to this computer with a USB cable.",
    "A phone that is switched off can be started in flash mode: hold Volume up while you connect \
     the cable.",
    "The phone is found by itself in every mode this program knows.",
];

/// The text of a JSON string without its quotes.
fn in_json(text: &str) -> String {
    let quoted = serde_json::to_string(text).expect("a text is JSON");
    quoted[1..quoted.len() - 1].to_owned()
}

/// The frame of a scene as the text of its file. The one sentence that
/// depends on the system this test runs on is replaced by the one about
/// Windows.
fn text_of(scene: &str) -> String {
    let state = scenes::named(scene).unwrap_or_else(|| panic!("no scene {scene:?}"));
    let mut text = serde_json::to_string_pretty(&ui::frame(&state)).expect("a frame is JSON");
    for line in connect_help() {
        if !EVERYWHERE.contains(&line.as_str()) {
            text = text.replace(&in_json(&line), &in_json(ON_WINDOWS));
        }
    }
    text.push('\n');
    text
}

#[test]
fn the_help_about_connecting_is_what_the_files_expect() {
    let lines = connect_help();
    for line in EVERYWHERE {
        assert!(lines.iter().any(|each| each == line), "{line}\n{lines:#?}");
    }
    if cfg!(windows) {
        assert!(lines.iter().any(|each| each == ON_WINDOWS), "{lines:#?}");
    }
    assert!(
        lines.len() <= EVERYWHERE.len() + 1,
        "one sentence at most is about the system: {lines:#?}"
    );
}

#[test]
fn the_fixtures_are_up_to_date() {
    let folder = folder();
    let mut stale = Vec::new();
    for (name, scene) in FIXTURES {
        let file = folder.join(format!("{name}.json"));
        let wanted = text_of(scene);
        // Compared as JSON: a checkout may have changed the line ends.
        let wanted: Value = serde_json::from_str(&wanted).expect("the frame is JSON");
        let found = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        if found.as_ref() != Some(&wanted) {
            stale.push(name);
        }
    }
    assert!(
        stale.is_empty(),
        "These files in tests/fixtures are missing or out of date: {stale:?}. Run this test \
         again with WPI_UPDATE_FIXTURES=1 and look at what changed."
    );

    // Nothing else lies around that a front end could take for a frame.
    let mut found: Vec<String> = std::fs::read_dir(&folder)
        .expect("the folder is there")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let mut wanted: Vec<String> = FIXTURES
        .iter()
        .map(|(name, _)| format!("{name}.json"))
        .collect();
    wanted.sort();
    assert_eq!(found, wanted);
}

fn fixture(name: &str) -> Frame {
    let file = folder().join(format!("{name}.json"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|error| {
        panic!(
            "{}: {error}. Run with WPI_UPDATE_FIXTURES=1.",
            file.display()
        )
    });
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: not a frame: {error}"))
}

#[test]
fn every_fixture_is_a_frame_and_shows_what_its_name_says() {
    for (name, _) in FIXTURES {
        let frame = fixture(name);
        assert_eq!(frame.title, "Windows Phone Internals", "{name}");
        assert_eq!(
            frame.badges.len(),
            1,
            "{name}: the demo says that it is one"
        );
    }
    let kind = |name: &str| fixture(name).overlay.map(|overlay| overlay.kind);

    assert_eq!(kind("disclaimer"), Some(OverlayKind::Disclaimer));

    let home = fixture("home-no-phone");
    assert_eq!(home.page.id, "home");
    assert_eq!(home.overlay, None);
    assert_eq!(home.phone_line.detail, None);
    let text = serde_json::to_string(&home).unwrap();
    assert!(text.contains(&in_json(ON_WINDOWS)));

    let home = fixture("home-phone");
    assert_eq!(home.page.id, "home");
    assert!(home.phone_line.detail.is_some());

    let assistant = fixture("unlock-assistant-check");
    assert_eq!(assistant.page.id, "unlock_assistant");
    assert!(
        assistant
            .page
            .cards
            .iter()
            .any(|card| card.id == "checklist")
    );

    let download = fixture("download-running");
    assert_eq!(download.page.id, "download");
    let downloads = download
        .page
        .cards
        .iter()
        .find(|card| card.id == "downloads")
        .expect("the downloads are listed");
    let text = serde_json::to_string(downloads).unwrap();
    assert!(text.contains(r#""kind":"progress""#), "{text}");

    assert_eq!(kind("confirmation"), Some(OverlayKind::Confirmation));
    assert_eq!(kind("operation"), Some(OverlayKind::Operation));
    // Only this one asks the user to do something by hand.
    for (name, _) in FIXTURES {
        let asks = fixture(name).attention.is_some();
        assert_eq!(asks, name == "operation-restart", "{name}");
    }
    assert_eq!(kind("result"), Some(OverlayKind::Result));
}
