//! Compares this crate with the original C# code.
//!
//! The reference records come from `rust/tools/oracle/usb/wpi-customflash.ps1`.
//! Most of them are calls of the pure code of the original through
//! reflection. The records of the kinds `v3-run` and `v2-run` are whole runs
//! of `LumiaV3CustomFlash` and `LumiaV2CustomFlashInternal` against a phone
//! that exists only in memory: they hold every FFU command the original
//! sent, and the names of the other commands. The tests here drive the
//! plans of this crate the way the C# drives the phone, with the same
//! failures of that phone, and compare what would be sent byte for byte.
//!
//! See `wpi-test-oracle` for where the records are; without `WPI_ORACLE_DIR`
//! the tests skip themselves.

use std::collections::HashMap;

use wpi_customflash::memory::{self, AllocationId, UefiMemorySim};
use wpi_customflash::payload::{self, FlashPart, FlashingPayload};
use wpi_customflash::v2::{
    self, AttemptOutcome, ExploitAttempt, FlashProfile, NextStep, OlderInput, PhaseEnd,
    ProfileSearch, Step,
};
use wpi_customflash::{Command, Error, PhoneFlashInfo, ReferenceFfu, dispatch, v3};
use wpi_test_oracle::{Oracle, Value, flag, list, local_path, number, sha256, text};

const SUITE: &str = "usb/wpi-customflash";

/// Every kind of record that the suite writes.
const KINDS: &[&str] = &[
    "payloads",
    "catalog",
    "pad",
    "manifest",
    "memory",
    "round-up-to-pages",
    "older-flash-app",
    "reference",
    "v3-run",
    "v2-run",
];

fn oracle() -> Option<Oracle> {
    Oracle::from_env()
}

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

#[test]
fn every_record_has_a_known_kind() {
    let Some(oracle) = oracle() else { return };
    for record in oracle.suite(SUITE) {
        let kind = text(&record, "kind").expect("a record without a kind");
        assert!(KINDS.contains(&kind), "unknown record kind {kind}");
    }
}

fn unhex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd number of hex digits");
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

/// Bytes as the suite writes them: `{hex}` or `{blob, len}`.
fn data(oracle: &Oracle, value: &Value) -> Vec<u8> {
    if let Some(hex) = text(value, "hex") {
        return unhex(hex);
    }
    let blob = text(value, "blob").unwrap_or_else(|| panic!("no bytes in {value}"));
    let bytes = oracle.blob(blob);
    assert_eq!(bytes.len() as u64, number(value, "len"), "length of {blob}");
    bytes
}

fn u32_of(value: &Value, key: &str) -> u32 {
    u32::try_from(number(value, key)).unwrap_or_else(|_| panic!("{key} is not a u32"))
}

/// The data of the parts of a record, and the parts over it.
struct Parts {
    data: Vec<Vec<u8>>,
    starts: Vec<u32>,
    texts: Vec<Option<String>>,
}

impl Parts {
    fn load(oracle: &Oracle, value: &Value) -> Self {
        let mut parts = Self {
            data: Vec::new(),
            starts: Vec::new(),
            texts: Vec::new(),
        };
        if value.is_null() {
            return parts;
        }
        for part in value.as_array().expect("parts is not a list") {
            parts.data.push(data(oracle, &part["data"]));
            parts.starts.push(u32_of(part, "start_sector"));
            parts
                .texts
                .push(text(part, "progress_text").map(str::to_owned));
        }
        parts
    }

    fn parts(&self) -> Vec<FlashPart<'_>> {
        self.data
            .iter()
            .zip(&self.starts)
            .zip(&self.texts)
            .map(|((data, &start), progress_text)| FlashPart {
                start_sector: start,
                data,
                progress_text: progress_text.as_deref(),
            })
            .collect()
    }
}

fn check_payloads(expected: &[Value], actual: &[FlashingPayload], name: &str) {
    assert_eq!(actual.len(), expected.len(), "{name}: number of payloads");
    for (index, (want, got)) in expected.iter().zip(actual).enumerate() {
        let hashes: Vec<String> = list(want, "chunk_hashes")
            .iter()
            .map(|hash| hash.as_str().unwrap().to_owned())
            .collect();
        let got_hashes: Vec<String> = got
            .chunk_hashes
            .iter()
            .map(|hash| hash.iter().map(|byte| format!("{byte:02X}")).collect())
            .collect();
        let numbers = |key: &str| -> Vec<u64> {
            list(want, key)
                .iter()
                .map(|value| value.as_u64().unwrap())
                .collect()
        };
        assert_eq!(
            u64::from(got.chunk_count),
            number(want, "chunk_count"),
            "{name}/{index}"
        );
        assert_eq!(got_hashes, hashes, "{name}/{index}: hashes");
        assert_eq!(
            got.target_locations
                .iter()
                .map(|&v| u64::from(v))
                .collect::<Vec<_>>(),
            numbers("target_locations"),
            "{name}/{index}: locations"
        );
        assert_eq!(
            got.stream_indexes
                .iter()
                .map(|&v| u64::from(v))
                .collect::<Vec<_>>(),
            numbers("stream_indexes"),
            "{name}/{index}: stream indexes"
        );
        assert_eq!(
            got.stream_locations,
            numbers("stream_locations"),
            "{name}/{index}: offsets"
        );
        assert_eq!(
            u64::from(got.security_header_size()),
            number(want, "security_header_size"),
            "{name}/{index}"
        );
        assert_eq!(
            u64::from(got.store_header_size()),
            number(want, "store_header_size"),
            "{name}/{index}"
        );
    }
}

#[test]
fn payloads_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "payloads") {
        let chunk = u32_of(&record, "chunk_size");
        let parts = Parts::load(&oracle, &record["parts"]);
        let flash_parts = parts.parts();
        let method = text(&record, "method").unwrap();
        let actual = match method {
            "GetNonOptimizedPayloads" => payload::non_optimized_payloads(&flash_parts, chunk),
            "GetOptimizedPayloads" => payload::optimized_payloads(&flash_parts, chunk),
            other => panic!("unknown payload method {other}"),
        };
        let result = &record["result"];
        assert!(flag(result, "ok"), "{method}: the original failed");
        check_payloads(list(result, "value"), &actual, method);
    }
}

#[test]
fn catalogs_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "catalog") {
        let input = data(&oracle, &record["input"]);
        let expected = unhex(text(&record, "catalog").unwrap());
        assert_eq!(v3::generate_catalog(&input), expected);
    }
}

#[test]
fn padding_matches() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "pad") {
        let mut buffer = data(&oracle, &record["input"]);
        v3::round_up_to_chunks(&mut buffer, u32_of(&record, "chunk_size"));
        assert_eq!(buffer.len() as u64, number(&record, "output_len"));
        assert_eq!(sha256(&buffer), text(&record, "output_sha256").unwrap());
    }
}

#[test]
fn manifests_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "manifest") {
        let fields = &record["fields"];
        let field = |key: &str| text(fields, key).unwrap_or("").to_owned();
        let full_flash = v3::FullFlash {
            anti_theft_version: field("AntiTheftVersion"),
            os_version: field("OSVersion"),
            description: field("Description"),
            version: field("Version"),
            device_platform_id0: field("DevicePlatformId0"),
        };
        let manifest = v3::build_manifest(
            &full_flash,
            u32_of(&record, "sector_size"),
            u32_of(&record, "min_sector_count"),
        );
        assert_eq!(manifest, text(&record, "manifest").unwrap());
        // The image header carries the manifest as ASCII, '?' for anything else.
        let header = v3::image_header(&manifest);
        let ascii = unhex(text(&record, "ascii").unwrap());
        assert_eq!(&header[0x18..0x18 + ascii.len()], &ascii[..]);
    }
}

fn allocation_fields(allocation: &memory::Allocation) -> [u32; 8] {
    [
        allocation.total_start,
        allocation.total_end,
        allocation.content_start,
        allocation.content_end,
        allocation.head_start,
        allocation.head_end,
        allocation.tail_start,
        allocation.tail_end,
    ]
}

fn recorded_fields(value: &Value) -> [u32; 8] {
    [
        "TotalStart",
        "TotalEnd",
        "ContentStart",
        "ContentEnd",
        "HeadStart",
        "HeadEnd",
        "TailStart",
        "TailEnd",
    ]
    .map(|key| u32_of(value, key))
}

#[test]
fn memory_model_matches() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "memory") {
        let steps = list(&record, "steps");
        let mut sim = UefiMemorySim::new();
        let mut known: Vec<Option<AllocationId>> = Vec::new();
        let mut op_of: HashMap<AllocationId, usize> = HashMap::new();
        for (index, step) in steps.iter().enumerate() {
            let op = text(step, "op").unwrap();
            let outcome = &step["outcome"];
            let ok = flag(outcome, "ok");
            match op {
                "pool" | "pages" => {
                    let size = u32_of(step, "size");
                    let result = if op == "pool" {
                        sim.allocate_pool(size)
                    } else {
                        sim.allocate_pages(size)
                    };
                    assert_eq!(result.is_ok(), ok, "step {index}: {result:?}");
                    if let Ok(id) = result {
                        assert_eq!(
                            allocation_fields(sim.allocation(id)),
                            recorded_fields(&outcome["value"]),
                            "step {index}"
                        );
                        op_of.insert(id, index);
                    }
                    known.push(result.ok());
                }
                "free" => {
                    let id =
                        known[number(step, "of") as usize].expect("free of a failed allocation");
                    let result = sim.free_pool(id);
                    assert_eq!(result.is_ok(), ok, "step {index}: {result:?}");
                    known.push(None);
                }
                "copy" => {
                    let id =
                        known[number(step, "of") as usize].expect("copy into a failed allocation");
                    let bytes = unhex(text(step, "bytes").expect("a copy step without its bytes"));
                    let result = sim.copy_to(id, u32_of(step, "at"), &bytes);
                    assert_eq!(result.is_ok(), ok, "step {index}: {result:?}");
                    known.push(None);
                }
                other => panic!("unknown memory step {other}"),
            }

            let state = &step["state"];
            assert_eq!(
                sim.buffer().len() as u64,
                number(state, "buffer_len"),
                "step {index}"
            );
            if let Some(hash) = text(state, "buffer_sha256") {
                assert_eq!(sha256(sim.buffer()), hash, "step {index}: buffer");
            }
            let allocations: Vec<(i64, [u32; 8])> = sim
                .allocations()
                .map(|(id, allocation)| {
                    (
                        op_of.get(&id).map_or(-1, |&op| op as i64),
                        allocation_fields(allocation),
                    )
                })
                .collect();
            let expected: Vec<(i64, [u32; 8])> = list(state, "allocations")
                .iter()
                .map(|entry| {
                    (
                        entry["id"].as_i64().unwrap(),
                        recorded_fields(&entry["fields"]),
                    )
                })
                .collect();
            assert_eq!(allocations, expected, "step {index}: allocations");
            let ranges: Vec<(u32, u32)> = sim
                .free_ranges()
                .iter()
                .map(|range| (range.start, range.end))
                .collect();
            let expected: Vec<(u32, u32)> = list(state, "free_ranges")
                .iter()
                .map(|range| (u32_of(range, "start"), u32_of(range, "end")))
                .collect();
            assert_eq!(ranges, expected, "step {index}: free ranges");
        }
    }
}

#[test]
fn round_up_to_pages_matches() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "round-up-to-pages") {
        for case in list(&record, "cases") {
            assert_eq!(
                memory::round_up_to_pages(u32_of(case, "size")),
                u32_of(case, "result"),
                "{case}"
            );
        }
    }
}

#[test]
fn older_flash_app_matches() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "older-flash-app") {
        for case in list(&record, "cases") {
            let info = PhoneFlashInfo {
                flash_app_protocol_version_major: number(case, "major") as u8,
                flash_app_protocol_version_minor: number(case, "minor") as u8,
                ..PhoneFlashInfo::default()
            };
            assert_eq!(
                dispatch::is_older_flash_app(&info),
                flag(case, "older"),
                "{case}"
            );
        }
    }
}

/// The reference image of a record, as the older method sees it.
fn reference(oracle: &Oracle, record: &Value) -> ReferenceFfu {
    let ffu = ReferenceFfu {
        chunk_size: u32_of(record, "chunk_size"),
        security_header: data(oracle, &record["security_header"]),
        image_header: data(oracle, &record["image_header"]),
        store_header: data(oracle, &record["store_header"]),
        total_chunk_count: number(record, "total_chunk_count"),
        file_len: number(record, "total_size"),
        is_partial: false,
        boot_manager_size: u32_of(record, "boot_manager_size"),
    };
    assert_eq!(ffu.header_size(), number(record, "header_size"));
    for case in list(record, "rounding") {
        let size = u32_of(case, "size");
        assert_eq!(
            ffu.round_up_to_chunks(size),
            u32_of(case, "up"),
            "up {size:#x}"
        );
        assert_eq!(
            ffu.round_down_to_chunks(size),
            u32_of(case, "down"),
            "down {size:#x}"
        );
    }
    let uefi = data(oracle, &record["uefi"]);
    assert_eq!(
        v2::boot_manager_size(&uefi).expect("boot manager size"),
        ffu.boot_manager_size,
        "boot manager {}",
        text(record, "boot_manager_name").unwrap_or("")
    );
    ffu
}

#[test]
fn reference_images_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "reference") {
        let ffu = reference(&oracle, &record);
        // The same values straight from the image, when it is on this machine.
        let path = local_path(text(&record, "path").unwrap());
        if path.exists() {
            let mut image = wpi_ffu::Ffu::open(&path).expect("open the image");
            let read = ReferenceFfu::from_ffu(&mut image).expect("read the image");
            assert_eq!(read, ffu, "{}", path.display());
        }
    }
}

// ---------------------------------------------------------------------------
// Runs against the phone in memory
// ---------------------------------------------------------------------------

/// The phone of a run record, as `PhoneFlashInfo`.
fn phone_info(phone: &Value) -> PhoneFlashInfo {
    let security = unhex(text(phone, "security").unwrap());
    let authenticated = security[5] == 1 || security[5] == 2;
    let rdc_present = security[4] == 1;
    let secure_ffu = security[2] == 1;
    PhoneFlashInfo {
        platform_id: text(phone, "platform_id").unwrap().to_owned(),
        write_buffer_size: u32_of(phone, "write_buffer_size"),
        emmc_size_in_sectors: u32_of(phone, "emmc_size_in_sectors"),
        flash_app_protocol_version_major: number(phone, "flash_app_protocol_version_major") as u8,
        flash_app_protocol_version_minor: number(phone, "flash_app_protocol_version_minor") as u8,
        secure_ffu_supported_protocol_mask: number(phone, "secure_ffu_supported_protocol_mask")
            as u16,
        uefi_secure_boot_enabled: security[6] == 1,
        is_bootloader_secure: !(authenticated || rdc_present || !secure_ffu),
    }
}

/// One FFU command as the phone received it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sent {
    kind: &'static str,
    protocol: u16,
    progress: u8,
    options: u8,
    total: Option<u32>,
    offset: Option<u32>,
    data_sha256: String,
    data_len: usize,
}

fn recorded_command(oracle: &Oracle, value: &Value) -> Sent {
    let kind = match text(value, "kind").unwrap() {
        "header_v1" => "header_v1",
        "header_v2" => "header_v2",
        "payload_v1" => "payload_v1",
        "payload_v2" => "payload_v2",
        other => panic!("unknown FFU command {other}"),
    };
    let bytes = data(oracle, &value["data"]);
    Sent {
        kind,
        protocol: number(value, "protocol") as u16,
        progress: number(value, "progress") as u8,
        options: number(value, "options") as u8,
        total: value.get("total").and_then(Value::as_u64).map(|v| v as u32),
        offset: value
            .get("offset")
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        data_sha256: sha256(&bytes),
        data_len: bytes.len(),
    }
}

/// What the phone receives for a command of this crate. `file` is the
/// reference FFU file, for the full flash.
fn sent(command: &Command, parts: &[FlashPart<'_>], file: Option<&[u8]>) -> Sent {
    let with = |kind, protocol, progress: i32, options, total, offset, bytes: Vec<u8>| Sent {
        kind,
        protocol,
        // The request carries the low byte of the progress.
        progress: progress as u8,
        options,
        total,
        offset,
        data_sha256: sha256(&bytes),
        data_len: bytes.len(),
    };
    match command {
        Command::SendFfuHeaderV1 { header, options } => {
            with("header_v1", 1, 0, *options, None, None, header.clone())
        }
        Command::SendFfuHeaderV2 {
            total_header_length,
            offset,
            data,
            options,
        } => with(
            "header_v2",
            4,
            0,
            *options,
            Some(*total_header_length),
            Some(*offset),
            data.clone(),
        ),
        Command::SendFullFlashPayload {
            file_offset,
            length,
            progress,
        } => {
            let file = file.expect("a full flash without the file");
            let start = *file_offset as usize;
            let bytes = file[start..start + *length as usize].to_vec();
            with("payload_v2", 4, *progress, 0, None, None, bytes)
        }
        Command::SendFfuPayloadV1 { data, progress, .. } => with(
            "payload_v1",
            1,
            *progress,
            0,
            None,
            None,
            data.assemble(parts).unwrap(),
        ),
        Command::SendFfuPayloadV2 { data, progress, .. } => with(
            "payload_v2",
            4,
            *progress,
            0,
            None,
            None,
            data.assemble(parts).unwrap(),
        ),
    }
}

fn is_header(command: &Command) -> bool {
    matches!(
        command,
        Command::SendFfuHeaderV1 { .. } | Command::SendFfuHeaderV2 { .. }
    )
}

/// The commands of a record that matter for the flash, in order: the FFU
/// commands as `NOKXFS`, the async flash and backup commands, and resets.
fn recorded_tokens(record: &Value) -> Vec<String> {
    list(record, "commands")
        .iter()
        .map(|name| {
            name.as_str()
                .unwrap()
                .chars()
                .filter(char::is_ascii_uppercase)
                .collect::<String>()
        })
        .filter(|name| ["NOKXFS", "NOKXFFS", "NOKXFFE", "NOKXFB", "NOKR"].contains(&name.as_str()))
        .collect()
}

fn error_of(record: &Value) -> Option<(String, String)> {
    let error = &record["error"];
    if error.is_null() {
        return None;
    }
    Some((
        text(error, "type").unwrap().to_owned(),
        text(error, "message").unwrap().to_owned(),
    ))
}

/// The C# exception for an error of the checks before anything is sent.
fn check_failure(error: &Error) -> (&'static str, &'static str) {
    match error {
        Error::StartSectorAlignment { .. } => {
            ("System.ArgumentException", "Invalid StartSector alignment")
        }
        Error::DataLength { .. } => ("System.ArgumentException", "Invalid Data length"),
        other => panic!("no C# exception known for {other}"),
    }
}

/// The time in the description of the image header the original sent.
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

#[test]
fn newer_method_runs_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "v3-run") {
        let name = text(&record, "name")
            .expect("a run without a name")
            .to_owned();
        let args = &record["args"];
        let parts = Parts::load(&oracle, &args["parts"]);
        let flash_parts = parts.parts();
        let info = phone_info(&record["phone"]);
        let expected: Vec<Sent> = list(&record, "ffu_commands")
            .iter()
            .map(|command| recorded_command(&oracle, command))
            .collect();
        let time = list(&record, "ffu_commands")
            .first()
            .and_then(|first| update_time(&data(&oracle, &first["data"])))
            .unwrap_or_else(|| "2026-12-13 00:00:00Z".to_owned());
        let plan = v3::plan(&v3::V3Input {
            parts: &flash_parts,
            check_sector_alignment: flag(args, "check_sector_alignment"),
            info: &info,
            plat_last_sector: args["plat_last_sector"].as_u64(),
            update_time: &time,
        });
        let error = error_of(&record);

        let plan = match plan {
            Ok(plan) => plan,
            Err(failure) => {
                let (kind, message) = error.expect("the original did not fail");
                let wanted = match failure {
                    Error::ProtocolSyncV2NotSupported
                    | Error::FlashProtocolTooOld(_)
                    | Error::UefiSecureBootEnabled => {
                        // Inside the error handling of the C#: a generic failure.
                        (
                            "WPinternals.HelperClasses.WPinternalsException",
                            "Custom flash failed",
                        )
                    }
                    other => check_failure(&other),
                };
                assert_eq!((kind.as_str(), message.as_str()), wanted, "{name}");
                assert!(expected.is_empty(), "{name}: the original sent something");
                continue;
            }
        };

        // The phone fails the command with this number; the C# stops there
        // with FlashNotAnsweredException, which lets the caller fall back.
        let mut commands = vec![plan.header.clone()];
        commands.extend(plan.sends.iter().cloned());
        let fail_at = match &error {
            Some((kind, _)) => {
                assert_eq!(
                    kind, "WPinternals.HelperClasses.FlashNotAnsweredException",
                    "{name}"
                );
                Some(expected.len() - 1)
            }
            None => None,
        };
        let sent_commands: Vec<Sent> = commands
            .iter()
            .take(fail_at.map_or(usize::MAX, |at| at + 1))
            .map(|command| sent(command, &flash_parts, None))
            .collect();
        assert_eq!(
            sent_commands.len(),
            expected.len(),
            "{name}: number of FFU commands"
        );
        for (index, (got, want)) in sent_commands.iter().zip(&expected).enumerate() {
            assert_eq!(got, want, "{name}: FFU command {index}");
        }
        let mut tokens = vec!["NOKXFS".to_owned(); sent_commands.len()];
        if fail_at.is_none() {
            tokens.push("NOKR".to_owned());
        }
        assert_eq!(recorded_tokens(&record), tokens, "{name}: commands");
    }
}

/// The phone of the suite, as far as it decides whether a command fails.
struct FakePhone {
    fail_gpt_sends: u64,
    no_answer_start_async: u64,
    fail_payload_v2_number: Option<u64>,
    payload_v2_count: u64,
    after_header: bool,
}

impl FakePhone {
    fn new(args: &Value) -> Self {
        Self {
            fail_gpt_sends: number(args, "fail_gpt_sends"),
            no_answer_start_async: number(args, "no_answer_start_async"),
            fail_payload_v2_number: args["fail_payload_v2_number"].as_u64(),
            payload_v2_count: 0,
            after_header: false,
        }
    }

    /// Whether the phone takes this command.
    fn takes(&mut self, command: &Command) -> bool {
        let gpt_send = matches!(command, Command::SendFfuPayloadV1 { .. }) && self.after_header;
        self.after_header = is_header(command);
        if gpt_send && self.fail_gpt_sends > 0 {
            self.fail_gpt_sends -= 1;
            return false;
        }
        if matches!(
            command,
            Command::SendFfuPayloadV2 { .. } | Command::SendFullFlashPayload { .. }
        ) {
            let number = self.payload_v2_count;
            self.payload_v2_count += 1;
            if Some(number) == self.fail_payload_v2_number {
                return false;
            }
        }
        true
    }

    fn start_async(&mut self) -> bool {
        if self.no_answer_start_async > 0 {
            self.no_answer_start_async -= 1;
            return false;
        }
        true
    }

    fn reset(&mut self) {
        self.after_header = false;
    }
}

/// What a run of the older method sends: the FFU commands and the tokens.
struct Run {
    commands: Vec<Command>,
    tokens: Vec<String>,
    succeeded: bool,
}

/// Drives the older method the way `LumiaV2CustomFlashInternal` does.
fn drive_older(
    input: OlderInput<'_>,
    profile: Option<FlashProfile>,
    experimental: bool,
    phone: &mut FakePhone,
) -> Run {
    let mut run = Run {
        commands: Vec::new(),
        tokens: Vec::new(),
        succeeded: false,
    };
    let mut search = ProfileSearch::new(
        input.ffu,
        experimental,
        input.perform_full_flash_first,
        profile,
    );
    let mut finished: Option<ExploitAttempt<'_>> = None;
    // A bound on the attempts, so that a mistake does not loop forever.
    for _ in 0..10_000 {
        let settings = search.begin_attempt();
        let mut init_failed = false;
        if settings.allocate_async_buffers {
            run.tokens.push("NOKXFFS".into());
            if phone.start_async() {
                run.tokens.push("NOKXFFE".into());
            } else {
                init_failed = true;
            }
        }
        if !init_failed && settings.allocate_backup_buffers {
            for _ in v2::BACKUP_PARTITIONS {
                run.tokens.push("NOKXFB".into());
            }
        }

        let mut attempt = ExploitAttempt::new(input, &settings).expect("memory model");
        let outcome = if init_failed {
            AttemptOutcome::InitFailed
        } else {
            let mut outcome = None;
            while outcome.is_none() {
                let phase = attempt.phase().expect("phase");
                let mut started = attempt.flash_in_progress() && phase.index > 0;
                let mut failed = false;
                for step in &phase.steps {
                    match step {
                        Step::FlashStarted => started = true,
                        Step::Send(command) => {
                            run.commands.push(command.clone());
                            run.tokens.push("NOKXFS".into());
                            if !phone.takes(command) {
                                failed = true;
                                break;
                            }
                        }
                    }
                }
                if failed {
                    outcome = Some(if started {
                        AttemptOutcome::Aborted
                    } else {
                        AttemptOutcome::Failed
                    });
                    break;
                }
                match phase.end {
                    PhaseEnd::Finished => outcome = Some(AttemptOutcome::Succeeded),
                    PhaseEnd::MorePhases => {}
                    PhaseEnd::Fails(error) => panic!("a phase that the C# cannot finish: {error}"),
                }
            }
            outcome.unwrap()
        };

        if outcome != AttemptOutcome::Succeeded {
            // A failed attempt ends with a reset of the phone.
            run.tokens.push("NOKR".into());
            phone.reset();
        }
        match search.finish_attempt(outcome) {
            NextStep::Done => {
                finished = Some(attempt);
                break;
            }
            NextStep::GiveUp => break,
            NextStep::Retry => {}
        }
    }

    if let Some(mut attempt) = finished {
        run.succeeded = true;
        if !input.clear_flashing_status_at_end {
            for command in attempt.hard_exit().expect("hard exit") {
                run.commands.push(command);
                run.tokens.push("NOKXFS".into());
            }
        }
    }
    run.tokens.push("NOKR".into());
    run
}

#[test]
fn older_method_runs_match() {
    let Some(oracle) = oracle() else { return };
    for record in records(&oracle, "v2-run") {
        let args = &record["args"];
        let name = text(&record, "name")
            .expect("a run without a name")
            .to_owned();
        let parts = Parts::load(&oracle, &args["parts"]);
        let flash_parts = parts.parts();
        let info = phone_info(&record["phone"]);
        let ffu = reference(&oracle, &args["reference"]);
        let file = (!args["reference"]["ffu_file"].is_null())
            .then(|| data(&oracle, &args["reference"]["ffu_file"]));
        let perform_full_flash_first = flag(args, "perform_full_flash_first");
        let error = error_of(&record);
        let expected: Vec<Sent> = list(&record, "ffu_commands")
            .iter()
            .map(|command| recorded_command(&oracle, command))
            .collect();

        // The checks, in the order of the C#.
        v2::check_reference(&ffu, perform_full_flash_first).expect("reference image");
        if let Err(failure) = payload::validate_parts(
            &flash_parts,
            ffu.chunk_size,
            flag(args, "check_sector_alignment"),
        ) {
            let (kind, message) = error.expect("the original did not fail");
            assert_eq!(
                (kind.as_str(), message.as_str()),
                check_failure(&failure),
                "{name}"
            );
            assert!(expected.is_empty(), "{name}: the original sent something");
            continue;
        }
        v2::check_phone(&info).expect("phone");

        // GetGptChunk: a chunk with the first 0x4400 bytes of the disk.
        let mut gpt_chunk = data(&oracle, &record["disk_start"]);
        gpt_chunk.resize(ffu.chunk_size as usize, 0);
        let payloads = payload::payloads_for(&flash_parts, ffu.chunk_size);
        let input = OlderInput {
            ffu: &ffu,
            gpt_chunk: &gpt_chunk,
            payloads: &payloads,
            info: &info,
            perform_full_flash_first,
            skip_write: flag(args, "skip_write"),
            clear_flashing_status_at_end: flag(args, "clear_flashing_status_at_end"),
            show_progress: flag(args, "show_progress"),
        };
        let profile = (!args["profile"].is_null()).then(|| {
            let profile = &args["profile"];
            FlashProfile {
                fill_size: u32_of(profile, "fill"),
                header_size: u32_of(profile, "header"),
                assume_image_header_falls_in_gap: flag(profile, "assume"),
                allocate_async_buffers_on_phone: flag(profile, "async"),
            }
        });
        let mut phone = FakePhone::new(args);
        let run = drive_older(input, profile, flag(args, "experimental"), &mut phone);

        match &error {
            None => assert!(run.succeeded, "{name}: the original succeeded"),
            Some((kind, message)) => {
                assert!(!run.succeeded, "{name}: the original failed");
                assert_eq!(
                    (kind.as_str(), message.as_str()),
                    (
                        "WPinternals.HelperClasses.WPinternalsException",
                        "Custom flash failed"
                    ),
                    "{name}"
                );
            }
        }
        let sent_commands: Vec<Sent> = run
            .commands
            .iter()
            .map(|command| sent(command, &flash_parts, file.as_deref()))
            .collect();
        assert_eq!(
            sent_commands.len(),
            expected.len(),
            "{name}: number of FFU commands"
        );
        for (index, (got, want)) in sent_commands.iter().zip(&expected).enumerate() {
            assert_eq!(got, want, "{name}: FFU command {index}");
        }
        assert_eq!(recorded_tokens(&record), run.tokens, "{name}: commands");
    }
}
