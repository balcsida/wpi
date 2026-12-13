use std::time::Duration;

use wpi_transport::TransportError;
use wpi_transport::testing::{Event, RespondingTransport, ScriptedTransport};

use super::*;

fn result(body: &str) -> Vec<u8> {
    format!(r#"{{"jsonrpc":"2.0","id":0,"result":{body}}}"#).into_bytes()
}

const METHOD_NOT_FOUND: &str =
    r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"Method not found"}}"#;

/// A phone with these answers, already taken over.
fn scripted<const N: usize>(answers: [&str; N]) -> NokiaCareSuite<ScriptedTransport> {
    NokiaCareSuite::new(ScriptedTransport::new(
        answers.map(|answer| answer.as_bytes().to_vec()),
    ))
    .unwrap()
}

fn written(phone: NokiaCareSuite<ScriptedTransport>) -> Vec<String> {
    phone
        .into_inner()
        .written()
        .into_iter()
        .map(|request| String::from_utf8(request.to_vec()).unwrap())
        .collect()
}

#[test]
fn taking_over_a_connection_sets_the_default_time_limits() {
    let phone = scripted([]);
    let limit = Some(Duration::from_secs(30));
    assert_eq!(
        phone.into_inner().events(),
        [Event::SetTimeouts(limit, limit)]
    );
}

#[test]
fn time_limits_and_pipe_reset_reach_the_connection() {
    let mut phone = scripted([]);
    phone
        .set_transfer_timeouts(Some(FAST_PROBE_TIMEOUT), None)
        .unwrap();
    phone.reset_pipes().unwrap();
    let events = phone.into_inner();
    assert_eq!(
        events.events()[1..],
        [
            Event::SetTimeouts(Some(Duration::from_secs(3)), None),
            Event::ResetPipes
        ]
    );
}

#[test]
fn a_request_is_one_write_and_one_read_of_64_kib() {
    let mut phone = NokiaCareSuite::new(ScriptedTransport::new([result(
        r#"{"ProductCode":"059Q9D7"}"#,
    )]))
    .unwrap();
    assert_eq!(phone.product_code().unwrap(), "059Q9D7");
    let transport = phone.into_inner();
    let request =
        br#"{"jsonrpc":"2.0","id":0,"method":"ReadProductCode","params":{"MessageVersion":0}}"#;
    assert_eq!(
        transport.events()[1..],
        [
            Event::Write(request.to_vec()),
            Event::Read {
                max: 0x10000,
                data: result(r#"{"ProductCode":"059Q9D7"}"#)
            }
        ]
    );
}

#[test]
fn every_request_gets_the_next_number() {
    let mut phone = scripted([r#"{"result":{}}"#, r#"{"result":{"SwVersion":"1.2"}}"#]);
    assert_eq!(phone.next_message_id(), 0);
    phone.execute("WriteNVData", &Params::new()).unwrap();
    phone.switch_to_flash_mode().unwrap();
    assert_eq!(phone.firmware_version().unwrap(), "1.2");
    assert_eq!(phone.next_message_id(), 3);
    assert_eq!(
        written(phone),
        [
            r#"{"jsonrpc":"2.0","id":0,"method":"WriteNVData","params":{"MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"SetDeviceMode","params":{"DeviceMode":"Flash","ResetMethod":"HwReset","MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ReadSwVersion","params":{"MessageVersion":0}}"#,
        ]
    );
}

#[test]
fn the_number_wraps_around_like_a_32_bit_integer() {
    let mut phone = scripted([]);
    phone.set_next_message_id(i32::MAX);
    phone.reboot().unwrap();
    phone.power_off().unwrap();
    assert_eq!(
        written(phone),
        [
            r#"{"jsonrpc":"2.0","id":2147483647,"method":"SetDeviceMode","params":{"DeviceMode":"Normal","ResetMethod":"HwReset","MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":-2147483648,"method":"SetDeviceMode","params":{"DeviceMode":"PowerOff","ResetMethod":"HwReset","MessageVersion":0}}"#,
        ]
    );
}

#[test]
fn a_mode_switch_does_not_wait_for_an_answer() {
    let mut phone = scripted([r#"{"result":{}}"#]);
    phone.set_device_mode(DeviceMode::Flash).unwrap();
    let transport = phone.into_inner();
    assert_eq!(transport.unread(), 1);
    assert_eq!(transport.written().len(), 1);
}

#[test]
fn a_reserved_parameter_name_is_refused_and_uses_up_a_number() {
    let mut phone = scripted([r#"{"result":{}}"#]);
    let params = Params::new().with("MessageVersion", 1);
    assert!(matches!(
        phone.execute("X", &params),
        Err(Error::ReservedParameter)
    ));
    assert!(!Error::ReservedParameter.is_not_reported());
    phone.execute("Y", &Params::new()).unwrap();
    assert_eq!(
        written(phone),
        [r#"{"jsonrpc":"2.0","id":1,"method":"Y","params":{"MessageVersion":0}}"#]
    );
}

#[test]
fn an_error_of_the_phone_is_reported_with_code_and_message() {
    let mut phone = scripted([METHOD_NOT_FOUND, r#"{"id":1,"error":"Error: 150"}"#]);
    let error = phone.product_code().unwrap_err();
    assert!(error.is_not_reported());
    let Error::Rpc(rpc) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(rpc.code, Some(-32601));
    assert_eq!(rpc.message.as_deref(), Some("Method not found"));
    assert_eq!(rpc.text, r#"{"code":-32601,"message":"Method not found"}"#);
    assert_eq!(
        error.to_string(),
        "the phone answered with an error: Method not found (code -32601)"
    );

    let error = phone.write_nv_data(3534, &[0]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the phone answered with an error: \"Error: 150\""
    );
}

#[test]
fn a_result_counts_even_when_an_error_comes_with_it() {
    let mut phone = scripted([r#"{"error":{"code":1},"result":{"ProductCode":"A"}}"#]);
    assert_eq!(phone.product_code().unwrap(), "A");
}

#[test]
fn answers_without_the_value_are_told_apart() {
    type Check = fn(&Error) -> bool;
    let cases: [(&str, Check); 9] = [
        (r#"{"jsonrpc":"2.0","id":0}"#, |e| {
            matches!(e, Error::NoResult)
        }),
        ("[1,2]", |e| matches!(e, Error::NoResult)),
        ("5", |e| matches!(e, Error::NoResult)),
        (
            r#"{"result":null}"#,
            |e| matches!(e, Error::WrongType { element, .. } if element == "result"),
        ),
        (
            r#"{"result":[1]}"#,
            |e| matches!(e, Error::WrongType { element, .. } if element == "result"),
        ),
        (
            r#"{"result":{}}"#,
            |e| matches!(e, Error::MissingElement(name) if name == "ProductCode"),
        ),
        (r#"{"result":{"productcode":"x"}}"#, |e| {
            matches!(e, Error::MissingElement(_))
        }),
        (
            r#"{"result":{"ProductCode":5}}"#,
            |e| matches!(e, Error::WrongType { element, expected } if element == "ProductCode" && *expected == "a text"),
        ),
        (r#"{"result":{"ProductCode":null}}"#, |e| {
            matches!(e, Error::WrongType { .. })
        }),
    ];
    for (answer, expected) in cases {
        let mut phone = scripted([answer]);
        let error = phone.product_code().unwrap_err();
        assert!(expected(&error), "{answer}: {error:?}");
        assert!(error.is_not_reported(), "{answer}");
    }
}

#[test]
fn an_answer_that_is_not_json_is_an_error() {
    for answer in [
        "",
        "<html>busy</html>",
        r#"{"result":{"ProductCode":"059"#,
        "{\"result\":{\"ProductCode\":\"A\"}}\0",
        r#"{"result":{"ProductCode":"A"}}{"result":{}}"#,
    ] {
        let mut phone = scripted([answer]);
        let error = phone.product_code().unwrap_err();
        assert!(matches!(error, Error::BadJson(_)), "{answer:?}: {error:?}");
        assert!(!error.is_not_reported());
    }
}

#[test]
fn an_answer_that_is_not_json_is_shown_in_the_error() {
    let mut phone = scripted(["0\r\n{\"id\":0}\x01"]);
    let error = phone.product_code().unwrap_err();
    assert_eq!(
        error.to_string(),
        "the answer of the phone is not JSON: something follows the value at character 3; \
         the answer is 12 bytes: \"0\\r\\n{\\\"id\\\":0}\\x01\" \
         (30 0d 0a 7b 22 69 64 22 3a 30 7d 01)"
    );

    let long = format!("0{}", "x".repeat(60));
    let mut phone = scripted([long.as_str()]);
    let Error::BadJson(not_json) = phone.product_code().unwrap_err() else {
        panic!("not a JSON error");
    };
    assert_eq!(not_json.length, 61);
    assert_eq!(not_json.start.len(), 48);
    let text = not_json.to_string();
    assert!(
        text.contains("the answer is 61 bytes and starts with \"0xxx"),
        "{text}"
    );
    assert!(text.ends_with("78 78 ...)"), "{text}");

    let mut phone = scripted([""]);
    let error = phone.product_code().unwrap_err();
    assert!(
        error.to_string().ends_with("; the answer is empty"),
        "{error}"
    );
}

#[test]
fn no_answer_is_a_bad_connection() {
    let mut phone = scripted([]);
    let error = phone.product_code().unwrap_err();
    assert!(matches!(
        error,
        Error::BadConnection(TransportError::Timeout)
    ));
    assert!(!error.is_not_reported());

    let mut transport = ScriptedTransport::default();
    transport.disconnect_after_writes(0);
    let mut phone = NokiaCareSuite::new(transport).unwrap();
    assert!(matches!(
        phone.switch_to_flash_mode(),
        Err(Error::BadConnection(TransportError::Disconnected))
    ));
}

#[test]
fn bytes_outside_ascii_become_question_marks() {
    let mut answer = result(r#"{"OperatorName":"caf__"}"#);
    let at = answer.iter().position(|byte| *byte == b'_').unwrap();
    answer[at] = 0xC3;
    answer[at + 1] = 0xA9;
    let mut phone = NokiaCareSuite::new(ScriptedTransport::new([answer])).unwrap();
    assert_eq!(phone.operator_name().unwrap(), "caf??");
}

#[test]
fn texts_numbers_and_bytes_are_read_strictly() {
    let mut phone = scripted([
        r#"{"result":{"LogSize":4096}}"#,
        r#"{"result":{"LogSize":4096.0}}"#,
        r#"{"result":{"LogSize":"4096"}}"#,
        r#"{"result":{"LogSize":-1}}"#,
        r#"{"result":{"PublicId":[165,229,0,255]}}"#,
        r#"{"result":{"PublicId":[]}}"#,
        r#"{"result":{"PublicId":[256]}}"#,
        r#"{"result":{"PublicId":"a5e5"}}"#,
    ]);
    assert_eq!(phone.log_file_size("a").unwrap(), 4096);
    assert!(matches!(
        phone.log_file_size("a"),
        Err(Error::WrongType { .. })
    ));
    assert!(matches!(
        phone.log_file_size("a"),
        Err(Error::WrongType { .. })
    ));
    assert!(matches!(
        phone.log_file_size("a"),
        Err(Error::WrongType { .. })
    ));
    assert_eq!(phone.public_id().unwrap(), [0xA5, 0xE5, 0, 0xFF]);
    assert_eq!(phone.public_id().unwrap(), []);
    assert!(matches!(phone.public_id(), Err(Error::WrongType { .. })));
    assert!(matches!(phone.public_id(), Err(Error::WrongType { .. })));
}

#[test]
fn a_flag_may_be_a_string() {
    let cases = [
        ("true", Some(true)),
        ("false", Some(false)),
        (r#""true""#, Some(true)),
        (r#""TRUE""#, Some(true)),
        (r#""false""#, Some(false)),
        // The original takes every string that is not "true" as false.
        (r#""yes""#, Some(false)),
        (r#""1""#, Some(false)),
        ("1", None),
        ("null", None),
    ];
    for (value, expected) in cases {
        let answer = format!(r#"{{"result":{{"SimLockActive":{value}}}}}"#);
        let mut phone = scripted([answer.as_str()]);
        assert_eq!(phone.simlock_active().ok(), expected, "{value}");
    }
}

#[test]
fn a_single_value_is_the_first_one_of_the_result() {
    let cases = [
        (r#"{"TypeDesignator":"RM-821"}"#, Some("RM-821")),
        (
            r#"{"TypeDesignator":"RM-821","MessageVersion":0}"#,
            Some("RM-821"),
        ),
        (
            r#"{"MessageVersion":0,"TypeDesignator":"RM-821"}"#,
            Some("0"),
        ),
        (r#"{"Value": 1.50 }"#, Some("1.50")),
        (r#"{"Value":[1, 2]}"#, Some("[1, 2]")),
        (r#"{"Value":null}"#, Some("null")),
        (r#"{"Value":"a\"b"}"#, Some("a\"b")),
        ("{}", None),
    ];
    for (body, expected) in cases {
        let answer = format!(r#"{{"result":{body}}}"#);
        let mut phone = scripted([answer.as_str()]);
        assert_eq!(phone.product_type().ok().as_deref(), expected, "{body}");
    }
    let mut phone = scripted([r#"{"result":{}}"#]);
    assert!(matches!(phone.product_type(), Err(Error::EmptyResult)));
}

#[test]
fn a_single_flag_may_be_written_in_many_ways() {
    let cases = [
        ("true", Some(true)),
        ("false", Some(false)),
        (r#""True""#, Some(true)),
        (r#"" FALSE ""#, Some(false)),
        ("1", Some(true)),
        ("0", Some(false)),
        (r#""1""#, Some(true)),
        ("2", None),
        ("1.0", None),
        (r#""yes""#, None),
        ("null", None),
    ];
    for (value, expected) in cases {
        let answer = format!(r#"{{"result":{{"SecureFfuEnabled":{value}}}}}"#);
        let mut phone = scripted([answer.as_str()]);
        assert_eq!(phone.secure_ffu_enabled().ok(), expected, "{value}");
    }

    let mut phone = scripted([r#"{"result":{"CertificateAvailable":true}}"#]);
    assert!(phone.certificate_available("RDC").unwrap());
    assert_eq!(
        written(phone),
        [
            r#"{"jsonrpc":"2.0","id":0,"method":"ReadCertificateAvailable","params":{"CertName":"RDC","MessageVersion":0}}"#
        ]
    );
}

#[test]
fn a_list_is_returned_as_texts() {
    let mut phone = scripted([
        r#"{"result":{"SupportedLogFiles":["a.log","b.txt"]}}"#,
        r#"{"result":{"SupportedLogFiles":[]}}"#,
        r#"{"result":{"SupportedLogFiles":["a", 1, true, {"x": 1}]}}"#,
        r#"{"result":{"SupportedLogFiles":"a.log"}}"#,
        r#"{"result":{"BootMethod":["USB"]}}"#,
    ]);
    assert_eq!(phone.supported_log_files().unwrap(), ["a.log", "b.txt"]);
    assert!(phone.supported_log_files().unwrap().is_empty());
    assert_eq!(
        phone.supported_log_files().unwrap(),
        ["a", "1", "true", r#"{"x": 1}"#]
    );
    assert!(matches!(
        phone.supported_log_files(),
        Err(Error::WrongType { .. })
    ));
    assert_eq!(phone.test_mode_boot_methods().unwrap(), ["USB"]);
}

#[test]
fn the_requests_of_the_application_are_spelled_like_the_original() {
    let mut phone = scripted([
        r#"{"result":{"OperatorName":"000-NL"}}"#,
        r#"{"result":{"ManufacturerModelName":"RM-821_eu_denmark_251"}}"#,
        r#"{"result":{"HWVersion":"1002"}}"#,
        r#"{"result":{"SerialNumber":"356355051883955"}}"#,
        r#"{"result":{"SerialNumber":"356355051883963"}}"#,
        r#"{"result":{"BtId":[188,198,219,1,2,3]}}"#,
        r#"{"result":{"WlanMacAddress1":[1],"WlanMacAddress4":[4,4]}}"#,
        r#"{"result":{"NVData":[0]}}"#,
    ]);
    assert_eq!(phone.operator_name().unwrap(), "000-NL");
    assert_eq!(
        phone.manufacturer_model_name().unwrap(),
        "RM-821_eu_denmark_251"
    );
    assert_eq!(phone.hardware_version().unwrap(), "1002");
    assert_eq!(phone.serial_number(None).unwrap(), "356355051883955");
    assert_eq!(phone.serial_number(Some(1)).unwrap(), "356355051883963");
    assert_eq!(
        phone.bluetooth_address().unwrap(),
        [0xBC, 0xC6, 0xDB, 1, 2, 3]
    );
    assert_eq!(phone.wlan_mac_address(4).unwrap(), [4, 4]);
    assert_eq!(phone.read_nv_data(3534).unwrap(), [0]);
    let methods: Vec<String> = written(phone)
        .into_iter()
        .map(|request| {
            let start = request.find("\"method\"").unwrap();
            request[start..].to_owned()
        })
        .collect();
    assert_eq!(
        methods,
        [
            r#""method":"ReadOperatorName","params":{"MessageVersion":0}}"#,
            r#""method":"ReadManufacturerModelName","params":{"MessageVersion":0}}"#,
            r#""method":"ReadHwVersion","params":{"MessageVersion":0}}"#,
            r#""method":"ReadSerialNumber","params":{"MessageVersion":0}}"#,
            r#""method":"ReadSerialNumber","params":{"SubscriptionId":1,"MessageVersion":0}}"#,
            r#""method":"ReadBtId","params":{"MessageVersion":0}}"#,
            r#""method":"ReadWlanMacAddress","params":{"MessageVersion":0}}"#,
            r#""method":"ReadNVData","params":{"ID":3534,"MessageVersion":0}}"#,
        ]
    );
}

#[test]
fn the_security_of_the_boot_loader_needs_a_restricted_mode_and_a_finished_production() {
    let done = |flag: &str| format!(r#"{{"result":{{"ProductionDone":{flag}}}}}"#);
    let mode = |name: &str| format!(r#"{{"result":{{"SecMode":"{name}"}}}}"#);
    let cases = [
        (done("true"), mode("Restricted"), true),
        (done("false"), mode("Restricted"), false),
        (done("true"), mode("Open"), false),
        (METHOD_NOT_FOUND.to_owned(), mode("restricted"), true),
        (METHOD_NOT_FOUND.to_owned(), mode("Open"), false),
    ];
    for (first, second, expected) in cases {
        let mut phone = scripted([first.as_str(), second.as_str()]);
        assert_eq!(
            phone.bootloader_security_enabled().unwrap(),
            expected,
            "{first} {second}"
        );
        assert_eq!(phone.next_message_id(), 2);
    }

    // Without a security mode there is no answer to give.
    let mut phone = scripted([done("true").as_str(), METHOD_NOT_FOUND]);
    assert!(matches!(
        phone.bootloader_security_enabled(),
        Err(Error::Rpc(_))
    ));
    // A broken connection is not taken for "not reported".
    let mut phone = scripted([]);
    assert!(matches!(
        phone.bootloader_security_enabled(),
        Err(Error::BadConnection(_))
    ));
}

#[test]
fn the_secure_boot_state_is_read_with_one_request() {
    let mut phone = scripted([
        r#"{"result":{"BootPolicy":"Retail","Db":"Production","Dbx":null,"Pk":"Production"}}"#,
        r#"{"result":{"BootPolicy":5}}"#,
    ]);
    assert_eq!(
        phone.uefi_certificate_status().unwrap(),
        UefiCertificateStatus {
            boot_policy: Some("Retail".to_owned()),
            db: Some("Production".to_owned()),
            dbx: None,
            kek: None,
            pk: Some("Production".to_owned()),
        }
    );
    assert!(matches!(
        phone.uefi_certificate_status(),
        Err(Error::WrongType { .. })
    ));
    assert_eq!(phone.next_message_id(), 2);
}

/// A phone with one log file of this content.
fn log_phone(
    content: Vec<u8>,
    deliver: usize,
) -> RespondingTransport<impl FnMut(&[u8]) -> Vec<Vec<u8>>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let encode = |data: &[u8]| -> String {
        let mut out = String::new();
        for group in data.chunks(3) {
            let mut bytes = [0u8; 3];
            bytes[..group.len()].copy_from_slice(group);
            let bits = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
            for index in 0..4 {
                if index <= group.len() {
                    out.push(char::from(
                        ALPHABET[(bits >> (18 - 6 * index)) as usize & 63],
                    ));
                } else {
                    out.push('=');
                }
            }
        }
        out
    };
    RespondingTransport::new(move |request: &[u8]| {
        let request = Value::parse(std::str::from_utf8(request).unwrap()).unwrap();
        let params = request.get("params").unwrap();
        let answer = match request.get("method").unwrap().as_str().unwrap() {
            "ReadLogFileSize" => format!(r#"{{"result":{{"LogSize":{}}}}}"#, content.len()),
            "ReadLogFile" => {
                let offset =
                    usize::try_from(params.get("ReadOffset").unwrap().as_i32().unwrap()).unwrap();
                let size =
                    usize::try_from(params.get("ReadSize").unwrap().as_i32().unwrap()).unwrap();
                assert!(size <= 0x1000);
                let end = (offset + size).min(deliver);
                let part = content.get(offset..end).unwrap_or_default();
                format!(r#"{{"result":{{"Log":"{}"}}}}"#, encode(part))
            }
            other => panic!("unexpected request {other}"),
        };
        vec![answer.into_bytes()]
    })
}

#[test]
fn a_log_file_is_read_in_parts() {
    let content: Vec<u8> = (0..0x2064u32).map(|index| (index % 251) as u8).collect();
    let mut phone = NokiaCareSuite::new(log_phone(content.clone(), content.len())).unwrap();
    let log = phone.read_log_file("pmic.log").unwrap();
    assert!(log.is_complete());
    assert_eq!(log.size, 0x2064);
    assert_eq!(log.data, content);
    let transport = phone.into_inner();
    let requests: Vec<String> = transport
        .written()
        .iter()
        .map(|request| String::from_utf8(request.clone()).unwrap())
        .collect();
    assert_eq!(
        requests,
        [
            r#"{"jsonrpc":"2.0","id":0,"method":"ReadLogFileSize","params":{"LogFile":"pmic.log","MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ReadLogFile","params":{"LogFile":"pmic.log","ReadOffset":0,"ReadSize":4096,"MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ReadLogFile","params":{"LogFile":"pmic.log","ReadOffset":4096,"ReadSize":4096,"MessageVersion":0}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"ReadLogFile","params":{"LogFile":"pmic.log","ReadOffset":8192,"ReadSize":100,"MessageVersion":0}}"#,
        ]
    );
}

#[test]
fn a_log_file_that_stops_early_is_returned_as_far_as_it_came() {
    let content = vec![7u8; 5000];
    let mut phone = NokiaCareSuite::new(log_phone(content, 4500)).unwrap();
    let log = phone.read_log_file("a").unwrap();
    assert!(!log.is_complete());
    assert_eq!(log.data.len(), 4500);
    assert_eq!(log.size, 5000);

    // An error of the phone for a part ends the file as well.
    let mut phone = scripted([
        r#"{"result":{"LogSize":10}}"#,
        r#"{"result":{"Log":"AAEC"}}"#,
        METHOD_NOT_FOUND,
    ]);
    let log = phone.read_log_file("a").unwrap();
    assert_eq!(log.data, [0, 1, 2]);
    assert!(!log.is_complete());

    // A file of no bytes needs no part.
    let mut phone = scripted([r#"{"result":{"LogSize":0}}"#]);
    let log = phone.read_log_file("a").unwrap();
    assert!(log.is_complete());
    assert_eq!(phone.next_message_id(), 1);

    // A broken connection is an error, not a short file.
    let mut phone = scripted([r#"{"result":{"LogSize":10}}"#]);
    assert!(matches!(
        phone.read_log_file("a"),
        Err(Error::BadConnection(_))
    ));
}

#[test]
fn a_part_of_a_log_file_has_to_be_base64() {
    let mut phone = scripted([
        r#"{"result":{"Log":"TG9n\r\nIQ=="}}"#,
        r#"{"result":{"Log":null}}"#,
        r#"{"result":{"Log":"TG9"}}"#,
        r#"{"result":{"Log":5}}"#,
        r#"{"result":{}}"#,
    ]);
    assert_eq!(phone.read_log_file_part("a", 0, 16).unwrap(), b"Log!");
    assert_eq!(phone.read_log_file_part("a", 0, 16).unwrap(), b"");
    assert!(matches!(
        phone.read_log_file_part("a", 0, 16),
        Err(Error::WrongType { .. })
    ));
    assert!(matches!(
        phone.read_log_file_part("a", 0, 16),
        Err(Error::WrongType { .. })
    ));
    assert!(matches!(
        phone.read_log_file_part("a", 0, 16),
        Err(Error::MissingElement(_))
    ));
}

#[test]
fn the_terminal_challenge_gives_the_public_id_and_the_root_key_hash() {
    // Root node 0x10000 with entry 3 (two bytes) and entry 7 (three bytes).
    let response = [
        0, 0, 1, 0, 21, 0, 0, 0, 3, 0, 0, 0, 2, 0, 0, 0, 0xA5, 0xE5, 7, 0, 0, 0, 3, 0, 0, 0, 1, 2,
        3,
    ];
    let numbers: Vec<String> = response.iter().map(u8::to_string).collect();
    let answer = format!(
        r#"{{"result":{{"TerminalResponse":[{}]}}}}"#,
        numbers.join(",")
    );
    let mut phone = scripted([
        answer.as_str(),
        r#"{"result":{"TerminalResponse":[1,2,3]}}"#,
    ]);
    let terminal = phone.terminal_challenge().unwrap();
    assert_eq!(terminal.public_id(), Some(&[0xA5, 0xE5][..]));
    assert_eq!(terminal.root_key_hash(), Some(&[1, 2, 3][..]));
    let error = phone.terminal_challenge().unwrap_err();
    assert!(matches!(error, Error::BadTerminalResponse));
    assert!(error.is_not_reported());

    let zeros = vec!["0"; 0x88].join(",");
    let expected = format!(
        concat!(
            r#"{{"jsonrpc":"2.0","id":0,"method":"TerminalChallenge","params":{{"#,
            r#""AsskMask":[1,0,16,4,0,0,0,0,0,0,0,0,0,0,0,64],"Challenge":[{}],"AsicIndex":0,"MessageVersion":0}}}}"#
        ),
        zeros
    );
    assert_eq!(written(phone)[0], expected);
}

#[test]
fn the_generic_functions_return_what_the_answer_holds() {
    let mut phone = scripted([
        r#"{"jsonrpc":"2.0","id":0,"result":{"A":1}}"#,
        r#"{"result":{"A": {"B":[1, 2]} }}"#,
        r#"{"result":{"A": {"B":[1, 2]} }}"#,
        r#"{"result":5}"#,
    ]);
    let answer = phone.request("M", &Params::new()).unwrap();
    assert_eq!(answer.get("id").unwrap().as_i32(), Some(0));
    assert_eq!(answer.get("result").unwrap().raw_text(), r#"{"A":1}"#);
    let whole = phone.execute_result("M", &Params::new()).unwrap();
    assert_eq!(whole.raw_text(), r#"{"A": {"B":[1, 2]} }"#);
    let value = phone.execute_value("M", &Params::new(), "A").unwrap();
    assert_eq!(value.raw_text(), r#"{"B":[1, 2]}"#);
    assert_eq!(value.get("B").unwrap().as_bytes(), Some(vec![1, 2]));
    assert!(matches!(
        phone.execute_result("M", &Params::new()),
        Err(Error::WrongType { .. })
    ));
}
