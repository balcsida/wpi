//! Repeats the conversations that the original code had with a scripted
//! phone (suite `ms-ufp` of `rust/tools/oracle/usb-oracle.ps1`) and compares
//! what is sent and what comes out.
//!
//! A scenario names the method to call and its arguments. Some members of
//! the arguments say where the port does something else than the original on
//! purpose; see the suite script for what they mean.

use std::io::Cursor;

use ms_ufp::{
    AppType, BootOption, DeviceLogType, DeviceTargetingInfo, EfiTime, Error, FileInfo,
    FlashOptions, Guid, Mode, NextMode, PhoneInfo, UefiVariableAttributes, Ufp, select_pipes,
    status_message,
};
use wpi_bytes::hex;
use wpi_ffu::Ffu;
use wpi_test_oracle::{Oracle, ReplayTransport, UsbScenario, Value, flag, json, list, number};

type Phone<'a> = Ufp<&'a mut ReplayTransport>;

/// The name of an error, as the scenarios write it.
fn kind(error: &Error) -> String {
    match error {
        Error::Send(_) => "Send".to_owned(),
        Error::NoAnswer(_) => "NoAnswer".to_owned(),
        Error::NotSupported => "NotSupported".to_owned(),
        Error::NoValue => "NoValue".to_owned(),
        Error::BadAnswer(_) => "BadAnswer".to_owned(),
        Error::Rejected { code } => format!("Rejected(0x{code:04X})"),
        Error::FlashProtocolV2NotSupported => "FlashProtocolV2NotSupported".to_owned(),
        Error::NoFlashProtocol => "NoFlashProtocol".to_owned(),
        Error::ResetAfterFlash(_) => "ResetAfterFlash".to_owned(),
        Error::InvalidArgument(_) => "InvalidArgument".to_owned(),
        Error::Gpt(_) => "Gpt".to_owned(),
        Error::Ffu(_) => "Ffu".to_owned(),
        Error::Io(_) => "Io".to_owned(),
    }
}

fn hex_of(bytes: &[u8]) -> Value {
    Value::String(hex::encode_upper(bytes, ""))
}

/// The name that the original has for an application type.
fn app_type(value: AppType) -> String {
    match value {
        AppType::Min => "Min".to_owned(),
        AppType::Uefi => "UEFI".to_owned(),
        AppType::Boot => "BOOT".to_owned(),
        AppType::Max => "Max".to_owned(),
        AppType::Other(other) => other.to_string(),
    }
}

fn targeting(info: &DeviceTargetingInfo) -> Value {
    json!({
        "manufacturer": info.manufacturer,
        "family": info.family,
        "product_name": info.product_name,
        "product_version": info.product_version,
        "sku_number": info.sku_number,
        "baseboard_manufacturer": info.baseboard_manufacturer,
        "baseboard_product": info.baseboard_product,
    })
}

fn phone_info(info: &PhoneInfo) -> Value {
    json!({
        "app": info.app,
        "flash_app_version_major": info.flash_app_version_major,
        "flash_app_version_minor": info.flash_app_version_minor,
        "flash_app_protocol_version_major": info.flash_app_protocol_version_major,
        "flash_app_protocol_version_minor": info.flash_app_protocol_version_minor,
        "transfer_size": info.transfer_size,
        "mmos_over_usb_supported": info.mmos_over_usb_supported,
        "sd_card_size_in_sectors": info.sd_card_size_in_sectors,
        "write_buffer_size": info.write_buffer_size,
        "emmc_size_in_sectors": info.emmc_size_in_sectors,
        "platform_id": info.platform_id,
        "secure_ffu_supported_protocol_mask": info.secure_ffu_supported_protocol_mask,
        "async_support": info.async_support,
        "platform_secure_boot_enabled": info.platform_secure_boot_enabled,
        "secure_ffu_enabled": info.secure_ffu_enabled,
        "jtag_disabled": info.jtag_disabled,
        "rdc_present": info.rdc_present,
        "authenticated": info.authenticated,
        "uefi_secure_boot_enabled": info.uefi_secure_boot_enabled,
        "secondary_hardware_key_present": info.secondary_hardware_key_present,
        "targeting": info.targeting.as_ref().map(targeting),
        "largest_memory_region": info.largest_memory_region,
        "app_type": app_type(info.app_type),
        "boot_devices": info.boot_devices.iter().map(|device| json!({
            "sector_count": device.sector_count,
            "sector_size": device.sector_size,
            "flash_type": device.flash_type,
            "flash_index": device.flash_index,
            "unknown": device.unknown,
            "device_path": device.device_path,
        })).collect::<Vec<_>>(),
        "is_bootloader_secure": info.is_bootloader_secure,
    })
}

fn boot_options(options: &[BootOption]) -> Value {
    json!({
        "options": options.iter().map(|option| json!({
            "boot_order_index": option.boot_order_index,
            "boot_option": option.boot_option,
            "attributes": option.attributes.0,
            "description": option.description,
            "device_path": option.device_path,
            "command_line": option.command_line,
            "description_string_offset": option.description_string_offset,
            "device_path_string_offset": option.device_path_string_offset,
            "command_line_string_offset": option.command_line_string_offset,
            "total_size": option.total_size,
        })).collect::<Vec<_>>(),
    })
}

fn time(time: &EfiTime) -> Value {
    json!({
        "year": time.year,
        "month": time.month,
        "day": time.day,
        "hour": time.hour,
        "minute": time.minute,
        "second": time.second,
        "nanosecond": time.nanosecond,
        "timezone": time.timezone,
        "daylight": time.daylight,
    })
}

fn listing(entries: &[FileInfo]) -> Value {
    json!({
        "entries": entries.iter().map(|entry| json!({
            "size": entry.size,
            "file_size": entry.file_size,
            "physical_size": entry.physical_size,
            "create_time": time(&entry.create_time),
            "last_access_time": time(&entry.last_access_time),
            "modification_time": time(&entry.modification_time),
            "attribute": entry.attribute.0,
            "file_name": entry.file_name,
        })).collect::<Vec<_>>(),
    })
}

/// Checks what a command tells its caller to wait for.
fn left(scenario: &UsbScenario, next: NextMode) -> Value {
    assert_eq!(
        Some(format!("{next:?}").as_str()),
        scenario.args["next"].as_str(),
        "{}",
        scenario.name
    );
    Value::Null
}

/// Makes the call of a scenario. The result is in the form of the records.
fn call(scenario: &UsbScenario, ufp: &mut Phone) -> Result<Value, Error> {
    let args = &scenario.args;
    let text = |key: &str| {
        args[key]
            .as_str()
            .unwrap_or_else(|| panic!("{}: no text {key}", scenario.name))
    };
    let bytes = |key: &str| UsbScenario::hex(&args[key]);
    let small = |key: &str| u8::try_from(number(args, key)).expect("a byte");
    let word = |key: &str| u16::try_from(number(args, key)).expect("16 bits");
    let long = |key: &str| u32::try_from(number(args, key)).expect("32 bits");
    let guid = |key: &str| text(key).parse::<Guid>().expect("a GUID");

    Ok(match scenario.call.as_str() {
        // The transport of the test has no pipes. What is compared is the
        // choice that a real one has to make among the pipes of the device.
        "pipes" => {
            let addresses: Vec<u8> = list(args, "pipes")
                .iter()
                .map(|address| u8::try_from(address.as_u64().expect("an address")).expect("a byte"))
                .collect();
            match select_pipes(&addresses) {
                Some(pipes) => {
                    ufp.hello()?;
                    json!({ "out_pipe": pipes.output, "in_pipe": pipes.input })
                }
                // The original refuses the device and sends nothing.
                None => Value::Null,
            }
        }
        "execute" => hex_of(&ufp.execute(&bytes("request"))?),
        "send" => {
            ufp.send(&bytes("request"))?;
            Value::Null
        }

        "hello" => {
            ufp.hello()?;
            Value::Null
        }
        "relock" => {
            ufp.relock()?;
            Value::Null
        }
        "clear_screen" => {
            ufp.clear_screen()?;
            Value::Null
        }
        "telemetry_start" => {
            ufp.telemetry_start()?;
            Value::Null
        }
        "telemetry_end" => {
            ufp.telemetry_end()?;
            Value::Null
        }
        "display_custom_message" => {
            ufp.display_custom_message(text("message"), word("row"))?;
            Value::Null
        }
        "echo" => hex_of(&ufp.echo(&bytes("data"))?),

        "mass_storage" => left(scenario, ufp.mass_storage()?),
        "reboot" => left(scenario, ufp.reboot()?),
        "switch_to_ufp" => left(scenario, ufp.switch_to_ufp()?),
        "continue_boot" => left(scenario, ufp.continue_boot()?),
        "power_off" => left(scenario, ufp.power_off()?),
        "transition_to_ufp_boot_app" => left(scenario, ufp.transition_to_ufp_boot_app()?),
        "reset" => left(scenario, ufp.reset()?),
        "shutdown" => left(scenario, ufp.shutdown()?),

        "read_param" => hex_of(&ufp.read_param(text("param"))?),
        "read_string_param" => json!(ufp.read_string_param(text("param"))?),
        "read_public_id" => hex_of(&ufp.read_public_id()?),
        "read_root_key_hash" => hex_of(&ufp.read_root_key_hash()?),

        "read_app_type" => json!(app_type(ufp.read_app_type()?)),
        "read_reset_protection" => {
            let info = ufp.read_reset_protection()?;
            json!({
                "is_reset_protection_enabled": info.is_reset_protection_enabled,
                "major_version": info.major_version,
                "minor_version": info.minor_version,
            })
        }
        "read_bitlocker" => json!(ufp.read_bitlocker()?),
        "read_build_info" => json!(ufp.read_build_info()?),
        "read_current_boot_option" => json!(ufp.read_current_boot_option()?),
        "read_device_async_support" => json!(ufp.read_device_async_support()?),
        "read_device_platform_id" => json!(ufp.read_device_platform_id()?),
        "read_device_properties" => json!(ufp.read_device_properties()?),
        "read_device_target_info" => targeting(&ufp.read_device_target_info()?),
        "read_data_verify_speed" => json!(ufp.read_data_verify_speed()?),
        "read_device_id" => json!(ufp.read_device_id()?.to_string()),
        "read_emmc_test_result" => json!(ufp.read_emmc_test_result()?),
        "read_emmc_size" => json!(ufp.read_emmc_size()?),
        "read_emmc_write_speed" => json!(ufp.read_emmc_write_speed()?),
        "read_flash_app_info" => {
            let info = ufp.read_flash_app_info()?;
            json!({
                "protocol_major_version": info.protocol_major_version,
                "protocol_minor_version": info.protocol_minor_version,
                "implementation_major_version": info.implementation_major_version,
                "implementation_minor_version": info.implementation_minor_version,
            })
        }
        "read_flash_options" => json!(ufp.read_flash_options()?),
        "read_flashing_status" => json!(ufp.read_flashing_status()?),
        "read_secure_boot_status" => json!(ufp.read_secure_boot_status()?),
        "read_largest_memory_region" => json!(ufp.read_largest_memory_region()?),
        "read_mac_address" => json!(ufp.read_mac_address()?),
        "read_processor_manufacturer" => json!(ufp.read_processor_manufacturer()?),
        "read_sd_card_size" => json!(ufp.read_sd_card_size()?),
        "read_serial_number" => json!(ufp.read_serial_number()?.to_string()),
        "read_size_of_system_memory" => json!(ufp.read_size_of_system_memory()?),
        "read_transfer_size" => json!(ufp.read_transfer_size()?),
        "read_uefi_boot_flag" => json!(ufp.read_uefi_boot_flag()?),
        "read_unlock_id" => hex_of(&ufp.read_unlock_id()?),
        "read_usb_speed" => {
            let speed = ufp.read_usb_speed()?;
            json!({
                "current_usb_speed": speed.current_usb_speed,
                "max_usb_speed": speed.max_usb_speed,
            })
        }
        "read_write_buffer_size" => json!(ufp.read_write_buffer_size()?),
        "read_supported_ffu_protocol_info" => hex_of(&ufp.read_supported_ffu_protocol_info()?),
        "read_smbios_data" => hex_of(&ufp.read_smbios_data()?),
        "read_security_status" => hex_of(&ufp.read_security_status()?),
        "read_telemetry_log_size" => hex_of(&ufp.read_telemetry_log_size()?),
        "read_unlock_token_files" => hex_of(&ufp.read_unlock_token_files()?),

        "read_directory_entries_size" => {
            json!(ufp.read_directory_entries_size(text("partition"), text("directory"))?)
        }
        "read_file_size" => json!(ufp.read_file_size(text("partition"), text("file"))?),
        "read_uefi_variable_size" => {
            json!(ufp.read_uefi_variable_size(guid("guid"), text("name"))?)
        }
        "read_uefi_variable" => {
            let variable = ufp.read_uefi_variable(guid("guid"), text("name"), long("size"))?;
            json!({
                "attributes": variable.attributes.0,
                "data_size": variable.data_size,
                "data": hex_of(&variable.data),
            })
        }
        "read_log_size" => {
            let log = match text("log") {
                "Flashing" => DeviceLogType::Flashing,
                "Servicing" => DeviceLogType::Servicing,
                other => panic!("{}: unknown log {other}", scenario.name),
            };
            json!(ufp.read_log_size(log)?)
        }
        "read_mode_data" => {
            assert_eq!(text("mode"), "Diagnostic", "{}", scenario.name);
            json!(ufp.read_mode_data(Mode::Diagnostic)?)
        }
        "read_uefi_boot_options" => boot_options(&ufp.read_uefi_boot_options()?),

        "write_param" => {
            let answer = ufp.write_param(text("param"), &bytes("data"))?;
            assert_eq!(hex_of(&answer), args["answer"], "{}", scenario.name);
            Value::Null
        }
        "set_one_time_boot_sequence" => {
            ufp.set_one_time_boot_sequence(word("boot_entry_id"))?;
            Value::Null
        }
        "set_boot_option_as_first_entry" => {
            ufp.set_boot_option_as_first_entry(word("boot_entry_id"))?;
            Value::Null
        }
        "set_boot_option_as_last_entry" => {
            ufp.set_boot_option_as_last_entry(word("boot_entry_id"))?;
            Value::Null
        }
        "set_progress_bar" => {
            ufp.set_progress_bar(small("percentage"))?;
            Value::Null
        }
        "set_uefi_variable" => {
            ufp.set_uefi_variable(
                guid("guid"),
                text("name"),
                UefiVariableAttributes(long("attributes")),
                &bytes("data"),
            )?;
            Value::Null
        }

        "phone_info" => phone_info(ufp.phone_info()?),
        "phone_info_twice" => {
            let first = phone_info(ufp.phone_info()?);
            let second = phone_info(ufp.phone_info()?);
            json!({ "first": first, "second": second })
        }
        "read_gpt" => {
            let table = ufp.read_gpt()?;
            assert_eq!(
                u64::from(table.sector_size),
                number(args, "sector_size"),
                "{}",
                scenario.name
            );
            json!({
                "partitions": table.gpt.partitions.iter().map(|partition| json!({
                    "name": partition.name,
                    "first_sector": partition.first_sector(),
                    "last_sector": partition.last_sector(),
                    "attributes": partition.attributes,
                    "type_guid": partition.partition_type_guid.to_string(),
                    "guid": partition.partition_guid.to_string(),
                })).collect::<Vec<_>>(),
            })
        }
        "read_log" => json!(ufp.read_log()?),
        "directory_entries" => {
            listing(&ufp.directory_entries(text("partition"), text("directory"))?)
        }

        "flash_sectors" => {
            ufp.flash_sectors(
                long("start_sector"),
                &bytes("data"),
                small("target_device"),
                small("progress"),
            )?;
            Value::Null
        }
        "send_ffu_header_v1" => {
            ufp.send_ffu_header_v1(&bytes("header"), small("progress"), small("options"))?;
            Value::Null
        }
        "send_ffu_header_v2" => {
            ufp.send_ffu_header_v2(
                long("total_header_length"),
                long("offset_for_this_part"),
                &bytes("header_part"),
                small("progress"),
                small("options"),
            )?;
            Value::Null
        }
        "send_ffu_payload_v1" => {
            ufp.send_ffu_payload_v1(&bytes("chunk"), small("progress"), small("options"))?;
            Value::Null
        }
        "send_ffu_payload_v2" => {
            ufp.send_ffu_payload_v2(&bytes("chunks"), small("progress"), small("options"))?;
            Value::Null
        }
        "send_ffu_payload_v3" => {
            ufp.send_ffu_payload_v3(
                &bytes("chunks"),
                long("write_descriptor_index"),
                long("crc"),
                small("progress"),
                small("options"),
            )?;
            Value::Null
        }
        "flash_ffu" => {
            let image = scenario.blob(text("ffu"));
            let ffu = Ffu::new(Cursor::new(image)).expect("the image of the scenario is an FFU");
            if flag(args, "info_first") {
                ufp.phone_info()?;
            }
            let options = FlashOptions {
                header_options: small("header_options"),
                reset_afterwards: flag(args, "reset_afterwards"),
            };
            let mut seen = Vec::new();
            let mut progress = |done: u64, total: u64| seen.push(json!([done, total]));
            let next = ufp.flash_ffu(ffu, options, Some(&mut progress))?;
            json!({ "progress": seen, "next": next.map(|next| format!("{next:?}")) })
        }

        other => panic!("{}: no test for the call {other}", scenario.name),
    })
}

/// What the port has to return: what the original returned, or what the
/// scenario says instead.
fn expected(scenario: &UsbScenario) -> Value {
    if let Some(instead) = scenario.args.get("rust_result") {
        return instead.clone();
    }
    // The original leaves the NULs that end a text in it; the port cuts them off.
    let mut expected = scenario.result.clone();
    let texts: &[(&str, &[&str])] = match scenario.call.as_str() {
        "read_uefi_boot_options" => &[("options", &["description", "device_path", "command_line"])],
        "directory_entries" => &[("entries", &["file_name"])],
        _ => &[],
    };
    for (list, members) in texts {
        for item in expected[*list].as_array_mut().into_iter().flatten() {
            for member in *members {
                if let Some(text) = item[*member].as_str() {
                    item[*member] = json!(text.trim_end_matches('\0'));
                }
            }
        }
    }
    expected
}

/// Compares the texts of the result codes with those of the original.
fn check_status_messages(scenario: &UsbScenario) {
    let messages = &scenario.result["messages"];
    let default = scenario.result["default"].as_str().expect("a default text");
    let mut named = 0;
    for code in number(&scenario.args, "first")..number(&scenario.args, "limit") {
        let code = u16::try_from(code).expect("a code has 16 bits");
        let expected = match messages[format!("0x{code:04X}")].as_str() {
            Some(message) => {
                named += 1;
                message
            }
            None => default,
        };
        assert_eq!(status_message(code), expected, "code 0x{code:04X}");
    }
    assert_eq!(
        named,
        messages.as_object().expect("the named codes").len(),
        "a code outside the range has a text"
    );
}

/// How the scenarios came out.
#[derive(Default)]
struct Tally {
    /// The port returned what the original returned.
    same: usize,
    /// The original threw and the port returned the error that was expected.
    failed_like_the_original: usize,
    /// The original returned null or a default, and the port an error.
    error_for_no_result: usize,
    /// The port returned something else, as the scenario says.
    other_result: usize,
    /// The port refused what the original sent.
    refused: usize,
    /// The original never gets as far as the phone.
    not_compared: usize,
}

#[test]
fn conversations_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let scenarios = oracle.usb_scenarios("ms-ufp");
    let mut tally = Tally::default();
    for scenario in &scenarios {
        let mut phone = scenario.replay();
        let args = &scenario.args;

        if scenario.call == "status_message" {
            check_status_messages(scenario);
            phone.finish();
            tally.same += 1;
            continue;
        }
        if args.get("original_sends_nothing").is_some() {
            assert!(scenario.failed(), "{}", scenario.name);
            assert_eq!(phone.remaining(), 0, "{}", scenario.name);
            tally.not_compared += 1;
            continue;
        }

        let mut ufp = Ufp::new(&mut phone);
        let result = call(scenario, &mut ufp);
        let wanted_error = args.get("rust_error").and_then(Value::as_str);
        match (&result, wanted_error) {
            (Ok(value), None) => {
                assert!(
                    !scenario.failed() || args.get("rust_result").is_some(),
                    "{}: the original failed with {:?}, the port returned {value}",
                    scenario.name,
                    scenario.error_type
                );
                assert_eq!(*value, expected(scenario), "{}", scenario.name);
            }
            (Err(error), Some(wanted)) => {
                assert_eq!(kind(error), wanted, "{}: {error}", scenario.name);
            }
            (Ok(value), Some(wanted)) => {
                panic!(
                    "{}: the port returned {value} where {wanted} is expected",
                    scenario.name
                )
            }
            (Err(error), None) => panic!("{}: the port failed: {error}", scenario.name),
        }

        if args.get("port_refuses").is_some() {
            // The original went on to send what the port refuses to.
            assert!(
                matches!(result, Err(Error::InvalidArgument(_))),
                "{}",
                scenario.name
            );
            assert!(phone.remaining() > 0, "{}", scenario.name);
            tally.refused += 1;
            continue;
        }
        phone.finish();

        if args.get("rust_result").is_some() {
            tally.other_result += 1;
        } else if result.is_ok() {
            tally.same += 1;
        } else if scenario.failed() {
            tally.failed_like_the_original += 1;
        } else {
            tally.error_for_no_result += 1;
        }
    }
    println!(
        "{} conversations with the flashing application repeated like the original: \
         {} with the same result, {} that fail in both, {} where the original returns \
         null or a default and the port an error, {} with another result on purpose, \
         {} that the port refuses to send, {} that the original cannot send",
        scenarios.len(),
        tally.same,
        tally.failed_like_the_original,
        tally.error_for_no_result,
        tally.other_result,
        tally.refused,
        tally.not_compared
    );
}
