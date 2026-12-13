//! Repeats the conversations that the original code had with a scripted
//! phone (suite `qcom-edl` of `rust/tools/oracle/usb-oracle.ps1`) and
//! compares what is sent, when the time limits change, and what comes out.

use std::collections::HashMap;
use std::io::Cursor;
use std::time::Duration;

use qcom_edl::{
    Download, Error, Firehose, Flasher, LOADER_ADDRESS, QualcommSerial, Result, Sahara, SaharaMode,
    sector_count,
};
use wpi_bytes::hex::encode_upper;
use wpi_qcom_image::possible_loaders_for_root_key_hash;
use wpi_test_oracle::{Oracle, ReplayTransport, UsbScenario, Value, json, local_path};
use wpi_transport::Transport;

const SUITE: &str = "qcom-edl";

/// What the port did on the connection, as far as the order of time limits
/// and transfers goes. The content of the transfers is compared by
/// [`ReplayTransport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// A write, a read or a flush of the input.
    Transfer,
    /// A new time limit for both directions, in milliseconds.
    Limit(u64),
}

/// The steps of the original, from the transcript of a scenario.
///
/// `QualcommSerial.SetTimeOut` sets `USBDevice.ControlPipeTimeout`, which in
/// the USB library of the original is the time limit of the two bulk pipes.
/// The stand-in records it as `control_timeout`, and [`ReplayTransport`] does
/// not look at those events.
fn steps_of_original(record: &Value) -> Vec<Step> {
    record["transcript"]
        .as_array()
        .expect("a transcript")
        .iter()
        .filter_map(|event| match event["op"].as_str().expect("an op") {
            "write" | "read" | "timeout" | "flush" => Some(Step::Transfer),
            "control_timeout" => Some(Step::Limit(event["ms"].as_u64().expect("a limit"))),
            "open" | "close" => None,
            other => panic!("the suite does not expect the event {other}"),
        })
        .collect()
}

/// Passes everything on to the replayed phone and notes the order of time
/// limits and transfers.
struct Recording {
    phone: ReplayTransport,
    steps: Vec<Step>,
}

impl Transport for Recording {
    fn write(&mut self, data: &[u8]) -> wpi_transport::Result<()> {
        self.steps.push(Step::Transfer);
        self.phone.write(data)
    }

    fn read(&mut self, buffer: &mut [u8]) -> wpi_transport::Result<usize> {
        self.steps.push(Step::Transfer);
        self.phone.read(buffer)
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> wpi_transport::Result<()> {
        match (read, write) {
            (Some(read), Some(write)) if read == write => {
                let milliseconds = u64::try_from(read.as_millis()).expect("a short time");
                self.steps.push(Step::Limit(milliseconds));
            }
            other => panic!("the original sets one limit for both directions, not {other:?}"),
        }
        self.phone.set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> wpi_transport::Result<()> {
        self.steps.push(Step::Transfer);
        self.phone.flush_input()
    }

    fn reset_pipes(&mut self) -> wpi_transport::Result<()> {
        self.phone.reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> wpi_transport::Result<()> {
        self.phone
            .control_out(request_type, request, value, index, data)
    }
}

type Serial = QualcommSerial<Recording>;

/// One scenario and what the original did in it.
struct Case<'a> {
    scenario: &'a UsbScenario,
    steps: &'a [Step],
}

impl Case<'_> {
    fn args(&self) -> &Value {
        &self.scenario.args
    }

    fn flag(&self, name: &str) -> bool {
        self.args()[name]
            .as_bool()
            .unwrap_or_else(|| panic!("{}: {name} is not a flag", self.scenario.name))
    }

    fn number<N: TryFrom<u64>>(&self, name: &str) -> N {
        number(self.args(), name)
    }

    /// Bytes of an argument: hex, or a file when they are long.
    fn bytes(&self, value: &Value) -> Vec<u8> {
        match value["blob"].as_str() {
            Some(blob) => self.scenario.blob(blob),
            None => UsbScenario::hex(value),
        }
    }

    /// An argument that is hex, or null where the original was given none.
    fn optional_hex(&self, name: &str) -> Option<Vec<u8>> {
        let value = &self.args()[name];
        (!value.is_null()).then(|| UsbScenario::hex(value))
    }

    /// Makes a call on a connection to the replayed phone, set up like that
    /// of the original, and checks that the conversation was the same up to
    /// its end.
    fn play<R>(&self, call: impl FnOnce(&mut Serial) -> R) -> R {
        let mut serial = QualcommSerial::new(Recording {
            phone: self.scenario.replay(),
            steps: Vec::new(),
        });
        serial.set_encode_commands(self.flag("encode"));
        serial.set_decode_responses(self.flag("decode"));

        let result = call(&mut serial);

        let Recording { phone, steps } = serial.into_inner();
        assert_eq!(
            steps, self.steps,
            "{}: time limits and transfers come in another order than in the original",
            self.scenario.name
        );
        phone.finish();
        result
    }

    /// Compares what the port returned with what the original did.
    ///
    /// `caught` is what the original method returns when it catches a failure
    /// itself, for the methods that do; the port reports those as errors.
    fn compare(&self, outcome: Result<Value>, caught: Option<Value>) {
        let name = &self.scenario.name;
        let original = &self.scenario.result;
        match (&self.scenario.error_type, outcome) {
            (Some(exception), Err(error)) => {
                let message = self.scenario.error_message.as_deref().unwrap_or_default();
                assert!(
                    same_failure(exception, message, &error),
                    "{name}: the original threw {exception} ({message}), the port fails with {error:?}"
                );
            }
            (Some(exception), Ok(value)) => {
                panic!("{name}: the original threw {exception}, the port returned {value}")
            }
            (None, Ok(value)) => {
                assert_eq!(&value, original, "{name}: another result");
            }
            (None, Err(error)) => {
                let caught = caught.unwrap_or_else(|| {
                    panic!(
                        "{name}: the original returned {original}, the port fails with {error:?}"
                    )
                });
                assert_eq!(
                    &caught, original,
                    "{name}: the port fails with {error:?}, the original did not"
                );
            }
        }
    }
}

/// Whether an error of the port stands for the exception of the original.
fn same_failure(exception: &str, message: &str, error: &Error) -> bool {
    match exception {
        "WPinternals.BadConnectionException" => error.is_bad_connection(),
        // Thrown where a command of zero bytes is to be framed.
        "WPinternals.BadMessageException" => matches!(error, Error::EmptyCommand),
        "System.ArgumentException" if message == "Wrong offset" => matches!(error, Error::NoData),
        // The original reads fields from an answer without looking at its length.
        "System.ArgumentException"
        | "System.ArgumentOutOfRangeException"
        | "System.IndexOutOfRangeException" => matches!(error, Error::ShortAnswer { .. }),
        other => panic!("the original threw {other}, which this test does not know"),
    }
}

fn number<N: TryFrom<u64>>(value: &Value, name: &str) -> N {
    value[name]
        .as_u64()
        .and_then(|number| N::try_from(number).ok())
        .unwrap_or_else(|| panic!("{name} is not a number that fits in {value}"))
}

fn hex(bytes: &[u8]) -> Value {
    json!(encode_upper(bytes, ""))
}

/// The part of `data` that the original sends when it is given an offset and
/// a length: a length past the end means everything from the offset on.
fn part(data: &[u8], offset: usize, length: u32) -> &[u8] {
    let rest = data.get(offset..).unwrap_or_default();
    let length = usize::try_from(length).map_or(rest.len(), |length| length.min(rest.len()));
    &rest[..length]
}

/// The original sends nothing and returns when it is told to send zero bytes
/// of data that it has, while it refuses an offset at the end of the data. A
/// slice cannot tell the two apart, and the port refuses both.
fn nothing_asked_for(data: &[u8], offset: usize, length: u32) -> bool {
    length == 0 && offset < data.len()
}

fn sahara_mode(number: u64) -> SaharaMode {
    match number {
        0 => SaharaMode::ImageTransferPending,
        1 => SaharaMode::ImageTransferComplete,
        2 => SaharaMode::MemoryDebug,
        3 => SaharaMode::Command,
        other => panic!("there is no Sahara mode {other}"),
    }
}

/// Makes the call of a scenario and compares it with the original.
fn replay(case: &Case) {
    let scenario = case.scenario;
    let args = case.args();
    let done = |result: Result<()>| result.map(|()| Value::Null);
    let succeeded = |result: Result<()>| result.map(|()| json!(true));

    match scenario.call.as_str() {
        // QualcommSerial
        "serial.send_data" => {
            let data = UsbScenario::hex(&args["data"]);
            case.compare(done(case.play(|serial| serial.send_data(&data))), None);
        }
        "serial.send_command" => {
            let command = UsbScenario::hex(&args["command"]);
            let pattern = case.optional_hex("pattern");
            let outcome = case.play(|serial| serial.send_command(&command, pattern.as_deref()));
            case.compare(outcome.map(|answer| hex(&answer)), None);
        }
        "serial.get_response" => {
            let pattern = case.optional_hex("pattern");
            let size: usize = case.number("size");
            let outcome = case.play(|serial| serial.get_response_sized(pattern.as_deref(), size));
            case.compare(outcome.map(|answer| hex(&answer)), None);
            if size == qcom_edl::DEFAULT_RESPONSE_SIZE {
                let outcome = case.play(|serial| serial.get_response(pattern.as_deref()));
                case.compare(outcome.map(|answer| hex(&answer)), None);
            }
        }
        "serial.set_timeout_and_command" => {
            let limit = Duration::from_millis(case.number("ms"));
            let command = UsbScenario::hex(&args["command"]);
            let pattern = case.optional_hex("pattern");
            let outcome = case.play(|serial| {
                serial.set_timeout(limit)?;
                serial.send_command(&command, pattern.as_deref())
            });
            case.compare(outcome.map(|answer| hex(&answer)), None);
        }

        // Sahara
        "sahara.get_rkh" => {
            let outcome = case.play(|serial| Sahara::new(serial).get_rkh());
            case.compare(outcome.map(|hash| hex(&hash)), Some(Value::Null));
        }
        "sahara.get_rkhs" => {
            let outcome = case.play(|serial| Sahara::new(serial).get_rkhs());
            let list = |hashes: Vec<[u8; 32]>| hashes.iter().map(|hash| hex(hash)).collect();
            case.compare(outcome.map(list), None);
        }
        "sahara.send_image" => {
            let path = local_path(args["path"].as_str().expect("a path"));
            let outcome = case.play(|serial| Sahara::new(serial).send_image_file(&path));
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
            // No image: the scenario is about a file that is not there.
            if let Some(blob) = args["image"].as_str() {
                let image = scenario.blob(blob);
                let outcome = case.play(|serial| Sahara::new(serial).send_image(&image));
                case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
            }
        }
        "sahara.handshake" => {
            let outcome = case.play(|serial| Sahara::new(serial).handshake());
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
        }
        "sahara.reset" => {
            case.compare(done(case.play(|serial| Sahara::new(serial).reset())), None);
        }
        "sahara.switch_mode" => {
            let mode = sahara_mode(case.number("mode"));
            let outcome = case.play(|serial| Sahara::new(serial).switch_mode(mode));
            case.compare(done(outcome), None);
        }
        "sahara.start_programmer" => {
            let outcome = case.play(|serial| Sahara::new(serial).start_programmer());
            case.compare(done(outcome), None);
        }
        "sahara.load_programmer" => {
            let path = local_path(args["path"].as_str().expect("a path"));
            let image = scenario.blob(args["image"].as_str().expect("an image"));
            // The original returns false when the image was not taken, and
            // throws when the programmer does not start.
            let outcome = case.play(|serial| Sahara::new(serial).load_programmer_file(&path));
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
            let outcome = case.play(|serial| Sahara::new(serial).load_programmer(&image));
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
        }

        // Firehose
        "firehose.connect" => {
            let hello = UsbScenario::hex(&args["hello"]);
            let outcome = case.play(|serial| Firehose::new(serial).connect_to_programmer(&hello));
            case.compare(succeeded(outcome), Some(json!(false)));
        }
        "firehose.connect_test_mode" => {
            let outcome =
                case.play(|serial| Firehose::new(serial).connect_to_programmer_in_test_mode());
            case.compare(succeeded(outcome), Some(json!(false)));
        }
        "firehose.reset" => {
            let outcome = case.play(|serial| Firehose::new(serial).reset());
            // The original returns false only when the handshake fails.
            if let (Err(error), false) = (&outcome, scenario.failed()) {
                assert!(
                    matches!(error, Error::HandshakeFailed { attempts: 6, .. }),
                    "{}: {error:?}",
                    scenario.name
                );
            }
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
        }
        "firehose.send_ed_payload" => {
            let path = local_path(args["path"].as_str().expect("a path"));
            let payload = scenario.blob(args["payload"].as_str().expect("a payload"));
            // The wait before the first message is not part of the
            // conversation; without it the test does not take a minute.
            let outcome = case.play(|serial| {
                let mut firehose = Firehose::new(serial);
                firehose.set_startup_delay(Duration::ZERO);
                firehose.send_ed_payload_file(&path)
            });
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
            let outcome = case.play(|serial| {
                let mut firehose = Firehose::new(serial);
                firehose.set_startup_delay(Duration::ZERO);
                firehose.send_ed_payload(&payload)
            });
            case.compare(outcome.map(|_| json!(true)), Some(json!(false)));
        }

        // The download protocol
        "download.is_alive" => {
            let outcome = case.play(|serial| Download::new(serial).check_alive());
            if let Err(error) = &outcome {
                assert!(error.is_bad_connection(), "{}: {error:?}", scenario.name);
            }
            case.compare(succeeded(outcome), Some(json!(false)));
        }
        "download.reset" => {
            case.compare(
                done(case.play(|serial| Download::new(serial).reset())),
                None,
            );
        }
        "download.shutdown" => {
            let outcome = case.play(|serial| Download::new(serial).shutdown());
            case.compare(done(outcome), None);
        }
        "download.start_bootloader" => {
            let address: u32 = case.number("address");
            let outcome = case.play(|serial| Download::new(serial).start_bootloader(address));
            case.compare(done(outcome), None);
        }
        "download.get_rkh" => {
            let outcome = case.play(|serial| Download::new(serial).get_rkh());
            case.compare(outcome.map(|hash| hex(&hash)), None);
        }
        "download.send_to_phone_memory" => {
            let address: u32 = case.number("address");
            let data = case.bytes(&args["data"]);
            let offset: usize = case.number("offset");
            let length: u32 = case.number("length");
            let data = part(&data, offset, length);
            let outcome =
                case.play(|serial| Download::new(serial).send_to_phone_memory(address, data));
            if nothing_asked_for(&case.bytes(&args["data"]), offset, length) {
                assert!(matches!(outcome, Err(Error::NoData)), "{}", scenario.name);
                assert!(!scenario.failed() && scenario.result.is_null());
            } else {
                case.compare(done(outcome), None);
            }
        }
        "download.send_stream_to_phone_memory" => {
            let address: u32 = case.number("address");
            let data = case.bytes(&args["data"]);
            let position: u64 = case.number("position");
            let length: u32 = case.number("length");
            // The original takes a length of all ones for "to the end".
            let mut lengths = vec![Some(length)];
            if length == u32::MAX {
                lengths.push(None);
            }
            for length in lengths {
                let mut stream = Cursor::new(data.as_slice());
                stream.set_position(position);
                let outcome = case.play(|serial| {
                    Download::new(serial).send_stream_to_phone_memory(address, &mut stream, length)
                });
                let position = stream.position();
                case.compare(outcome.map(|()| json!({ "position": position })), None);
            }
        }

        // The streaming download protocol
        "flasher.hello" => {
            case.compare(done(case.play(|serial| Flasher::new(serial).hello())), None);
        }
        "flasher.set_security_mode" => {
            let mode: u8 = case.number("mode");
            let outcome = case.play(|serial| Flasher::new(serial).set_security_mode(mode));
            case.compare(done(outcome), None);
        }
        "flasher.open_partition" => {
            let id: u8 = case.number("id");
            let outcome = case.play(|serial| Flasher::new(serial).open_partition(id));
            case.compare(done(outcome), None);
        }
        "flasher.close_partition" => {
            let outcome = case.play(|serial| Flasher::new(serial).close_partition());
            case.compare(done(outcome), None);
        }
        "flasher.reboot" => {
            case.compare(
                done(case.play(|serial| Flasher::new(serial).reboot())),
                None,
            );
        }
        "flasher.flash" => {
            let start: u32 = case.number("start");
            let whole = case.bytes(&args["data"]);
            let offset: usize = case.number("offset");
            let length: u32 = case.number("length");
            let data = part(&whole, offset, length);

            let mut sectors = 0u64;
            let outcome = case.play(|serial| {
                Flasher::new(serial).flash_with_progress(start, data, |count| sectors += count)
            });
            if nothing_asked_for(&whole, offset, length) {
                assert!(matches!(outcome, Err(Error::NoData)), "{}", scenario.name);
                assert_eq!(scenario.result, json!({ "sectors": 0 }));
            } else {
                case.compare(outcome.map(|()| json!({ "sectors": sectors })), None);
                // The same without a count of the sectors.
                let outcome = case.play(|serial| Flasher::new(serial).flash(start, data));
                case.compare(outcome.map(|()| scenario.result.clone()), None);
            }
        }
        "flasher.flash_stream" => {
            let start: u32 = case.number("start");
            let data = case.bytes(&args["data"]);
            let position: u64 = case.number("position");
            let length: u32 = case.number("length");
            let mut lengths = vec![Some(length)];
            if length == u32::MAX {
                lengths.push(None);
            }
            for length in lengths {
                let mut stream = Cursor::new(data.as_slice());
                stream.set_position(position);
                let mut sectors = 0u64;
                let outcome = case.play(|serial| {
                    Flasher::new(serial).flash_stream(start, &mut stream, length, |count| {
                        sectors += count;
                    })
                });
                let position = stream.position();
                let result = json!({ "sectors": sectors, "position": position });
                case.compare(outcome.map(|()| result), None);
            }
        }
        "flasher.sector_count" => {
            let bytes: u64 = args["bytes"]
                .as_str()
                .and_then(|text| text.parse().ok())
                .expect("a number of bytes");
            case.play(|_| ());
            case.compare(Ok(json!(sector_count(bytes).to_string())), None);
        }

        // What the application does with these classes
        "flow.load_programmer_and_reset" => {
            let path = local_path(args["path"].as_str().expect("a path"));
            let image = scenario.blob(args["image"].as_str().expect("an image"));
            let outcome = case.play(|serial| {
                Sahara::new(serial).load_programmer_file(&path)?;
                Firehose::new(serial).reset()?;
                Ok(json!({ "loaded": true, "reset": true }))
            });
            case.compare(outcome, None);
            let outcome = case.play(|serial| {
                Sahara::new(serial).load_programmer(&image)?;
                Firehose::new(serial).reset()?;
                Ok(json!({ "loaded": true, "reset": true }))
            });
            case.compare(outcome, None);
        }
        "flow.send_loader" => {
            let directory = local_path(args["directory"].as_str().expect("a directory"));
            let address: u32 = case.number("address");
            assert_eq!(address, LOADER_ADDRESS);
            let outcome = case.play(|serial| {
                let mut download = Download::new(serial);
                let hash = download.get_rkh()?;
                let loaders = possible_loaders_for_root_key_hash(&directory, Some(&hash));
                let loader = loaders.first().expect("a loader for this root key hash");
                download.check_alive()?;
                download.send_loader(&loader.binary)?;
                Ok(json!({
                    "rkh": encode_upper(&hash, ""),
                    "loaders": loaders.len(),
                    "alive": true,
                    "size": loader.binary.len(),
                }))
            });
            case.compare(outcome, None);
        }
        "flow.flash" => {
            let parts: Vec<(u32, Vec<u8>, u32)> = args["parts"]
                .as_array()
                .expect("parts")
                .iter()
                .map(|part| {
                    (
                        number(part, "start"),
                        case.bytes(&part["data"]),
                        number(part, "length"),
                    )
                })
                .collect();
            let outcome = case.play(|serial| {
                let mut flasher = Flasher::new(serial);
                let mut sectors = 0u64;
                flasher.hello()?;
                flasher.set_security_mode(0)?;
                flasher.open_partition(0x21)?;
                for (start, data, length) in &parts {
                    flasher.flash_with_progress(*start, part(data, 0, *length), |count| {
                        sectors += count;
                    })?;
                }
                flasher.close_partition()?;
                flasher.reboot()?;
                Ok(json!({ "sectors": sectors }))
            });
            case.compare(outcome, None);
        }

        other => panic!("{}: the test does not know the call {other}", scenario.name),
    }
}

#[test]
fn the_port_talks_like_the_original() {
    let Some(oracle) = Oracle::from_env() else {
        return;
    };
    let steps: HashMap<String, Vec<Step>> = oracle
        .suite(&format!("usb/{SUITE}"))
        .iter()
        .map(|record| {
            let name = record["name"].as_str().expect("a name").to_owned();
            (name, steps_of_original(record))
        })
        .collect();

    let scenarios = oracle.usb_scenarios(SUITE);
    let mut calls: HashMap<&str, usize> = HashMap::new();
    for scenario in &scenarios {
        let case = Case {
            scenario,
            steps: &steps[&scenario.name],
        };
        replay(&case);
        *calls.entry(scenario.call.as_str()).or_default() += 1;
    }

    let mut calls: Vec<_> = calls.into_iter().collect();
    calls.sort_unstable();
    for (call, count) in &calls {
        eprintln!("{count:4} {call}");
    }
    eprintln!(
        "{} scenarios of {} kinds repeated",
        scenarios.len(),
        calls.len()
    );
}
