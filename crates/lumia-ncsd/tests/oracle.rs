//! Repeats the conversations that the original code had with a scripted
//! phone (suite `lumia-ncsd` of `rust/tools/oracle/usb-oracle.ps1`) and
//! compares what is sent and what comes out.

use std::time::Duration;

use lumia_ncsd::{DeviceMode, Error, NokiaCareSuite, Params};
use wpi_bytes::hex::encode_upper;
use wpi_test_oracle::{Oracle, ReplayTransport, UsbScenario, Value, json, sha256};
use wpi_transport::TransportError;

type Phone<'a> = NokiaCareSuite<&'a mut ReplayTransport>;

/// The parameters of a step, in the order in which the original was given them.
fn params(step: &Value) -> Params {
    let mut params = Params::new();
    for parameter in step["params"].as_array().into_iter().flatten() {
        let name = parameter["name"].as_str().expect("a name");
        if let Some(number) = parameter.get("int").or_else(|| parameter.get("long")) {
            params.set(name, number.as_i64().expect("a whole number"));
        } else if let Some(text) = parameter.get("text") {
            params.set(name, text.as_str().expect("a text"));
        } else if let Some(bytes) = parameter.get("bytes") {
            params.set(name, UsbScenario::hex(bytes));
        } else if let Some(flag) = parameter.get("bool") {
            params.set(name, flag.as_bool().expect("a flag"));
        } else {
            panic!("parameter {name} has no value");
        }
    }
    params
}

fn hex(bytes: &[u8]) -> Value {
    json!({ "hex": encode_upper(bytes, "") })
}

fn limit(step: &Value, name: &str) -> Option<Duration> {
    // The original leaves a direction alone when it is given a negative number.
    step[name].as_u64().map(Duration::from_millis)
}

fn number<T: TryFrom<u64>>(step: &Value, name: &str) -> T {
    step[name]
        .as_u64()
        .and_then(|number| T::try_from(number).ok())
        .unwrap_or_else(|| panic!("{name} is not a number that fits"))
}

/// Makes the call of one step and returns the result in the form in which
/// the suite script recorded the result of the original.
fn run(phone: &mut Phone, step: &Value) -> Result<Value, Error> {
    let call = step["call"].as_str().expect("a call");
    let method = step["method"].as_str().unwrap_or_default();
    let element = step["element"].as_str().unwrap_or_default();
    let name = step["name"].as_str().unwrap_or_default();
    let params = params(step);

    Ok(match call {
        // The generic functions.
        "execute" | "execute_async_without_params" => {
            phone.execute(method, &params)?;
            Value::Null
        }
        "send" => {
            phone.send(method, &params)?;
            Value::Null
        }
        "execute_result" => json!(phone.execute_result(method, &params)?.raw_text()),
        "execute_string" => json!(phone.execute_string(method, &params, element)?),
        "execute_integer" => {
            json!({ "value": phone.execute_integer(method, &params, element)?, "present": true })
        }
        "execute_bytes" => hex(&phone.execute_bytes(method, &params, element)?),
        "execute_boolean" => json!(phone.execute_boolean(method, &params, element)?),
        "execute_single_value" => json!(phone.execute_single_value(method, &params)?),
        "execute_single_boolean" => json!(phone.execute_single_boolean(method, &params)?),
        "execute_string_list" => {
            json!({ "list": phone.execute_string_list(method, &params, element)? })
        }

        // The functions of the original that answer through a callback. The
        // port has no callbacks; the same request is made with the generic
        // functions, and the value is taken the way the original takes it.
        "async_token" | "async_string" => match step.get("element") {
            Some(_) => json!(phone.execute_value(method, &params, element)?.raw_text()),
            None => {
                phone.request(method, &params)?;
                Value::Null
            }
        },
        "async_boolean" => {
            let flag = phone.execute_value(method, &params, element)?.as_bool();
            json!(flag.ok_or_else(|| Error::WrongType {
                element: element.to_owned(),
                expected: "a flag",
            })?)
        }
        "async_bytes" => json!(encode_upper(
            &phone.execute_bytes(method, &params, element)?,
            ""
        )),
        "async_integer" => json!(phone.execute_integer(method, &params, element)?),

        // The requests of the application.
        "operator_name" => json!(phone.operator_name()?),
        "manufacturer_model_name" => json!(phone.manufacturer_model_name()?),
        "product_code" => json!(phone.product_code()?),
        "firmware_version" => json!(phone.firmware_version()?),
        "hardware_version" => json!(phone.hardware_version()?),
        "serial_number" => {
            let subscription = step
                .get("subscription")
                .map(|_| number(step, "subscription"));
            json!(phone.serial_number(subscription)?)
        }
        "public_id" => hex(&phone.public_id()?),
        "bluetooth_address" => hex(&phone.bluetooth_address()?),
        "wlan_mac_address" => hex(&phone.wlan_mac_address(number(step, "number"))?),
        "production_done" => json!(phone.production_done()?),
        "security_mode" => json!(phone.security_mode()?),
        "bootloader_security_enabled" => json!(phone.bootloader_security_enabled()?),
        "simlock_active" => json!(phone.simlock_active()?),
        "uefi_certificate_status" => {
            let status = phone.uefi_certificate_status()?;
            json!({
                "BootPolicy": status.boot_policy,
                "Db": status.db,
                "Dbx": status.dbx,
                "Kek": status.kek,
                "Pk": status.pk,
            })
        }
        "product_type" => json!(phone.product_type()?),
        "platform_secure_boot_enabled" => json!(phone.platform_secure_boot_enabled()?),
        "secure_ffu_enabled" => json!(phone.secure_ffu_enabled()?),
        "debug_disabled" => json!(phone.debug_disabled()?),
        "shk_enabled" => json!(phone.shk_enabled()?),
        "certificate_available" => json!(phone.certificate_available(name)?),
        "test_mode_boot_methods" => json!({ "list": phone.test_mode_boot_methods()? }),
        "supported_log_files" => json!({ "list": phone.supported_log_files()? }),
        "log_file_size" => json!(phone.log_file_size(name)?),
        "read_log_file_part" => {
            let part =
                phone.read_log_file_part(name, number(step, "offset"), number(step, "size"))?;
            json!({ "reported": true, "hex": encode_upper(&part, "") })
        }
        "read_log_file" => {
            let log = phone.read_log_file(name)?;
            json!({
                "size": log.size,
                "complete": log.is_complete(),
                "length": log.data.len(),
                "sha256": sha256(&log.data),
            })
        }
        "terminal_challenge" => {
            let response = phone.terminal_challenge()?;
            let entries: Vec<Value> = response
                .entries()
                .map(|(number, data)| json!({ "number": number, "hex": encode_upper(data, "") }))
                .collect();
            json!({
                "public_id": response.public_id().map(|id| encode_upper(id, "")),
                "root_key_hash": response.root_key_hash().map(|hash| encode_upper(hash, "")),
                "entries": entries,
            })
        }
        "write_nv_data" => {
            phone.write_nv_data(number(step, "id"), &UsbScenario::hex(&step["data"]))?;
            Value::Null
        }
        "read_nv_data" => hex(&phone.read_nv_data(number(step, "id"))?),
        "set_device_mode" => {
            let mode = match step["mode"].as_str().expect("a mode") {
                "Normal" => DeviceMode::Normal,
                "Flash" => DeviceMode::Flash,
                "PowerOff" => DeviceMode::PowerOff,
                other => panic!("no such mode: {other}"),
            };
            assert_eq!(mode.name(), step["mode"]);
            phone.set_device_mode(mode)?;
            Value::Null
        }
        "switch_to_flash_mode" => {
            phone.switch_to_flash_mode()?;
            Value::Null
        }
        "reboot" => {
            phone.reboot()?;
            Value::Null
        }
        "power_off" => {
            phone.power_off()?;
            Value::Null
        }

        // What the original has from its base class.
        "set_transfer_timeout" => {
            let both = limit(step, "ms");
            phone.set_transfer_timeouts(both, both)?;
            Value::Null
        }
        "set_transfer_timeouts" => {
            phone.set_transfer_timeouts(limit(step, "read_ms"), limit(step, "write_ms"))?;
            Value::Null
        }
        "reset_pipes" => {
            phone.reset_pipes()?;
            Value::Null
        }
        other => panic!("no test for the call {other}"),
    })
}

/// Whether the original returned nothing, where the port gives an error
/// that says why.
fn original_had_nothing(call: &str, expected: &Value) -> bool {
    match call {
        // The original does not look at the answer of these.
        "execute" | "execute_async_without_params" | "write_nv_data" => true,
        // It returns 0 when the value is not there.
        "execute_integer" => expected["value"] == 0 && expected["present"] != true,
        "read_log_file_part" => expected["reported"] == false,
        // It returns a response without entries for bytes that are none.
        "terminal_challenge" => {
            expected.is_null() || expected["entries"].as_array().is_some_and(Vec::is_empty)
        }
        _ => expected.is_null(),
    }
}

/// Whether an error of the port is the counterpart of an exception of the original.
fn same_failure(call: &str, error: &Error, exception: &str) -> bool {
    match exception {
        "MadWizard.WinUSBNet.USBException" => {
            matches!(error, Error::BadConnection(TransportError::Timeout))
        }
        "System.Text.Json.JsonReaderException" => matches!(error, Error::BadJson(_)),
        "System.ArgumentException" | "System.OverflowException" if call == "terminal_challenge" => {
            matches!(error, Error::BadTerminalResponse)
        }
        // The original cannot add its own parameter.
        "System.ArgumentException" => matches!(error, Error::ReservedParameter),
        // A value of the wrong kind, a missing value where the original does not
        // check, a null where it expects a text.
        "System.InvalidOperationException"
        | "System.FormatException"
        | "System.Collections.Generic.KeyNotFoundException"
        | "System.Management.Automation.RuntimeException" => {
            error.is_not_reported() && !matches!(error, Error::BadTerminalResponse)
        }
        other => panic!("no counterpart for the exception {other}"),
    }
}

fn check(
    context: &str,
    step: &Value,
    got: Result<Value, Error>,
    expected: &Value,
    exception: Option<&str>,
) {
    let call = step["call"].as_str().expect("a call");
    let (expected, exception) = if call.starts_with("async_") {
        if step.get("element").is_none() {
            // Without the name of a value the original calls back with nothing
            // and then fails on the thread pool. The request is all there is to compare.
            assert!(got.is_ok(), "{context}: {got:?}");
            assert_eq!(expected["callbacks"], 1, "{context}");
            assert!(expected["value"].is_null(), "{context}");
            return;
        }
        (&expected["value"], expected["failure"].as_str())
    } else {
        (expected, exception)
    };

    match (got, exception) {
        (Ok(got), None) => {
            if call == "execute_integer" {
                assert_ne!(
                    expected["present"], false,
                    "{context}: the original had no value"
                );
                assert_eq!(got["value"], expected["value"], "{context}");
            } else {
                assert_eq!(&got, expected, "{context}");
            }
        }
        (Err(error), Some(exception)) => assert!(
            same_failure(call, &error, exception),
            "{context}: {error:?} where the original threw {exception}"
        ),
        (Err(error), None) => assert!(
            error.is_not_reported() && original_had_nothing(call, expected),
            "{context}: {error:?} where the original returned {expected}"
        ),
        (Ok(got), Some(exception)) => {
            panic!("{context}: {got} where the original threw {exception}")
        }
    }
}

#[test]
fn conversations_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let scenarios = oracle.usb_scenarios("lumia-ncsd");
    let mut calls = 0;
    for scenario in &scenarios {
        let mut transport = scenario.replay();
        let mut phone = NokiaCareSuite::new(&mut transport).expect("time limits are set");
        if scenario.call == "session" {
            if let Some(first) = scenario.args["first_id"].as_i64() {
                phone.set_next_message_id(i32::try_from(first).expect("32 bits"));
            }
            let steps = scenario.args["steps"].as_array().expect("steps");
            let outcomes = scenario.result["steps"].as_array().expect("outcomes");
            assert_eq!(steps.len(), outcomes.len(), "{}", scenario.name);
            for (index, (step, outcome)) in steps.iter().zip(outcomes).enumerate() {
                let context = format!("{} step {}", scenario.name, index + 1);
                let got = run(&mut phone, step);
                check(
                    &context,
                    step,
                    got,
                    &outcome["result"],
                    outcome["error"].as_str(),
                );
                calls += 1;
            }
        } else {
            assert_eq!(scenario.call, scenario.args["call"], "{}", scenario.name);
            let got = run(&mut phone, &scenario.args);
            check(
                &scenario.name,
                &scenario.args,
                got,
                &scenario.result,
                scenario.error_type.as_deref(),
            );
            calls += 1;
        }
        transport.finish();
    }
    println!(
        "{} conversations with a running phone ({calls} calls) repeated like the original",
        scenarios.len()
    );
}
