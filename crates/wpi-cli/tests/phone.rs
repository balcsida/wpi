//! A tour of the commands that use a phone, run as the built `wpi` binary
//! against a real one. It only reads the phone and restarts it between
//! modes, and writes nothing to it. The settings are those of a temporary
//! folder.
//!
//! It takes every phone on USB, one after the other, and is ignored unless
//! asked for:
//! `cargo test -p wpi-cli --test phone -- --ignored --nocapture`.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use wpi_phone_report::{PluggedIn, Report, each_phone};

const SHORT: Duration = Duration::from_secs(120);
/// A phone may take up to 600 s to start Windows.
const BOOT: Duration = Duration::from_secs(720);

/// What every command of a tour needs.
struct Tour<'a> {
    /// The folder with the settings.
    home: &'a Path,
    log: PathBuf,
    /// The USB socket of the phone.
    socket: &'a str,
    report: Report,
}

impl Tour<'_> {
    /// Runs `wpi` as a step of the tour.
    fn step(&self, name: &str, args: &[&str], limit: Duration) -> String {
        self.report.step(name);
        run(self.home, &self.log, name, args, limit)
    }

    /// The same with a command for the phone of this tour.
    fn on_phone(&self, name: &str, args: &[&str], limit: Duration) -> String {
        let output = self.step(name, &[args, &["--socket", self.socket]].concat(), limit);
        self.report.learn(&output);
        output
    }

    /// The same with `wpi devices`, and only what it says about this phone.
    fn devices(&self, name: &str, args: &[&str]) -> String {
        let output = self.step(name, args, SHORT);
        let about = about(&output, self.socket);
        assert!(!about.is_empty(), "the phone is gone:\n{output}");
        self.report.learn(&about);
        about
    }

    fn to_normal(&self, name: &str) {
        let output = self.on_phone(name, &["switch-mode", "normal"], BOOT);
        assert!(output.contains("Phone is in normal mode"), "{output}");
    }
}

/// The line of `wpi devices` about the phone in `socket`, and the lines below
/// it that belong to it.
fn about(devices: &str, socket: &str) -> String {
    let is_it = |line: &&str| {
        let after = line.split_once(", socket ").map(|(_, after)| after);
        after.and_then(|after| after.split(", ").next()) == Some(socket)
    };
    let mut lines = devices.lines().skip_while(|line| !is_it(line));
    let first = lines.next();
    let below = lines.take_while(|line| line.starts_with("    "));
    first
        .into_iter()
        .chain(below)
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Runs `wpi` with the settings in `home` and without the service of the
/// shared flashing profiles, and gives its standard output when it succeeds
/// within `limit`.
fn run(home: &Path, log: &Path, step_name: &str, args: &[&str], limit: Duration) -> String {
    println!("{step_name}: wpi {}", args.join(" "));
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wpi"))
        .args(args)
        .env("WPI_NO_SHARING", "1")
        .env("ALLUSERSPROFILE", home)
        .env("APPDATA", home.join("AppData"))
        .env("LOCALAPPDATA", home.join("LocalAppData"))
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
        .open(log)
        .and_then(|mut log| log.write_all(report.as_bytes()))
        .expect("the log is written");
    assert!(status.success() && !timed_out, "{report}");
    stdout
}

/// Asks the phone back to Windows when the tour ends early.
struct BackToNormal<'a>(&'a Tour<'a>);

impl Drop for BackToNormal<'_> {
    fn drop(&mut self) {
        let tour = self.0;
        tour.report.failed();
        // A failure here must not panic out of a drop during a panic.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tour.on_phone("cleanup", &["switch-mode", "normal"], BOOT)
        }));
        println!("Log: {}", tour.log.display());
    }
}

#[test]
#[ignore = "needs a phone on USB"]
fn the_command_line_tours_the_phone() {
    each_phone(tour);
}

fn tour(phone: &PluggedIn) {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-tests");
    let log = phone.folder(&folder).join("cli.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "").unwrap();
    let settings = tempfile::tempdir().unwrap();
    let tour = Tour {
        home: settings.path(),
        log,
        socket: &phone.socket,
        report: Report::start(&folder, "cli", false).on(phone),
    };

    tour.devices("list the phones", &["devices"]);
    let output = tour.devices("list the interfaces", &["devices", "--verbose"]);
    assert!(output.contains("<- used:"), "{output}");

    let guard = BackToNormal(&tour);
    tour.to_normal("go to Normal mode");

    let output = tour.on_phone("read the info", &["phone-info"], SHORT);
    for label in ["Flash app:", "Flash protocol:", "SecureBoot:"] {
        assert!(output.contains(label), "no {label}\n{output}");
    }

    let output = tour.on_phone("read the partition table", &["read-gpt"], SHORT);
    for name in ["MainOS", "EFIESP"] {
        assert!(
            output.lines().any(|line| line.starts_with(name)),
            "no {name}\n{output}"
        );
    }

    let xml = settings.path().join("gpt.xml");
    tour.on_phone(
        "save the partition table",
        &["backup-gpt", xml.to_str().unwrap()],
        SHORT,
    );
    let written = fs::read_to_string(&xml).expect("the partition list was written");
    assert!(written.contains("MainOS"), "{written}");

    let output = tour.on_phone("switch to Flash mode", &["switch-mode", "flash"], SHORT);
    assert!(output.contains("Phone is in flash mode"), "{output}");

    tour.to_normal("back to Normal mode");
    // The phone is in normal mode, so the guard has nothing to do.
    std::mem::forget(guard);
    tour.report.passed();
    println!("Log: {}", tour.log.display());
}

#[test]
fn a_tour_never_asks_or_tells_the_shared_profiles() {
    let home = tempfile::tempdir().unwrap();
    let log = home.path().join("log");
    fs::write(&log, "").unwrap();
    let output = run(home.path(), &log, "sharing", &["sharing"], SHORT);
    assert!(output.contains("WPI_NO_SHARING is set"), "{output}");
}

#[test]
fn a_tour_looks_only_at_its_own_phone() {
    let first = "  0421:06FC \"Lumia 730 (RM-1040)\": normal mode, bus 02 device 1, \
                 socket 02:1, serial number 5E71A1\n    interface 1: class FF/FF/FF\n";
    let second = "  0421:0661: normal mode, bus 02 device 2, socket 02:1.2\n    \
                  interface 2: class FF/FF/FF  <- used: its GUID\n";
    let devices = format!(
        "Phones:\n{first}{second}Devices that look like a phone in another mode:\n  \
         0421:0001: not in a mode, bus 02 device 3, socket 02:3\n"
    );
    assert_eq!(about(&devices, "02:1"), first);
    assert_eq!(about(&devices, "02:1.2"), second);
    assert_eq!(about(&devices, "02:2"), "");
}
