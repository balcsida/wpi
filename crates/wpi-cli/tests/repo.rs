//! The repository commands, run as the built `wpi` binary against a settings
//! file in a temporary folder. The command `sharing` is here too, with the
//! other file of that folder.
//!
//! With `WPI_ORACLE_DIR`, the scenarios that the suite of `wpi-repo`
//! recorded with the original are replayed through the commands: each step
//! that is a command of the original runs as one process, on the settings
//! file that the original had before the step, and prints what the original
//! printed and leaves the file that the original wrote. The real FFU images
//! and emergency files that some steps name are only read.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use wpi_repo::settings::{FileSettings, SettingsStore};
use wpi_test_oracle::{Oracle, Value, list, text};

/// A settings folder of its own, given to the binary through the variables
/// that `wpi_repo::Locations` reads.
struct Settings {
    folder: tempfile::TempDir,
}

impl Settings {
    fn new() -> Self {
        Settings {
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn config(&self) -> PathBuf {
        let root = self.folder.path();
        if cfg!(windows) {
            root.join("WPInternals").join("WPInternals.config")
        } else if cfg!(target_os = "macos") {
            root.join("Library")
                .join("Application Support")
                .join("WPinternals")
                .join("WPInternals.config")
        } else {
            root.join("config")
                .join("wpinternals")
                .join("WPInternals.config")
        }
    }

    /// The file with the choice about sharing, which the apps use too.
    fn choice(&self) -> PathBuf {
        if cfg!(windows) {
            let data = self.folder.path().join("AppData");
            data.join("WPInternals").join("settings.json")
        } else {
            self.config().with_file_name("settings.json")
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.folder.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_wpi"));
        command
            .args(args)
            .env("WPI_NO_SHARING", "1")
            .env_remove("SUDO_USER")
            .env("ALLUSERSPROFILE", root)
            .env("APPDATA", root.join("AppData"))
            .env("LOCALAPPDATA", root.join("LocalAppData"))
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"));
        command
    }

    fn wpi(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("the wpi binary runs")
    }
}

fn stdout(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn sharing_is_one_setting_for_the_apps_and_the_command_line() {
    let settings = Settings::new();
    let says = |args: &[&str], what: &str| {
        let output = settings.wpi(args);
        assert!(output.status.success(), "{}", stderr(&output));
        let lines = stdout(&output);
        assert!(lines[0].starts_with(what), "{args:?}: {lines:?}");
    };

    // On without an answer, and looking does not store one.
    says(&["sharing"], "Sharing is on:");
    assert!(!settings.choice().exists());

    // The "no" of `wpi` is what the apps read.
    says(&["sharing", "off"], "Sharing is off:");
    let stored = FileSettings::new(settings.choice());
    assert_eq!(stored.share_flash_results().unwrap(), Some(false));
    says(&["sharing"], "Sharing is off:");

    // And what an app stores is what `wpi` shows.
    FileSettings::new(settings.choice())
        .set_share_flash_results(Some(true))
        .unwrap();
    says(&["sharing"], "Sharing is on:");
    says(&["sharing", "off"], "Sharing is off:");
    says(&["sharing", "on"], "Sharing is on:");
    assert_eq!(stored.share_flash_results().unwrap(), Some(true));
}

/// The question before a flash gets no answer here, so `wpi` ends before it
/// looks for a phone. The socket and the proxy lead nowhere, in case it ever
/// goes on.
#[test]
fn sharing_is_announced_before_the_question() {
    let settings = Settings::new();
    let list = settings.folder.path().join("gpt.xml");
    std::fs::write(&list, "<Partitions/>").unwrap();
    let list = list.to_str().unwrap();
    let announced = |off_for_this_run: bool, sudo: bool| {
        let mut command = settings.command(&["restore-gpt", list, "--socket", "none"]);
        if !off_for_this_run {
            command.env_remove("WPI_NO_SHARING");
        }
        let mut turns_off = "`wpi sharing off`";
        if sudo {
            // On Linux it has the setting of root then.
            command.env("SUDO_USER", "someone");
            turns_off = "`sudo wpi sharing off`";
        }
        let output = command
            .env("ALL_PROXY", "http://127.0.0.1:9")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(stderr(&output).contains("nothing was written"));
        let lines = stdout(&output);
        assert!(lines.last().unwrap().starts_with("Continue?"), "{lines:?}");
        lines.iter().filter(|line| line.contains(turns_off)).count()
    };

    assert_eq!(announced(false, false), 1);
    assert_eq!(announced(false, true), 1);
    assert_eq!(announced(true, false), 0);
    settings.wpi(&["sharing", "off"]);
    assert_eq!(announced(false, false), 0);
}

#[test]
fn sharing_that_cannot_be_read_is_an_error() {
    let settings = Settings::new();
    std::fs::create_dir_all(settings.choice().parent().unwrap()).unwrap();
    std::fs::write(settings.choice(), "{\"shareFlashResults\": false").unwrap();
    for args in [&["sharing"][..], &["sharing", "on"]] {
        let output = settings.wpi(args);
        assert!(!output.status.success(), "{args:?}: {:?}", stdout(&output));
    }
    assert!(stderr(&settings.wpi(&["sharing"])).contains("no report is sent"));
}

#[test]
fn the_help_of_sharing_says_what_is_sent() {
    let output = Settings::new().wpi(&["sharing", "--help"]);
    let help = stdout(&output).join(" ");
    for part in wpi_unlock::REPORT_SENDS {
        assert!(help.contains(part), "no {part}\n{help}");
    }
    assert!(help.contains("To look up a profile, also when sharing is off"));
}

#[test]
fn commands_on_an_empty_repository() {
    let settings = Settings::new();

    let output = settings.wpi(&["listrepository"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        ["", "FFU Repository:", "", "Emergency Repository:"]
    );

    let output = settings.wpi(&["removeffu", "X:\\none.ffu"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        ["FFU was not removed from repository because it was not present."]
    );
    let output = settings.wpi(&["remove-emergency", "X:\\none.ede"]);
    assert_eq!(
        stdout(&output),
        ["Emergency file was not removed from repository because it was not present."]
    );
    assert!(
        !settings.config().exists(),
        "nothing changed, nothing written"
    );

    // A file that is not an FFU image is refused, and nothing is written.
    let not_ffu = settings.folder.path().join("not.ffu");
    std::fs::write(&not_ffu, b"not an image").unwrap();
    let output = settings.wpi(&["add-ffu", not_ffu.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).starts_with("Error:"), "{}", stderr(&output));
    assert!(!settings.config().exists());

    // A programmer that cannot be read: the original says what it adds first.
    let missing = settings.folder.path().join("missing.ede");
    let output = settings.wpi(&["addemergency", "RM-1", missing.to_str().unwrap()]);
    assert!(!output.status.success());
    assert_eq!(
        stdout(&output),
        [
            format!(
                "Adding emergency files to repository: {}",
                missing.display()
            ),
            "Type: RM-1".to_owned()
        ]
    );
    assert!(!settings.config().exists());
}

#[test]
fn flashing_profiles_go_out_and_come_back() {
    let settings = Settings::new();
    let xml = settings.folder.path().join("profiles.xml");
    let xml_text = xml.to_str().unwrap();

    let output = settings.wpi(&["exportflashingprofiles", xml_text]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        [format!("Exported 0 flashing profiles to: {xml_text}")]
    );
    assert!(xml.is_file());

    let output = settings.wpi(&["import-flashing-profiles", xml_text]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        [format!(
            "Flashing profiles from {xml_text}: There are no flashing profiles in that file."
        )]
    );

    std::fs::write(&xml, b"this is not XML").unwrap();
    let output = settings.wpi(&["importflashingprofiles", xml_text]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("not a file with flashing profiles"),
        "{}",
        stderr(&output)
    );
    assert!(!settings.config().exists());
}

#[test]
fn importing_from_a_missing_folder_fails() {
    let settings = Settings::new();
    let folder = settings.folder.path().join("no-such-folder");
    let output = settings.wpi(&["importemergency", folder.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(!settings.config().exists());
}

// ---------------------------------------------------------------------------
// The scenarios of the original
// ---------------------------------------------------------------------------

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn opt(value: &Value) -> Option<&str> {
    value.as_str()
}

fn lines(step: &Value, key: &str) -> Vec<String> {
    list(step, key)
        .iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

/// The lines of an import of emergency files that are not exceptions,
/// which the original writes to its log only.
fn import_lines(log: &[String]) -> Vec<String> {
    const PREFIXES: &[&str] = &[
        "Adding emergency files to repository: ",
        "Type: ",
        "Updating emergency payload path in repository: ",
        "Emergency files not added, ",
        "Emergency files not imported from: ",
    ];
    log.iter()
        .filter(|line| PREFIXES.iter().any(|prefix| line.starts_with(prefix)))
        .cloned()
        .collect()
}

struct Replay<'a> {
    name: &'a str,
    settings: &'a Settings,
    problems: Vec<String>,
    commands: usize,
}

impl Replay<'_> {
    fn problem(&mut self, index: usize, op: &str, message: impl std::fmt::Display) {
        self.problems
            .push(format!("{} step {index} ({op}): {message}", self.name));
    }

    fn check<T: PartialEq + std::fmt::Debug>(
        &mut self,
        index: usize,
        op: &str,
        what: &str,
        here: T,
        original: T,
    ) {
        if here != original {
            self.problem(
                index,
                op,
                format!("{what}\n   here     {here:?}\n   original {original:?}"),
            );
        }
    }

    /// The command line of a step, or `None` for an operation that has no
    /// command. A file that the step reads is put in `folder`.
    fn command(step: &Value, index: usize, folder: &Path) -> Option<Vec<String>> {
        let args = &step["args"];
        let arg = |name: &str| opt(&args[name]).map(str::to_owned);
        let file = folder.join(format!("profiles-{index}.xml"));
        let file = file.to_str().unwrap().to_owned();
        Some(match text(step, "op").unwrap() {
            "add_ffu" => vec!["addffu".into(), arg("path")?],
            "remove_ffu" => vec!["removeffu".into(), arg("path")?],
            "add_emergency" => {
                let mut command = vec!["addemergency".into(), arg("type")?, arg("programmer")?];
                command.extend(arg("payload"));
                command
            }
            "remove_emergency" => vec!["removeemergency".into(), arg("programmer")?],
            "import_emergency" => vec!["importemergency".into(), arg("root")?],
            "export_profiles" => vec!["exportflashingprofiles".into(), file],
            "import_profiles" => {
                if let Some(bytes) = arg("file") {
                    std::fs::write(&file, unhex(&bytes)).unwrap();
                }
                vec!["importflashingprofiles".into(), file]
            }
            _ => return None,
        })
    }

    fn run_step(&mut self, index: usize, step: &Value, before: Option<&[u8]>) {
        let op = text(step, "op").unwrap();
        let folder = self.settings.folder.path().join("files");
        std::fs::create_dir_all(&folder).unwrap();
        let Some(command) = Self::command(step, index, &folder) else {
            return;
        };
        self.commands += 1;

        let config = self.settings.config();
        let _ = std::fs::remove_file(&config);
        if let Some(bytes) = before {
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            std::fs::write(&config, bytes).unwrap();
        }
        let args: Vec<&str> = command.iter().map(String::as_str).collect();
        let output = self.settings.wpi(&args);
        let printed = stdout(&output);
        let file = command.last().unwrap().clone();
        let log: Vec<String> = lines(step, "log")
            .into_iter()
            .map(|line| line.replace("<file>", &file))
            .collect();
        let ok = step["ok"].as_bool().unwrap();
        let swallowed = log.first().is_some_and(|line| line.starts_with("Error"));

        if !ok || swallowed {
            // The original threw, or logged the exception and went on: an
            // error here, with what the original printed before it.
            if output.status.success() {
                self.problem(
                    index,
                    op,
                    format!("done here, refused by the original: {printed:?}"),
                );
            }
            let before_error: Vec<String> = match op {
                "add_emergency" => log.clone(),
                _ => Vec::new(),
            };
            self.check(index, op, "printed", printed, before_error);
        } else if !output.status.success() {
            self.problem(index, op, format!("refused here: {}", stderr(&output)));
        } else {
            match op {
                "import_emergency" => {
                    let summary = text(&step["value"], "text").unwrap().to_owned();
                    let mut expected = import_lines(&log);
                    expected.push(summary);
                    self.check(index, op, "printed", printed, expected);
                }
                "import_profiles" => {
                    self.check(
                        index,
                        op,
                        "printed",
                        printed,
                        log.last().cloned().into_iter().collect(),
                    );
                }
                "export_profiles" => {
                    self.check(index, op, "printed", printed, log);
                    let written = std::fs::read(&file).unwrap();
                    let expected = unhex(text(&step["value"], "file").unwrap());
                    self.check(index, op, "exported file", written, expected);
                }
                _ => self.check(index, op, "printed", printed, log),
            }
        }

        let after = std::fs::read(&config).ok();
        if step["written"].as_bool().unwrap() {
            let expected = unhex(text(step, "file").unwrap());
            if after.as_deref() != Some(expected.as_slice()) {
                self.problem(
                    index,
                    op,
                    "the settings file is not the one the original wrote",
                );
            }
        } else if after.as_deref() != before {
            self.problem(
                index,
                op,
                "the settings file changed; the original did not write it",
            );
        }
    }
}

#[test]
fn scenarios_of_the_original_through_the_commands() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    if !cfg!(windows) {
        eprintln!("skipped: the scenarios name files by Windows paths");
        return;
    }
    let mut problems = Vec::new();
    let mut counts = Vec::new();
    for record in oracle
        .suite("usb/wpi-repo")
        .into_iter()
        .filter(|record| record["kind"] == "scenario")
    {
        let name = text(&record, "name").unwrap();
        let steps = list(&record, "steps");
        // Files that are not on every PC.
        let needed = steps
            .iter()
            .find_map(|step| opt(&step["args"]["path"]).or_else(|| opt(&step["args"]["root"])));
        if matches!(
            name,
            "real-files" | "emergency-files" | "emergency-import-repository"
        ) && needed.is_some_and(|path| !Path::new(path).exists())
        {
            eprintln!("skipped: the scenario {name} needs {}", needed.unwrap());
            continue;
        }

        let settings = Settings::new();
        let mut replay = Replay {
            name,
            settings: &settings,
            problems: Vec::new(),
            commands: 0,
        };
        let mut state: Option<Vec<u8>> = opt(&record["start"]).map(unhex);
        for (index, step) in steps.iter().enumerate() {
            replay.run_step(index, step, state.as_deref());
            // The settings as the original had them after the step.
            state = Some(unhex(text(step, "file").unwrap()));
        }
        counts.push(format!("{name} {}/{}", replay.commands, steps.len()));
        problems.extend(replay.problems);
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(!counts.is_empty(), "no scenarios were recorded");
    eprintln!("scenarios (commands/steps): {}", counts.join(", "));
}
