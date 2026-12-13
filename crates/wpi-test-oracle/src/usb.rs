//! Replays conversations with a phone that the original code had.
//!
//! The scripts in `rust/tools/oracle/usb/` run the original protocol classes
//! against a scripted phone and record every transfer. A [`UsbScenario`] is
//! one such call. [`UsbScenario::replay`] gives a [`Transport`] that expects
//! exactly the recorded writes, in order, and hands out exactly the recorded
//! reads, so a test can make the same call on the Rust port and knows that it
//! puts the same bytes on the wire.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use wpi_transport::{Result, Transport, TransportError};

use crate::{Oracle, sha256};

/// Bytes of a transfer: in the record itself, or in a file next to it.
#[derive(Debug, Clone)]
enum Payload {
    Inline(Vec<u8>),
    Blob {
        len: usize,
        sha256: String,
        path: PathBuf,
    },
}

impl Payload {
    fn from_event(event: &Value, dir: &Path) -> Self {
        if let Some(hex) = event["hex"].as_str() {
            return Self::Inline(parse_hex(hex));
        }
        let blob = event["blob"]
            .as_str()
            .unwrap_or_else(|| panic!("a transfer has neither hex nor blob: {event}"));
        Self::Blob {
            len: usize::try_from(crate::number(event, "len")).expect("length fits"),
            sha256: event["sha256"]
                .as_str()
                .expect("a blob has a hash")
                .to_owned(),
            path: dir.join(blob),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Inline(data) => data.len(),
            Self::Blob { len, .. } => *len,
        }
    }

    fn matches(&self, actual: &[u8]) -> bool {
        match self {
            Self::Inline(data) => data == actual,
            Self::Blob {
                len, sha256: hash, ..
            } => *len == actual.len() && *hash == sha256(actual),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        match self {
            Self::Inline(data) => data.clone(),
            Self::Blob { path, .. } => fs::read(path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display())),
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Inline(data) => preview(data),
            Self::Blob { len, sha256, .. } => format!("{len} bytes with SHA-256 {sha256}"),
        }
    }
}

fn parse_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2), "odd number of hex digits");
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex digits"))
        .collect()
}

fn preview(data: &[u8]) -> String {
    const SHOWN: usize = 96;
    let hex: String = data
        .iter()
        .take(SHOWN)
        .map(|byte| format!("{byte:02X}"))
        .collect();
    if data.len() > SHOWN {
        format!("{hex}... ({} bytes)", data.len())
    } else {
        format!("{hex} ({} bytes)", data.len())
    }
}

/// One step of a recorded conversation that the port has to repeat.
#[derive(Debug, Clone)]
enum Step {
    Write(Payload),
    Read {
        max: usize,
        data: Payload,
    },
    Timeout {
        max: usize,
    },
    Control {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: Vec<u8>,
    },
    Flush,
    Reset,
    /// The original changed the time limit of one direction.
    SetTimeout {
        input: bool,
        limit: Duration,
    },
}

fn steps(transcript: &[Value], dir: &Path) -> Vec<Step> {
    let small = |event: &Value, key: &str| -> u64 { crate::number(event, key) };
    let mut steps: Vec<Step> = Vec::new();
    for event in transcript {
        let op = event["op"].as_str().expect("an event has an op");
        match op {
            "write" => steps.push(Step::Write(Payload::from_event(event, dir))),
            "read" => steps.push(Step::Read {
                max: usize::try_from(small(event, "max")).expect("size fits"),
                data: Payload::from_event(event, dir),
            }),
            "timeout" => steps.push(Step::Timeout {
                max: usize::try_from(small(event, "max")).expect("size fits"),
            }),
            "control" => steps.push(Step::Control {
                request_type: u8::try_from(small(event, "request_type")).expect("a byte"),
                request: u8::try_from(small(event, "request")).expect("a byte"),
                value: u16::try_from(small(event, "value")).expect("16 bits"),
                index: u16::try_from(small(event, "index")).expect("16 bits"),
                data: parse_hex(event["hex"].as_str().unwrap_or_default()),
            }),
            "flush" => steps.push(Step::Flush),
            // The original aborts and resets pipe after pipe; for the port that is one call.
            "abort" | "reset" => {
                if !matches!(steps.last(), Some(Step::Reset)) {
                    steps.push(Step::Reset);
                }
            }
            "set_timeout" => steps.push(Step::SetTimeout {
                input: small(event, "pipe") & 0x80 != 0,
                limit: Duration::from_millis(small(event, "ms")),
            }),
            "open" | "close" | "control_timeout" => {}
            other => panic!("unknown event {other} in a transcript"),
        }
    }
    steps
}

/// One recorded call of the original code against a scripted phone.
#[derive(Debug, Clone)]
pub struct UsbScenario {
    /// Name of the scenario, unique in its suite.
    pub name: String,
    /// What was called. The tests dispatch on this.
    pub call: String,
    /// The arguments of the call.
    pub args: Value,
    /// What the original returned. Null when it threw.
    pub result: Value,
    /// Full name of the .NET exception that the original threw, if it did.
    pub error_type: Option<String>,
    /// Message of that exception.
    pub error_message: Option<String>,
    steps: Vec<Step>,
    dir: PathBuf,
}

impl UsbScenario {
    /// A transport that plays the part of the scripted phone.
    pub fn replay(&self) -> ReplayTransport {
        ReplayTransport {
            scenario: self.name.clone(),
            steps: self.steps.clone(),
            position: 0,
            read_limit: None,
            write_limit: None,
            expected_read_limit: None,
            expected_write_limit: None,
            check_limits: true,
        }
    }

    /// Whether the original threw.
    pub fn failed(&self) -> bool {
        self.error_type.is_some()
    }

    /// Reads a file that the scenario refers to with a path relative to the
    /// output folder, such as `blobs/<sha256>.bin`.
    ///
    /// # Panics
    ///
    /// When the file cannot be read.
    pub fn blob(&self, relative: &str) -> Vec<u8> {
        let path = self.dir.join(relative);
        fs::read(&path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
    }

    /// Bytes from a member of the arguments or the result that holds hex.
    ///
    /// # Panics
    ///
    /// When the value is not a string of hex digits.
    pub fn hex(value: &Value) -> Vec<u8> {
        parse_hex(
            value
                .as_str()
                .unwrap_or_else(|| panic!("{value} is not a hex string")),
        )
    }
}

impl Oracle {
    /// The scenarios of one suite: the files in `usb/<suite>/` of the output
    /// folder, in the order of their names.
    ///
    /// # Panics
    ///
    /// When the suite was not recorded or a file of it is broken: a missing
    /// reference must not look like a pass.
    pub fn usb_scenarios(&self, suite: &str) -> Vec<UsbScenario> {
        let folder = self.dir.join("usb").join(suite);
        let mut paths: Vec<PathBuf> = fs::read_dir(&folder)
            .unwrap_or_else(|error| {
                panic!(
                    "cannot read {}: {error}; run rust/tools/oracle/usb-oracle.ps1",
                    folder.display()
                )
            })
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "{} holds no scenarios", folder.display());

        paths
            .iter()
            .map(|path| {
                let content = fs::read_to_string(path)
                    .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
                let record: Value = serde_json::from_str(content.trim_start_matches('\u{feff}'))
                    .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()));
                let transcript = record["transcript"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{} has no transcript", path.display()));
                UsbScenario {
                    name: record["name"].as_str().expect("a name").to_owned(),
                    call: record["call"].as_str().expect("a call").to_owned(),
                    args: record["args"].clone(),
                    result: record["result"].clone(),
                    error_type: record["error"]["type"].as_str().map(str::to_owned),
                    error_message: record["error"]["message"].as_str().map(str::to_owned),
                    steps: steps(transcript, &self.dir),
                    dir: self.dir.clone(),
                }
            })
            .collect()
    }
}

/// Plays the part of the phone in a recorded conversation.
///
/// Every write has to be the next recorded write, byte for byte, and every
/// read gets the next recorded answer and has to ask with the same buffer
/// size. Anything else panics with a description of the difference, as does a
/// transfer under another time limit than the original had set at that point.
#[derive(Debug)]
pub struct ReplayTransport {
    scenario: String,
    steps: Vec<Step>,
    position: usize,
    read_limit: Option<Duration>,
    write_limit: Option<Duration>,
    expected_read_limit: Option<Duration>,
    expected_write_limit: Option<Duration>,
    check_limits: bool,
}

impl ReplayTransport {
    /// Stops comparing the time limits of transfers with those of the original.
    #[must_use]
    pub fn ignore_time_limits(mut self) -> Self {
        self.check_limits = false;
        self
    }

    /// Number of recorded transfers that were not repeated yet.
    pub fn remaining(&mut self) -> usize {
        self.skip_limit_changes();
        self.steps[self.position..]
            .iter()
            .filter(|step| !matches!(step, Step::SetTimeout { .. }))
            .count()
    }

    /// Checks that the whole conversation was repeated.
    ///
    /// # Panics
    ///
    /// When recorded transfers are left.
    pub fn finish(mut self) {
        let left = self.remaining();
        assert!(
            left == 0,
            "{}: the original went on for {left} more transfers; the next one is {}",
            self.scenario,
            self.describe_next()
        );
    }

    fn skip_limit_changes(&mut self) {
        while let Some(Step::SetTimeout { input, limit }) = self.steps.get(self.position) {
            if *input {
                self.expected_read_limit = Some(*limit);
            } else {
                self.expected_write_limit = Some(*limit);
            }
            self.position += 1;
        }
    }

    fn describe_next(&self) -> String {
        match self.steps.get(self.position) {
            None => "nothing: the original was done".to_owned(),
            Some(Step::Write(data)) => format!("a write of {}", data.describe()),
            Some(Step::Read { max, .. }) => format!("a read of up to {max} bytes"),
            Some(Step::Timeout { max }) => {
                format!("a read of up to {max} bytes that times out")
            }
            Some(Step::Control { .. }) => "a control transfer".to_owned(),
            Some(Step::Flush) => "a flush of the input".to_owned(),
            Some(Step::Reset) => "a reset of the pipes".to_owned(),
            Some(Step::SetTimeout { .. }) => "a change of a time limit".to_owned(),
        }
    }

    fn next(&mut self, doing: &str) -> Step {
        self.skip_limit_changes();
        let Some(step) = self.steps.get(self.position).cloned() else {
            panic!(
                "{}: transfer {} is {doing}, but the original was done",
                self.scenario,
                self.position + 1
            );
        };
        step
    }

    fn mismatch(&self, doing: &str) -> ! {
        panic!(
            "{}: transfer {} is {doing}, but the original did {}",
            self.scenario,
            self.position + 1,
            self.describe_next()
        );
    }

    fn check_limit(&self, direction: &str, actual: Option<Duration>, expected: Option<Duration>) {
        if self.check_limits && expected.is_some() && actual != expected {
            panic!(
                "{}: transfer {} is a {direction} with a time limit of {actual:?}, the original had set {expected:?}",
                self.scenario,
                self.position + 1
            );
        }
    }
}

impl Transport for ReplayTransport {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        let doing = format!("a write of {}", preview(data));
        match self.next(&doing) {
            Step::Write(expected) => {
                if !expected.matches(data) {
                    self.mismatch(&doing);
                }
                self.check_limit("write", self.write_limit, self.expected_write_limit);
                self.position += 1;
                Ok(())
            }
            _ => self.mismatch(&doing),
        }
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let doing = format!("a read of up to {} bytes", buffer.len());
        match self.next(&doing) {
            Step::Read { max, data } => {
                if max != buffer.len() {
                    self.mismatch(&doing);
                }
                self.check_limit("read", self.read_limit, self.expected_read_limit);
                self.position += 1;
                let bytes = data.bytes();
                assert_eq!(bytes.len(), data.len(), "{}: a blob changed", self.scenario);
                buffer[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Step::Timeout { max } => {
                if max != buffer.len() {
                    self.mismatch(&doing);
                }
                self.check_limit("read", self.read_limit, self.expected_read_limit);
                self.position += 1;
                Err(TransportError::Timeout)
            }
            _ => self.mismatch(&doing),
        }
    }

    fn set_timeouts(&mut self, read: Option<Duration>, write: Option<Duration>) -> Result<()> {
        if read.is_some() {
            self.read_limit = read;
        }
        if write.is_some() {
            self.write_limit = write;
        }
        Ok(())
    }

    fn flush_input(&mut self) -> Result<()> {
        match self.next("a flush of the input") {
            Step::Flush => {
                self.position += 1;
                Ok(())
            }
            _ => self.mismatch("a flush of the input"),
        }
    }

    fn reset_pipes(&mut self) -> Result<()> {
        match self.next("a reset of the pipes") {
            Step::Reset => {
                self.position += 1;
                Ok(())
            }
            _ => self.mismatch("a reset of the pipes"),
        }
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        let doing = format!(
            "a control transfer {request_type:#04X} {request:#04X} {value:#06X} {index:#06X} with {}",
            preview(data)
        );
        match self.next(&doing) {
            Step::Control {
                request_type: expected_type,
                request: expected_request,
                value: expected_value,
                index: expected_index,
                data: expected_data,
            } => {
                if (
                    expected_type,
                    expected_request,
                    expected_value,
                    expected_index,
                ) != (request_type, request, value, index)
                    || expected_data != data
                {
                    self.mismatch(&doing);
                }
                self.position += 1;
                Ok(())
            }
            _ => self.mismatch(&doing),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scenario(transcript: Value) -> UsbScenario {
        let dir = std::env::temp_dir();
        UsbScenario {
            name: "test".to_owned(),
            call: "call".to_owned(),
            args: Value::Null,
            result: Value::Null,
            error_type: None,
            error_message: None,
            steps: steps(transcript.as_array().unwrap(), &dir),
            dir,
        }
    }

    fn conversation() -> UsbScenario {
        scenario(json!([
            { "op": "open" },
            { "op": "set_timeout", "pipe": 129, "ms": 30000 },
            { "op": "set_timeout", "pipe": 1, "ms": 30000 },
            { "op": "write", "pipe": 1, "hex": "4E4F4B56" },
            { "op": "read", "pipe": 129, "max": 16, "hex": "4E4F4B5600020100" },
            { "op": "timeout", "pipe": 129, "max": 16 },
            { "op": "flush", "pipe": 129 },
            { "op": "abort", "pipe": 129 },
            { "op": "reset", "pipe": 129 },
            { "op": "abort", "pipe": 1 },
            { "op": "reset", "pipe": 1 },
            { "op": "control", "request_type": 33, "request": 34, "value": 1, "index": 0, "hex": "" },
            { "op": "close" }
        ]))
    }

    #[test]
    fn the_same_conversation_passes() {
        let mut phone = conversation().replay();
        phone.set_timeout(Duration::from_secs(30)).unwrap();
        phone.write(b"NOKV").unwrap();
        assert_eq!(phone.read_vec(16).unwrap(), b"NOKV\0\x02\x01\0");
        assert!(matches!(phone.read_vec(16), Err(TransportError::Timeout)));
        phone.flush_input().unwrap();
        phone.reset_pipes().unwrap();
        phone.control_out(33, 34, 1, 0, &[]).unwrap();
        phone.finish();
    }

    #[test]
    #[should_panic(expected = "but the original did a write of 4E4F4B56")]
    fn another_write_is_caught() {
        let mut phone = conversation().replay().ignore_time_limits();
        let _ = phone.write(b"NOKI");
    }

    #[test]
    #[should_panic(expected = "the original had set Some(30s)")]
    fn another_time_limit_is_caught() {
        let mut phone = conversation().replay();
        phone.set_timeout(Duration::from_secs(3)).unwrap();
        let _ = phone.write(b"NOKV");
    }

    #[test]
    #[should_panic(
        expected = "a read of up to 8 bytes, but the original did a read of up to 16 bytes"
    )]
    fn another_buffer_size_is_caught() {
        let mut phone = conversation().replay().ignore_time_limits();
        phone.write(b"NOKV").unwrap();
        let _ = phone.read_vec(8);
    }

    #[test]
    #[should_panic(expected = "the original went on for 5 more transfers")]
    fn stopping_early_is_caught() {
        let mut phone = conversation().replay().ignore_time_limits();
        phone.write(b"NOKV").unwrap();
        phone.finish();
    }

    #[test]
    #[should_panic(expected = "but the original was done")]
    fn going_on_too_long_is_caught() {
        let mut phone = scenario(json!([{ "op": "write", "pipe": 1, "hex": "00" }])).replay();
        phone.write(&[0]).unwrap();
        let _ = phone.write(&[0]);
    }

    #[test]
    fn long_transfers_are_compared_by_hash() {
        let dir = std::env::temp_dir().join(format!("wpi-usb-replay-{}", std::process::id()));
        fs::create_dir_all(dir.join("blobs")).unwrap();
        let data = vec![0xA5u8; 5000];
        fs::write(dir.join("blobs").join("x.bin"), &data).unwrap();
        let transcript = json!([
            { "op": "write", "pipe": 1, "len": 5000, "sha256": sha256(&data), "blob": "blobs/x.bin" },
            { "op": "read", "pipe": 129, "max": 8192, "len": 5000, "sha256": sha256(&data), "blob": "blobs/x.bin" }
        ]);
        let scenario = UsbScenario {
            steps: steps(transcript.as_array().unwrap(), &dir),
            dir: dir.clone(),
            ..scenario(json!([]))
        };
        let mut phone = scenario.replay();
        phone.write(&data).unwrap();
        assert_eq!(phone.read_vec(8192).unwrap(), data);
        phone.finish();
        assert_eq!(scenario.blob("blobs/x.bin").len(), 5000);
        fs::remove_dir_all(&dir).unwrap();
    }
}
