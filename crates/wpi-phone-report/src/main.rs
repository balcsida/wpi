//! `cargo phone-report [FOLDER...]`: the results of the tests on real phones
//! as a table for a release.

use std::path::PathBuf;
use std::process::ExitCode;

const RESULTS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/tmp/phone-tests/results"
);

fn main() -> ExitCode {
    let mut folders: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if folders.is_empty() {
        folders.push(RESULTS.into());
    }
    match wpi_phone_report::markdown(&folders) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
