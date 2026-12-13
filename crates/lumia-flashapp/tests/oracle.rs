//! Repeats the conversations that the original code had with scripted
//! phones (suite `lumia-flashapp` of `rust/tools/oracle/usb-oracle.ps1`) and
//! compares what is sent and what comes out.
//!
//! A scenario is a list of steps on one application object, so that what an
//! application remembers between calls is compared as well. Every step has
//! to put the bytes of the original on the wire, in its order, with its
//! buffer sizes and under its time limits.
//!
//! The results cannot be the same everywhere: the original returns nothing
//! or carries on where the port gives an error, and crashes where the port
//! gives one too. [`check_error`] and [`check_stricter`] say which error has
//! to come out for which behaviour of the original.
//!
//! A step that the suite marks with `port_differs` is one that the port does
//! differently on purpose. It is not repeated on the wire; [`check_difference`]
//! checks what can be checked of it.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::panic::{self, AssertUnwindSafe};
use std::time::Duration;

use lumia_flashapp::{
    BootManager, BootManagerPhoneInfo, CommonPhoneInfo, Error, FlashApp, FlashAppPhoneInfo,
    FlashAppType, FlashError, FlashOptions, Fuse, LogAudience, ModeChange, NokiaUefi, PhoneInfoApp,
    PhoneInfoAppPhoneInfo, PhoneInfoState, PhoneMode, Progress, SecureBootKeyType,
};
use wpi_ffu::Ffu;
use wpi_ffu::partial::PartialFfuReader;
use wpi_gpt::Gpt;
use wpi_test_oracle::{Oracle, ReplayTransport, UsbScenario, Value, json, sha256};
use wpi_transport::testing::ScriptedTransport;

/// One of the three applications, or what they have in common.
enum App {
    Uefi(NokiaUefi<ReplayTransport>),
    BootManager(BootManager<ReplayTransport>),
    Flash(FlashApp<ReplayTransport>),
    PhoneInfo(PhoneInfoApp<ReplayTransport>),
}

impl App {
    fn connect(kind: &str, phone: ReplayTransport) -> Self {
        let connected = "the time limits are set";
        match kind {
            "uefi" => Self::Uefi(NokiaUefi::new(phone).expect(connected)),
            "bootmgr" => Self::BootManager(BootManager::new(phone).expect(connected)),
            "flash" => Self::Flash(FlashApp::new(phone).expect(connected)),
            "phoneinfo" => Self::PhoneInfo(PhoneInfoApp::new(phone).expect(connected)),
            other => panic!("unknown kind of application {other}"),
        }
    }

    fn uefi(&mut self) -> &mut NokiaUefi<ReplayTransport> {
        match self {
            Self::Uefi(uefi) => uefi,
            Self::BootManager(app) => app,
            Self::Flash(app) => app,
            Self::PhoneInfo(app) => app,
        }
    }

    fn into_inner(self) -> ReplayTransport {
        match self {
            Self::Uefi(uefi) => uefi.into_inner(),
            Self::BootManager(app) => app.into_inner(),
            Self::Flash(app) => app.into_inner(),
            Self::PhoneInfo(app) => app.into_inner(),
        }
    }
}

/// What a step of the port came to.
enum Got {
    /// Nothing to compare.
    Nothing,
    /// A value, in the shape in which the suite records that of the original.
    Value(Value),
    /// What the caller has to wait for, if anything.
    Mode(Option<ModeChange>),
}

type Outcome = Result<Got, Error>;

fn done(result: Result<(), Error>) -> Outcome {
    result.map(|()| Got::Nothing)
}

fn mode(result: Result<ModeChange, Error>) -> Outcome {
    result.map(|change| Got::Mode(Some(change)))
}

fn value<T: Into<Value>>(result: Result<T, Error>) -> Outcome {
    result.map(|value| Got::Value(value.into()))
}

// ---------------------------------------------------------------------
// Arguments of a step
// ---------------------------------------------------------------------

fn text<'a>(step: &'a Value, key: &str) -> &'a str {
    step[key]
        .as_str()
        .unwrap_or_else(|| panic!("step {step} has no text {key}"))
}

fn number(step: &Value, key: &str) -> i64 {
    step[key]
        .as_i64()
        .unwrap_or_else(|| panic!("step {step} has no number {key}"))
}

fn flag(step: &Value, key: &str) -> bool {
    step[key]
        .as_bool()
        .unwrap_or_else(|| panic!("step {step} has no flag {key}"))
}

/// Bytes of a step: in the record, or in a file next to it when they are long.
fn bytes(scenario: &UsbScenario, step: &Value, key: &str) -> Vec<u8> {
    let payload = &step[key];
    if payload["hex"].is_string() {
        return UsbScenario::hex(&payload["hex"]);
    }
    let blob = payload["blob"]
        .as_str()
        .unwrap_or_else(|| panic!("step {step} has no bytes {key}"));
    let data = scenario.blob(blob);
    assert_eq!(Some(data.len() as u64), payload["len"].as_u64());
    data
}

/// The original takes a percentage as a number and sends its low byte.
fn low_byte(step: &Value, key: &str) -> u8 {
    number(step, key) as u8
}

fn audience(step: &Value) -> LogAudience {
    match text(step, "audience") {
        "file" => LogAudience::File,
        "console" => LogAudience::Console,
        other => panic!("unknown audience {other}"),
    }
}

fn key_type(step: &Value) -> SecureBootKeyType {
    match number(step, "key_type") {
        0 => SecureBootKeyType::Retail,
        1 => SecureBootKeyType::Engineering,
        other => panic!("unknown key type {other}"),
    }
}

fn fuse(name: &str) -> Fuse {
    match name {
        "SecureBoot" => Fuse::SecureBoot,
        "FfuVerify" => Fuse::FfuVerify,
        "Jtag" => Fuse::Jtag,
        "Shk" => Fuse::Shk,
        "Simlock" => Fuse::Simlock,
        "ProductionDone" => Fuse::ProductionDone,
        "Rkh" => Fuse::Rkh,
        "PublicId" => Fuse::PublicId,
        "Dak" => Fuse::Dak,
        "SecGen" => Fuse::SecGen,
        "OemId" => Fuse::OemId,
        "FastBoot" => Fuse::FastBoot,
        "SpdmSecMode" => Fuse::SpdmSecMode,
        "RpmWdog" => Fuse::RpmWdog,
        "Ssm" => Fuse::Ssm,
        other => panic!("unknown fuse {other}"),
    }
}

/// A time limit of the original; it leaves a direction alone for -1.
fn limit(step: &Value, key: &str) -> Option<Duration> {
    u64::try_from(number(step, key))
        .ok()
        .map(Duration::from_millis)
}

// ---------------------------------------------------------------------
// Results in the shape of the records
// ---------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn state(state: PhoneInfoState) -> &'static str {
    match state {
        PhoneInfoState::Empty => "Empty",
        PhoneInfoState::Basic => "Basic",
        PhoneInfoState::Extended => "Extended",
    }
}

/// The number of an application type; the original has 0 for none.
fn app_number(app: Option<FlashAppType>) -> u8 {
    app.map_or(0, FlashAppType::value)
}

fn common_record(info: &CommonPhoneInfo) -> Value {
    json!({
        "State": state(info.state),
        "App": app_number(info.app),
        "VersionMajor": info.version_major,
        "VersionMinor": info.version_minor,
        "ProtocolVersionMajor": info.protocol_version_major,
        "ProtocolVersionMinor": info.protocol_version_minor,
    })
}

fn boot_manager_record(info: &BootManagerPhoneInfo) -> Value {
    json!({
        "State": state(info.state),
        "App": app_number(info.app),
        "FlashAppVersionMajor": info.flash_app_version_major,
        "FlashAppVersionMinor": info.flash_app_version_minor,
        "FlashAppProtocolVersionMajor": info.flash_app_protocol_version_major,
        "FlashAppProtocolVersionMinor": info.flash_app_protocol_version_minor,
        "BootManagerVersionMajor": info.boot_manager_version_major,
        "BootManagerVersionMinor": info.boot_manager_version_minor,
        "BootManagerProtocolVersionMajor": info.boot_manager_protocol_version_major,
        "BootManagerProtocolVersionMinor": info.boot_manager_protocol_version_minor,
        "TransferSize": info.transfer_size,
        "MmosOverUsbSupported": info.mmos_over_usb_supported,
    })
}

fn flash_record(info: &FlashAppPhoneInfo) -> Value {
    json!({
        "State": state(info.state),
        "Firmware": info.firmware,
        "RKH": info.root_key_hash.as_deref().map(hex),
        "App": app_number(info.app),
        "FlashAppVersionMajor": info.flash_app_version_major,
        "FlashAppVersionMinor": info.flash_app_version_minor,
        "FlashAppProtocolVersionMajor": info.flash_app_protocol_version_major,
        "FlashAppProtocolVersionMinor": info.flash_app_protocol_version_minor,
        "TransferSize": info.transfer_size,
        "MmosOverUsbSupported": info.mmos_over_usb_supported,
        "SdCardSizeInSectors": info.sd_card_size_in_sectors,
        "WriteBufferSize": info.write_buffer_size,
        "EmmcSizeInSectors": info.emmc_size_in_sectors,
        "PlatformID": info.platform_id,
        "SecureFfuSupportedProtocolMask": info.secure_ffu_supported_protocol_mask,
        "AsyncSupport": info.async_support,
        "PlatformSecureBootEnabled": info.platform_secure_boot_enabled,
        "SecureFfuEnabled": info.secure_ffu_enabled,
        "JtagDisabled": info.jtag_disabled,
        "RdcPresent": info.rdc_present,
        "Authenticated": info.authenticated,
        "UefiSecureBootEnabled": info.uefi_secure_boot_enabled,
        "SecondaryHardwareKeyPresent": info.secondary_hardware_key_present,
        "IsBootloaderSecure": info.is_bootloader_secure,
    })
}

fn phone_info_record(info: &PhoneInfoAppPhoneInfo) -> Value {
    json!({
        "State": state(info.state),
        "Type": info.phone_type,
        "ProductCode": info.product_code,
        "Imei": info.imei,
        "App": app_number(info.app),
        "PhoneInfoAppVersionMajor": info.phone_info_app_version_major,
        "PhoneInfoAppVersionMinor": info.phone_info_app_version_minor,
        "PhoneInfoAppProtocolVersionMajor": info.phone_info_app_protocol_version_major,
        "PhoneInfoAppProtocolVersionMinor": info.phone_info_app_protocol_version_minor,
    })
}

fn gpt_record(gpt: &Gpt) -> Value {
    let partitions: Vec<Value> = gpt
        .partitions
        .iter()
        .map(|partition| {
            json!({
                "name": partition.name,
                "first": partition.first_sector(),
                "last": partition.last_sector(),
            })
        })
        .collect();
    json!({
        "len": gpt.buffer().len(),
        "sha256": sha256(gpt.buffer()),
        "partitions": partitions,
    })
}

fn bytes_record(bytes: &[u8]) -> Value {
    json!({ "len": bytes.len(), "sha256": sha256(bytes) })
}

fn log_record(lines: Vec<String>) -> Outcome {
    Ok(Got::Value(json!({ "lines": lines })))
}

fn counter_record(progress: &Progress<'_>) -> Value {
    json!({ "progress": progress.done(), "percentage": progress.percentage() })
}

/// A counter with the maximum that the step gave to the original, if it
/// gave one.
fn counter(step: &Value) -> Option<Progress<'static>> {
    step["progress_total"].as_u64().map(Progress::new)
}

// ---------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------

/// A step that every application takes. `None` when it is not one of those.
fn common_step(
    uefi: &mut NokiaUefi<ReplayTransport>,
    scenario: &UsbScenario,
    step: &Value,
) -> Option<Outcome> {
    Some(match text(step, "op") {
        "get_flash_app_type" => value(uefi.flash_app_type().map(FlashAppType::value)),
        "read_phone_info_common" => value(
            uefi.read_phone_info_common()
                .map(|info| common_record(&info)),
        ),
        "common_log" => log_record(uefi.common_info().log_lines()),
        "disable_reboot_timeout" => done(uefi.disable_reboot_timeout()),
        "hello" => done(uefi.hello()),
        "switch_to_flash_app" => mode(uefi.switch_to_flash_app()),
        "switch_to_phone_info_app" => mode(uefi.switch_to_phone_info_app()),
        "switch_to_boot_manager" => mode(uefi.switch_to_boot_manager()),
        "switch_to_mmos" => mode(uefi.switch_to_mmos()),
        "switch_to_normal_mode" => mode(uefi.switch_to_normal_mode()),
        "switch_to_mass_storage_mode" => mode(uefi.switch_to_mass_storage_mode()),
        "switch_to_reset" => mode(uefi.switch_to_reset()),
        "switch_to_emergency_mode" => mode(uefi.switch_to_emergency_mode()),
        "send_switch_command" => {
            let letter = text(step, "mode").as_bytes()[0];
            done(uefi.send_switch_command(letter))
        }
        "set_transfer_timeout" => {
            let limit = limit(step, "ms").expect("a time limit");
            done(uefi.set_transfer_timeout(limit))
        }
        "set_transfer_timeouts" => {
            done(uefi.set_transfer_timeouts(limit(step, "read_ms"), limit(step, "write_ms")))
        }
        "reset_device" => done(uefi.reset_device()),
        "execute" => value(
            uefi.execute(&bytes(scenario, step, "request"))
                .map(|answer| hex(&answer)),
        ),
        "send" => done(uefi.send(&bytes(scenario, step, "request"))),
        _ => return None,
    })
}

fn boot_manager_step(app: &mut BootManager<ReplayTransport>, step: &Value) -> Outcome {
    match text(step, "op") {
        "read_phone_info" => value(app.read_phone_info().map(|info| boot_manager_record(&info))),
        "log" => log_record(app.info().log_lines()),
        "read_gpt" => value(app.read_gpt().map(|gpt| gpt_record(&gpt))),
        "gpt_chunk" => {
            let size = number(step, "size") as u32;
            value(app.gpt_chunk(size).map(|chunk| bytes_record(&chunk)))
        }
        "reset_to_mass_storage_mode" => mode(app.reset_to_mass_storage_mode()),
        "continue_boot" => mode(app.continue_boot()),
        "provision_secure_boot_keys" => done(app.provision_secure_boot_keys(key_type(step))),
        "shutdown" => mode(app.shutdown()),
        "reset_phone" => mode(app.reset_phone()),
        "reset_phone_to_flash_mode" => mode(app.reset_phone_to_flash_mode()),
        "switch_to_phone_info_app_legacy" => mode(app.switch_to_phone_info_app_legacy()),
        other => panic!("the boot manager has no step {other}"),
    }
}

fn phone_info_step(app: &mut PhoneInfoApp<ReplayTransport>, step: &Value) -> Outcome {
    match text(step, "op") {
        "read_phone_info" => value(
            app.read_phone_info(flag(step, "extended"))
                .map(|info| phone_info_record(&info)),
        ),
        "log" => log_record(app.info().log_lines(audience(step))),
        "phone_info_text" => value(app.phone_info_text()),
        "read_phone_info_variable" => value(app.read_phone_info_variable(text(step, "name"))),
        "read_product_code" => value(app.read_product_code()),
        "continue_boot" => mode(app.continue_boot()),
        other => panic!("the phone info application has no step {other}"),
    }
}

/// A step of the flash application. The second value is the state of the
/// counter after the step, for the steps that count.
fn flash_step(
    app: &mut FlashApp<ReplayTransport>,
    scenario: &UsbScenario,
    step: &Value,
) -> (Outcome, Option<Value>) {
    let mut counted = None;
    let outcome = match text(step, "op") {
        "read_phone_info" => value(
            app.read_phone_info(flag(step, "extended"))
                .map(|info| flash_record(&info)),
        ),
        "log" => log_record(app.info().log_lines(audience(step))),
        // `CanReadGPT` of the original, which is what it reads before it
        // asks for the partition table: a silent phone counts as not locked.
        "is_bootloader_secure" => match app.read_phone_info(false) {
            Ok(info) => Ok(Got::Value(json!(info.is_bootloader_secure))),
            Err(Error::BadConnection(_)) => Ok(Got::Value(json!(false))),
            Err(error) => Err(error),
        },
        "read_gpt" => value(app.read_gpt().map(|gpt| gpt_record(&gpt))),
        "gpt_chunk" => {
            let size = number(step, "size") as u32;
            value(app.gpt_chunk(size).map(|chunk| bytes_record(&chunk)))
        }
        "read_param" => value(app.read_param(text(step, "name")).map(|value| hex(&value))),
        "read_string_param" => value(app.read_string_param(text(step, "name"))),
        "read_bitlocker_state" => value(app.read_bitlocker_state()),
        "read_security_flags" => value(app.read_security_flags()),
        "read_fuse_status" => value(app.read_fuse_status(fuse(text(step, "fuse")))),
        "read_current_charge_level" => value(app.read_current_charge_level()),
        "read_current_charge_current" => value(app.read_current_charge_current()),
        "read_security_status" => value(app.read_security_status().map(|status| {
            json!({
                "IsTestDevice": status.is_test_device,
                "PlatformSecureBootStatus": status.platform_secure_boot_status,
                "SecureFfuEfuseStatus": status.secure_ffu_efuse_status,
                "DebugStatus": status.debug_status,
                "RdcStatus": status.rdc_status,
                "AuthenticationStatus": status.authentication_status,
                "UefiSecureBootStatus": status.uefi_secure_boot_status,
                "CryptoHardwareKey": status.crypto_hardware_key,
            })
        })),
        "is_bootloader_unlocked" => value(app.is_bootloader_unlocked()),
        "flash_version" => value(app.flash_version().map(|version| {
            json!({
                "ApplicationMajor": version.application_major,
                "ApplicationMinor": version.application_minor,
                "ProtocolMajor": version.protocol_major,
                "ProtocolMinor": version.protocol_minor,
            })
        })),
        "read_secure_ffu_supported_protocol_mask" => {
            value(app.read_secure_ffu_supported_protocol_mask())
        }
        "terminal_response" => value(app.terminal_response().map(|response| {
            // The original has signed numbers for the entries.
            let entries: BTreeMap<String, String> = response
                .raw_entries
                .iter()
                .map(|(number, data)| ((*number as i32).to_string(), hex(data)))
                .collect();
            json!({
                "raw_entries": entries,
                "public_id": response.public_id.as_deref().map(hex),
                "root_key_hash": response.root_key_hash.as_deref().map(hex),
            })
        })),

        "write_param" => done(app.write_param(text(step, "name"), &bytes(scenario, step, "value"))),
        "reset_to_mass_storage_mode" => mode(app.reset_to_mass_storage_mode()),
        "send_ffu_header_v1" => done(app.send_ffu_header_v1(
            &bytes(scenario, step, "header"),
            FlashOptions(low_byte(step, "options")),
        )),
        "send_ffu_header_v2" => done(app.send_ffu_header_v2(
            number(step, "total") as u32,
            number(step, "offset") as u32,
            &bytes(scenario, step, "header"),
            FlashOptions(low_byte(step, "options")),
        )),
        "send_ffu_payload_v1" => done(app.send_ffu_payload_v1(
            &bytes(scenario, step, "payload"),
            low_byte(step, "progress"),
            FlashOptions(low_byte(step, "options")),
        )),
        "send_ffu_payload_v2" => done(app.send_ffu_payload_v2(
            &bytes(scenario, step, "payload"),
            low_byte(step, "progress"),
            FlashOptions(low_byte(step, "options")),
        )),
        "backup_partition_to_ram" => done(app.backup_partition_to_ram(text(step, "name"))),
        "load_mmos_binary" => done(app.load_mmos_binary(
            number(step, "total") as u32,
            number(step, "offset") as u32,
            flag(step, "skip_check"),
            &bytes(scenario, step, "part"),
        )),
        "erase_partition" => done(app.erase_partition(text(step, "name"))),
        "start_async_flash" => done(app.start_async_flash()),
        "end_async_flash" => done(app.end_async_flash()),
        "factory_reset" => done(app.factory_reset()),
        "provision_secure_boot_keys" => done(app.provision_secure_boot_keys(key_type(step))),
        "shutdown" => mode(app.shutdown()),
        "reset_phone" => mode(app.reset_phone()),
        "switch_to_phone_info_app_legacy" => mode(app.switch_to_phone_info_app_legacy()),
        "flash_sectors" => done(app.flash_sectors(
            number(step, "start") as u32,
            &bytes(scenario, step, "data"),
            low_byte(step, "progress"),
        )),
        // The text that the original has for an error code of the phone.
        "flash_error_text" => Err(Error::Flash(FlashError {
            code: number(step, "code") as u32,
        })),
        "write_gpt" => Gpt::parse(bytes(scenario, step, "gpt"))
            .map_err(Error::from)
            .and_then(|mut gpt| done(app.write_gpt(&mut gpt))),
        "flash_mmos" => {
            let image = bytes(scenario, step, "image");
            let length = u32::try_from(image.len()).expect("a small image");
            let mut progress = counter(step);
            let outcome = mode(app.flash_mmos(Cursor::new(image), length, progress.as_mut()));
            counted = progress.as_ref().map(counter_record);
            outcome
        }
        "flash_ffu" => {
            let image = Cursor::new(bytes(scenario, step, "ffu"));
            let reset = flag(step, "reset");
            let options = FlashOptions(low_byte(step, "options"));
            let mut progress = counter(step);
            let result = if step.get("partial").is_some() {
                let image = PartialFfuReader::new(image).expect("an image that was saved in part");
                Ffu::new(image)
                    .map_err(Error::from)
                    .and_then(|ffu| app.flash_ffu(ffu, reset, options, progress.as_mut()))
            } else {
                Ffu::new(image)
                    .map_err(Error::from)
                    .and_then(|ffu| app.flash_ffu(ffu, reset, options, progress.as_mut()))
            };
            counted = progress.as_ref().map(counter_record);
            result.map(Got::Mode)
        }
        "flash_raw_partition" => {
            let image = bytes(scenario, step, "image");
            let length = image.len() as u64;
            // The length of a compressed image is in its header.
            let known_length = step.get("unpacked_length").is_none().then_some(length);
            let mut progress = match text(step, "via") {
                "path_plain" => None,
                // What the original makes of a callback: a counter of the
                // sectors of the image.
                "path_callback" => Some(Progress::new(length / 0x200)),
                _ => counter(step),
            };
            // Without a table at hand the original reads it from the phone.
            let gpt = if step["gpt"].is_null() {
                app.read_gpt()
            } else {
                Gpt::parse(bytes(scenario, step, "gpt")).map_err(Error::from)
            };
            let outcome = gpt.and_then(|gpt| {
                done(app.flash_raw_partition(
                    &gpt,
                    text(step, "partition"),
                    Cursor::new(image),
                    known_length,
                    progress.as_mut(),
                ))
            });
            // The counter that the original makes itself cannot be seen.
            if !step["progress_total"].is_null() {
                counted = progress.as_ref().map(counter_record);
            }
            outcome
        }
        other => panic!("the flash application has no step {other}"),
    };
    (outcome, counted)
}

// ---------------------------------------------------------------------
// Comparing a step with that of the original
// ---------------------------------------------------------------------

/// Whether the last thing on the wire in a step was a read without an answer.
fn timed_out(outcome: &Value) -> bool {
    outcome["last_op"] == "timeout"
}

/// What the caller has to wait for after a step that changes the mode. The
/// original raises an event when the next application is on the same
/// connection; otherwise the phone comes back as another device.
fn expected_mode(op: &str, step: &Value, outcome: &Value) -> Option<ModeChange> {
    let announced = outcome["interface_changed"]
        .as_array()
        .expect("a list of interfaces");
    if let Some(interface) = announced.last() {
        assert_eq!(announced.len(), 1, "one announcement for a step");
        let app = match interface.as_str().expect("the name of an interface") {
            "Lumia_Flash" => FlashAppType::FlashApp,
            "Lumia_PhoneInfo" => FlashAppType::PhoneInfoApp,
            "Lumia_Bootloader" => FlashAppType::BootManager,
            other => panic!("unknown interface {other}"),
        };
        return Some(ModeChange::SameConnection(app));
    }
    let mode = match op {
        "switch_to_flash_app" | "reset_phone_to_flash_mode" => PhoneMode::Flash,
        "switch_to_phone_info_app" | "switch_to_phone_info_app_legacy" => PhoneMode::PhoneInfo,
        "switch_to_boot_manager" => PhoneMode::BootManager,
        "switch_to_mmos" | "flash_mmos" => PhoneMode::Mmos,
        "switch_to_normal_mode" | "continue_boot" => PhoneMode::Normal,
        "switch_to_mass_storage_mode" | "reset_to_mass_storage_mode" => PhoneMode::MassStorage,
        "switch_to_reset" | "reset_phone" => PhoneMode::Restart,
        "switch_to_emergency_mode" => PhoneMode::EmergencyDownload,
        "shutdown" => PhoneMode::Off,
        "flash_ffu" if flag(step, "reset") => PhoneMode::Restart,
        "flash_ffu" => return None,
        other => panic!("{other} does not change the mode"),
    };
    Some(ModeChange::Reconnect(mode))
}

/// Both sides came to a result.
fn check_value(
    context: &str,
    op: &str,
    step: &Value,
    outcome: &Value,
    got: Got,
    counted: Option<Value>,
) {
    let expected = &outcome["value"];
    match got {
        Got::Nothing if op == "flash_raw_partition" => {
            let counted = counted.unwrap_or(Value::Null);
            assert_eq!(&counted, expected, "{context}: counter");
        }
        Got::Nothing => assert!(
            expected.is_null(),
            "{context}: the original gave {expected}"
        ),
        Got::Value(value) => {
            // Information that the original could not read is an error here.
            assert_ne!(expected["State"], "Empty", "{context}: nothing was read");
            assert_eq!(&value, expected, "{context}");
        }
        Got::Mode(change) => {
            assert_eq!(change, expected_mode(op, step, outcome), "{context}: mode");
            if matches!(op, "flash_mmos" | "flash_ffu") {
                let counted = counted.unwrap_or(Value::Null);
                assert_eq!(&counted, expected, "{context}: counter");
            } else {
                assert!(
                    expected.is_null(),
                    "{context}: the original gave {expected}"
                );
            }
        }
    }
}

/// The original returned and the port gave an error: the cases in which the
/// original hides a failure.
fn check_stricter(context: &str, op: &str, outcome: &Value, error: &Error) {
    let silent = timed_out(outcome);
    let expected = &outcome["value"];
    let fits = match op {
        // The original returns nothing when the phone does not give the value.
        "execute"
        | "read_param"
        | "read_string_param"
        | "read_bitlocker_state"
        | "read_security_flags"
        | "read_fuse_status"
        | "read_current_charge_level"
        | "read_current_charge_current"
        | "read_security_status"
        | "is_bootloader_unlocked"
        | "flash_version"
        | "terminal_response"
        | "phone_info_text"
        | "read_phone_info_variable"
        | "read_product_code"
            if expected.is_null() =>
        {
            if silent {
                matches!(error, Error::BadConnection(_))
            } else {
                matches!(
                    error,
                    Error::BadAnswer | Error::NotSupported | Error::Unsupported(_)
                )
            }
        }
        // The original does not wait to see whether these were heard.
        "disable_reboot_timeout" | "erase_partition" | "factory_reset" | "shutdown" => {
            silent && matches!(error, Error::BadConnection(_))
        }
        // The original hands out empty information after a failure.
        "read_phone_info_common" | "read_phone_info" if expected["State"] == "Empty" => {
            silent && matches!(error, Error::BadConnection(_))
        }
        _ => false,
    };
    assert!(
        fits,
        "{context}: the original returned {expected}, the port fails with {error:?}"
    );
}

/// The code in a message such as `WriteParam: Error 0x0008`.
fn refusal_code(message: &str) -> Option<u16> {
    let (_, code) = message.split_once("Error 0x")?;
    u16::from_str_radix(code, 16).ok()
}

/// The original threw: the error of the port has to say the same.
fn check_error(context: &str, outcome: &Value, error: &Error) {
    let thrown = &outcome["error"];
    let kind = thrown["type"].as_str().expect("the type of an exception");
    let message = thrown["message"].as_str().unwrap_or_default();
    let sub_message = thrown["sub_message"].as_str().unwrap_or_default();
    let garbled = matches!(error, Error::BadAnswer | Error::NotSupported);

    let fits = match (kind, message) {
        // Refusals that have nothing to do with what the phone said last.
        ("System.InvalidOperationException", "Bootloader is not unlocked!") => {
            matches!(error, Error::BootloaderLocked)
        }
        ("System.InvalidOperationException", "Sequence contains no matching element") => {
            matches!(error, Error::PartitionNotFound(_))
        }
        ("System.InvalidOperationException", message) if message.ends_with("size is too big!") => {
            matches!(error, Error::ImageTooLarge(_))
        }
        (_, "Specified partition cannot be backupped to RAM") => {
            matches!(error, Error::InvalidArgument(_))
        }
        (_, "This FFU-image was only downloaded in part") => matches!(error, Error::PartialFfu),
        ("System.BadImageFormatException", _) => matches!(error, Error::InvalidArgument(_)),

        // Whatever the original made of a phone that stays silent.
        _ if timed_out(outcome) => matches!(error, Error::BadConnection(_)),

        ("WPinternals.BadConnectionException", _) => garbled,
        ("System.NotSupportedException", message) => match refusal_code(message) {
            Some(expected) => matches!(error, Error::Refused { code, .. } if *code == expected),
            None => matches!(error, Error::NotSupported),
        },
        ("System.InvalidOperationException", "Unable to read GPT!") => garbled,
        (_, "Flash failed!") if sub_message.starts_with("Error 0x") => {
            matches!(error, Error::Flash(flash) if flash.to_string() == sub_message)
        }
        (_, "Flash failed!") if sub_message.starts_with("Protocols not supported") => {
            matches!(error, Error::Unsupported(_))
        }
        (_, "Flash protocol v2 not supported") => matches!(error, Error::Unsupported(_)),
        (_, "Bad response from phone!") => garbled,
        (_, "Bad GPT") => matches!(error, Error::Gpt(_)),

        // The original crashed: on its arguments when it had sent nothing
        // yet, otherwise on what the phone answered.
        (
            "System.ArgumentException"
            | "System.ArgumentOutOfRangeException"
            | "System.IndexOutOfRangeException"
            | "System.NullReferenceException"
            | "System.DivideByZeroException"
            | "System.OverflowException",
            _,
        ) => {
            if outcome["last_op"].is_null() {
                matches!(error, Error::InvalidArgument(_))
            } else {
                garbled || matches!(error, Error::InvalidArgument(_))
            }
        }
        _ => panic!("{context}: the test does not know the failure {thrown} of the original"),
    };
    assert!(
        fits,
        "{context}: the original failed with {thrown}, the port with {error:?}"
    );
}

/// The answer of an unlocked phone to the question for its security state.
const UNLOCKED: &[u8] = b"NOKXFR\0\0\0\0\0\0\0\0\0\0\x08\x00\x01\x01\x00\x01\x00\x01\x01";

/// A step that the port does differently on purpose; the suite script says
/// why. Checks that the original still behaves as it says there, and for the
/// image that the original cuts off, that the port sends all of it.
fn check_difference(context: &str, scenario: &UsbScenario, step: &Value, outcome: &Value) {
    match text(step, "op") {
        // The original fails before it sends anything.
        "write_param" | "send_ffu_payload_v3" => {
            assert_eq!(outcome["ok"], false, "{context}");
            assert!(outcome["last_op"].is_null(), "{context}");
        }
        // The original crashes without a counter; the port does not need one.
        "flash_mmos" => {
            let crash = "System.NullReferenceException";
            assert_eq!(outcome["error"]["type"], crash, "{context}");
        }
        // The original sends empty messages until the phone stops answering;
        // the port does not start.
        "flash_ffu" => {
            assert_eq!(outcome["ok"], false, "{context}");
            assert!(timed_out(outcome), "{context}");
        }
        // The original takes the first piece of the unpacked image for all
        // of it.
        "flash_raw_partition" => {
            let unpacked = bytes(scenario, step, "unpacked");
            let written = outcome["written"].as_u64().expect("a number of bytes");
            assert_eq!(outcome["ok"], true, "{context}");
            assert!(
                written < unpacked.len() as u64,
                "{context}: the original sent the whole image after all"
            );

            let mut phone = ScriptedTransport::default();
            phone.answer(UNLOCKED).answer(b"NOKF\0\0\0\0".to_vec());
            let mut app = FlashApp::new(phone).expect("the time limits are set");
            let gpt = Gpt::parse(bytes(scenario, step, "gpt")).expect("a partition table");
            let image = Cursor::new(bytes(scenario, step, "image"));
            app.flash_raw_partition(&gpt, text(step, "partition"), image, None, None)
                .expect("the image is flashed");

            let phone = app.into_inner();
            let sent: Vec<u8> = phone.written()[1..]
                .iter()
                .flat_map(|message| message[0x40..].iter().copied())
                .collect();
            assert_eq!(
                sha256(&sent),
                sha256(&unpacked),
                "{context}: what the port sent"
            );
        }
        other => panic!("{context}: the test knows no difference for {other}"),
    }
}

/// Repeats a scenario and returns the number of steps that were compared.
fn replay(scenario: &UsbScenario) -> usize {
    let steps = scenario.args["steps"].as_array().expect("a list of steps");
    let outcomes = scenario.result.as_array().expect("a list of outcomes");
    assert_eq!(steps.len(), outcomes.len(), "{}", scenario.name);

    let mut app = App::connect(&scenario.call, scenario.replay());
    let mut compared = 0;
    let mut left_out = false;
    for (index, (step, outcome)) in steps.iter().zip(outcomes).enumerate() {
        let op = text(step, "op");
        let context = format!("{} step {} ({op})", scenario.name, index + 1);
        if step.get("port_differs").is_some() {
            // What the original sent in a step that the port does differently
            // cannot be repeated, so nothing may come after it.
            if !outcome["last_op"].is_null() {
                assert_eq!(index + 1, steps.len(), "{context}: has to be the last step");
                left_out = true;
            }
            check_difference(&context, scenario, step, outcome);
            continue;
        }

        let (result, counted) = match common_step(app.uefi(), scenario, step) {
            Some(result) => (result, None),
            None => match &mut app {
                App::Uefi(_) => panic!("{context}: unknown step"),
                App::BootManager(app) => (boot_manager_step(app, step), None),
                App::PhoneInfo(app) => (phone_info_step(app, step), None),
                App::Flash(app) => flash_step(app, scenario, step),
            },
        };

        match (outcome["ok"] == true, result) {
            (true, Ok(got)) => check_value(&context, op, step, outcome, got, counted),
            (true, Err(error)) => check_stricter(&context, op, outcome, &error),
            (false, Err(error)) => check_error(&context, outcome, &error),
            (false, Ok(_)) => panic!(
                "{context}: the original failed with {}, the port did not",
                outcome["error"]
            ),
        }
        assert_eq!(
            app.uefi().last_communication_failed(),
            outcome["comm_failed"] == true,
            "{context}: whether the last question stayed without an answer"
        );
        compared += 1;
    }
    let phone = app.into_inner();
    if !left_out {
        phone.finish();
    }
    compared
}

/// The counter of the original, which the port has to count like.
fn replay_progress(scenario: &UsbScenario) {
    let total = scenario.args["total"].as_u64().expect("a maximum");
    let steps = scenario.args["steps"].as_array().expect("a list of steps");
    let states = scenario.result.as_array().expect("a list of states");
    assert_eq!(steps.len(), states.len(), "{}", scenario.name);

    let mut progress = Progress::new(total);
    for (step, state) in steps.iter().zip(states) {
        progress.advance(step.as_u64().expect("a number of steps"));
        assert_eq!(&counter_record(&progress), state, "{}", scenario.name);
    }
}

#[test]
fn the_port_talks_like_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let scenarios = oracle.usb_scenarios("lumia-flashapp");
    let mut steps = 0;
    let mut different = Vec::new();
    for scenario in &scenarios {
        // Go on after a difference, so that one run shows all of them.
        let repeated = panic::catch_unwind(AssertUnwindSafe(|| {
            assert!(
                !scenario.failed(),
                "{}: the suite itself failed: {:?}",
                scenario.name,
                scenario.error_message
            );
            match scenario.call.as_str() {
                "uefi" | "bootmgr" | "flash" | "phoneinfo" => replay(scenario),
                "progress" => {
                    replay_progress(scenario);
                    0
                }
                other => panic!("{}: unknown call {other}", scenario.name),
            }
        }));
        match repeated {
            Ok(compared) => steps += compared,
            Err(_) => different.push(scenario.name.as_str()),
        }
    }
    assert!(
        different.is_empty(),
        "{} of {} scenarios differ: {different:?}",
        different.len(),
        scenarios.len()
    );
    println!(
        "lumia-flashapp: {} scenarios with {steps} steps repeated",
        scenarios.len()
    );
}
