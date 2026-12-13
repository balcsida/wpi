//! The interface of a running Lumia, in normal mode and in label mode, as
//! Nokia Care Suite uses it.
//!
//! The phone answers JSON-RPC 2.0 requests over one pipe out and one pipe in:
//! a request is one transfer, the answer is one transfer. Requests read values
//! such as the product code, the IMEI and the firmware version, and tell the
//! phone to restart in another mode.
//!
//! [`NokiaCareSuite`] has a function for every request the application makes,
//! and generic functions ([`NokiaCareSuite::execute_string`] and the like) for
//! any other.
//!
//! Ported from `NokiaCareSuiteModel.cs` and `NokiaPhoneModel.cs` of
//! WPinternals, Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT
//! licensed.

use std::fmt;
use std::time::Duration;

use wpi_bytes::text::read_ascii;
use wpi_transport::{Transport, TransportError};

mod base64;
mod json;
mod request;
mod terminal;

pub use json::{JsonError, Kind, Value};
pub use request::{Param, Params};
pub use terminal::TerminalResponse;

/// Time limit of a transfer unless the caller sets another one.
pub const DEFAULT_TRANSFER_TIMEOUT: Duration = Duration::from_millis(30_000);

/// A short time limit, for asking a phone that may not answer at all.
pub const FAST_PROBE_TIMEOUT: Duration = Duration::from_millis(3_000);

/// Size of the buffer that an answer is read into. An answer has to arrive as
/// one transfer of at most this size.
const ANSWER_BUFFER_SIZE: usize = 0x10000;

/// The mask that the application sends with a terminal challenge.
const ASSK_MASK: [u8; 16] = [1, 0, 16, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64];

/// Size of the challenge that the application sends; it is all zeros.
const CHALLENGE_SIZE: usize = 0x88;

/// Most bytes of a log file that are asked for with one request.
const LOG_PART_SIZE: u32 = 0x1000;

/// The error that a phone answers with in place of a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    /// The `code` of the error, when it has one.
    pub code: Option<i64>,
    /// The `message` of the error, when it has one.
    pub message: Option<String>,
    /// The error as the phone wrote it.
    pub text: String,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.message, self.code) {
            (Some(message), Some(code)) => write!(f, "{message} (code {code})"),
            (Some(message), None) => f.write_str(message),
            _ => f.write_str(&self.text),
        }
    }
}

impl RpcError {
    fn from_value(error: &Value) -> Self {
        Self {
            code: error.get("code").and_then(Value::as_i64),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned),
            text: error.raw_text().to_owned(),
        }
    }
}

/// Most bytes of an answer that [`NotJson`] shows.
const EXCERPT_SIZE: usize = 48;

/// An answer that is not JSON: why, and what the phone sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{error}; {}", describe_answer(.start, *.length))]
pub struct NotJson {
    /// What the parser found.
    #[source]
    pub error: JsonError,
    /// Size of the answer in bytes.
    pub length: usize,
    /// The first bytes of the answer, at most 48.
    pub start: Vec<u8>,
}

impl NotJson {
    fn new(error: JsonError, answer: &[u8]) -> Self {
        Self {
            error,
            length: answer.len(),
            start: answer[..answer.len().min(EXCERPT_SIZE)].to_vec(),
        }
    }
}

/// Says what an answer was, for a message: its size, its first bytes as
/// text with everything but printable ASCII escaped, and the same bytes in
/// hexadecimal. `start` is the beginning of an answer of `length` bytes.
fn describe_answer(start: &[u8], length: usize) -> String {
    if length == 0 {
        return "the answer is empty".to_owned();
    }
    let mut text = String::new();
    for &byte in start {
        match byte {
            b'"' => text.push_str("\\\""),
            b'\\' => text.push_str("\\\\"),
            b'\r' => text.push_str("\\r"),
            b'\n' => text.push_str("\\n"),
            b'\t' => text.push_str("\\t"),
            0x20..=0x7E => text.push(char::from(byte)),
            _ => text.push_str(&format!("\\x{byte:02x}")),
        }
    }
    let hex: Vec<String> = start.iter().map(|byte| format!("{byte:02x}")).collect();
    let bytes = if length == 1 { "byte" } else { "bytes" };
    if start.len() < length {
        format!(
            "the answer is {length} {bytes} and starts with \"{text}...\" ({} ...)",
            hex.join(" ")
        )
    } else {
        format!(
            "the answer is {length} {bytes}: \"{text}\" ({})",
            hex.join(" ")
        )
    }
}

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The phone did not answer, or the connection broke.
    #[error("no answer from the phone: {0}")]
    BadConnection(#[source] TransportError),
    /// The answer of the phone is not JSON.
    #[error("the answer of the phone is not JSON: {0}")]
    BadJson(#[source] NotJson),
    /// The phone answered with an error. It does that for a request it does
    /// not know and for a value it does not have.
    #[error("the phone answered with an error: {0}")]
    Rpc(RpcError),
    /// The answer holds neither a result nor an error.
    #[error("the answer of the phone has no result")]
    NoResult,
    /// The result holds no values.
    #[error("the result is empty")]
    EmptyResult,
    /// The result has no value of this name.
    #[error("the result has no value named {0}")]
    MissingElement(String),
    /// A value is there, but it is not what was asked for.
    #[error("{element} in the answer is not {expected}")]
    WrongType {
        /// Name of the value.
        element: String,
        /// What it should have been.
        expected: &'static str,
    },
    /// A parameter has the name that every request ends with. Nothing was sent.
    #[error("a parameter cannot be called MessageVersion")]
    ReservedParameter,
    /// The answer to a terminal challenge is cut off or damaged.
    #[error("the terminal response of the phone makes no sense")]
    BadTerminalResponse,
}

impl Error {
    /// Whether the phone did answer the request, only not with the value that
    /// was asked for: it does not know the request, has no such value, or
    /// gives it in another form.
    ///
    /// After such an error the next request can be made. After any other
    /// error the next answer cannot be trusted to belong to the next request.
    pub fn is_not_reported(&self) -> bool {
        match self {
            Self::Rpc(_)
            | Self::NoResult
            | Self::EmptyResult
            | Self::MissingElement(_)
            | Self::WrongType { .. }
            | Self::BadTerminalResponse => true,
            Self::BadConnection(_) | Self::BadJson(_) | Self::ReservedParameter => false,
        }
    }
}

/// The mode that a phone is told to restart in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMode {
    /// A normal restart.
    Normal,
    /// The flash application.
    Flash,
    /// Off.
    PowerOff,
}

impl DeviceMode {
    /// The name of the mode in a request.
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Flash => "Flash",
            Self::PowerOff => "PowerOff",
        }
    }
}

/// Which keys and policies of UEFI Secure Boot the phone has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UefiCertificateStatus {
    /// State of the boot policy.
    pub boot_policy: Option<String>,
    /// State of the signature database.
    pub db: Option<String>,
    /// State of the database of revoked signatures.
    pub dbx: Option<String>,
    /// State of the key exchange key.
    pub kek: Option<String>,
    /// State of the platform key.
    pub pk: Option<String>,
}

/// A log file of the phone, as far as it could be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    /// The bytes that were read.
    pub data: Vec<u8>,
    /// The size that the phone gave for the file.
    pub size: u32,
}

impl LogFile {
    /// Whether the phone delivered the whole file.
    pub fn is_complete(&self) -> bool {
        u32::try_from(self.data.len()).is_ok_and(|length| length >= self.size)
    }
}

fn wrong_type(element: &str, expected: &'static str) -> Error {
    Error::WrongType {
        element: element.to_owned(),
        expected,
    }
}

/// The `result` of an answer.
fn result_of(answer: &Value) -> Result<&Value, Error> {
    // Like the original, a result counts even when an error comes with it.
    if let Some(result) = answer.get("result") {
        return Ok(result);
    }
    match answer.get("error") {
        Some(error) => Err(Error::Rpc(RpcError::from_value(error))),
        None => Err(Error::NoResult),
    }
}

/// The `result` of an answer, which has to be an object.
fn result_object(answer: &Value) -> Result<&Value, Error> {
    let result = result_of(answer)?;
    match result.kind() {
        Kind::Object => Ok(result),
        _ => Err(wrong_type("result", "an object")),
    }
}

/// The value with this name in the `result` of an answer.
fn element_of<'a>(answer: &'a Value, element: &str) -> Result<&'a Value, Error> {
    result_object(answer)?
        .get(element)
        .ok_or_else(|| Error::MissingElement(element.to_owned()))
}

/// Reads a flag the way the original does: a string counts as true when it
/// says "true" in any case, and as false otherwise.
fn flag_of(value: &Value, element: &str) -> Result<bool, Error> {
    match value.kind() {
        Kind::String => value
            .as_str()
            .map(|text| text.to_uppercase() == "TRUE")
            .ok_or_else(|| wrong_type(element, "a flag")),
        _ => value.as_bool().ok_or_else(|| wrong_type(element, "a flag")),
    }
}

/// A connection to a phone in normal mode or in label mode.
pub struct NokiaCareSuite<T> {
    transport: T,
    message_id: i32,
}

impl<T: Transport> NokiaCareSuite<T> {
    /// Takes over a connection and sets the default time limits.
    pub fn new(mut transport: T) -> Result<Self, Error> {
        transport
            .set_timeout(DEFAULT_TRANSFER_TIMEOUT)
            .map_err(Error::BadConnection)?;
        Ok(Self {
            transport,
            message_id: 0,
        })
    }

    /// Gives the connection back.
    pub fn into_inner(self) -> T {
        self.transport
    }

    /// Sets how long a read and a write may take. `None` leaves that
    /// direction as it is.
    pub fn set_transfer_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> Result<(), Error> {
        self.transport
            .set_timeouts(read, write)
            .map_err(Error::BadConnection)
    }

    /// Cancels what is pending on the pipes and clears an error state.
    pub fn reset_pipes(&mut self) -> Result<(), Error> {
        self.transport.reset_pipes().map_err(Error::BadConnection)
    }

    /// The number that the next request gets. It starts at zero and goes up
    /// by one with every request.
    pub fn next_message_id(&self) -> i32 {
        self.message_id
    }

    /// Sets the number of the next request, to go on where another
    /// conversation with the phone stopped.
    pub fn set_next_message_id(&mut self, id: i32) {
        self.message_id = id;
    }

    // ------------------------------------------------------------------
    // Any request
    // ------------------------------------------------------------------

    /// Sends a request and does not wait for an answer.
    ///
    /// This is for requests that make the phone restart: it drops off the bus
    /// before it answers.
    pub fn send(&mut self, method: &str, params: &Params) -> Result<(), Error> {
        // The original takes the number first and then finds that it cannot
        // add its own parameter, so a refused request uses up a number.
        let id = self.message_id;
        self.message_id = id.wrapping_add(1);
        if params.contains(request::MESSAGE_VERSION) {
            return Err(Error::ReservedParameter);
        }
        self.transport
            .write(&request::encode(id, method, params))
            .map_err(Error::BadConnection)
    }

    /// Sends a request and returns the whole answer.
    pub fn request(&mut self, method: &str, params: &Params) -> Result<Value, Error> {
        self.send(method, params)?;
        let answer = self
            .transport
            .read_vec(ANSWER_BUFFER_SIZE)
            .map_err(Error::BadConnection)?;
        // The original reads the answer as ASCII, which turns every other byte into '?'.
        let text = read_ascii(&answer, 0, answer.len()).unwrap_or_default();
        Value::parse(&text).map_err(|error| Error::BadJson(NotJson::new(error, &answer)))
    }

    /// Makes a request whose result holds nothing of interest.
    ///
    /// The original only checks that the answer is JSON. Here an answer
    /// without a result is an error as well, so that a refusal of the phone
    /// does not pass for success.
    pub fn execute(&mut self, method: &str, params: &Params) -> Result<(), Error> {
        let answer = self.request(method, params)?;
        result_of(&answer).map(|_| ())
    }

    /// Makes a request and returns its result, which is an object.
    pub fn execute_result(&mut self, method: &str, params: &Params) -> Result<Value, Error> {
        let answer = self.request(method, params)?;
        result_object(&answer).cloned()
    }

    /// Makes a request and returns one value of its result.
    pub fn execute_value(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<Value, Error> {
        let answer = self.request(method, params)?;
        element_of(&answer, element).cloned()
    }

    /// Makes a request and returns a text of its result.
    pub fn execute_string(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<String, Error> {
        self.execute_value(method, params, element)?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| wrong_type(element, "a text"))
    }

    /// Makes a request and returns a whole number of its result.
    pub fn execute_integer(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<i32, Error> {
        self.execute_value(method, params, element)?
            .as_i32()
            .ok_or_else(|| wrong_type(element, "a whole number of 32 bits"))
    }

    /// Makes a request and returns bytes of its result. The phone sends them
    /// as an array of numbers.
    pub fn execute_bytes(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<Vec<u8>, Error> {
        self.execute_value(method, params, element)?
            .as_bytes()
            .ok_or_else(|| wrong_type(element, "an array of bytes"))
    }

    /// Makes a request and returns a flag of its result.
    ///
    /// The flag may come as `true` or `false` or as a string. A string that
    /// is not "true", in any case, counts as false.
    pub fn execute_boolean(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<bool, Error> {
        let value = self.execute_value(method, params, element)?;
        flag_of(&value, element)
    }

    /// Makes a request whose result holds a single value, and returns that
    /// value as text, whatever its name is. A value that is not a string is
    /// returned as it is written in the answer.
    ///
    /// When the result holds several values, this is the first one.
    pub fn execute_single_value(&mut self, method: &str, params: &Params) -> Result<String, Error> {
        let answer = self.request(method, params)?;
        let (name, value) = result_object(&answer)?
            .as_object()
            .and_then(<[(String, Value)]>::first)
            .ok_or(Error::EmptyResult)?;
        value
            .display_text()
            .ok_or_else(|| wrong_type(name, "a text"))
    }

    /// Makes a request whose result holds a single flag, and returns it.
    ///
    /// The flag may come as `true` or `false`, as "true" or "false" in any
    /// case, or as 1 or 0.
    pub fn execute_single_boolean(&mut self, method: &str, params: &Params) -> Result<bool, Error> {
        let text = self.execute_single_value(method, params)?;
        let text = text.trim();
        if text == "1" || text.to_uppercase() == "TRUE" {
            Ok(true)
        } else if text == "0" || text.to_uppercase() == "FALSE" {
            Ok(false)
        } else {
            Err(wrong_type("the value", "a flag"))
        }
    }

    /// Makes a request and returns a list of its result as texts. An entry
    /// that is not a string is returned as it is written in the answer.
    pub fn execute_string_list(
        &mut self,
        method: &str,
        params: &Params,
        element: &str,
    ) -> Result<Vec<String>, Error> {
        let answer = self.request(method, params)?;
        element_of(&answer, element)?
            .as_array()
            .and_then(|entries| entries.iter().map(Value::display_text).collect())
            .ok_or_else(|| wrong_type(element, "a list of texts"))
    }

    // ------------------------------------------------------------------
    // The requests of the application
    // ------------------------------------------------------------------

    fn read_string(&mut self, method: &str, element: &str) -> Result<String, Error> {
        self.execute_string(method, &Params::new(), element)
    }

    fn read_bytes(&mut self, method: &str, element: &str) -> Result<Vec<u8>, Error> {
        self.execute_bytes(method, &Params::new(), element)
    }

    /// The operator that the phone was made for, such as `000-NL`.
    pub fn operator_name(&mut self) -> Result<String, Error> {
        self.read_string("ReadOperatorName", "OperatorName")
    }

    /// The model name with the variant, such as `RM-821_eu_denmark_251`.
    pub fn manufacturer_model_name(&mut self) -> Result<String, Error> {
        self.read_string("ReadManufacturerModelName", "ManufacturerModelName")
    }

    /// The product code, such as `059Q9D7`.
    pub fn product_code(&mut self) -> Result<String, Error> {
        self.read_string("ReadProductCode", "ProductCode")
    }

    /// The firmware version, such as `3051.40000.1349.0007`.
    pub fn firmware_version(&mut self) -> Result<String, Error> {
        self.read_string("ReadSwVersion", "SwVersion")
    }

    /// The hardware version, such as `1002`.
    pub fn hardware_version(&mut self) -> Result<String, Error> {
        self.read_string("ReadHwVersion", "HWVersion")
    }

    /// The IMEI.
    ///
    /// In normal mode the application names the SIM slot, 0 or 1; a phone
    /// with one slot answers with an error for slot 1. In label mode it asks
    /// without a slot.
    pub fn serial_number(&mut self, subscription: Option<u32>) -> Result<String, Error> {
        let params = match subscription {
            Some(subscription) => Params::new().with("SubscriptionId", subscription),
            None => Params::new(),
        };
        self.execute_string("ReadSerialNumber", &params, "SerialNumber")
    }

    /// The public id of the phone, 20 bytes.
    pub fn public_id(&mut self) -> Result<Vec<u8>, Error> {
        self.read_bytes("ReadPublicId", "PublicId")
    }

    /// The Bluetooth address, 6 bytes.
    pub fn bluetooth_address(&mut self) -> Result<Vec<u8>, Error> {
        self.read_bytes("ReadBtId", "BtId")
    }

    /// One of the WLAN addresses, 6 bytes. The application asks for numbers 1
    /// to 4.
    pub fn wlan_mac_address(&mut self, number: u8) -> Result<Vec<u8>, Error> {
        self.read_bytes("ReadWlanMacAddress", &format!("WlanMacAddress{number}"))
    }

    /// Whether the production of the phone was finished, which is when the
    /// security of the boot loader was switched on.
    pub fn production_done(&mut self) -> Result<bool, Error> {
        self.execute_boolean("ReadProductionDoneState", &Params::new(), "ProductionDone")
    }

    /// The security mode, such as `Restricted`.
    pub fn security_mode(&mut self) -> Result<String, Error> {
        self.read_string("GetSecurityMode", "SecMode")
    }

    /// Whether the security of the boot loader is on: the security mode is
    /// restricted and, when the phone reports it, the production is done.
    ///
    /// This makes two requests. Like the application, it takes every security
    /// mode with "restricted" in its name as restricted.
    pub fn bootloader_security_enabled(&mut self) -> Result<bool, Error> {
        let production_done = match self.production_done() {
            Ok(done) => Some(done),
            Err(error) if error.is_not_reported() => None,
            Err(error) => return Err(error),
        };
        let restricted = self.security_mode()?.to_uppercase().contains("RESTRICTED");
        Ok(restricted && production_done.unwrap_or(true))
    }

    /// Whether the phone is locked to an operator.
    pub fn simlock_active(&mut self) -> Result<bool, Error> {
        self.execute_boolean("ReadSimlockActive", &Params::new(), "SimLockActive")
    }

    /// The state of the keys and policies of UEFI Secure Boot.
    ///
    /// The application makes this request once for every value. Here it is
    /// made once, and a value that the answer lacks is `None`.
    pub fn uefi_certificate_status(&mut self) -> Result<UefiCertificateStatus, Error> {
        let result = self.execute_result("GetUefiCertificateStatus", &Params::new())?;
        let text = |element: &str| match result.get(element) {
            None => Ok(None),
            Some(value) if value.kind() == Kind::Null => Ok(None),
            Some(value) => value
                .as_str()
                .map(|text| Some(text.to_owned()))
                .ok_or_else(|| wrong_type(element, "a text")),
        };
        Ok(UefiCertificateStatus {
            boot_policy: text("BootPolicy")?,
            db: text("Db")?,
            dbx: text("Dbx")?,
            kek: text("Kek")?,
            pk: text("Pk")?,
        })
    }

    /// The product type, such as `RM-821`.
    pub fn product_type(&mut self) -> Result<String, Error> {
        self.execute_single_value("ReadTypeDesignator", &Params::new())
    }

    /// Whether the secure boot of the platform is on.
    pub fn platform_secure_boot_enabled(&mut self) -> Result<bool, Error> {
        self.execute_single_boolean("ReadPlatformSecureBootEnabled", &Params::new())
    }

    /// Whether the phone only takes signed FFU images.
    pub fn secure_ffu_enabled(&mut self) -> Result<bool, Error> {
        self.execute_single_boolean("ReadSecureFfuEnabled", &Params::new())
    }

    /// Whether debugging is switched off.
    pub fn debug_disabled(&mut self) -> Result<bool, Error> {
        self.execute_single_boolean("ReadDebugDisabled", &Params::new())
    }

    /// Whether the phone has its secure hardware key.
    pub fn shk_enabled(&mut self) -> Result<bool, Error> {
        self.execute_single_boolean("ReadSHKEnabled", &Params::new())
    }

    /// Whether the phone has the certificate of this name. The application
    /// asks for `RDC`.
    pub fn certificate_available(&mut self, name: &str) -> Result<bool, Error> {
        self.execute_single_boolean(
            "ReadCertificateAvailable",
            &Params::new().with("CertName", name),
        )
    }

    /// From where the phone can start its test mode. `USB` means that it
    /// takes the test mode image from the computer.
    pub fn test_mode_boot_methods(&mut self) -> Result<Vec<String>, Error> {
        self.execute_string_list(
            "ReadSupportedTestModeBootMethods",
            &Params::new(),
            "BootMethod",
        )
    }

    /// The names of the log files that the phone can hand out.
    pub fn supported_log_files(&mut self) -> Result<Vec<String>, Error> {
        self.execute_string_list("GetSupportedLogFiles", &Params::new(), "SupportedLogFiles")
    }

    /// The size of a log file in bytes.
    pub fn log_file_size(&mut self, name: &str) -> Result<u32, Error> {
        let size = self.execute_integer(
            "ReadLogFileSize",
            &Params::new().with("LogFile", name),
            "LogSize",
        )?;
        u32::try_from(size).map_err(|_| wrong_type("LogSize", "a size"))
    }

    /// Reads `size` bytes of a log file from `offset` on. The phone may
    /// return fewer. A part without bytes means that there is no more.
    pub fn read_log_file_part(
        &mut self,
        name: &str,
        offset: u32,
        size: u32,
    ) -> Result<Vec<u8>, Error> {
        let params = Params::new()
            .with("LogFile", name)
            .with("ReadOffset", offset)
            .with("ReadSize", size);
        let result = self.execute_result("ReadLogFile", &params)?;
        let log = result
            .get("Log")
            .ok_or_else(|| Error::MissingElement("Log".to_owned()))?;
        if log.kind() == Kind::Null {
            return Ok(Vec::new());
        }
        // The phone sends the bytes as base64 text.
        log.as_str()
            .and_then(base64::decode)
            .ok_or_else(|| wrong_type("Log", "base64 text"))
    }

    /// Reads a log file, part by part.
    ///
    /// Like the application, this stops at the first part that the phone does
    /// not deliver and returns what it has; [`LogFile::is_complete`] tells.
    pub fn read_log_file(&mut self, name: &str) -> Result<LogFile, Error> {
        let size = self.log_file_size(name)?;
        let mut data = Vec::new();
        loop {
            let offset = u32::try_from(data.len()).unwrap_or(u32::MAX);
            if offset >= size {
                break;
            }
            let part = match self.read_log_file_part(name, offset, LOG_PART_SIZE.min(size - offset))
            {
                Ok(part) => part,
                Err(error) if error.is_not_reported() => break,
                Err(error) => return Err(error),
            };
            if part.is_empty() {
                break;
            }
            data.extend_from_slice(&part);
        }
        Ok(LogFile { data, size })
    }

    /// Asks the phone, in label mode, for its terminal response. It holds the
    /// public id and the hash of the root key.
    pub fn terminal_challenge(&mut self) -> Result<TerminalResponse, Error> {
        let params = Params::new()
            .with("AsskMask", &ASSK_MASK)
            .with("Challenge", vec![0u8; CHALLENGE_SIZE])
            .with("AsicIndex", 0);
        let response = self.execute_bytes("TerminalChallenge", &params, "TerminalResponse")?;
        TerminalResponse::parse(&response)
    }

    /// Writes an item of the non-volatile memory of the modem. This works in
    /// label mode only.
    pub fn write_nv_data(&mut self, id: u32, data: &[u8]) -> Result<(), Error> {
        self.execute(
            "WriteNVData",
            &Params::new().with("ID", id).with("NVData", data),
        )
    }

    /// Reads an item of the non-volatile memory of the modem. This works in
    /// label mode only.
    pub fn read_nv_data(&mut self, id: u32) -> Result<Vec<u8>, Error> {
        self.execute_bytes("ReadNVData", &Params::new().with("ID", id), "NVData")
    }

    /// Tells the phone to restart in another mode, with a hardware reset.
    ///
    /// The phone drops off the bus as soon as it acts on this, so no answer
    /// is read. The caller has to wait for the phone to come back.
    pub fn set_device_mode(&mut self, mode: DeviceMode) -> Result<(), Error> {
        let params = Params::new()
            .with("DeviceMode", mode.name())
            .with("ResetMethod", "HwReset");
        self.send("SetDeviceMode", &params)
    }

    /// Tells the phone to restart in the flash application.
    pub fn switch_to_flash_mode(&mut self) -> Result<(), Error> {
        self.set_device_mode(DeviceMode::Flash)
    }

    /// Tells the phone to restart.
    pub fn reboot(&mut self) -> Result<(), Error> {
        self.set_device_mode(DeviceMode::Normal)
    }

    /// Tells the phone to switch itself off.
    pub fn power_off(&mut self) -> Result<(), Error> {
        self.set_device_mode(DeviceMode::PowerOff)
    }
}

#[cfg(test)]
mod tests;
