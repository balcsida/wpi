//! Compares this crate with the original C# code.
//!
//! The reference records come from `rust/tools/oracle/usb/wpi-repo.ps1`,
//! which lets the original write, read and change settings files in a
//! sandbox folder, import emergency files and flashing profiles, and talk to
//! a stand-in for the shared profile service. See `wpi-test-oracle` for
//! where the records are; without `WPI_ORACLE_DIR` the tests skip themselves.
//!
//! Where this crate does something else than the original on purpose, the
//! record is named in a list here with the reason. A name in such a list
//! that is not needed any more fails the test.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;

use wpi_patch::PatchEngine;
use wpi_repo::settings::MemorySettings;
use wpi_repo::shared::{
    self, FlashReport, HttpExchange, HttpRequest, HttpResponse, Origin, SharedProfiles,
};
use wpi_repo::{
    Change, Config, EmergencyFileEntry, Error, FfuEntry, FlashProfile, FlashSettings,
    ProfileSource, Repository, SecWimEntry, emergency, profiles,
};
use wpi_test_oracle::{Oracle, Value, flag, json, list, local_path, number, sha256, text};

const SUITE: &str = "usb/wpi-repo";

/// Every kind of record that the suite writes, and the test that reads it.
const KINDS: &[&str] = &[
    "profile-encode",
    "profile-decode",
    "profile-keys",
    "profile-match",
    "profile-builtin",
    "profile-import-describe",
    "write-config",
    "read-config",
    "real-config",
    "scenario",
    "emergency-product-type",
    "emergency-describe",
    "shared-client",
    "shared-find-queries",
    "shared-find-answers",
    "shared-report",
    "shared-origin",
    "shared-not-recorded",
];

fn records(oracle: &Oracle, kind: &str) -> Vec<Value> {
    assert!(KINDS.contains(&kind), "{kind} is not in the list of kinds");
    let found: Vec<Value> = oracle
        .suite(SUITE)
        .into_iter()
        .filter(|record| record["kind"] == kind)
        .collect();
    assert!(!found.is_empty(), "there is no record of the kind {kind}");
    found
}

fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd number of hex digits");
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// A list of names of records, with a check that every name was needed.
struct Exceptions {
    what: &'static str,
    names: &'static [&'static str],
    used: BTreeSet<&'static str>,
}

impl Exceptions {
    fn new(what: &'static str, names: &'static [&'static str]) -> Self {
        Self {
            what,
            names,
            used: BTreeSet::new(),
        }
    }

    /// Whether `name` is in the list. Marks it as needed.
    fn take(&mut self, name: &str) -> bool {
        match self.names.iter().find(|listed| **listed == name) {
            Some(listed) => {
                self.used.insert(listed);
                true
            }
            None => false,
        }
    }

    fn finish(self) {
        let stale: Vec<&str> = self
            .names
            .iter()
            .filter(|name| !self.used.contains(*name))
            .copied()
            .collect();
        assert!(
            stale.is_empty(),
            "these names are in the list \"{}\" without need: {stale:?}",
            self.what
        );
    }
}

fn opt(value: &Value) -> Option<&str> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text),
        other => panic!("{other} is not a text"),
    }
}

fn owned(value: &Value) -> Option<String> {
    opt(value).map(str::to_owned)
}

fn settings_of(fill: &Value, header: &Value, gap: &Value, asynchronous: &Value) -> FlashSettings {
    FlashSettings {
        fill_size: u32::try_from(fill.as_u64().unwrap()).unwrap(),
        header_size: u32::try_from(header.as_u64().unwrap()).unwrap(),
        assume_image_header_falls_in_gap: gap.as_bool().unwrap(),
        allocate_async_buffers_on_phone: asynchronous.as_bool().unwrap(),
    }
}

/// A profile the way the suite describes one.
fn describe_profile(profile: &FlashProfile) -> Value {
    let (confirmed, installs) = match profile.source {
        ProfileSource::Shared {
            confirmed,
            installs,
        } => (confirmed, installs),
        _ => (false, 0),
    };
    json!({
        "Type": profile.phone_type,
        "PlatformID": profile.platform_id,
        "ProductCode": profile.product_code,
        "PhoneFirmware": profile.phone_firmware,
        "FfuFirmware": profile.ffu_firmware,
        "FillSize": profile.settings.fill_size,
        "HeaderSize": profile.settings.header_size,
        "Gap": profile.settings.assume_image_header_falls_in_gap,
        "Async": profile.settings.allocate_async_buffers_on_phone,
        "IsBuiltIn": profile.source == ProfileSource::BuiltIn,
        "IsShared": matches!(profile.source, ProfileSource::Shared { .. }),
        "IsConfirmed": confirmed,
        "SharedInstalls": installs,
    })
}

fn describe_profile_opt(profile: Option<&FlashProfile>) -> Value {
    profile.map_or(Value::Null, describe_profile)
}

fn profile_from(described: &Value) -> FlashProfile {
    let source = if flag(described, "IsShared") {
        ProfileSource::Shared {
            confirmed: flag(described, "IsConfirmed"),
            installs: i32::try_from(described["SharedInstalls"].as_i64().unwrap()).unwrap(),
        }
    } else if flag(described, "IsBuiltIn") {
        ProfileSource::BuiltIn
    } else {
        ProfileSource::Saved
    };
    FlashProfile {
        phone_type: owned(&described["Type"]),
        platform_id: owned(&described["PlatformID"]),
        product_code: owned(&described["ProductCode"]),
        phone_firmware: owned(&described["PhoneFirmware"]),
        ffu_firmware: owned(&described["FfuFirmware"]),
        settings: settings_of(
            &described["FillSize"],
            &described["HeaderSize"],
            &described["Gap"],
            &described["Async"],
        ),
        source,
    }
}

/// Settings the way the suite describes them.
fn describe_config(config: &Config) -> Value {
    json!({
        "FlashProfiles": config.flash_profiles.iter().map(describe_profile).collect::<Vec<_>>(),
        "FFURepository": config.ffu_repository.iter().map(|entry| json!({
            "PlatformID": entry.platform_id,
            "FirmwareVersion": entry.firmware_version,
            "OSVersion": entry.os_version,
            "Path": entry.path,
        })).collect::<Vec<_>>(),
        "SecWimRepository": config.sec_wim_repository.iter().map(|entry| json!({
            "FirmwareVersion": entry.firmware_version,
            "Path": entry.path,
        })).collect::<Vec<_>>(),
        "EmergencyRepository": config.emergency_repository.iter().map(|entry| json!({
            "Type": entry.phone_type,
            "RKH": entry.root_key_hash.as_deref().map(hex_upper),
            "ProgrammerPath": entry.programmer_path,
            "PayloadPath": entry.payload_path,
        })).collect::<Vec<_>>(),
    })
}

fn config_from(described: &Value) -> Config {
    Config {
        flash_profiles: list(described, "FlashProfiles")
            .iter()
            .map(profile_from)
            .collect(),
        ffu_repository: list(described, "FFURepository")
            .iter()
            .map(|entry| FfuEntry {
                platform_id: owned(&entry["PlatformID"]),
                firmware_version: owned(&entry["FirmwareVersion"]),
                os_version: owned(&entry["OSVersion"]),
                path: owned(&entry["Path"]),
            })
            .collect(),
        sec_wim_repository: list(described, "SecWimRepository")
            .iter()
            .map(|entry| SecWimEntry {
                firmware_version: owned(&entry["FirmwareVersion"]),
                path: owned(&entry["Path"]),
            })
            .collect(),
        emergency_repository: list(described, "EmergencyRepository")
            .iter()
            .map(|entry| EmergencyFileEntry {
                phone_type: owned(&entry["Type"]),
                root_key_hash: opt(&entry["RKH"]).map(unhex),
                programmer_path: owned(&entry["ProgrammerPath"]),
                payload_path: owned(&entry["PayloadPath"]),
            })
            .collect(),
    }
}

/// The described settings without the items that are `null`. Returns
/// whether there were any.
fn without_null_items(described: &Value) -> (Value, bool) {
    let mut result = described.clone();
    let mut dropped = false;
    for lists in result.as_object_mut().unwrap().values_mut() {
        let items = lists.as_array_mut().unwrap();
        let before = items.len();
        items.retain(|item| !item.is_null());
        dropped |= items.len() != before;
    }
    (result, dropped)
}

#[test]
fn every_kind_of_record_is_read_by_a_test() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    for record in oracle.suite(SUITE) {
        let kind = text(&record, "kind").expect("a record without a kind");
        assert!(
            KINDS.contains(&kind),
            "no test reads records of the kind {kind}"
        );
    }
}

#[test]
fn profile_texts_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    let mut encoded = 0;
    for record in records(&oracle, "profile-encode") {
        for case in list(&record, "cases") {
            let settings =
                settings_of(&case["fill"], &case["header"], &case["gap"], &case["async"]);
            let expected = text(case, "text").unwrap();
            assert_eq!(settings.to_text(), expected, "{case}");
            assert_eq!(
                FlashSettings::from_text(expected).unwrap(),
                settings,
                "{case}"
            );

            // Validity was recorded for a profile whose texts are all there.
            let profile = FlashProfile {
                platform_id: Some("P".to_owned()),
                phone_firmware: Some("1".to_owned()),
                ffu_firmware: Some("2".to_owned()),
                settings,
                ..FlashProfile::default()
            };
            assert_eq!(profile.is_valid(), flag(case, "valid"), "{case}");
            assert_eq!(settings.is_valid(), flag(case, "valid"), "{case}");
            encoded += 1;
        }
    }

    // The records were made on .NET 11, which refuses Base64 text whose last
    // group has bits that do not make a whole byte. The app runs on .NET 8,
    // which drops those bits, and so does this crate.
    let mut dropped_bits = Exceptions::new(
        "Base64 with spare bits, taken by .NET 8",
        &["AQAABAAAAAYAAx==", "AQAABAAAAAYAA/=="],
    );
    let (mut decoded, mut refused) = (0, 0);
    for record in records(&oracle, "profile-decode") {
        for case in list(&record, "cases") {
            let input = text(case, "text").unwrap();
            let result = FlashSettings::from_text(input);
            if flag(case, "ok") {
                let settings = result.unwrap_or_else(|error| panic!("{input:?}: {error}"));
                let expected =
                    settings_of(&case["fill"], &case["header"], &case["gap"], &case["async"]);
                assert_eq!(settings, expected, "{input:?}");
                assert_eq!(
                    settings.to_text(),
                    text(case, "encoded_again").unwrap(),
                    "{input:?}"
                );
                decoded += 1;
            } else if dropped_bits.take(input) {
                assert_eq!(result.unwrap().to_text(), "AQAABAAAAAYAAw==");
            } else {
                // The original has two messages, and this crate two errors.
                let message = text(
                    case["error"]["chain"].as_array().unwrap().last().unwrap(),
                    "message",
                )
                .unwrap();
                let error = result.expect_err(input);
                if message == "Unknown flashing profile format" {
                    assert!(matches!(error, Error::ProfileFormat), "{input:?}: {error}");
                } else {
                    assert!(matches!(error, Error::ProfileBase64), "{input:?}: {error}");
                }
                refused += 1;
            }
        }
    }
    dropped_bits.finish();

    let mut keys = 0;
    for record in records(&oracle, "profile-keys") {
        for case in list(&record, "cases") {
            let value = owned(&case["text"]);
            let good = || Some("x".to_owned());
            let profile = |platform: Option<String>, phone: Option<String>, ffu: Option<String>| {
                FlashProfile {
                    phone_type: value.clone(),
                    platform_id: platform,
                    product_code: value.clone(),
                    phone_firmware: phone,
                    ffu_firmware: ffu,
                    settings: FlashSettings {
                        fill_size: 0x40000,
                        header_size: 0x60000,
                        ..FlashSettings::default()
                    },
                    source: ProfileSource::Saved,
                }
            };
            let valid = &case["valid"];
            assert_eq!(
                profile(value.clone(), good(), good()).is_valid(),
                flag(valid, "PlatformID"),
                "{case}"
            );
            assert_eq!(
                profile(good(), value.clone(), good()).is_valid(),
                flag(valid, "PhoneFirmware"),
                "{case}"
            );
            assert_eq!(
                profile(good(), good(), value.clone()).is_valid(),
                flag(valid, "FfuFirmware"),
                "{case}"
            );
            // Type and product code can be anything.
            assert!(flag(valid, "Type") && flag(valid, "ProductCode"), "{case}");
            assert!(profile(good(), good(), good()).is_valid(), "{case}");
            keys += 1;
        }
    }
    eprintln!(
        "profile texts: {encoded} encoded, {decoded} decoded, {refused} refused, {keys} key texts"
    );
}

#[test]
fn profile_matching_matches_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    // The original compares with the rules of the language of the user, here
    // Hungarian. This crate compares characters, the same way everywhere.
    let mut collation = Exceptions::new(
        "equal for the collation of the user, not equal character by character",
        &[
            "composed-decomposed",
            "soft-hyphen",
            "zero-width-joiner",
            "embedded-nul",
            "digraph-ccs",
            "ligature-fi",
        ],
    );
    let (mut same, mut different) = (0, 0);
    for record in records(&oracle, "profile-match") {
        for case in list(&record, "cases") {
            let name = text(case, "name").unwrap();
            let stored = owned(&case["stored"]);
            let asked = opt(&case["asked"]);
            let other = Some("same".to_owned());
            let profile =
                |platform: &Option<String>, phone: &Option<String>, ffu: &Option<String>| {
                    FlashProfile {
                        platform_id: platform.clone(),
                        phone_firmware: phone.clone(),
                        ffu_firmware: ffu.clone(),
                        ..FlashProfile::default()
                    }
                };
            let platform =
                profile(&stored, &other, &other).matches(asked, Some("same"), Some("same"));
            let phone = profile(&other, &stored, &other).matches(Some("same"), asked, Some("same"));
            let ffu = profile(&other, &other, &stored).matches(Some("same"), Some("same"), asked);
            let got = [platform, phone, ffu];
            let expected = [
                flag(case, "platform"),
                flag(case, "phone"),
                flag(case, "ffu"),
            ];
            if collation.take(name) {
                assert_eq!(expected, [true; 3], "{name}");
                assert_eq!(got, [false; 3], "{name}");
                different += 1;
            } else {
                assert_eq!(got, expected, "{name}");
                same += 1;
            }

            // The FFU images for a phone are found by the start of the
            // platform ID, compared by character without regard to case.
            if let (Some(stored), Some(asked), Some(expected)) =
                (stored.as_deref(), asked, case["starts_with"].as_bool())
            {
                let config = Config {
                    ffu_repository: vec![FfuEntry {
                        platform_id: Some(stored.to_owned()),
                        path: Some("x".to_owned()),
                        ..FfuEntry::default()
                    }],
                    ..Config::default()
                };
                let found = !config.profile_ffus_where(asked, &|_| true).is_empty();
                assert_eq!(found, expected, "{name}: starts with");
            }
        }
    }
    collation.finish();
    eprintln!("profile matching: {same} cases as the original, {different} known differences");
}

/// The built-in list of the build of the original that made the records,
/// when it is not the list that this crate embeds. The newer list may only
/// add profiles to it.
fn older_built_in(oracle: &Oracle) -> Option<Vec<FlashProfile>> {
    let record = records(oracle, "profile-builtin").remove(0);
    let older: Vec<FlashProfile> = profiles::read_list(&unhex(text(&record, "resource").unwrap()))
        .unwrap()
        .into_iter()
        .filter(FlashProfile::is_valid)
        .map(|profile| FlashProfile {
            source: ProfileSource::BuiltIn,
            ..profile
        })
        .collect();
    let embedded = profiles::built_in();
    if older.as_slice() == embedded {
        return None;
    }
    for profile in &older {
        assert!(
            embedded.contains(profile),
            "the original has a built-in profile that this crate does not: {profile:?}"
        );
    }
    Some(older)
}

#[test]
fn built_in_profiles_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    for record in records(&oracle, "profile-builtin") {
        // The list that this crate was built with is the one of the record.
        let resource = unhex(text(&record, "resource").unwrap());
        let from_resource: Vec<Value> = profiles::read_list(&resource)
            .unwrap()
            .iter()
            .filter(|profile| profile.is_valid())
            .map(|profile| {
                describe_profile(&FlashProfile {
                    source: ProfileSource::BuiltIn,
                    ..profile.clone()
                })
            })
            .collect();
        let expected = list(&record, "profiles");
        assert_eq!(from_resource, expected);
        let older = older_built_in(&oracle);
        if let Some(older) = &older {
            // The build of the original was made before profiles were added
            // to the list. Its list is read above; the lookups are made in it.
            eprintln!(
                "the original was built with {} built-in profiles, this crate with {}",
                older.len(),
                profiles::built_in().len()
            );
        }

        let lookups = list(&record, "lookups");
        for lookup in lookups {
            let (platform, phone, ffu) = (
                opt(&lookup["platform"]),
                opt(&lookup["phone"]),
                opt(&lookup["ffu"]),
            );
            let found = match &older {
                Some(older) => older
                    .iter()
                    .find(|profile| profile.matches(platform, phone, ffu)),
                None => profiles::find_built_in(platform, phone, ffu),
            };
            assert_eq!(describe_profile_opt(found), lookup["found"], "{lookup}");
        }

        let texts = list(&record, "count_texts");
        for expected in texts {
            let expected = expected.as_str().unwrap();
            let count: usize = expected.split(' ').next().unwrap().parse().unwrap();
            assert_eq!(profiles::count_text(count), expected);
        }
        eprintln!(
            "built-in profiles: {} profiles, {} lookups",
            expected.len(),
            lookups.len()
        );
    }
}

#[test]
fn import_texts_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let mut count = 0;
    for record in records(&oracle, "profile-import-describe") {
        for case in list(&record, "cases") {
            let result = profiles::ImportResult {
                added: number(case, "added") as usize,
                already_known: number(case, "already_known") as usize,
                not_valid: number(case, "not_valid") as usize,
            };
            assert_eq!(result.to_string(), text(case, "text").unwrap());
            count += 1;
        }
    }
    eprintln!("import texts: {count}");
}

#[test]
fn written_settings_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let (mut written, mut refused) = (0, 0);
    for record in records(&oracle, "write-config") {
        let name = text(&record, "name").unwrap();
        let config = config_from(&record["config"]);
        // The description is enough to build the settings again.
        assert_eq!(describe_config(&config), record["config"], "{name}");

        let result = config.to_xml();
        if !flag(&record, "written") {
            // The original fails on a character that XML cannot carry, and
            // leaves an empty file behind. Here nothing is written.
            assert_eq!(text(&record, "file_left_behind"), Some(""), "{name}");
            assert!(
                matches!(result, Err(Error::UnwritableCharacter { .. })),
                "{name}: {result:?}"
            );
            refused += 1;
            continue;
        }
        let expected = unhex(text(&record, "file").unwrap());
        assert_eq!(
            result.unwrap().into_bytes(),
            expected,
            "{name}: the file is not the one the original writes"
        );

        // What the original reads back from its file is not always what it
        // wrote. This crate reads the same.
        let read_back = &record["read_back"];
        assert!(flag(read_back, "ok"), "{name}");
        let again = Config::from_bytes(&expected).unwrap();
        assert_eq!(
            describe_config(&again),
            read_back["value"],
            "{name}: read back"
        );
        written += 1;
    }
    eprintln!("written settings: {written} files byte for byte, {refused} refused");
}

#[test]
fn read_settings_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };

    // An item with xsi:nil is `null` in the list of the original, which fails
    // on it later. Here it is left out.
    let mut nil_items = Exceptions::new(
        "items that are null are left out",
        &[
            "nil-entry",
            "nil-entry-null-attribute",
            "nil-entry-older-namespaces",
            "nil-entry-other-prefix",
            "nil-entry-with-content",
            "nil-profile",
            "written-with-nulls",
        ],
    );
    // Files that the original reads and this crate refuses.
    let mut refused_here = Exceptions::new(
        "read by the original, refused here",
        &[
            // The original reads the file as UTF-8 and then once more in the
            // encoding that the declaration names, which garbles every
            // character outside of ASCII. Only a declared UTF-8 is read here.
            "encoding-declared-ascii",
            "encoding-declared-ascii-non-ascii",
            "encoding-declared-latin1",
            "encoding-declared-latin1-non-ascii",
            // The original has no settings at all after this file (null), and
            // fails at the first use.
            "root-nil",
        ],
    );

    let (mut same, mut errors) = (0, 0);
    let mut problems = Vec::new();
    for record in records(&oracle, "read-config") {
        let name = text(&record, "name").unwrap();
        let result = match opt(&record["file"]) {
            Some(file) => Config::from_bytes(&unhex(file)),
            None => {
                Config::load(std::env::temp_dir().join("wpi-repo-there-is-no-such-file.config"))
            }
        };
        let expected = &record["result"];
        if !flag(expected, "ok") {
            match result {
                Err(_) => errors += 1,
                Ok(_) => problems.push(format!("{name}: the original refuses this file")),
            }
            continue;
        }
        if refused_here.take(name) {
            if result.is_ok() {
                problems.push(format!("{name}: expected to be refused here"));
            }
            continue;
        }
        let config = match result {
            Ok(config) => config,
            Err(error) => {
                problems.push(format!("{name}: {error}"));
                continue;
            }
        };
        if expected["value"].is_null() {
            problems.push(format!("{name}: the original reads no settings at all"));
            continue;
        }
        let (value, had_null_items) = without_null_items(&expected["value"]);
        if had_null_items != nil_items.take(name) {
            problems.push(format!("{name}: items that are null: {had_null_items}"));
        }
        let described = describe_config(&config);
        if described != value {
            problems.push(format!(
                "{name}:\n   here     {described}\n   original {value}"
            ));
        }
        same += 1;
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    nil_items.finish();
    refused_here.finish();
    eprintln!("read settings: {same} files read the same, {errors} refused by both");
}

#[test]
fn the_settings_of_this_pc_are_read() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    for record in records(&oracle, "real-config") {
        let path = local_path(text(&record, "path").unwrap());
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("skipped: there is no {}", path.display());
            continue;
        };
        let config = Config::from_bytes(&bytes).unwrap();
        let again = config.to_xml().unwrap();
        assert_eq!(Config::from_xml(&again).unwrap(), config);

        if sha256(&bytes) != text(&record, "sha256").unwrap() {
            eprintln!(
                "the settings file changed since the record was made: only read, not compared"
            );
            continue;
        }
        let expected = &record["result"]["value"];
        let counts = [
            config.flash_profiles.len(),
            config.ffu_repository.len(),
            config.sec_wim_repository.len(),
            config.emergency_repository.len(),
        ];
        let expected_counts = [
            number(expected, "flash_profiles") as usize,
            number(expected, "ffu_entries") as usize,
            number(expected, "sec_wim_entries") as usize,
            number(expected, "emergency_entries") as usize,
        ];
        assert_eq!(counts, expected_counts);
        assert_eq!(again.len() as u64, number(expected, "written_length"));
        assert_eq!(
            sha256(again.as_bytes()),
            text(expected, "written_sha256").unwrap()
        );
        eprintln!(
            "settings of this PC: {} profiles, {} FFU images, {} secure WIM files, {} emergency entries; written again byte for byte as the original does",
            counts[0], counts[1], counts[2], counts[3]
        );
    }
}

// ---------------------------------------------------------------------------
// Scenarios: runs of operations on one settings file
// ---------------------------------------------------------------------------

/// Scenarios whose paths name files of this PC, in the folders that the
/// suite used. They only run on Windows, where those paths are paths.
const SCENARIOS_WITH_FILES: &[&str] = &[
    "lookups",
    "real-files",
    "emergency-import",
    "emergency-import-repository",
    "emergency-files",
];

fn hex_or_null(value: &Value) -> Option<Vec<u8>> {
    opt(value).map(unhex)
}

fn paths_of<'a>(entries: impl IntoIterator<Item = &'a FfuEntry>) -> Value {
    entries
        .into_iter()
        .map(|entry| json!(entry.path))
        .collect::<Vec<_>>()
        .into()
}

fn lines(log: &[Value]) -> Vec<String> {
    log.iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

/// The lines of a log of an import of emergency files that this crate gives
/// as messages too. The original also logs its exceptions, which are errors
/// here.
fn import_messages(log: &[String]) -> Vec<String> {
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

/// One scenario, replayed on a settings file of its own.
struct Replay<'a> {
    name: &'a str,
    repository: Repository,
    folder: &'a Path,
    patches: &'a PatchEngine,
    problems: Vec<String>,
    /// The built-in list of the original, when it is older than this one.
    older_built_in: Option<&'a [FlashProfile]>,
    /// Lookups that come out otherwise only because of the newer list.
    newer_list: usize,
}

impl Replay<'_> {
    /// [`Config::profile`] with the built-in list of the original.
    fn older_profile(
        &self,
        older: &[FlashProfile],
        platform: Option<&str>,
        phone: Option<&str>,
        ffu: Option<&str>,
    ) -> Option<FlashProfile> {
        let config = self.repository.config();
        config
            .find_saved_profile(platform, phone, ffu)
            .or_else(|| {
                older
                    .iter()
                    .find(|profile| profile.matches(platform, phone, ffu))
            })
            .cloned()
    }

    /// Compares a lookup that consults the built-in list. When it differs
    /// and the original was built with an older list, the lookup is made
    /// again with that list, which must give what the original gave.
    fn check_lookup(
        &mut self,
        index: usize,
        op: &str,
        here: Value,
        original: &Value,
        with_older: impl FnOnce(&Self, &[FlashProfile]) -> Value,
    ) {
        if here != *original
            && let Some(older) = self.older_built_in
            && with_older(self, older) == *original
        {
            self.newer_list += 1;
            return;
        }
        self.check(index, op, "result", here, original.clone());
    }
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

    /// Compares what an operation on the repository did with what the
    /// original logged and whether it threw.
    fn check_change(&mut self, index: usize, step: &Value, change: Result<Change, Error>) {
        let op = text(step, "op").unwrap();
        let log = lines(list(step, "log"));
        match change {
            Ok(change) => {
                self.check(index, op, "ok", true, flag(step, "ok"));
                self.check(index, op, "log", change.messages(), log);
            }
            // The original logs the exception and goes on, or throws.
            Err(error) => {
                let logged_error = log.first().is_some_and(|line| line.starts_with("Error"));
                if flag(step, "ok") && !logged_error {
                    self.problem(
                        index,
                        op,
                        format!("refused here ({error}), done by the original: {log:?}"),
                    );
                }
            }
        }
    }

    fn run_step(&mut self, index: usize, step: &Value) {
        let op = text(step, "op").unwrap();
        let args = &step["args"];
        let arg = |name: &str| opt(&args[name]);
        let value = &step["value"];
        let path = self.repository.path().to_owned();
        let _ = std::fs::remove_file(&path);

        match op {
            "add_ffu" => {
                let change = self.repository.add_ffu(arg("path").unwrap());
                self.check_change(index, step, change);
            }
            "add_ffu_entry" => {
                let change = self.repository.add_ffu_entry(
                    arg("path").unwrap(),
                    arg("platform"),
                    arg("firmware"),
                    arg("os"),
                );
                self.check_change(index, step, change);
            }
            "remove_ffu" => {
                let change = self.repository.remove_ffu(arg("path").unwrap());
                self.check_change(index, step, change);
            }
            "add_sec_wim" => {
                let change = self
                    .repository
                    .add_sec_wim(arg("path").unwrap(), arg("firmware"));
                self.check_change(index, step, change);
            }
            "remove_sec_wim" => {
                let change = self.repository.remove_sec_wim(arg("path").unwrap());
                self.check_change(index, step, change);
            }
            "add_emergency" => {
                let change = self.repository.add_emergency(
                    arg("type"),
                    arg("programmer").unwrap(),
                    arg("payload"),
                );
                // The original logs that it adds the files before it reads
                // the programmer, and then throws.
                match change {
                    Err(_) if !flag(step, "ok") => {}
                    Err(error) => self.problem(index, op, format!("refused here: {error}")),
                    Ok(change) => self.check_change(index, step, Ok(change)),
                }
            }
            "remove_emergency" => {
                let change = self.repository.remove_emergency(arg("programmer").unwrap());
                self.check_change(index, step, change);
            }
            "set_profile" => {
                let settings =
                    settings_of(&args["fill"], &args["header"], &args["gap"], &args["async"]);
                let result = self.repository.set_profile(
                    arg("type"),
                    arg("platform"),
                    arg("product_code"),
                    arg("phone"),
                    arg("ffu"),
                    settings,
                );
                self.check(index, op, "ok", result.is_ok(), flag(step, "ok"));
            }
            "get_profile" => {
                let found =
                    self.repository
                        .config()
                        .profile(arg("platform"), arg("phone"), arg("ffu"));
                let found = describe_profile_opt(found);
                let (platform, phone, ffu) = (arg("platform"), arg("phone"), arg("ffu"));
                self.check_lookup(index, op, found, value, |replay, older| {
                    describe_profile_opt(replay.older_profile(older, platform, phone, ffu).as_ref())
                });
            }
            "find_saved_profile" => {
                let found = self.repository.config().find_saved_profile(
                    arg("platform"),
                    arg("phone"),
                    arg("ffu"),
                );
                let found = describe_profile_opt(found);
                self.check(index, op, "profile", found, value.clone());
            }
            "programmer_path" => {
                let hash = hex_or_null(&args["rkh"]);
                let found = self
                    .repository
                    .config()
                    .programmer_path(hash.as_deref(), arg("type"))
                    .map(str::to_owned);
                self.check(index, op, "path", found, owned(value));
            }
            "profile_ffus" => {
                let found = paths_of(
                    self.repository
                        .config()
                        .profile_ffus(arg("platform").unwrap()),
                );
                self.check(index, op, "paths", found, value.clone());
            }
            "select_profile_ffu" => {
                let found = self
                    .repository
                    .config()
                    .select_profile_ffu(arg("platform").unwrap(), arg("phone"))
                    .and_then(|entry| entry.path.clone());
                let (platform, phone) = (arg("platform").unwrap(), arg("phone"));
                self.check_lookup(index, op, json!(found), value, |replay, older| {
                    // Config::select_profile_ffu, with the older list.
                    let candidates = replay.repository.config().profile_ffus(platform);
                    let chosen = candidates
                        .iter()
                        .find(|entry| {
                            replay
                                .older_profile(
                                    older,
                                    Some(platform),
                                    phone,
                                    entry.firmware_version.as_deref(),
                                )
                                .is_some()
                        })
                        .or(candidates.first());
                    json!(chosen.and_then(|entry| entry.path.clone()))
                });
            }
            "donor_ffus" => {
                let name = arg("patch").unwrap();
                let patches = self.patches;
                let definition = patches
                    .definitions()
                    .iter()
                    .find(|definition| definition.name == name)
                    .unwrap_or_else(|| panic!("there is no patch {name}"));
                let targets: Vec<Value> = definition
                    .target_versions
                    .iter()
                    .map(|version| json!(version.description))
                    .collect();
                self.check(
                    index,
                    op,
                    "target versions",
                    Value::from(targets),
                    args["targets"].clone(),
                );
                let found = paths_of(
                    self.repository
                        .config()
                        .donor_ffus(|version| definition.supports_version(version)),
                );
                self.check(index, op, "paths", found, value.clone());
            }
            "sec_wim_path" => {
                let found = self
                    .repository
                    .config()
                    .sec_wim_path(arg("firmware"))
                    .map(str::to_owned);
                self.check(index, op, "path", found, owned(value));
            }
            "exists" => {
                let config = self.repository.config();
                let found = json!({
                    "ffu": config.ffu_repository.iter().map(FfuEntry::exists).collect::<Vec<_>>(),
                    "sec_wim": config.sec_wim_repository.iter().map(SecWimEntry::exists).collect::<Vec<_>>(),
                    "programmer": config.emergency_repository.iter().map(EmergencyFileEntry::programmer_exists).collect::<Vec<_>>(),
                    "payload": config.emergency_repository.iter().map(EmergencyFileEntry::payload_exists).collect::<Vec<_>>(),
                });
                self.check(index, op, "files", found, value.clone());
            }
            "export_profiles" => {
                let file = self.folder.join(format!("export-{index}.xml"));
                let count = self.repository.export_profiles(&file).unwrap();
                let bytes = std::fs::read(&file).unwrap();
                self.check(index, op, "count", count as u64, number(value, "count"));
                self.check(
                    index,
                    op,
                    "file",
                    hex_upper(&bytes),
                    text(value, "file").unwrap().to_owned(),
                );
                let expected = vec![profiles::export_message(count, "<file>")];
                self.check(index, op, "log", expected, lines(list(step, "log")));
            }
            "import_profiles" => {
                let file = self.folder.join(format!("import-{index}.xml"));
                if let Some(bytes) = hex_or_null(&args["file"]) {
                    std::fs::write(&file, bytes).unwrap();
                }
                match self.repository.import_profiles(&file) {
                    Ok(result) => {
                        let found = json!({
                            "added": result.added,
                            "already_known": result.already_known,
                            "not_valid": result.not_valid,
                            "text": result.to_string(),
                        });
                        self.check(index, op, "result", found, value.clone());
                        let message = profiles::import_message(&result, "<file>");
                        let logged = lines(list(step, "log")).pop();
                        self.check(index, op, "log", Some(message), logged);
                    }
                    Err(error) if flag(step, "ok") => self.problem(
                        index,
                        op,
                        format!("refused here ({error}), read by the original: {value}"),
                    ),
                    Err(_) => {}
                }
            }
            "import_emergency" => match self.repository.import_emergency(arg("root").unwrap()) {
                Ok(import) => {
                    let found = json!({
                        "added_types": import.added_types,
                        "already_present": import.already_present,
                        "failed": import.failures.len(),
                        "legacy_folders": import.legacy_folders,
                        "total": import.total(),
                        "text": import.to_string(),
                    });
                    self.check(index, op, "result", found, value.clone());
                    let messages = import_messages(import.messages());
                    let logged = import_messages(&lines(list(step, "log")));
                    self.check(index, op, "log", messages, logged);
                }
                Err(error) if flag(step, "ok") => self.problem(
                    index,
                    op,
                    format!("refused here ({error}), done by the original: {value}"),
                ),
                Err(_) => {}
            },
            other => panic!("{}: there is no test for the operation {other}", self.name),
        }

        let written = path.is_file();
        self.check(index, op, "written", written, flag(step, "written"));
        let expected_file = unhex(text(step, "file").unwrap());
        if written && std::fs::read(&path).unwrap() != expected_file {
            self.problem(index, op, "the file written is not the one of the original");
        }
        match self.repository.config().to_xml() {
            Ok(xml) if xml.as_bytes() == expected_file => {}
            Ok(_) => self.problem(
                index,
                op,
                "the settings afterwards are not written as the original writes them",
            ),
            Err(error) => self.problem(
                index,
                op,
                format!("the settings afterwards cannot be written: {error}"),
            ),
        }
        let described = describe_config(self.repository.config());
        self.check(
            index,
            op,
            "settings afterwards",
            described,
            step["config"].clone(),
        );
    }
}

#[test]
fn scenarios_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let definitions = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/PatchDefinitions.xml"),
    )
    .unwrap();
    let patches = PatchEngine::from_xml(&definitions).unwrap();
    let older_built_in = older_built_in(&oracle);

    let mut problems = Vec::new();
    let mut counts = Vec::new();
    let mut newer_list = 0;
    for record in records(&oracle, "scenario") {
        let name = text(&record, "name").unwrap();
        let steps = list(&record, "steps");
        if SCENARIOS_WITH_FILES.contains(&name) && !cfg!(windows) {
            eprintln!("skipped: the scenario {name} names files by Windows paths");
            continue;
        }
        // The real images are not on every PC.
        if let Some(first) = steps.first().and_then(|step| opt(&step["args"]["path"]))
            && name == "real-files"
            && !Path::new(first).is_file()
        {
            eprintln!("skipped: the scenario {name} needs {first}");
            continue;
        }

        let folder = tempfile::tempdir().unwrap();
        let config_path = folder.path().join("WPInternals").join("WPInternals.config");
        if let Some(start) = opt(&record["start"]) {
            std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
            std::fs::write(&config_path, unhex(start)).unwrap();
        }
        let mut replay = Replay {
            name,
            repository: Repository::open(&config_path).unwrap(),
            folder: folder.path(),
            patches: &patches,
            problems: Vec::new(),
            older_built_in: older_built_in.as_deref(),
            newer_list: 0,
        };
        for (index, step) in steps.iter().enumerate() {
            replay.run_step(index, step);
        }
        counts.push(format!("{name} {}", steps.len()));
        problems.extend(replay.problems);
        newer_list += replay.newer_list;
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    eprintln!("scenarios (steps): {}", counts.join(", "));
    if newer_list > 0 {
        eprintln!(
            "lookups that differ only because the original was built with an older built-in list: {newer_list}"
        );
    }
}

// ---------------------------------------------------------------------------
// Importing emergency files
// ---------------------------------------------------------------------------

#[test]
fn product_types_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    // The original takes the digits of every script. A phone reports its
    // type in ASCII; here only ASCII digits make a type.
    let mut other_digits = Exceptions::new(
        "digits of other scripts",
        &["RM-\u{0661}\u{0662}\u{0663}", "RM-\u{FF11}\u{FF12}\u{FF13}"],
    );
    let mut count = 0;
    for record in records(&oracle, "emergency-product-type") {
        for case in list(&record, "cases") {
            // The original takes null for no name. Here a name is a text.
            let Some(name) = opt(&case["name"]) else {
                assert!(case["type"].is_null());
                continue;
            };
            let here = emergency::product_type(name);
            if other_digits.take(name) {
                assert_eq!(here, None, "{name:?}");
                assert!(!opt(&case["type"]).unwrap().is_ascii(), "{name:?}");
            } else {
                assert_eq!(here.as_deref(), opt(&case["type"]), "{name:?}");
            }
            count += 1;
        }
    }
    other_digits.finish();
    eprintln!("product types: {count} names");
}

#[test]
fn import_results_are_described_as_by_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    for record in records(&oracle, "emergency-describe") {
        for case in list(&record, "cases") {
            let counts = ["added", "already_present", "failed", "legacy"]
                .map(|name| usize::try_from(number(case, name)).unwrap());
            let [added, already_present, failed, legacy] = counts;
            assert_eq!(
                emergency::describe(added, already_present, failed, legacy),
                text(case, "text").unwrap()
            );
            assert_eq!(counts.iter().sum::<usize>() as u64, number(case, "total"));
        }
    }
}

// ---------------------------------------------------------------------------
// The client of the shared profile service
// ---------------------------------------------------------------------------

/// A stand-in for the network: gives a prepared answer and keeps the
/// requests.
#[derive(Default)]
struct Canned {
    answer: Option<HttpResponse>,
    failure: Option<String>,
    requests: RefCell<Vec<HttpRequest>>,
}

impl HttpExchange for Canned {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.requests.borrow_mut().push(request.clone());
        match (&self.failure, &self.answer) {
            (Some(failure), _) => Err(failure.clone()),
            (None, Some(answer)) => Ok(answer.clone()),
            (None, None) => panic!("no answer was prepared"),
        }
    }
}

/// The messages of the exceptions that the suite makes its handler throw.
fn failure_message(name: Option<&str>) -> Option<String> {
    name.map(|name| match name {
        "request" => "No such host is known.".to_owned(),
        "timeout" => "The request was canceled due to the configured HttpClient.Timeout of 10 seconds elapsing.".to_owned(),
        other => panic!("unknown failure {other}"),
    })
}

fn header_lines(request: &HttpRequest) -> Vec<String> {
    request
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect()
}

fn app_version(oracle: &Oracle) -> String {
    let record = &records(oracle, "shared-client")[0];
    text(record, "app_version").unwrap().to_owned()
}

/// The reference data, when the build of the original that made it has the
/// shared profile client. An older build only gives the User-Agent of its
/// downloads, which the client sends as well; that is checked here.
fn shared_oracle() -> Option<Oracle> {
    let oracle = Oracle::from_env()?;
    let missing: Vec<Value> = oracle
        .suite(SUITE)
        .into_iter()
        .filter(|record| record["kind"] == "shared-not-recorded")
        .collect();
    let Some(record) = missing.first() else {
        return Some(oracle);
    };
    if let Some(user_agent) = opt(&record["user_agent"]) {
        let client = SharedProfiles::new(Canned::default(), text(record, "app_version").unwrap());
        assert_eq!(client.user_agent(), user_agent);
    }
    eprintln!(
        "skipped: {} has no shared profile client",
        text(record, "assembly").unwrap()
    );
    None
}

fn agreed() -> MemorySettings {
    MemorySettings {
        share_flash_results: Some(true),
        ..MemorySettings::default()
    }
}

#[test]
fn the_shared_profile_client_is_set_up_as_the_original() {
    let Some(oracle) = shared_oracle() else {
        return;
    };
    for record in records(&oracle, "shared-client") {
        assert_eq!(shared::SERVICE_URL, text(&record, "service_url").unwrap());
        assert_eq!(
            format!("{}/", shared::SERVICE_URL),
            text(&record, "base_address").unwrap()
        );
        assert_eq!(
            shared::TIMEOUT.as_secs_f64(),
            record["timeout_seconds"].as_f64().unwrap()
        );
        assert_eq!(
            shared::SHARE_QUESTION,
            text(&record, "share_question").unwrap()
        );
        let client = SharedProfiles::new(Canned::default(), text(&record, "app_version").unwrap());
        assert_eq!(client.user_agent(), text(&record, "user_agent").unwrap());
    }
}

/// Compares one lookup with what the original asked and found. Returns what
/// differs.
fn check_find(
    name: &str,
    canned: &Canned,
    found: Result<Option<FlashProfile>, Error>,
    expected: &Value,
) -> Option<String> {
    let requests = canned.requests.borrow();
    if requests.len() as u64 != number(expected, "requests") {
        return Some(format!(
            "{name}: {} requests here, {} by the original",
            requests.len(),
            expected["requests"]
        ));
    }
    if let Some(request) = requests.first() {
        let sent = json!({
            "method": request.method, "url": request.url, "headers": header_lines(request),
            "has_content": request.body.is_some(),
        });
        let original = json!({
            "method": expected["method"], "url": expected["url"], "headers": expected["headers"],
            "has_content": expected["has_content"],
        });
        if sent != original {
            return Some(format!(
                "{name}: request\n   here     {sent}\n   original {original}"
            ));
        }
        assert_eq!(request.timeout, shared::TIMEOUT);
    }
    // The original never throws: a failure is logged, and there is no profile.
    let failed_there = !list(expected, "log").is_empty();
    match found {
        Ok(profile) => {
            let described = describe_profile_opt(profile.as_ref());
            (failed_there || described != expected["value"]).then(|| {
                format!(
                    "{name}:\n   here     {described}\n   original {} {:?}",
                    expected["value"],
                    list(expected, "log")
                )
            })
        }
        Err(error) => (!failed_there).then(|| {
            format!(
                "{name}: refused here ({error}), the original found {}",
                expected["value"]
            )
        }),
    }
}

#[test]
fn shared_lookups_ask_what_the_original_asks() {
    let Some(oracle) = shared_oracle() else {
        return;
    };
    let version = app_version(&oracle);
    let mut problems = Vec::new();
    let mut count = 0;
    for record in records(&oracle, "shared-find-queries") {
        let body = text(&record, "answer").unwrap().as_bytes().to_vec();
        for case in list(&record, "cases") {
            let canned = Canned {
                answer: Some(HttpResponse {
                    status: 200,
                    body: body.clone(),
                }),
                ..Canned::default()
            };
            let client = SharedProfiles::new(&canned, version.as_str());
            let found = client.find(
                &agreed(),
                opt(&case["type"]),
                opt(&case["platform"]),
                opt(&case["phone"]),
                opt(&case["ffu"]),
            );
            problems.extend(check_find(
                &case.to_string(),
                &canned,
                found,
                &case["result"],
            ));
            count += 1;
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    eprintln!("shared lookups: {count} queries");
}

#[test]
fn shared_answers_are_read_as_by_the_original() {
    let Some(oracle) = shared_oracle() else {
        return;
    };
    let version = app_version(&oracle);
    // The HTTP exchange gives the body as bytes, without the headers of the
    // answer. The original decodes the text in the character set that the
    // Content-Type names; the service always answers in UTF-8.
    let mut by_headers = Exceptions::new(
        "the original decodes the body by the character set in the headers",
        &["utf16-body-declared-utf16"],
    );
    let mut problems = Vec::new();
    let mut count = 0;
    for record in records(&oracle, "shared-find-answers") {
        for case in list(&record, "cases") {
            let name = text(case, "name").unwrap();
            let canned = Canned {
                answer: Some(HttpResponse {
                    status: u16::try_from(number(case, "status")).unwrap(),
                    body: hex_or_null(&case["body"]).unwrap_or_default(),
                }),
                failure: failure_message(opt(&case["failure"])),
                ..Canned::default()
            };
            let client = SharedProfiles::new(&canned, version.as_str());
            let found = client.find(
                &agreed(),
                opt(&record["type"]),
                opt(&record["platform"]),
                opt(&record["phone"]),
                opt(&record["ffu"]),
            );
            let difference = check_find(name, &canned, found, &case["result"]);
            if by_headers.take(name) {
                assert!(
                    difference.is_some(),
                    "{name} is read as the original reads it now"
                );
            } else {
                problems.extend(difference);
            }
            count += 1;
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    by_headers.finish();
    eprintln!("shared answers: {count} answers");
}

#[test]
fn shared_reports_send_what_the_original_sends() {
    let Some(oracle) = shared_oracle() else {
        return;
    };
    let version = app_version(&oracle);
    // How the settings were found is one of four words here. The suite also
    // sends words that the app never sends.
    let mut origins = Exceptions::new("origins that the app never sends", &["other", "null"]);
    let mut count = 0;
    for record in records(&oracle, "shared-report") {
        for case in list(&record, "cases") {
            let report = &case["report"];
            let origin = match opt(&report["origin"]) {
                Some("scan") => Origin::Scan,
                Some("saved") => Origin::Saved,
                Some("builtin") => Origin::BuiltIn,
                Some("shared") => Origin::Shared,
                other => {
                    assert!(origins.take(other.unwrap_or("null")), "{other:?}");
                    continue;
                }
            };
            let flash = FlashReport {
                phone_type: opt(&report["type"]),
                platform_id: opt(&report["platform"]),
                phone_firmware: opt(&report["phone"]),
                ffu_firmware: opt(&report["ffu"]),
                settings: settings_of(
                    &report["fill"],
                    &report["header"],
                    &report["gap"],
                    &report["async"],
                ),
                origin,
                succeeded: flag(report, "succeeded"),
                chunks_done: report["chunks_done"].as_i64().unwrap(),
                chunks_total: report["chunks_total"].as_i64().unwrap(),
            };
            let canned = Canned {
                answer: case["status"].as_u64().map(|status| HttpResponse {
                    status: u16::try_from(status).unwrap(),
                    body: hex_or_null(&case["body"]).unwrap_or_default(),
                }),
                failure: failure_message(opt(&case["failure"])),
                ..Canned::default()
            };
            let mut settings = MemorySettings {
                install_id: owned(&report["install_id"]),
                ..agreed()
            };
            let result =
                SharedProfiles::new(&canned, version.as_str()).report(&mut settings, &flash);

            let sent = &case["sent"];
            let requests = canned.requests.borrow();
            assert_eq!(requests.len() as u64, number(sent, "requests"), "{case}");
            let request = &requests[0];
            assert_eq!(request.method, text(sent, "method").unwrap());
            assert_eq!(request.url, text(sent, "url").unwrap());
            let mut headers: Vec<Value> = list(sent, "headers").to_vec();
            headers.extend_from_slice(list(sent, "content_headers"));
            assert_eq!(
                Value::from(header_lines(request)),
                Value::from(headers),
                "{case}"
            );
            assert_eq!(
                hex_upper(request.body.as_deref().unwrap()),
                text(sent, "content").unwrap(),
                "{}",
                text(sent, "content_text").unwrap()
            );
            // The install ID that was stored is used, not a new one.
            assert_eq!(settings.install_id.as_deref(), opt(&report["install_id"]));

            if !flag(sent, "ok") {
                let message = text(&sent["error"], "message").unwrap();
                assert!(
                    matches!(&result, Err(Error::Http(here)) if here == message),
                    "{result:?}"
                );
            } else if flag(&sent["value"], "success") {
                assert!(result.unwrap(), "{case}");
            } else {
                // What the original logs is the status and the body.
                let Err(Error::ServiceStatus { status, body }) = &result else {
                    panic!("{case}: {result:?}");
                };
                assert_eq!(
                    format!("Flashing result was not shared: {status} {body}"),
                    text(&sent["value"], "log_line").unwrap()
                );
            }
            count += 1;
        }
    }
    origins.finish();
    eprintln!("shared reports: {count} sent as by the original");
}

#[test]
fn nothing_is_shared_without_consent() {
    // The original asks the service before every custom flash, also when the
    // user said no to sharing. Here nothing leaves the PC without a stored yes.
    let canned = Canned::default();
    let client = SharedProfiles::new(&canned, "1.0");
    for share in [None, Some(false)] {
        let mut settings = MemorySettings {
            share_flash_results: share,
            ..MemorySettings::default()
        };
        let found = client.find(&settings, None, Some("P.1"), Some("1"), Some("2"));
        assert_eq!(found.unwrap(), None);
        let report = FlashReport {
            phone_type: None,
            platform_id: Some("P.1"),
            phone_firmware: Some("1"),
            ffu_firmware: Some("2"),
            settings: FlashSettings::default(),
            origin: Origin::Scan,
            succeeded: true,
            chunks_done: 1,
            chunks_total: 1,
        };
        assert!(!client.report(&mut settings, &report).unwrap());
        assert_eq!(settings.install_id, None);
    }
    assert!(canned.requests.borrow().is_empty());
}

#[test]
fn origins_match_the_original() {
    let Some(oracle) = shared_oracle() else {
        return;
    };
    let mut both = Exceptions::new(
        "a profile here is either built in or shared, not both",
        &["shared and built in"],
    );
    for record in records(&oracle, "shared-origin") {
        for case in list(&record, "cases") {
            let described = &case["profile"];
            let profile = (!described.is_null()).then(|| {
                let source = match (flag(described, "is_shared"), flag(described, "is_built_in")) {
                    (true, built_in) => {
                        if built_in {
                            assert!(both.take("shared and built in"));
                        }
                        ProfileSource::Shared {
                            confirmed: flag(described, "is_confirmed"),
                            installs: 0,
                        }
                    }
                    (false, true) => ProfileSource::BuiltIn,
                    (false, false) => ProfileSource::Saved,
                };
                FlashProfile {
                    source,
                    ..FlashProfile::default()
                }
            });
            let origin = Origin::of(profile.as_ref()).as_str();
            assert_eq!(origin, text(case, "origin").unwrap(), "{case}");
        }
    }
    both.finish();
}
