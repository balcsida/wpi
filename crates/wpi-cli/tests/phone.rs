//! A tour of the commands that use a phone, run as the built `wpi` binary
//! against a real one. It only reads the phone and restarts it between
//! modes, and writes nothing to it. The settings are those of a temporary
//! folder.
//!
//! It needs exactly one phone on USB and is ignored unless asked for:
//! `cargo test -p wpi-cli --test phone -- --ignored --nocapture`.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use wpi_phone_report::Report;

const SHORT: Duration = Duration::from_secs(120);
/// A phone may take up to 600 s to start Windows.
const BOOT: Duration = Duration::from_secs(720);

fn log_path() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("phone-tests")
        .join("cli.log")
}

/// Runs `wpi` with the settings in `home`, and gives its standard output when
/// it succeeds within `limit`.
fn run(home: &Path, step_name: &str, args: &[&str], limit: Duration) -> String {
    println!("{step_name}: wpi {}", args.join(" "));
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wpi"))
        .args(args)
        .env("ALLUSERSPROFILE", home)
        .env("APPDATA", home.join("AppData"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the wpi binary runs");
    // Read while the child runs, so that a full pipe cannot block it.
    let read = |mut pipe: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).expect("the pipe is read");
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let (status, timed_out) = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break (status, false);
        }
        if start.elapsed() >= limit {
            child.kill().unwrap();
            break (child.wait().unwrap(), true);
        }
        thread::sleep(Duration::from_millis(100));
    };
    let (stdout, stderr) = (stdout.join().unwrap(), stderr.join().unwrap());
    println!("{step_name}: took {:.1?}", start.elapsed());
    let report = format!(
        "== {step_name}: wpi {}\n{status}{}\n-- stdout\n{stdout}\n-- stderr\n{stderr}\n",
        args.join(" "),
        if timed_out {
            format!(", killed after {limit:?}")
        } else {
            String::new()
        },
    );
    fs::OpenOptions::new()
        .append(true)
        .open(log_path())
        .and_then(|mut log| log.write_all(report.as_bytes()))
        .expect("the log is written");
    assert!(status.success() && !timed_out, "{report}");
    stdout
}

/// Asks the phone back to Windows when the tour ends early.
struct BackToNormal<'a>(&'a Path, &'a Report);

impl Drop for BackToNormal<'_> {
    fn drop(&mut self) {
        self.1.failed();
        // A failure here must not panic out of a drop during a panic.
        let _ =
            std::panic::catch_unwind(|| run(self.0, "cleanup", &["switch-mode", "normal"], BOOT));
        println!("Log: {}", log_path().display());
    }
}

#[test]
#[ignore = "needs a phone on USB"]
fn the_command_line_tours_the_phone() {
    fs::create_dir_all(log_path().parent().unwrap()).unwrap();
    fs::write(log_path(), "").unwrap();
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let report = Report::start(log_path().parent().unwrap(), "cli", false);
    let run = |home: &Path, step_name: &str, args: &[&str], limit| {
        report.step(step_name);
        let output = run(home, step_name, args, limit);
        report.learn(&output);
        output
    };

    let output = run(home, "list the phones", &["devices"], SHORT);
    let phones = output
        .lines()
        .skip_while(|line| *line != "Phones:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .count();
    assert_eq!(phones, 1, "plug in exactly one phone:\n{output}");

    let output = run(
        home,
        "list the interfaces",
        &["devices", "--verbose"],
        SHORT,
    );
    assert!(output.contains("<- used:"), "{output}");

    let guard = BackToNormal(home, &report);
    let normal = |step| {
        let output = run(home, step, &["switch-mode", "normal"], BOOT);
        assert!(output.contains("Phone is in normal mode"), "{output}");
    };
    normal("go to Normal mode");

    let output = run(home, "read the info", &["phone-info"], SHORT);
    for label in ["Flash app:", "Flash protocol:", "SecureBoot:"] {
        assert!(output.contains(label), "no {label}\n{output}");
    }

    let output = run(home, "read the partition table", &["read-gpt"], SHORT);
    for name in ["MainOS", "EFIESP"] {
        assert!(
            output.lines().any(|line| line.starts_with(name)),
            "no {name}\n{output}"
        );
    }

    let xml = home.join("gpt.xml");
    run(
        home,
        "save the partition table",
        &["backup-gpt", xml.to_str().unwrap()],
        SHORT,
    );
    let written = fs::read_to_string(&xml).expect("the partition list was written");
    assert!(written.contains("MainOS"), "{written}");

    let output = run(
        home,
        "switch to Flash mode",
        &["switch-mode", "flash"],
        SHORT,
    );
    assert!(output.contains("Phone is in flash mode"), "{output}");

    normal("back to Normal mode");
    // The phone is in normal mode, so the guard has nothing to do.
    std::mem::forget(guard);
    report.passed();
    println!("Log: {}", log_path().display());
}
