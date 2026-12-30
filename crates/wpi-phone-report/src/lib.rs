//! Test support for the tests on a real phone: every tour and every life cycle
//! leaves a small file with its result, and [`markdown`] makes one table of
//! many of them.
//!
//! The files are made to be published. What a tour prints also has the IMEI,
//! the serial number and other numbers of the phone, so [`Report::learn`]
//! takes only what is on a list, and of a failure only the name of the step
//! is kept.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env::consts;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

mod plugged;
mod table;

pub use plugged::{PluggedIn, each_phone};
pub use table::markdown;

const SCHEMA: u32 = 1;

/// The type of the phone is the start of its value.
const MODEL: &str = "Manufacturer Model Name";
const PRODUCT_CODE: &str = "Product Code";
/// What Windows on the phone says, in the log of the apps.
const FIRMWARE: &str = "Firmware";
/// What the flash app says, which can be a bit older. From `wpi phone-info`.
const FLASH_FIRMWARE: &str = "Firmware version";

/// The only lines `<key>: <value>` that get into a file.
const FACTS: [&str; 9] = [
    MODEL,
    PRODUCT_CODE,
    FIRMWARE,
    FLASH_FIRMWARE,
    "Flash app",
    "Flash protocol",
    "SecureBoot",
    "Flash app security",
    "JTAG",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    schema: u32,
    /// Files from before the life cycle do not say it: those are tours.
    #[serde(default)]
    test: Test,
    interface: String,
    result: Outcome,
    /// `None` for a tour that passed, and when nobody knows.
    failed_step: Option<String>,
    /// The steps that were done.
    steps: Vec<Step>,
    #[serde(default)]
    skipped: Vec<Skipped>,
    /// Whether someone had to press a button of the phone.
    #[serde(default)]
    person_acted: bool,
    /// The time of these steps together.
    seconds: f64,
    /// In UTC, such as `2026-12-29T16:41:07Z`.
    finished: String,
    phone: Phone,
    host: Host,
    tool: Tool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Test {
    /// Only reads the phone.
    #[default]
    Tour,
    /// Flashes, unlocks and relocks the phone.
    LifeCycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Passed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Step {
    name: String,
    seconds: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Skipped {
    name: String,
    why: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Phone {
    name: Option<String>,
    #[serde(rename = "type")]
    product_type: Option<String>,
    /// The USB port, when phones of the same type were plugged in together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<String>,
    facts: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Host {
    os: String,
    os_version: String,
    arch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tool {
    version: String,
    commit: String,
    /// `None` without git.
    modified: Option<bool>,
}

/// The result of a tour that runs. The file is written when this is dropped,
/// also by a panic. A tour that did not say that it passed has failed.
pub struct Report {
    folder: PathBuf,
    state: RefCell<State>,
}

struct State {
    record: Record,
    running: Option<(String, Instant)>,
    ended: bool,
}

impl Report {
    /// Starts the report of `interface`, such as `tui`. The file goes to
    /// `results` in `folder`, or to `results-demo` for the simulated phone.
    pub fn start(folder: &Path, interface: &str, demo: bool) -> Self {
        let or_unknown = |text: Option<String>| text.unwrap_or_else(|| "unknown".to_owned());
        let record = Record {
            schema: SCHEMA,
            test: Test::Tour,
            interface: interface.to_owned(),
            result: Outcome::Failed,
            failed_step: None,
            steps: Vec::new(),
            skipped: Vec::new(),
            person_acted: false,
            seconds: 0.0,
            finished: String::new(),
            phone: Phone::default(),
            host: Host {
                os: consts::OS.to_owned(),
                os_version: or_unknown(os_version()),
                arch: consts::ARCH.to_owned(),
            },
            tool: Tool {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                // A fixed length, so that every clone gives the same name.
                commit: or_unknown(git(&["rev-parse", "--short=7", "HEAD"])),
                modified: git(&["status", "--porcelain"]).map(|changes| !changes.is_empty()),
            },
        };
        Report {
            folder: folder.join(if demo { "results-demo" } else { "results" }),
            state: RefCell::new(State {
                record,
                running: None,
                ended: false,
            }),
        }
    }

    /// Says which phone this is about, so that also a tour that fails at once
    /// has the file of its phone. Else the table still shows an older result.
    pub fn on(self, phone: &PluggedIn) -> Self {
        {
            let known = &mut self.state.borrow_mut().record.phone;
            known.product_type = phone.product_type.clone();
            known.port = phone.port.clone();
        }
        self
    }

    /// Makes this the report of a life cycle, which has a file of its own.
    pub fn life_cycle(self) -> Self {
        self.state.borrow_mut().record.test = Test::LifeCycle;
        self
    }

    /// The step called `name` is left out. Both texts are published, so they
    /// are fixed words of the test.
    pub fn skip(&self, name: &'static str, why: &'static str) {
        self.state.borrow_mut().record.skipped.push(Skipped {
            name: name.to_owned(),
            why: why.to_owned(),
        });
    }

    /// Someone had to press a button of the phone.
    pub fn person_acted(&self) {
        self.state.borrow_mut().record.person_acted = true;
    }

    /// The step before is done, and the one called `name` starts. The name
    /// is published: fixed words, no path and nothing from the phone.
    pub fn step(&self, name: &str) {
        let mut state = self.state.borrow_mut();
        state.finish_step();
        if !state.ended {
            state.running = Some((name.to_owned(), Instant::now()));
        }
    }

    /// Takes over the steps of a tour in another program from its log, which
    /// has a line `== <step>: done (<n> s)` or `== <step>: FAILED, ...` for
    /// each.
    pub fn follow(&self, log: &str) {
        let mut state = self.state.borrow_mut();
        for line in log.lines().filter_map(|line| line.strip_prefix("== ")) {
            if let Some((name, _)) = line.split_once(": FAILED") {
                state.record.failed_step = Some(name.to_owned());
                state.ended = true;
                return;
            }
            if let Some((name, took)) = line.split_once(": done (") {
                state.record.steps.push(Step {
                    name: name.to_owned(),
                    seconds: took.trim_end_matches(" s)").parse().unwrap_or(0.0),
                });
            }
        }
    }

    /// Takes the facts about the phone from what the tool printed, and leaves
    /// everything else.
    pub fn learn(&self, text: &str) {
        let phone = &mut self.state.borrow_mut().record.phone;
        text.lines().for_each(|line| phone.learn(line));
    }

    /// The tour passed. Without this it has failed.
    pub fn passed(&self) {
        let mut state = self.state.borrow_mut();
        state.finish_step();
        if !state.ended {
            state.record.result = Outcome::Passed;
            state.ended = true;
        }
    }

    /// The step that runs has failed. The steps after it only clean up, and
    /// are not kept.
    pub fn failed(&self) {
        let mut state = self.state.borrow_mut();
        if let Some((name, _)) = state.running.take() {
            state.record.failed_step = Some(name);
        }
        state.ended = true;
    }
}

impl State {
    fn finish_step(&mut self) {
        if let Some((name, start)) = self.running.take() {
            self.record.steps.push(Step {
                name,
                seconds: tenths(start.elapsed().as_secs_f64()),
            });
        }
    }
}

impl Drop for Report {
    fn drop(&mut self) {
        // Nothing is left to fail after `passed`.
        self.failed();
        let record = &mut self.state.get_mut().record;
        record.seconds = tenths(record.steps.iter().map(|step| step.seconds).sum());
        record.finished = utc(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs()));
        let port = record.phone.port.as_ref();
        let file = self.folder.join(format!(
            "phone-test-{}{}-{}-{}{}.json",
            record.phone.product_type.as_deref().unwrap_or("unknown"),
            port.map(|port| format!("-port-{port}")).unwrap_or_default(),
            record.host.os,
            record.interface,
            match record.test {
                Test::Tour => "",
                Test::LifeCycle => "-life-cycle",
            }
        ));
        let text = serde_json::to_string_pretty(record).expect("a record is JSON") + "\n";
        // Not a panic: this may run because of one.
        match fs::create_dir_all(&self.folder).and_then(|()| fs::write(&file, text)) {
            Ok(()) => println!("Result: {}", file.display()),
            Err(error) => eprintln!("{} was not written: {error}", file.display()),
        }
    }
}

impl Phone {
    fn learn(&mut self, line: &str) {
        if let Some(name) = usb_name(line) {
            self.learn_name(name);
        }
        // The log of the apps has the time in front.
        let line = line
            .trim_start_matches(|first: char| !first.is_alphabetic())
            .trim_end();
        if let Some(name) = line.strip_suffix(" in Normal (Windows Phone OS) mode") {
            self.learn_name(name);
        }
        let Some((key, value)) = line.split_once(": ") else {
            return;
        };
        if FACTS.contains(&key) {
            if key == MODEL {
                self.learn_type(value.split('_').next().unwrap_or_default());
            }
            self.facts.insert(key.to_owned(), value.trim().to_owned());
        }
    }

    /// Takes a name such as `Lumia 730 Dual SIM (RM-1040)`. The first one
    /// stays: a phone can have another name in another mode.
    fn learn_name(&mut self, name: &str) {
        let parts = name
            .strip_suffix(')')
            .and_then(|name| name.rsplit_once(" ("))
            .filter(|(_, product_type)| is_type(product_type));
        if let Some((_, product_type)) = parts {
            self.learn_type(product_type);
        }
        let name = parts.map_or(name, |(name, _)| name);
        self.name.get_or_insert_with(|| name.to_owned());
    }

    fn learn_type(&mut self, product_type: &str) {
        if self.product_type.is_none() && is_type(product_type) {
            self.product_type = Some(product_type.to_owned());
        }
    }
}

/// Whether this is a product type such as `RM-1040`. It becomes a part of the
/// name of the file.
fn is_type(text: &str) -> bool {
    text.strip_prefix("RM-").is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// The name in a line about a USB device, which has the IDs of the device
/// first: `0421:06FC "Lumia 730 Dual SIM (RM-1040)": normal mode`.
fn usb_name(line: &str) -> Option<&str> {
    let is_id = |part: &str| part.len() == 4 && part.bytes().all(|byte| byte.is_ascii_hexdigit());
    let (ids, rest) = line.split_once('"')?;
    ids.split_whitespace()
        .any(|word| {
            word.split_once(':')
                .is_some_and(|(vendor, product)| is_id(vendor) && is_id(product))
        })
        .then(|| rest.split_once('"'))?
        .map(|(name, _)| name)
}

/// What a program prints, when it runs and succeeds.
fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program).args(arguments).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    output.status.success().then_some(text)
}

fn git(arguments: &[&str]) -> Option<String> {
    let here = ["-C", env!("CARGO_MANIFEST_DIR")];
    output("git", &[&here, arguments].concat())
}

fn os_version() -> Option<String> {
    match consts::OS {
        "macos" => output("sw_vers", &["-productVersion"]),
        "windows" => version_in(&output("cmd", &["/c", "ver"])?),
        _ => fs::read_to_string("/etc/os-release")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .map(|name| name.trim_matches('"').to_owned()),
    }
}

/// The number in what `ver` prints: `Microsoft Windows [Version 10.0.26100.1]`.
/// The word before it is in the language of the system.
fn version_in(text: &str) -> Option<String> {
    text.split(|letter: char| !letter.is_ascii_digit() && letter != '.')
        .find(|part| part.contains('.'))
        .map(str::to_owned)
}

fn tenths(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}

/// A time in seconds since 1970 as `2026-12-29T16:41:07Z`. The date is Howard
/// Hinnant's `civil_from_days`.
fn utc(seconds: u64) -> String {
    let z = seconds / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `tour` with a report, and gives the text of the only file it left
    /// and the name of that file.
    fn file_of(demo: bool, tour: impl FnOnce(&Report)) -> (String, String) {
        let folder = tempfile::tempdir().unwrap();
        let report = Report::start(folder.path(), "cli", demo);
        tour(&report);
        drop(report);
        let results = folder
            .path()
            .join(if demo { "results-demo" } else { "results" });
        let files: Vec<_> = fs::read_dir(results).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let name = files[0].file_name().into_string().unwrap();
        (name, fs::read_to_string(files[0].path()).unwrap())
    }

    fn record(text: &str) -> Record {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn only_the_facts_on_the_list_get_into_the_file() {
        let (name, text) = file_of(false, |report| {
            report.step("list the phones");
            report.learn(
                "Phones:\n  0421:06FC \"Lumia 730 Dual SIM (RM-1040)\": normal mode, \
                 bus 02 device 1, socket 02:1, serial number 5E71A1A1A1\n    \
                 interface 1: class FF/FF/FF, \"Secret interface\", GUID {ABCD}\n",
            );
            report.learn(
                "00:08 Operator: 000-33\n00:08 Manufacturer Model Name: RM-1040_1022\n\
                 00:08 Product Code: 059W5Q2\n00:08 Firmware: 02040.00021.15063.02003\n\
                 00:08 IMEI: 356789012345678\nIMEI: 356789012345678\n\
                 00:08 Public ID: AA BB CC\n00:08 Bluetooth MAC: 11 22 33 44 55 66\n\
                 Root key hash: DEADBEEF\nFirmware version: 02040.00021.15063.02000\n\
                 Flash app: 2.57\nFlash app security: Enabled\nJTAG: Disabled\n\
                 The phone said: Product Code: 356789012345678\n",
            );
        });
        assert_eq!(name, format!("phone-test-RM-1040-{}-cli.json", consts::OS));
        for secret in [
            "IMEI", "356789", "serial", "5E71", "Secret", "ABCD", "000-33", "AA BB", "11 22",
            "DEADBEEF",
        ] {
            assert!(!text.contains(secret), "{secret} is in the file:\n{text}");
        }
        let phone = record(&text).phone;
        assert_eq!(phone.name.as_deref(), Some("Lumia 730 Dual SIM"));
        assert_eq!(phone.product_type.as_deref(), Some("RM-1040"));
        let facts: Vec<_> = phone
            .facts
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            facts,
            [
                (FIRMWARE, "02040.00021.15063.02003"),
                (FLASH_FIRMWARE, "02040.00021.15063.02000"),
                ("Flash app", "2.57"),
                ("Flash app security", "Enabled"),
                ("JTAG", "Disabled"),
                (MODEL, "RM-1040_1022"),
                (PRODUCT_CODE, "059W5Q2"),
            ]
        );
    }

    #[test]
    fn a_name_without_a_type_leaves_the_type_to_the_model() {
        let mut phone = Phone::default();
        phone.learn("0421:0661 normal mode \"Lumia 630\"");
        phone.learn("  Lumia 640 (LTE) in Normal (Windows Phone OS) mode");
        phone.learn("Manufacturer Model Name: ../../x_1");
        assert_eq!(phone.name.as_deref(), Some("Lumia 630"));
        assert_eq!(phone.product_type, None);
        phone.learn("Manufacturer Model Name: RM-976_eu_euro1_212");
        assert_eq!(phone.product_type.as_deref(), Some("RM-976"));

        let mut phone = Phone::default();
        phone.learn("  Lumia 730 Dual SIM (RM-1040) in Normal (Windows Phone OS) mode");
        assert_eq!(phone.name.as_deref(), Some("Lumia 730 Dual SIM"));
        assert_eq!(phone.product_type.as_deref(), Some("RM-1040"));
    }

    #[test]
    fn a_tour_that_passed_has_all_its_steps() {
        let (name, text) = file_of(true, |report| {
            report.step("one");
            report.step("two");
            report.passed();
        });
        assert_eq!(name, format!("phone-test-unknown-{}-cli.json", consts::OS));
        let record = record(&text);
        assert_eq!(record.result, Outcome::Passed);
        assert_eq!(record.failed_step, None);
        let steps: Vec<_> = record.steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(steps, ["one", "two"]);
    }

    #[test]
    fn a_life_cycle_says_what_it_skipped_and_who_helped() {
        let folder = tempfile::tempdir().unwrap();
        let report = Report::start(folder.path(), "cli", false).life_cycle();
        report.step("one");
        report.skip("two", "older boot loader");
        report.person_acted();
        report.passed();
        drop(report);
        let file = folder.path().join(format!(
            "results/phone-test-unknown-{}-cli-life-cycle.json",
            consts::OS
        ));
        let text = fs::read_to_string(file).unwrap();
        assert!(text.contains("\"test\": \"life-cycle\""), "{text}");
        let record = record(&text);
        assert_eq!(record.result, Outcome::Passed);
        assert!(record.person_acted);
        assert_eq!(record.skipped[0].name, "two");
        assert_eq!(record.skipped[0].why, "older boot loader");
    }

    #[test]
    fn phones_of_one_type_have_files_of_their_own() {
        let names = |found: &[(&str, &str)]| {
            let folder = tempfile::tempdir().unwrap();
            let found = found
                .iter()
                .map(|(socket, name)| ((*socket).to_owned(), Some((*name).to_owned())));
            for phone in PluggedIn::all(found.collect()) {
                // Dropped before it learned anything: a tour that failed.
                drop(Report::start(folder.path(), "cli", false).on(&phone));
            }
            let files = fs::read_dir(folder.path().join("results")).unwrap();
            let mut names: Vec<_> = files
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let file = |which: &str| format!("phone-test-{which}-{}-cli.json", consts::OS);
        assert_eq!(names(&[("02:1", "RM-1040")]), [file("RM-1040")]);
        assert_eq!(
            names(&[("02:1", "RM-1040"), ("02:2", "RM-1077")]),
            [file("RM-1040"), file("RM-1077")]
        );
        assert_eq!(
            names(&[("02:1", "RM-1040"), ("02:2", "RM-1040")]),
            [file("RM-1040-port-1"), file("RM-1040-port-2")]
        );
    }

    #[test]
    fn a_tour_that_did_not_pass_names_the_step() {
        let (_, text) = file_of(false, |report| {
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                report.step("one");
                report.step("two");
                panic!("IMEI: 356789012345678 in /Users/me");
            }));
            assert!(panic.is_err());
        });
        assert!(!text.contains("IMEI") && !text.contains("/Users"), "{text}");
        let stopped = record(&text);
        assert_eq!(stopped.result, Outcome::Failed);
        assert_eq!(stopped.failed_step.as_deref(), Some("two"));
        assert_eq!(stopped.steps.len(), 1);

        // What comes after the failure does not hide it.
        let (_, text) = file_of(false, |report| {
            report.step("one");
            report.failed();
            report.step("clean up");
            report.passed();
        });
        let cleaned = record(&text);
        assert_eq!(cleaned.result, Outcome::Failed);
        assert_eq!(cleaned.failed_step.as_deref(), Some("one"));
        assert!(cleaned.steps.is_empty());
    }

    #[test]
    fn the_steps_of_another_program_come_from_its_log() {
        const DONE: &str = "== The app starts: done (1.7 s)\n  Home\n\n== Info: done (2.5 s)\n";
        let (_, text) = file_of(false, |report| {
            report.follow(DONE);
            report.passed();
        });
        let passed = record(&text);
        assert_eq!(passed.result, Outcome::Passed);
        assert_eq!((passed.steps.len(), passed.seconds), (2, 4.2));

        let (_, text) = file_of(false, |report| {
            report.follow(&format!(
                "{DONE}== Flash mode: FAILED, the app asked:\n  IMEI 356789 (9.2 s)\n\n\
                 == Back to normal mode after the failure: done (20.0 s)\n"
            ));
        });
        assert!(!text.contains("356789"), "{text}");
        let failed = record(&text);
        assert_eq!(failed.result, Outcome::Failed);
        assert_eq!(failed.failed_step.as_deref(), Some("Flash mode"));
        assert_eq!(failed.steps.len(), 2);
    }

    #[test]
    fn times_and_versions_are_written_out() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(utc(1_798_562_467), "2026-12-29T16:41:07Z");
        assert_eq!(
            version_in("Microsoft Windows [Version 10.0.26100.2605]").as_deref(),
            Some("10.0.26100.2605")
        );
    }
}
