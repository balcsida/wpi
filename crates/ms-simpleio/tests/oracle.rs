//! Repeats the conversations that the original code had with a scripted
//! phone (suite `ms-simpleio` of `rust/tools/oracle/usb-oracle.ps1`) and
//! compares what is sent and what comes out.

use std::time::Duration;

use ms_simpleio::{DeviceId, Error, SimpleIo, SioOpcode, select_pipes};
use wpi_bytes::hex::encode_upper;
use wpi_bytes::text::utf16le_bytes;
use wpi_test_oracle::{Oracle, ReplayTransport, UsbScenario, Value, json, sha256};
use wpi_transport::{Transport, TransportError};

type Phone<'a> = SimpleIo<EndedWithReset<'a>>;

/// The phone of the original, with one difference that is on purpose: the
/// original ends a transfer with "skip", which lets the phone boot. This
/// crate sends "reset", like Microsoft's own library. The original never
/// sends that, so this cannot hide another difference.
struct EndedWithReset<'a>(&'a mut ReplayTransport);

impl Transport for EndedWithReset<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data == [u8::from(SioOpcode::Reset)] {
            self.0.write(&[u8::from(SioOpcode::Skip)])
        } else {
            self.0.write(data)
        }
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buffer)
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> Result<(), TransportError> {
        self.0.set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> Result<(), TransportError> {
        self.0.flush_input()
    }

    fn reset_pipes(&mut self) -> Result<(), TransportError> {
        self.0.reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<(), TransportError> {
        self.0
            .control_out(request_type, request, value, index, data)
    }
}

/// Size of the buffer that the original reads the servicing logs into.
const LOG_BUFFER_SIZE: usize = 262_144;

/// The test data of the suite script: byte `i` is `(i * 7 + seed) % 251`.
fn pattern(count: usize, seed: usize) -> Vec<u8> {
    (0..count)
        .map(|index| ((index * 7 + seed) % 251) as u8)
        .collect()
}

fn number<T: TryFrom<u64>>(step: &Value, name: &str) -> T {
    step[name]
        .as_u64()
        .and_then(|number| T::try_from(number).ok())
        .unwrap_or_else(|| panic!("{name} is not a number that fits"))
}

fn hex(bytes: &[u8]) -> String {
    encode_upper(bytes, "")
}

fn id_record(id: &DeviceId) -> Value {
    json!({
        "position": id.position,
        "id": id.id.to_string(),
        "supports_fast_flash": id.supports_fast_flash,
        "supports_compat_fast_flash": id.supports_compat_fast_flash,
        "client_version": id.client_version,
        "device_unique_id": id.device_unique_id.to_string(),
        "friendly_name_utf16": hex(&utf16le_bytes(&id.friendly_name)),
    })
}

/// The bytes of a raw request. The original can be told to send only the
/// start of an array.
fn request(step: &Value) -> Vec<u8> {
    let mut request = UsbScenario::hex(&step["request"]);
    if step.get("length").is_some() {
        request.truncate(number(step, "length"));
    }
    request
}

/// The sizes of the reads that take `count` bytes from the disk.
fn part_sizes(step: &Value) -> Vec<usize> {
    let count: usize = number(step, "count");
    let transfer_size: usize = number(step, "transfer_size");
    (0..count)
        .step_by(transfer_size)
        .map(|start| transfer_size.min(count - start))
        .collect()
}

/// Makes the call of one step and returns the result in the form in which
/// the suite script recorded the result of the original.
fn run(phone: &mut Phone, step: &Value) -> Result<Value, Error> {
    let call = step["call"].as_str().expect("a call");
    Ok(match call {
        "execute_raw" => json!({ "hex": hex(&phone.execute_raw(&request(step))?) }),
        "send_raw" => {
            phone.send_raw(&request(step))?;
            Value::Null
        }
        "id" => id_record(&phone.id()?),
        "id_v2" => id_record(&phone.id_v2()?),
        "continue_boot" => {
            phone.continue_boot()?;
            json!(true)
        }
        "enter_mass_storage" => {
            phone.enter_mass_storage()?;
            json!(true)
        }
        "clear_id_override" => {
            phone.clear_id_override()?;
            json!(true)
        }
        "end_transfer" => json!(phone.end_transfer()?),
        // The original is not finished: it sends the command and nothing of
        // the file.
        "flash_data_file" => {
            phone.send_raw(&[u8::from(SioOpcode::File)])?;
            Value::Null
        }
        "reboot" => {
            phone.reboot()?;
            Value::Null
        }
        "read_disk_info" => {
            let info = phone.read_disk_info()?;
            json!({
                // The original takes this number as a signed one.
                "transfer_size": info.transfer_size.cast_signed(),
                "block_size": info.block_size,
                "last_block": info.last_block,
            })
        }
        "read_disk" => {
            let mut buffer = vec![0u8; number(step, "count")];
            phone.read_disk(
                number(step, "disk_offset"),
                &mut buffer,
                number(step, "transfer_size"),
            )?;
            json!({
                "length": buffer.len(),
                "sha256": sha256(&buffer),
                "surroundings_intact": true,
            })
        }
        "write_disk" => {
            let data = pattern(number(step, "count"), number(step, "seed"));
            phone.write_disk(
                number(step, "disk_offset"),
                &data,
                number(step, "transfer_size"),
            )?;
            json!(true)
        }
        "serial_number" => json!(phone.serial_number()?.to_string()),
        "set_boot_mode" => {
            let profile = step["profile"].as_str().expect("a profile name");
            json!(phone.set_boot_mode(number(step, "mode"), profile)?)
        }
        "device_version" => json!({ "hex": hex(&phone.device_version()?) }),
        "is_command_available" => {
            let command = SioOpcode::from_byte(number(step, "command")).expect("a command");
            json!(phone.is_command_available(command)?)
        }
        "servicing_logs" => {
            let logs = phone.servicing_logs()?;
            json!({ "length": logs.len(), "sha256": sha256(&logs) })
        }
        "device_unlock_id" => {
            let ids = phone.device_unlock_id()?;
            json!({
                "unlock_id": hex(&ids.unlock_id),
                "oem_id": hex(&ids.oem_id),
                "platform_id": hex(&ids.platform_id),
            })
        }
        "relock_device_unlock_id" => {
            phone.relock_device_unlock_id()?;
            Value::Null
        }
        "unlock_token_files" => json!({ "files": phone.unlock_token_files()? }),
        "write_unlock_token_file" => {
            let data = pattern(number(step, "size"), number(step, "seed"));
            // A number that does not fit the port's type is too high in any case.
            let id = step["id"]
                .as_u64()
                .map_or(u32::MAX, |id| u32::try_from(id).unwrap_or(u32::MAX));
            phone.write_unlock_token_file(id, &data)?;
            Value::Null
        }
        "bitlocker_state" => json!(phone.bitlocker_state()?),
        other => panic!("no test for the call {other}"),
    })
}

/// Whether an error of the port stands for a "no" of the original, which
/// has no exception for it.
fn original_said_no(step: &Value, error: &Error, expected: &Value) -> bool {
    let call = step["call"].as_str().expect("a call");
    match error {
        Error::NotAcknowledged(_) => {
            matches!(
                call,
                "continue_boot" | "enter_mass_storage" | "clear_id_override"
            ) && expected == false
        }
        Error::WriteIncomplete { expected: sent, .. } => {
            call == "write_disk" && expected == false && *sent == number::<u64>(step, "count")
        }
        // The original swallows the failed read and returns no answer.
        Error::BadConnection(TransportError::Timeout) => {
            call == "execute_raw" && expected.is_null()
        }
        _ => false,
    }
}

/// Whether an error of the port is the counterpart of an exception of the original.
fn same_failure(call: &str, error: &Error, exception: &str, message: &str) -> bool {
    match exception {
        "MadWizard.WinUSBNet.USBException" => {
            matches!(error, Error::BadConnection(TransportError::Timeout))
        }
        // The original swallows the failed read of an answer and then trips
        // over the answer that is not there.
        "System.ArgumentNullException" | "System.NullReferenceException" => {
            matches!(error, Error::BadConnection(TransportError::Timeout))
        }
        // The number of the file is too high or the file too large.
        "System.ArgumentException" if call == "write_unlock_token_file" => {
            matches!(error, Error::InvalidArgument(_))
        }
        // The name of the profile is too long.
        "System.ComponentModel.Win32Exception" => matches!(error, Error::InvalidArgument(_)),
        // An answer that is too short for what it has to hold, or a name
        // with a length that cannot be.
        "System.ArgumentException"
        | "System.IO.EndOfStreamException"
        | "System.IO.IOException"
        | "System.FormatException"
        | "System.IndexOutOfRangeException" => matches!(error, Error::BadAnswer),
        "System.Exception" => match error {
            Error::CommandNotAvailable(_) => message == "Command not available",
            Error::Status { status, .. } => {
                message.starts_with("Error while ") && message.ends_with(&format!(", {status}"))
            }
            _ => false,
        },
        other => panic!("no counterpart for the exception {other}"),
    }
}

fn check(
    context: &str,
    step: &Value,
    got: Result<Value, Error>,
    expected: &Value,
    exception: Option<&str>,
    message: Option<&str>,
) {
    let call = step["call"].as_str().expect("a call");
    if step["garbled"] == true {
        // The answer is too short. The original goes on as if the missing
        // bytes were zeros; whatever comes out of that, the port refuses.
        assert!(matches!(got, Err(Error::BadAnswer)), "{context}: {got:?}");
        return;
    }
    match (got, exception) {
        (Ok(got), None) if call == "servicing_logs" => {
            assert_eq!(got["length"], expected["length"], "{context}");
            assert_eq!(got["sha256"], expected["sha256"], "{context}");
            // The file of the original has the bytes of the phone in it, and
            // zeros up to the size of its buffer after every read.
            assert_eq!(expected["padding_is_zero"], true, "{context}");
            let file_length: usize = number(expected, "file_length");
            assert!(
                file_length >= LOG_BUFFER_SIZE && file_length.is_multiple_of(LOG_BUFFER_SIZE),
                "{context}"
            );
        }
        (Ok(got), None) => assert_eq!(&got, expected, "{context}"),
        (Err(error), None) => assert!(
            original_said_no(step, &error, expected),
            "{context}: {error:?} where the original returned {expected}"
        ),
        (Err(error), Some(exception)) => assert!(
            same_failure(call, &error, exception, message.unwrap_or_default()),
            "{context}: {error:?} where the original threw {exception}"
        ),
        (Ok(got), Some(exception)) => {
            panic!("{context}: {got} where the original threw {exception}")
        }
    }
}

/// Repeats what the original still read after an answer that the port
/// refused. `made` is the number of transfers that the port made.
fn read_on_like_the_original(transport: &mut ReplayTransport, step: &Value, made: usize) {
    // What these reads return is of no interest; they only have to be the
    // reads of the original.
    match step["call"].as_str().expect("a call") {
        // It reads all parts, whatever their lengths were, until a read fails.
        "read_disk" => {
            // Before the parts come the control transfer, the command and the range.
            for size in part_sizes(step).into_iter().skip(made - 3) {
                if transport.remaining() > 0 {
                    let _ = transport.read(&mut vec![0u8; size]);
                }
            }
        }
        // It reads until the announced length is reached or nothing comes.
        "servicing_logs" => {
            while transport.remaining() > 0 {
                let _ = transport.read(&mut vec![0u8; LOG_BUFFER_SIZE]);
            }
        }
        other => assert!(
            transport.remaining() == 0,
            "the original went on after a garbled answer to {other}"
        ),
    }
}

fn pipes_of(args: &Value) -> Vec<u8> {
    args["pipes"]
        .as_array()
        .expect("pipes")
        .iter()
        .map(|pipe| {
            pipe.as_u64()
                .and_then(|pipe| u8::try_from(pipe).ok())
                .expect("an address")
        })
        .collect()
}

#[test]
fn conversations_match_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let scenarios = oracle.usb_scenarios("ms-simpleio");
    let mut calls = 0;
    for scenario in &scenarios {
        let mut transport = scenario.replay();
        match scenario.call.as_str() {
            "open" => {
                SimpleIo::new(EndedWithReset(&mut transport))
                    .expect("the control transfer is taken");
                match (
                    select_pipes(&pipes_of(&scenario.args)),
                    &scenario.error_type,
                ) {
                    (Some(pipes), None) => assert_eq!(
                        json!({ "input": pipes.input, "output": pipes.output }),
                        scenario.result,
                        "{}",
                        scenario.name
                    ),
                    (None, Some(exception)) => {
                        assert_eq!(exception, "System.Exception", "{}", scenario.name);
                        assert_eq!(
                            scenario.error_message.as_deref(),
                            Some("Invalid USB device!"),
                            "{}",
                            scenario.name
                        );
                    }
                    (picked, _) => panic!("{}: {picked:?}", scenario.name),
                }
                calls += 1;
            }
            "session" => {
                let pipes = select_pipes(&pipes_of(&scenario.args)).expect("both directions");
                let used = &scenario.result["pipes"];
                assert_eq!(used["input"], pipes.input, "{}", scenario.name);
                assert_eq!(used["output"], pipes.output, "{}", scenario.name);
                assert_eq!(
                    used["written_to"],
                    json!([pipes.output]),
                    "{}",
                    scenario.name
                );
                assert_eq!(used["read_from"], json!([pipes.input]), "{}", scenario.name);

                let mut phone =
                    SimpleIo::new(EndedWithReset(&mut transport)).expect("the control transfer");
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
                        outcome["message"].as_str(),
                    );
                    calls += 1;
                }
            }
            _ => {
                assert_eq!(scenario.call, scenario.args["call"], "{}", scenario.name);
                let recorded = transport.remaining();
                let mut phone =
                    SimpleIo::new(EndedWithReset(&mut transport)).expect("the control transfer");
                let got = run(&mut phone, &scenario.args);
                check(
                    &scenario.name,
                    &scenario.args,
                    got,
                    &scenario.result,
                    scenario.error_type.as_deref(),
                    scenario.error_message.as_deref(),
                );
                if scenario.args["garbled"] == true {
                    let made = recorded - transport.remaining();
                    read_on_like_the_original(&mut transport, &scenario.args, made);
                }
                calls += 1;
            }
        }
        transport.finish();
    }
    println!(
        "{} conversations in Simple IO ({calls} calls) repeated like the original",
        scenarios.len()
    );
}
