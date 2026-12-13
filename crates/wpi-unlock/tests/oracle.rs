//! Compares the driving code of this crate with the original C#.
//!
//! The records of `rust/tools/oracle/usb/wpi-customflash.ps1` of the kinds
//! `v3-run` and `v2-run` are whole runs of `LumiaV3CustomFlash` and
//! `LumiaV2CustomFlashInternal` against a phone in memory. Here the same
//! runs go through [`Flasher::newer_method`] and [`Flasher::older_method`]
//! against a port of that phone on a simulated bus, and what the phone got
//! is compared: the name of every command in order, and every FFU command
//! decoded, its data by hash. The records hold neither the reads nor the
//! time limits; those are covered by the tests on the simulated bus only.
//!
//! Two differences of the set-up are taken out before comparing:
//! - the fake notifier of the suite does not ask a phone that arrives for
//!   its application (`NOKV`); the session here does, as the real notifier
//!   does. Those probes are left out.
//! - after the newer method the fake phone of the suite comes back at once
//!   and the notifier greets it with `NOKD` while the original only waits
//!   for the phone to leave; the port stops when it left. A last `NOKD`
//!   after the last `NOKR` of a `v3-run` is left out.
//!
//! Without `WPI_ORACLE_DIR` the tests skip themselves.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{CHUNK, FakeLumia, Settings};
use wpi_core::Session;
use wpi_core::sim::SimBus;
use wpi_customflash::v2::FlashProfile;
use wpi_test_oracle::{Oracle, Value, flag, list, number, sha256, text};
use wpi_unlock::{
    CustomFlash, Error, Event, FlashPart, Flasher, Host, MemoryStore, PhoneIdentity, ProfileStore,
};

const SUITE: &str = "usb/wpi-customflash";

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

/// An FFU command, as the suite decodes it.
#[derive(Debug, PartialEq, Eq)]
struct Sent {
    kind: String,
    protocol: u64,
    progress: u64,
    options: u64,
    total: Option<u64>,
    offset: Option<u64>,
    data: String,
}

fn be32(data: &[u8], offset: usize) -> u64 {
    u64::from(u32::from_be_bytes(
        data[offset..offset + 4].try_into().unwrap(),
    ))
}

fn decode(data: &[u8]) -> Sent {
    let slice = |start: usize, length: u64| sha256(&data[start..start + length as usize]);
    let mut sent = Sent {
        kind: String::new(),
        protocol: u64::from(data[6]) << 8 | u64::from(data[7]),
        progress: u64::from(data[8]),
        options: 0,
        total: None,
        offset: None,
        data: String::new(),
    };
    match be32(data, 0x0C) {
        0x0B => {
            sent.kind = "header_v1".into();
            sent.options = u64::from(data[0x1C]);
            sent.data = slice(0x20, be32(data, 0x18));
        }
        0x21 => {
            sent.kind = "header_v2".into();
            sent.options = u64::from(data[0x1C]);
            sent.total = Some(be32(data, 0x18));
            sent.offset = Some(be32(data, 0x1D));
            sent.data = slice(0x3C, be32(data, 0x21));
        }
        0x0C => {
            sent.kind = "payload_v1".into();
            sent.options = u64::from(data[0x18]);
            sent.data = slice(0x1C, be32(data, 0x14));
        }
        0x1B => {
            sent.kind = "payload_v2".into();
            sent.options = u64::from(data[0x18]);
            sent.data = slice(0x20, be32(data, 0x14));
        }
        other => sent.kind = format!("unknown-{other}"),
    }
    sent
}

fn recorded(oracle: &Oracle, command: &Value) -> Sent {
    let kind = text(command, "kind").unwrap().to_owned();
    let bytes = data(oracle, &command["data"]);
    let has = |key: &str| command.get(key).is_some_and(|value| !value.is_null());
    Sent {
        protocol: number(command, "protocol"),
        progress: number(command, "progress"),
        options: number(command, "options"),
        total: has("total").then(|| number(command, "total")),
        offset: has("offset").then(|| number(command, "offset")),
        data: sha256(&bytes),
        kind,
    }
}

/// The phone of a record, with the failures the suite gave it.
fn settings(oracle: &Oracle, record: &Value, name: &str) -> Settings {
    let phone = &record["phone"];
    let security: [u8; 8] = unhex(text(phone, "security").unwrap()).try_into().unwrap();
    let args = &record["args"];
    let signed = |key: &str| args.get(key).and_then(Value::as_i64);
    let mut settings = Settings {
        platform_id: text(phone, "platform_id").unwrap().to_owned(),
        write_buffer_size: number(phone, "write_buffer_size") as u32,
        emmc_sectors: number(phone, "emmc_size_in_sectors") as u32,
        flash_protocol_major: number(phone, "flash_app_protocol_version_major") as u8,
        flash_protocol_minor: number(phone, "flash_app_protocol_version_minor") as u8,
        mask: number(phone, "secure_ffu_supported_protocol_mask") as u16,
        security,
        gpt_answer: common::gpt_answer(&data(oracle, &record["disk_start"])),
        fail_gpt_sends: signed("fail_gpt_sends").unwrap_or(0) as u32,
        no_answer_start_async: signed("no_answer_start_async").unwrap_or(0) as u32,
        fail_payload_v2_number: signed("fail_payload_v2_number").unwrap_or(-1),
        ..Settings::default()
    };
    // The failures of the newer method are not in the records; these are
    // the settings of the suite for these runs.
    match name {
        "v3-run-header-not-answered" => {
            settings.fail_ffu_index = 0;
            settings.fail_ffu_no_answer = true;
        }
        "v3-run-header-refused" => settings.fail_ffu_index = 0,
        "v3-run-payload-refused" => settings.fail_ffu_index = 2,
        _ => {}
    }
    settings
}

struct Parts {
    data: Vec<Vec<u8>>,
    starts: Vec<u32>,
    texts: Vec<Option<String>>,
}

impl Parts {
    fn load(oracle: &Oracle, value: &Value) -> Option<Self> {
        let items = value.as_array()?;
        let mut parts = Parts {
            data: Vec::new(),
            starts: Vec::new(),
            texts: Vec::new(),
        };
        for item in items {
            parts.data.push(data(oracle, &item["data"]));
            parts.starts.push(number(item, "start_sector") as u32);
            parts
                .texts
                .push(text(item, "progress_text").map(str::to_owned));
        }
        Some(parts)
    }

    fn parts(&self) -> Vec<FlashPart<'_>> {
        self.data
            .iter()
            .zip(&self.starts)
            .zip(&self.texts)
            .map(|((data, start), text)| FlashPart {
                start_sector: *start,
                data,
                progress_text: text.as_deref(),
            })
            .collect()
    }
}

struct FixedTime(String);

impl Host for FixedTime {
    fn event(&mut self, _event: Event<'_>) {}

    fn update_time(&mut self) -> String {
        self.0.clone()
    }
}

fn update_time(header: &[u8]) -> Option<String> {
    let marker = b"Update on: ";
    let start = header
        .windows(marker.len())
        .position(|window| window == marker)?
        + marker.len();
    let length = header[start..]
        .windows(2)
        .position(|window| window == b"::")?;
    Some(String::from_utf8_lossy(&header[start..start + length]).into_owned())
}

/// The C# exception that an error of the port stands for.
fn exception_of(error: &Error) -> (&'static str, &'static str) {
    match error {
        Error::Plan(wpi_customflash::Error::StartSectorAlignment { .. }) => {
            ("System.ArgumentException", "Invalid StartSector alignment")
        }
        Error::Plan(wpi_customflash::Error::DataLength { .. }) => {
            ("System.ArgumentException", "Invalid Data length")
        }
        Error::NotAnswered(_) => (
            "WPinternals.HelperClasses.FlashNotAnsweredException",
            "The phone stopped answering during the flash",
        ),
        Error::CustomFlashFailed { .. } => (
            "WPinternals.HelperClasses.WPinternalsException",
            "Custom flash failed",
        ),
        other => panic!("no C# exception known for {other:?}"),
    }
}

fn compare(
    oracle: &Oracle,
    record: &Value,
    name: &str,
    phone: &FakeLumia,
    result: Result<(), Error>,
    v3: bool,
) {
    let expected_error = (!record["error"].is_null()).then(|| {
        (
            text(&record["error"], "type").unwrap().to_owned(),
            text(&record["error"], "message").unwrap().to_owned(),
        )
    });
    match (&result, &expected_error) {
        (Ok(()), None) => {}
        (Err(error), Some((kind, message))) => {
            assert_eq!(
                exception_of(error),
                (kind.as_str(), message.as_str()),
                "{name}"
            );
        }
        _ => panic!("{name}: the port gave {result:?}, the original {expected_error:?}"),
    }

    let mut wanted: Vec<String> = list(record, "commands")
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect();
    if v3 && wanted.len() >= 2 && wanted[wanted.len() - 2..] == ["NOKR", "NOKD"] {
        wanted.pop();
    }
    assert_eq!(phone.commands(), wanted, "{name}: commands");

    let expected: Vec<Sent> = list(record, "ffu_commands")
        .iter()
        .map(|command| recorded(oracle, command))
        .collect();
    let got: Vec<Sent> = phone
        .sent("NOKXFS")
        .iter()
        .map(|entry| decode(&entry.data))
        .collect();
    assert_eq!(got.len(), expected.len(), "{name}: number of FFU commands");
    for (index, (got, want)) in got.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "{name}: FFU command {index}");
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
fn newer_method_runs_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let mut count = 0;
    for record in oracle
        .suite(SUITE)
        .iter()
        .filter(|record| record["kind"] == "v3-run")
    {
        let name = text(record, "name").unwrap();
        let args = &record["args"];
        let parts = Parts::load(&oracle, &args["parts"]).unwrap_or(Parts {
            data: Vec::new(),
            starts: Vec::new(),
            texts: Vec::new(),
        });
        let time = list(record, "ffu_commands")
            .first()
            .and_then(|first| update_time(&data(&oracle, &first["data"])))
            .unwrap_or_else(|| "2026-12-13 00:00:00Z".to_owned());
        let (fake, mut session, phone) = connect(settings(&oracle, record, name));
        let mut host = FixedTime(time);
        let mut store = MemoryStore::default();
        let mut flasher = Flasher::new(&mut host, &mut store);
        let result = flasher
            .newer_method(
                &mut session,
                phone,
                &parts.parts(),
                flag(args, "check_sector_alignment"),
            )
            .map(|_| ());
        compare(&oracle, record, name, &fake, result, true);
        count += 1;
    }
    assert_eq!(count, 12);
}

/// The FFU image the original read: the recorded file of a full flash, or
/// the synthetic image of the suite rebuilt from its recorded parts.
fn reference_file(oracle: &Oracle, reference: &Value, dir: &std::path::Path) -> Option<PathBuf> {
    let path = dir.join("reference.ffu");
    if !reference["ffu_file"].is_null() {
        std::fs::write(&path, data(oracle, &reference["ffu_file"])).unwrap();
        return Some(path);
    }
    let mut file = data(oracle, &reference["security_header"]);
    file.extend(data(oracle, &reference["image_header"]));
    file.extend(data(oracle, &reference["store_header"]));
    let uefi = data(oracle, &reference["uefi"]);
    let uefi_chunks = uefi.len().div_ceil(CHUNK);
    let mut table = vec![0u8; CHUNK];
    let start = common::disk_start(&[(
        "UEFI",
        0x100,
        0x100 + (uefi_chunks * CHUNK / 0x200) as u64 - 1,
    )]);
    table[..start.len()].copy_from_slice(&start);
    file.extend(table);
    let mut payload = vec![0u8; uefi_chunks * CHUNK];
    payload[..uefi.len()].copy_from_slice(&uefi);
    file.extend(payload);
    // Only the synthetic images of the suite can be rebuilt.
    if file.len() as u64 != number(reference, "total_size") {
        return None;
    }
    std::fs::write(&path, file).unwrap();
    Some(path)
}

#[test]
fn older_method_runs_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let mut compared = Vec::new();
    for record in oracle
        .suite(SUITE)
        .iter()
        .filter(|record| record["kind"] == "v2-run")
    {
        let name = text(record, "name").unwrap();
        let args = &record["args"];
        let dir = tempfile::tempdir().unwrap();
        let Some(ffu) = reference_file(&oracle, &args["reference"], dir.path()) else {
            // v2-run-real-image: an image of the repository, not in the records.
            continue;
        };
        let parts = Parts::load(&oracle, &args["parts"]);
        let flash_parts = parts.as_ref().map(Parts::parts);
        let settings = settings(&oracle, record, name);
        let identity = PhoneIdentity {
            platform_id: Some(settings.platform_id.clone()),
            phone_firmware: Some(settings.firmware.clone()),
            phone_type: Some(settings.phone_type.clone()),
            product_code: Some(settings.product_code.clone()),
        };
        let (fake, mut session, phone) = connect(settings);
        let mut host = FixedTime("2026-12-13 00:00:00Z".to_owned());
        let mut store = MemoryStore::default();
        let profile = &args["profile"];
        if !profile.is_null() {
            store.save_profile(
                &identity,
                None,
                FlashProfile {
                    fill_size: number(profile, "fill") as u32,
                    header_size: number(profile, "header") as u32,
                    assume_image_header_falls_in_gap: flag(profile, "assume"),
                    allocate_async_buffers_on_phone: flag(profile, "async"),
                },
            );
        }
        let mut flasher = Flasher::new(&mut host, &mut store);
        let job = CustomFlash {
            ffu: Some(ffu),
            perform_full_flash_first: flag(args, "perform_full_flash_first"),
            skip_write: flag(args, "skip_write"),
            parts: flash_parts.as_deref(),
            do_reset_first: false,
            clear_flashing_status_at_end: flag(args, "clear_flashing_status_at_end"),
            check_sector_alignment: flag(args, "check_sector_alignment"),
            show_progress: flag(args, "show_progress"),
            experimental: flag(args, "experimental"),
            programmer: None,
        };
        let result = flasher.older_method(&mut session, phone, &job).map(|_| ());
        compare(&oracle, record, name, &fake, result, false);
        compared.push(name.to_owned());
    }
    assert_eq!(compared.len(), 13, "{compared:?}");
}
