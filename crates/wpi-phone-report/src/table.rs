//! The table of many result files, as Markdown for a release.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use crate::{FIRMWARE, FLASH_FIRMWARE, Outcome, PRODUCT_CODE, Record, SCHEMA, Test};

/// The systems with the interfaces that a full test has on each.
const SYSTEMS: [(&str, &str, [&str; 3]); 3] = [
    ("macos", "macOS", ["cli", "tui", "macos-app"]),
    ("linux", "Linux", ["cli", "tui", "gtk"]),
    ("windows", "Windows", ["cli", "tui", "win32"]),
];

/// Reads every `phone-test-*.json` in the folders and gives the Markdown.
/// Fails when a folder cannot be read or there is no such file.
pub fn markdown(folders: &[PathBuf]) -> Result<String, String> {
    let mut records = Vec::new();
    let mut left_out = Vec::new();
    for folder in folders {
        let in_folder = |error| format!("{}: {error}", folder.display());
        let mut files = fs::read_dir(folder)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(in_folder)?;
        files.sort_by_key(fs::DirEntry::file_name);
        for file in files {
            let name = file.file_name().to_string_lossy().into_owned();
            if !name.starts_with("phone-test-") || !name.ends_with(".json") {
                continue;
            }
            let bytes = fs::read(file.path()).map_err(in_folder)?;
            match parse(&bytes) {
                Ok(record) => records.push(record),
                Err(why) => left_out.push(format!("{name}: {why}")),
            }
        }
    }
    if records.is_empty() && left_out.is_empty() {
        return Err("there is no phone-test-*.json to make a table of".to_owned());
    }
    Ok(table(records, &left_out))
}

fn parse(bytes: &[u8]) -> Result<Record, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if value["schema"] != SCHEMA {
        return Err(format!("unknown schema {}", value["schema"]));
    }
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn table(records: Vec<Record>, left_out: &[String]) -> String {
    // The last run of each test and interface on each system, by phone.
    let mut phones: BTreeMap<String, BTreeMap<(String, Test, String), Record>> = BTreeMap::new();
    for record in records {
        let phone = type_and_port(&record, "unknown");
        let runs = phones.entry(phone).or_default();
        let key = (
            record.host.os.clone(),
            record.test,
            record.interface.clone(),
        );
        if runs
            .get(&key)
            .is_none_or(|known| known.finished < record.finished)
        {
            runs.insert(key, record);
        }
    }

    let runs = || phones.values().flat_map(BTreeMap::values);
    let mut text = head(&runs().map(source).collect());
    text += "\n| Phone | Type | Product code | Firmware |";
    for (_, title, _) in SYSTEMS {
        text += &format!(" {title} |");
    }
    text += "\n| --- | --- | --- | --- | --- | --- | --- |\n";
    for (type_and_port, runs) in &phones {
        let names = joined(runs.values().filter_map(|run| run.phone.name.as_deref()));
        let fact = |key| {
            joined(
                runs.values()
                    .filter_map(|run| Some(run.phone.facts.get(key)?.as_str())),
            )
        };
        let firmware = fact(FIRMWARE).or_else(|| fact(FLASH_FIRMWARE));
        for cell in [
            names,
            Some(type_and_port.clone()),
            fact(PRODUCT_CODE),
            firmware,
        ] {
            text += &format!("| {} ", cell.as_deref().unwrap_or("unknown"));
        }
        for (os, _, interfaces) in SYSTEMS {
            let result = |interface: &str| {
                let run = runs.get(&(os.to_owned(), Test::Tour, interface.to_owned()));
                run.map_or("not run", outcome)
            };
            let mut cells = if interfaces.iter().all(|each| result(each) == "not run") {
                vec!["not run".to_owned()]
            } else {
                interfaces
                    .map(|each| format!("{each} {}", result(each)))
                    .to_vec()
            };
            let life_cycles = runs
                .values()
                .filter(|run| run.host.os == os && run.test == Test::LifeCycle);
            cells.extend(life_cycles.map(|run| {
                let mut notes = Vec::new();
                if !run.skipped.is_empty() {
                    notes.push(format!("steps skipped: {}", run.skipped.len()));
                }
                if run.person_acted {
                    notes.push("a person helped".to_owned());
                }
                let mut cell = format!("{} {}", name_of(run), outcome(run));
                if !notes.is_empty() {
                    cell += &format!(" ({})", notes.join(", "));
                }
                cell
            }));
            let cell = cells.join(", ");
            text += &format!("| {cell} ");
        }
        text += "|\n";
    }

    let which = |run: &Record| {
        format!(
            "{} ({}), {}, {}",
            run.phone.name.as_deref().unwrap_or("Unknown phone"),
            type_and_port(run, "type unknown"),
            title_of(&run.host.os),
            name_of(run)
        )
    };
    let failures = runs()
        .filter(|run| run.result == Outcome::Failed)
        .map(|run| {
            let what = match &run.failed_step {
                Some(step) => format!("failed at the step \"{step}\""),
                None => "failed, the step is not known".to_owned(),
            };
            format!("{}: {what}", which(run))
        });
    text += &list("Failed", failures);
    let skipped = runs().flat_map(|run| {
        run.skipped
            .iter()
            .map(move |step| format!("{}: \"{}\", {}", which(run), step.name, step.why))
    });
    text += &list("Skipped steps", skipped);
    let hosts: BTreeSet<_> = runs()
        .map(|run| {
            let host = &run.host;
            format!(
                "{} ({}, {})",
                title_of(&host.os),
                host.os_version,
                host.arch
            )
        })
        .collect();
    text += &list("Run on", hosts);
    text += &list("Left out, because it could not be read", left_out.to_vec());
    text
}

/// The type of the phone, and its USB port when others of that type were
/// plugged in with it.
fn type_and_port(run: &Record, unknown: &str) -> String {
    let product_type = run.phone.product_type.as_deref().unwrap_or(unknown);
    match &run.phone.port {
        Some(port) => format!("{product_type}, port {port}"),
        None => product_type.to_owned(),
    }
}

fn outcome(run: &Record) -> &'static str {
    match run.result {
        Outcome::Passed => "passed",
        Outcome::Failed => "FAILED",
    }
}

/// The interface, and the test when it is not a tour.
fn name_of(run: &Record) -> String {
    match run.test {
        Test::Tour => run.interface.clone(),
        Test::LifeCycle => format!("{} life cycle", run.interface),
    }
}

/// Says what was tested, and does not hide that it was not one commit.
fn head(sources: &BTreeSet<String>) -> String {
    const WHAT: &str = "Tests that only read the phone, and where it says \"life cycle\" also flash, unlock and relock it, of";
    if sources.len() == 1 {
        return sources
            .iter()
            .map(|one| format!("{WHAT} {one}.\n"))
            .collect();
    }
    let lines: String = sources.iter().map(|one| format!("- {one}\n")).collect();
    format!(
        "{WHAT} more than one state of the source, so no single one had all of them:\n\n{lines}"
    )
}

fn source(run: &Record) -> String {
    let tool = &run.tool;
    format!(
        "version {}, commit {}{}",
        tool.version,
        tool.commit,
        match tool.modified {
            Some(false) => "",
            Some(true) => " with changes that are not in the commit",
            None => ", and it is not known if the source was changed",
        }
    )
}

fn title_of(os: &str) -> &str {
    SYSTEMS
        .iter()
        .find(|(id, ..)| *id == os)
        .map_or(os, |(_, title, _)| title)
}

/// The different values, or `None` when there is none.
fn joined<'a>(values: impl Iterator<Item = &'a str>) -> Option<String> {
    let values: Vec<&str> = values.collect::<BTreeSet<_>>().into_iter().collect();
    (!values.is_empty()).then(|| values.join(", "))
}

/// A title with a list under it, or nothing without lines.
fn list(title: &str, lines: impl IntoIterator<Item = String>) -> String {
    let lines: String = lines
        .into_iter()
        .map(|line| format!("- {line}\n"))
        .collect();
    if lines.is_empty() {
        return lines;
    }
    format!("\n{title}:\n\n{lines}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;

    /// A made-up result of a Lumia 730 that passed.
    fn result(os: &str, interface: &str) -> Value {
        json!({
            "schema": 1,
            "interface": interface,
            "result": "passed",
            "failed_step": null,
            "steps": [{ "name": "read the info", "seconds": 5.8 }],
            "seconds": 5.8,
            "finished": "2026-12-29T16:41:07Z",
            "phone": {
                "name": "Lumia 730 Dual SIM",
                "type": "RM-1040",
                "facts": { "Product Code": "059W5Q2", "Firmware": "02040.1" },
            },
            "host": { "os": os, "os_version": "27.3", "arch": "aarch64" },
            "tool": { "version": "0.1.0", "commit": "23a637d", "modified": false },
        })
    }

    fn write(folder: &Path, name: &str, value: &Value) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(name), value.to_string()).unwrap();
    }

    /// The table of these results.
    fn table_of(results: &[Value]) -> String {
        let folder = tempfile::tempdir().unwrap();
        for (number, value) in results.iter().enumerate() {
            write(folder.path(), &format!("phone-test-{number}.json"), value);
        }
        markdown(&[folder.path().to_owned()]).unwrap()
    }

    #[test]
    fn each_phone_has_a_row() {
        let mut cli = result("macos", "cli");
        // The command line does not tell the product code.
        cli["phone"]["facts"] = json!({ "Firmware version": "02040.0" });
        let mut other = result("windows", "win32");
        other["phone"] = json!({ "name": null, "type": null, "facts": {} });
        other["result"] = json!("failed");
        let mut failed = result("linux", "gtk");
        failed["result"] = json!("failed");
        failed["failed_step"] = json!("switch to Flash mode");
        assert_eq!(
            table_of(&[cli, result("macos", "tui"), failed, other]),
            "\
Tests that only read the phone, and where it says \"life cycle\" also flash, unlock and relock it, of version 0.1.0, commit 23a637d.

| Phone | Type | Product code | Firmware | macOS | Linux | Windows |
| --- | --- | --- | --- | --- | --- | --- |
| Lumia 730 Dual SIM | RM-1040 | 059W5Q2 | 02040.1 | cli passed, tui passed, macos-app not run | cli not run, tui not run, gtk FAILED | not run |
| unknown | unknown | unknown | unknown | not run | not run | cli not run, tui not run, win32 FAILED |

Failed:

- Lumia 730 Dual SIM (RM-1040), Linux, gtk: failed at the step \"switch to Flash mode\"
- Unknown phone (type unknown), Windows, win32: failed, the step is not known

Run on:

- Linux (27.3, aarch64)
- Windows (27.3, aarch64)
- macOS (27.3, aarch64)
"
        );
    }

    #[test]
    fn two_phones_of_one_type_have_two_rows() {
        let on_port = |port: &str, outcome: &str| {
            let mut result = result("linux", "cli");
            result["phone"]["port"] = json!(port);
            result["result"] = json!(outcome);
            result
        };
        let table = table_of(&[on_port("1.2", "passed"), on_port("1.3", "failed")]);
        for part in [
            "| RM-1040, port 1.2 | 059W5Q2 | 02040.1 | not run | cli passed, ",
            "| RM-1040, port 1.3 | 059W5Q2 | 02040.1 | not run | cli FAILED, ",
            "- Lumia 730 Dual SIM (RM-1040, port 1.3), Linux, cli: failed",
        ] {
            assert!(table.contains(part), "no {part}\n{table}");
        }
    }

    #[test]
    fn a_life_cycle_stands_next_to_the_tours() {
        let mut cycle = result("macos", "cli");
        cycle["test"] = json!("life-cycle");
        cycle["person_acted"] = json!(true);
        let mut skipping = result("windows", "cli");
        skipping["test"] = json!("life-cycle");
        skipping["result"] = json!("failed");
        skipping["failed_step"] = json!("read the phone");
        skipping["skipped"] =
            json!([{ "name": "flash the stock image", "why": "older boot loader" }]);
        // The tour is a file from before there were life cycles.
        let table = table_of(&[result("macos", "cli"), cycle, skipping]);
        for part in [
            "| cli passed, tui not run, macos-app not run, cli life cycle passed (a person helped) |",
            "| not run | not run, cli life cycle FAILED (steps skipped: 1) |",
            "Windows, cli life cycle: failed at the step \"read the phone\"\n",
            "Skipped steps:\n\n- Lumia 730 Dual SIM (RM-1040), Windows, cli life cycle: \
             \"flash the stock image\", older boot loader\n",
        ] {
            assert!(table.contains(part), "no {part}\n{table}");
        }
    }

    #[test]
    fn the_head_does_not_hide_other_sources() {
        let mut changed = result("macos", "tui");
        changed["tool"]["modified"] = json!(true);
        assert!(table_of(&[changed.clone()]).contains(
            " relock it, of version 0.1.0, commit 23a637d \
             with changes that are not in the commit.\n"
        ));
        assert!(table_of(&[changed, result("macos", "cli")]).contains(
            " relock it, of more than one state of the source, \
             so no single one had all of them:\n\n\
             - version 0.1.0, commit 23a637d\n\
             - version 0.1.0, commit 23a637d with changes that are not in the commit\n\n| Phone"
        ));
    }

    #[test]
    fn the_later_result_wins() {
        let mut later = result("macos", "cli");
        later["finished"] = json!("2026-12-30T08:00:00Z");
        later["result"] = json!("failed");
        for results in [
            [result("macos", "cli"), later.clone()],
            [later, result("macos", "cli")],
        ] {
            let table = table_of(&results);
            assert!(table.contains("| cli FAILED, "), "{table}");
            assert!(!table.contains("cli passed"), "{table}");
        }
    }

    #[test]
    fn a_file_that_is_not_known_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let more = folder.path().join("more");
        write(folder.path(), "phone-test-a.json", &json!({ "schema": 2 }));
        write(folder.path(), "phone-test-b.json", &json!({ "schema": 1 }));
        write(folder.path(), "other.json", &json!({}));
        write(&more, "phone-test-c.json", &result("linux", "cli"));
        let table = markdown(&[folder.path().to_owned(), more]).unwrap();
        assert!(table.contains("| cli passed, "), "{table}");
        assert!(
            table.contains("- phone-test-a.json: unknown schema 2\n- phone-test-b.json: missing"),
            "{table}"
        );
        assert!(!table.contains("other.json"), "{table}");
    }

    #[test]
    fn no_file_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        assert!(markdown(&[folder.path().to_owned()]).is_err());
        assert!(markdown(&[folder.path().join("missing")]).is_err());
    }
}
