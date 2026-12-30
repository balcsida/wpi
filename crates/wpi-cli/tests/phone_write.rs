//! The life cycle of a phone, run as the built `wpi` binary against a real one.
//! IT ERASES THE PHONE. `cargo phone-write-tests` runs it, on one plugged-in
//! phone after the other. See [`life_cycle`].

mod life_cycle;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::process::Command;

use life_cycle::tests::every_command;
use life_cycle::{NO_SHARING, Tool, run_all, run_shown, wpi_command};

const WPI: &str = env!("CARGO_BIN_EXE_wpi");

#[test]
#[ignore = "ERASES the phones on USB"]
fn the_command_line_takes_a_phone_through_its_life_cycle() {
    let tool = Tool {
        name: "cli",
        wpi: WPI.into(),
        app: None,
    };
    if let Err(why) = run_all(&tool) {
        panic!("\n\n{why}\n");
    }
}

/// `wpi` takes the plan: with a phone that is not there, every command gets
/// past the reading of its arguments.
#[test]
fn the_command_line_knows_every_command_of_the_plan() {
    for args in every_command() {
        // `--help` wins over everything else, so nothing runs; wrong options
        // before it are still refused.
        let output = Command::new(WPI)
            .args(&args)
            .arg("--help")
            .env("WPI_NO_SHARING", "1")
            .output();
        let output = output.unwrap();
        assert!(output.status.success(), "{args:?}");
        let shown = String::from_utf8_lossy(&output.stdout).into_owned();
        for option in args.iter().filter(|arg| arg.starts_with("--")) {
            assert!(shown.contains(option.as_str()), "{option} of {args:?}");
        }
    }
}

#[test]
fn no_command_asks_or_tells_the_shared_profiles() {
    let home = tempfile::tempdir().unwrap();
    let root = wpi_command(Path::new(WPI), home.path(), true);
    let args: Vec<_> = root.get_args().collect();
    let program = args.iter().position(|arg| *arg == WPI).unwrap();
    let named = args[..program].iter().any(|arg| *arg == NO_SHARING);
    let mut user = wpi_command(Path::new(WPI), home.path(), false);
    let output = user.arg("sharing").output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        named && said.contains("WPI_NO_SHARING is set"),
        "{args:?}\n{said}"
    );
}

#[test]
fn a_command_is_shown_collected_and_kept() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    fs::write(&log, "of the command before\n").unwrap();
    let shown = RefCell::new(Vec::new());
    let run = |args: &[&str]| {
        let show = |line: &str| shown.borrow_mut().push(line.to_owned());
        let mut command = Command::new(WPI);
        command.args(args).env("WPI_NO_SHARING", "1");
        run_shown(&mut command, &log, show).unwrap()
    };
    let (status, output) = run(&["show-ffu", "no-such-file.ffu"]);
    assert!(!status.success());
    // Standard error too, and nothing of the command before.
    assert!(
        output.starts_with("FFU: no-such-file.ffu\nError: "),
        "{output}"
    );
    let (status, output) = run(&["--version"]);
    assert!(status.success() && output.starts_with("wpi "), "{output}");
    assert_eq!(shown.borrow().last(), Some(&output));
    let log = fs::read_to_string(&log).unwrap();
    assert!(log.starts_with("of the command before\nFFU: ") && log.contains(&output));
}
