//! Compares the paths of this crate that the records of wpi-customflash do
//! not cover with the original C#.
//!
//! The records of `rust/tools/oracle/usb/wpi-unlock.ps1` are whole runs of
//! `LumiaV2CustomFlash` (the dispatcher, with its fall back and restarts),
//! `GetGptChunkFromFlashOrBootMgr` on a phone with a secure boot loader,
//! `LumiaFlashParts` on a flash application of protocol 1,
//! `LumiaV2FindFlashingProfile`, and `LumiaV2FlashArchive` and
//! `LumiaV2FlashPartitions` (written or refused), against a phone in memory
//! that leaves the bus when it restarts. Here the same runs go through the
//! port against a port of that phone on a simulated bus, and what the phone
//! got is compared: the name of every command in order, every FFU command
//! and protocol 1 write by its hash, how the run ended, the result (the
//! chunk of the partition table, by its hash; whether a profile was already
//! there; what a refusal said), and the flashing profile that was stored. The records hold neither the
//! reads nor the time limits.
//!
//! As in `oracle.rs`, the questions of the session for the application of
//! a phone that arrives are left out: the fake notifier of the suite does
//! not ask them.
//!
//! Without `WPI_ORACLE_DIR` the tests skip themselves.

mod common;

use std::io::Cursor;
use std::time::Duration;

use common::{FakeLumia, Settings, disk_start, gpt_answer};
use wpi_core::Session;
use wpi_core::sim::SimBus;
use wpi_customflash::v2::FlashProfile;
use wpi_test_oracle::{Oracle, Value, flag, list, number, sha256, text};
use wpi_unlock::{
    CustomFlash, Error, Event, FindProfileOutcome, FlashPart, Flasher, Host, MemoryStore,
    PartitionImages, PhoneIdentity, ProfileStore, RomArchive,
};

const SUITE: &str = "usb/wpi-unlock";

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn data(oracle: &Oracle, value: &Value) -> Vec<u8> {
    if let Some(hex) = text(value, "hex") {
        return unhex(hex);
    }
    let blob = text(value, "blob").unwrap_or_else(|| panic!("no bytes in {value}"));
    let bytes = oracle.blob(blob);
    assert_eq!(bytes.len() as u64, number(value, "len"), "length of {blob}");
    bytes
}

/// The phone of a record: the settings of the suite, by their C# names.
fn settings(phone: &Value) -> Settings {
    let mut settings = Settings::default();
    let Some(fields) = phone.as_object() else {
        return settings;
    };
    for (key, value) in fields {
        let int = || value.as_i64().unwrap();
        match key.as_str() {
            "FlashProtocolMajor" => settings.flash_protocol_major = int() as u8,
            "FlashProtocolMinor" => settings.flash_protocol_minor = int() as u8,
            "FailGptSends" => settings.fail_gpt_sends = int() as u32,
            "FailFfuIndex" => settings.fail_ffu_index = int(),
            "FailFfuNoAnswer" => settings.fail_ffu_no_answer = value.as_bool().unwrap(),
            "Security" => {
                let bytes: Vec<u8> = match value {
                    Value::String(hex) => unhex(hex),
                    _ => value
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|byte| byte.as_u64().unwrap() as u8)
                        .collect(),
                };
                settings.security = bytes.try_into().unwrap();
            }
            other => panic!("no setting {other} in the port of the phone"),
        }
    }
    settings
}

fn identity(settings: &Settings) -> PhoneIdentity {
    PhoneIdentity {
        platform_id: Some(settings.platform_id.clone()),
        phone_firmware: Some(settings.firmware.clone()),
        phone_type: Some(settings.phone_type.clone()),
        product_code: Some(settings.product_code.clone()),
    }
}

fn profile_of(value: &Value) -> Option<FlashProfile> {
    (!value.is_null()).then(|| FlashProfile {
        fill_size: number(value, "fill") as u32,
        header_size: number(value, "header") as u32,
        assume_image_header_falls_in_gap: flag(value, "assume"),
        allocate_async_buffers_on_phone: flag(value, "async"),
    })
}

struct Parts {
    data: Vec<Vec<u8>>,
    starts: Vec<u32>,
}

impl Parts {
    fn load(oracle: &Oracle, value: &Value) -> Self {
        let mut parts = Parts {
            data: Vec::new(),
            starts: Vec::new(),
        };
        for item in value.as_array().into_iter().flatten() {
            parts.data.push(data(oracle, &item["data"]));
            parts.starts.push(number(item, "start_sector") as u32);
        }
        parts
    }

    fn parts(&self) -> Vec<FlashPart<'_>> {
        self.data
            .iter()
            .zip(&self.starts)
            .map(|(data, start)| FlashPart {
                start_sector: *start,
                data,
                progress_text: None,
            })
            .collect()
    }
}

/// A host that gives the time of the run of the original, which the header
/// of the newer method holds.
struct FixedTime(String);

impl Host for FixedTime {
    fn event(&mut self, _event: Event<'_>) {}

    fn update_time(&mut self) -> String {
        self.0.clone()
    }
}

fn update_time(oracle: &Oracle, record: &Value) -> String {
    let marker = b"Update on: ";
    list(record, "ffu_commands")
        .iter()
        .filter(|command| !command["data"].is_null())
        .find_map(|command| {
            let header = data(oracle, &command["data"]);
            let start = header
                .windows(marker.len())
                .position(|window| window == marker)?
                + marker.len();
            let length = header[start..]
                .windows(2)
                .position(|window| window == b"::")?;
            Some(String::from_utf8_lossy(&header[start..start + length]).into_owned())
        })
        .unwrap_or_else(|| "2026-12-13 00:00:00Z".to_owned())
}

fn normalized(name: &str) -> String {
    if name.starts_with("NOKXFS") {
        "NOKXFS".to_owned()
    } else if name.starts_with("NOKF") {
        "NOKF".to_owned()
    } else {
        name.to_owned()
    }
}

/// An FFU command or protocol 1 write, as the suite records it.
#[derive(Debug, PartialEq, Eq)]
struct Sent {
    name: String,
    subblock: u64,
    progress: u64,
    len: u64,
    sha256: String,
}

fn compare(record: &Value, phone: &FakeLumia, result: &Result<(), Error>, store: &MemoryStore) {
    let name = text(record, "name").unwrap();
    // What `ExitFailure` got, for the calls that return through it.
    let refusals: Vec<&str> = record["result"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match (result, record["error"].is_null() && refusals.is_empty()) {
        (Ok(()), true) => {}
        (Err(error), false) if refusals.len() == 1 => {
            // The port words other errors in its own way; a refusal of its
            // own (`Flash failed!`) has the words of the original.
            if let Error::FlashRefused(message) = error {
                assert_eq!(
                    refusals[0],
                    format!("Flash failed!|{message}"),
                    "{name}: refusal"
                );
            }
        }
        _ => panic!(
            "{name}: the port gave {result:?}, the original {}",
            record["error"]
        ),
    }

    let wanted: Vec<String> = list(record, "commands")
        .iter()
        .map(|command| command.as_str().unwrap().to_owned())
        .collect();
    let got: Vec<String> = phone.commands().iter().map(|n| normalized(n)).collect();
    assert_eq!(got, wanted, "{name}: commands");

    let expected: Vec<Sent> = list(record, "ffu_commands")
        .iter()
        .map(|command| Sent {
            name: text(command, "name").unwrap().to_owned(),
            subblock: number(command, "subblock"),
            progress: number(command, "progress"),
            len: number(command, "len"),
            sha256: text(command, "sha256").unwrap().to_owned(),
        })
        .collect();
    let sent: Vec<Sent> = phone
        .journal()
        .iter()
        .filter(|entry| !entry.probe && !entry.emergency)
        .filter(|entry| matches!(normalized(&entry.name).as_str(), "NOKXFS" | "NOKF"))
        .map(|entry| Sent {
            name: normalized(&entry.name),
            subblock: entry.data.get(0x0C..0x10).map_or(0, |bytes| {
                u64::from(u32::from_be_bytes(bytes.try_into().unwrap()))
            }),
            progress: u64::from(entry.data[8]),
            len: entry.data.len() as u64,
            sha256: sha256(&entry.data),
        })
        .collect();
    assert_eq!(sent.len(), expected.len(), "{name}: number of FFU commands");
    for (index, (got, want)) in sent.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "{name}: FFU command {index}");
    }

    if let Some(wanted) = profile_of(&record["profile"]) {
        let stored = store
            .profiles
            .last()
            .unwrap_or_else(|| panic!("{name}: no profile stored"));
        assert_eq!(stored.settings, wanted, "{name}: stored profile");
    }
}

fn connect(
    settings: Settings,
) -> (
    FakeLumia,
    Session<SimBus>,
    wpi_core::Phone<wpi_core::sim::SimLink>,
) {
    let bus = SimBus::new();
    let phone = FakeLumia::new(settings);
    bus.plug("1", phone.clone());
    let mut session = Session::new(bus);
    let found = session.connect(Duration::from_secs(1)).unwrap();
    (phone, session, found.phone)
}

#[test]
fn runs_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let mut compared = Vec::new();
    for record in oracle
        .suite(SUITE)
        .iter()
        .filter(|record| record["kind"] == "wpi-unlock")
    {
        let name = text(record, "name").unwrap();
        let args = &record["args"];
        let mut settings = settings(&args["phone"]);
        if !args["partitions"].is_null() {
            let partitions: Vec<(&str, u64, u64)> = list(args, "partitions")
                .iter()
                .map(|partition| {
                    (
                        text(partition, "name").unwrap(),
                        number(partition, "first"),
                        number(partition, "last"),
                    )
                })
                .collect();
            settings.gpt_answer = gpt_answer(&disk_start(&partitions));
        }
        let who = identity(&settings);
        let dir = tempfile::tempdir().unwrap();
        let ffu = (!args["ffu"].is_null()).then(|| {
            let path = dir.path().join("reference.ffu");
            std::fs::write(&path, data(&oracle, &args["ffu"])).unwrap();
            path
        });
        let parts = Parts::load(&oracle, &args["parts"]);
        let flash_parts = parts.parts();
        let (fake, mut session, phone) = connect(settings);
        let mut host = FixedTime(update_time(&oracle, record));
        let mut store = MemoryStore::default();
        if let Some(profile) = profile_of(&args["profile"]) {
            store.save_profile(&who, None, profile);
        }
        let mut flasher = Flasher::new(&mut host, &mut store);
        let job = CustomFlash {
            ffu: ffu.clone(),
            parts: Some(&flash_parts),
            do_reset_first: args.get("do_reset_first").is_none_or(|v| v == true),
            clear_flashing_status_at_end: args
                .get("clear_flashing_status_at_end")
                .is_none_or(|v| v == true),
            ..CustomFlash::default()
        };
        let result = match text(record, "call").unwrap() {
            "custom_flash" => flasher.custom_flash(&mut session, phone, &job).map(|_| ()),
            "flash_parts" => flasher.flash_parts(&mut session, phone, &job).map(|_| ()),
            "gpt_chunk" => flasher
                .gpt_chunk_from_flash_or_boot_manager(
                    &mut session,
                    phone,
                    number(args, "size") as u32,
                )
                .map(|(chunk, _)| {
                    assert_eq!(
                        sha256(&chunk),
                        record["result"].as_str().unwrap(),
                        "{name}: chunk"
                    );
                }),
            "find_flashing_profile" => flasher
                .find_flashing_profile(
                    &mut session,
                    phone,
                    ffu.as_deref(),
                    flag(args, "do_reset_first"),
                    false,
                )
                .map(|(outcome, _)| {
                    let present = !args["profile"].is_null();
                    assert_eq!(
                        outcome == FindProfileOutcome::AlreadyPresent,
                        present,
                        "{name}: outcome {outcome:?}"
                    );
                }),
            "flash_archive" => {
                let mut archive =
                    RomArchive::new(Cursor::new(data(&oracle, &args["archive"]))).unwrap();
                flasher
                    .flash_archive(&mut session, phone, &mut archive)
                    .map(|_| ())
            }
            "flash_partitions" => {
                let file = |key: &str| {
                    (!args[key].is_null()).then(|| {
                        let path = dir.path().join(format!("{key}.bin"));
                        std::fs::write(&path, data(&oracle, &args[key])).unwrap();
                        path
                    })
                };
                let (efiesp, main_os, data) = (file("efiesp"), file("main_os"), file("data"));
                let images = PartitionImages {
                    efiesp: efiesp.as_deref(),
                    main_os: main_os.as_deref(),
                    data: data.as_deref(),
                };
                // `LumiaV2FlashPartitions` itself: the phone is in flash mode,
                // and nothing is asked before the partition table.
                flasher
                    .flash_partitions_v2(&mut session, phone, &images)
                    .map(|_| ())
            }
            other => panic!("{name}: unknown call {other}"),
        };
        drop(flasher);
        compare(record, &fake, &result, &store);
        compared.push(name.to_owned());
    }
    assert_eq!(compared.len(), 17, "{compared:?}");
}
