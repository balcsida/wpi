//! The help of the LumiaDB commands. Nothing here reaches the network or a
//! phone: `--help` ends the program before a command runs.

use std::process::Command;

fn help(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_wpi"))
        .args(args)
        .env("WPI_NO_SHARING", "1")
        .arg("--help")
        .output()
        .expect("the wpi binary runs");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn every_command_has_help() {
    for (command, flags) in [
        (
            "lumiadb-search",
            &["--product-type", "--product-code", "--wait"][..],
        ),
        (
            "download-ffu",
            &[
                "--product-type",
                "--product-code",
                "--file",
                "--partial",
                "--folder",
            ],
        ),
        ("download-emergency", &["--product-type", "--folder"]),
        (
            "download-all",
            &["--product-type", "--product-code", "--partial", "--folder"],
        ),
        ("download-donor-ffu", &["--folder"]),
    ] {
        let text = help(&[command]);
        for flag in flags {
            assert!(text.contains(flag), "{command} {flag}:\n{text}");
        }
        assert!(text.contains("download folder"), "{command}:\n{text}");
    }
}

#[test]
fn the_names_of_the_original_are_aliases() {
    assert_eq!(help(&["downloadffubyproductcode"]), help(&["download-ffu"]));
    assert_eq!(
        help(&["downloademergencybyproducttype"]),
        help(&["download-emergency"])
    );
    assert_eq!(help(&["downloadall"]), help(&["download-all"]));
    let overview = help(&[]);
    for command in [
        "lumiadb-search",
        "download-ffu",
        "download-emergency",
        "download-all",
        "download-donor-ffu",
    ] {
        assert!(overview.contains(command), "{command}");
    }
}
