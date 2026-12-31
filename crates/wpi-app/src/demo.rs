//! A simulated Lumia, for `--demo` and for the tests.
//!
//! [`DemoLumia`] is a Lumia 630 (Bootloader Spec B) that exists only in
//! memory. It speaks the protocols of the real phone, byte for byte as the
//! protocol crates expect them: Nokia Care Suite in normal and label mode,
//! and the boot manager, flash and phone info applications in between. It
//! leaves the bus and comes back in another mode when it is told to, the
//! way a real phone restarts, and it takes an FFU image. It is plugged into
//! a [`SimBus`] like any simulated phone.
//!
//! [`DemoBus`] puts a [`SimBus`] on the wall clock, so that the phone in the
//! demo takes a moment to restart and a flash takes a moment to run.
//!
//! [`firmware`] is what the demo downloads in place of LumiaDB: the demo
//! makes no network requests.
//!
//! [`scenes`] are states of the program on this phone, by name, for tests
//! and pictures.

pub mod firmware;
pub mod scenes;

use std::collections::VecDeque;
use std::thread;
use std::time::{Duration, Instant};

use lumia_ncsd::Value;
use wpi_core::sim::{EndlessWait, Presence, SimBus, SimLink, SimPhone};
use wpi_core::{Bus, BusDevice, BusError};
use wpi_gpt::{Gpt, Partition};
use wpi_transport::{Result as TransferResult, Transport, TransportError};

/// The modes the simulated phone can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoMode {
    /// Windows is running.
    Normal,
    /// The manufacturing operating system is running.
    Label,
    /// The boot manager.
    BootManager,
    /// The flash application.
    Flash,
    /// The phone info application.
    PhoneInfo,
    /// The storage shows as a disk.
    MassStorage,
}

/// What kind of phone the simulation is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoConfig {
    /// The mode the phone is in when it is plugged in.
    pub start: DemoMode,
    /// Whether the boot loader security is off: the phone then has an RDC
    /// certificate, gives its partition table in flash mode and goes to mass
    /// storage mode.
    pub unlocked: bool,
    /// The flash application refuses the payload message after this many
    /// with a hash mismatch, as a phone does with a damaged image.
    pub fail_flash_after: Option<u32>,
    /// The name the phone reports on the bus.
    pub product: String,
    /// The platform ID of the phone.
    pub platform_id: String,
}

impl Default for DemoConfig {
    fn default() -> Self {
        DemoConfig {
            start: DemoMode::Normal,
            unlocked: false,
            fail_flash_after: None,
            product: "Lumia 630".to_owned(),
            platform_id: DEMO_PLATFORM.to_owned(),
        }
    }
}

/// The platform ID of the simulated phone. An FFU image for it has to be
/// made for `Nokia.MSM8226.P6036`.
pub const DEMO_PLATFORM: &str = "Nokia.MSM8226.P6036.1.2";

/// How long the simulated phone is off the bus when it restarts into a
/// boot loader mode.
const TO_BOOT_LOADER: Duration = Duration::from_secs(5);
/// How long the boot manager waits for a command when the phone restarts
/// on its way to Windows. A command keeps it there.
const BOOT_WINDOW: Duration = Duration::from_secs(3);
/// How long Windows takes to start after the boot manager.
const TO_WINDOWS: Duration = Duration::from_secs(12);

const FIRMWARE: &str = "3058.50000.1425.0005";
const PRODUCT_CODE: &str = "059V1R8";
const PRODUCT_TYPE: &str = "RM-976";
const IMEI: &str = "004999010640000";
const PUBLIC_ID: [u8; 20] = [
    0x3A, 0x91, 0x07, 0xC4, 0x5E, 0x22, 0xB8, 0x6F, 0x10, 0xD3, 0x47, 0x8A, 0x9C, 0x01, 0x6E, 0xF2,
    0x35, 0xA8, 0x4B, 0x7D,
];
const ROOT_KEY_HASH: [u8; 32] = [
    0x9C, 0xFA, 0x9A, 0xD0, 0x1D, 0x54, 0x36, 0x0D, 0x1D, 0xB2, 0x57, 0x9C, 0x8C, 0x64, 0x2E, 0x1C,
    0x75, 0x5A, 0x8C, 0x24, 0x7E, 0x06, 0x92, 0x52, 0x3E, 0xA9, 0x83, 0x2F, 0x6E, 0x9D, 0xF8, 0x18,
];
const BLUETOOTH: [u8; 6] = [0xA8, 0xA1, 0x98, 0x3C, 0x51, 0x0E];
const WLAN: [u8; 6] = [0xA8, 0xA1, 0x98, 0x3C, 0x51, 0x0F];
/// The eMMC: 7.2 GB from Toshiba.
const EMMC_SECTORS: u32 = 15_269_888;
const LOG_FILES: [(&str, &str); 2] = [
    (
        "Boot.log",
        "Boot 00:00:01 UEFI\nBoot 00:00:04 Windows Phone\n",
    ),
    ("Update.log", "No updates were installed.\n"),
];

/// Where the phone comes back after it left the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It does not come back.
    Off,
    /// Straight into this mode.
    Into(DemoMode),
    /// Into Windows, passing the boot manager on the way, as a restarting
    /// Lumia does.
    Windows,
}

/// Where a phone that answered goes next.
#[derive(Debug, Clone, Copy)]
struct Leave {
    away: Duration,
    next: Next,
}

#[derive(Debug, Clone, Copy)]
enum State {
    In(DemoMode),
    Away { left: Duration, next: Next },
    Off,
}

/// A simulated Lumia 630. See the [module documentation](self).
pub struct DemoLumia {
    config: DemoConfig,
    state: State,
    /// Where the phone goes once it has said what it has to say.
    leaving: Option<Leave>,
    to_say: VecDeque<Vec<u8>>,
    /// Payload messages of the flash that is running.
    payloads: u32,
    /// While the boot manager is passed on the way to Windows: how long it
    /// still waits for a command.
    passing: Option<Duration>,
    /// Where the next restart goes, set with the parameter `UBF`.
    boot_to: Option<DemoMode>,
}

impl DemoLumia {
    /// A phone of this kind, in its start mode.
    pub fn new(config: DemoConfig) -> Self {
        DemoLumia {
            state: State::In(config.start),
            config,
            leaving: None,
            to_say: VecDeque::new(),
            payloads: 0,
            passing: None,
            boot_to: None,
        }
    }

    /// The mode the phone is in, or `None` while it is off the bus.
    pub fn mode(&self) -> Option<DemoMode> {
        match self.state {
            State::In(mode) => Some(mode),
            _ => None,
        }
    }

    fn depart(&mut self, leave: Leave) {
        self.leaving = None;
        self.to_say.clear();
        self.payloads = 0;
        self.passing = None;
        self.state = match leave.next {
            Next::Off => State::Off,
            next => State::Away {
                left: leave.away,
                next,
            },
        };
    }

    fn arrive(&mut self, next: Next) {
        self.state = match next {
            Next::Off => State::Off,
            Next::Into(mode) => State::In(mode),
            Next::Windows => {
                self.passing = Some(BOOT_WINDOW);
                State::In(DemoMode::BootManager)
            }
        };
    }

    /// Restarts: into the mode that the parameter `UBF` asked for, or into
    /// Windows.
    fn restart(&mut self) -> Leave {
        match self.boot_to.take() {
            Some(mode) => Leave {
                away: TO_WINDOWS,
                next: Next::Into(mode),
            },
            None => Leave {
                away: TO_BOOT_LOADER,
                next: Next::Windows,
            },
        }
    }

    fn say(&mut self, answer: impl Into<Vec<u8>>) {
        self.to_say.push_back(answer.into());
    }

    /// Answers, then leaves the bus.
    fn say_and_leave(&mut self, answer: impl Into<Vec<u8>>, leave: Leave) {
        self.say(answer);
        self.leaving = Some(leave);
    }

    /// Leaves the bus at once, without an answer.
    fn leave_now(&mut self, leave: Leave) {
        self.depart(leave);
    }

    fn presence_of(&self, mode: DemoMode) -> Presence {
        let (vendor, product) = match mode {
            DemoMode::Normal => (0x0421, 0x0661),
            DemoMode::Label => (0x0421, 0x0713),
            DemoMode::BootManager | DemoMode::Flash | DemoMode::PhoneInfo => (0x0421, 0x066E),
            DemoMode::MassStorage => (0x045E, MASS_STORAGE_PRODUCT),
        };
        Presence::new(vendor, product).named(&self.config.product)
    }

    // ------------------------------------------------------------------
    // Normal and label mode: JSON-RPC
    // ------------------------------------------------------------------

    fn care_suite(&mut self, data: &[u8], label: bool) {
        let text = String::from_utf8_lossy(data);
        let Ok(request) = Value::parse(&text) else {
            return;
        };
        let id = request.get("id").and_then(Value::as_i64).unwrap_or(0);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = request.get("params");
        let param = |name: &str| params.and_then(|params| params.get(name)).cloned();

        if method == "SetDeviceMode" {
            match param("DeviceMode").as_ref().and_then(Value::as_str) {
                Some("Flash") => self.leave_now(Leave {
                    away: TO_BOOT_LOADER,
                    next: Next::Into(DemoMode::Flash),
                }),
                Some("Normal") => {
                    let leave = self.restart();
                    self.leave_now(leave);
                }
                Some("PowerOff") => self.leave_now(OFF),
                _ => self.say(rpc_error(id)),
            }
            return;
        }

        let security_on = !self.config.unlocked;
        let result = match method.as_str() {
            "ReadManufacturerModelName" => {
                Some(format!(r#""ManufacturerModelName":"{PRODUCT_TYPE}_eu_euro1_212""#))
            }
            "ReadProductCode" => Some(format!(r#""ProductCode":"{PRODUCT_CODE}""#)),
            "ReadSwVersion" => Some(format!(r#""SwVersion":"{FIRMWARE}""#)),
            "ReadSerialNumber" => match param("SubscriptionId").and_then(|id| id.as_i64()) {
                Some(0) | None => Some(format!(r#""SerialNumber":"{IMEI}""#)),
                // A phone with one SIM slot has no second IMEI.
                _ => None,
            },
            "ReadBtId" => Some(format!(r#""BtId":{}"#, json_bytes(&BLUETOOTH))),
            "ReadWlanMacAddress" => Some(format!(r#""WlanMacAddress1":{}"#, json_bytes(&WLAN))),
            "ReadProductionDoneState" => Some(r#""ProductionDone":true"#.to_owned()),
            "TerminalChallenge" if label => Some(format!(
                r#""TerminalResponse":{}"#,
                json_bytes(&terminal_response())
            )),
            "ReadOperatorName" if !label => Some(r#""OperatorName":"000-DE""#.to_owned()),
            "ReadHwVersion" if !label => Some(r#""HWVersion":"6012""#.to_owned()),
            "ReadPublicId" if !label => Some(format!(r#""PublicId":{}"#, json_bytes(&PUBLIC_ID))),
            "GetSecurityMode" if !label => Some(format!(
                r#""SecMode":"{}""#,
                if security_on { "Restricted" } else { "Open" }
            )),
            "ReadSimlockActive" if !label => Some(r#""SimLockActive":false"#.to_owned()),
            "GetUefiCertificateStatus" if !label => Some(
                r#""BootPolicy":"Production","Db":"Production","Dbx":"Production","Kek":"Production","Pk":"Production""#
                    .to_owned(),
            ),
            "ReadTypeDesignator" if !label => {
                Some(format!(r#""TypeDesignator":"{PRODUCT_TYPE}""#))
            }
            "ReadPlatformSecureBootEnabled" if !label => {
                Some(r#""PlatformSecureBootEnabled":true"#.to_owned())
            }
            "ReadSecureFfuEnabled" if !label => Some(r#""SecureFfuEnabled":true"#.to_owned()),
            "ReadDebugDisabled" if !label => Some(r#""DebugDisabled":true"#.to_owned()),
            "ReadSHKEnabled" if !label => Some(r#""SHKEnabled":true"#.to_owned()),
            "ReadCertificateAvailable" if !label => Some(format!(
                r#""CertificateAvailable":{}"#,
                !security_on
            )),
            "ReadSupportedTestModeBootMethods" if !label => {
                Some(r#""BootMethod":["USB"]"#.to_owned())
            }
            "GetSupportedLogFiles" if !label => {
                let names: Vec<String> = LOG_FILES
                    .iter()
                    .map(|(name, _)| format!(r#""{name}""#))
                    .collect();
                Some(format!(r#""SupportedLogFiles":[{}]"#, names.join(",")))
            }
            "ReadLogFileSize" if !label => log_file(&param("LogFile"))
                .map(|content| format!(r#""LogSize":{}"#, content.len())),
            "ReadLogFile" if !label => log_file(&param("LogFile")).map(|content| {
                let offset = param("ReadOffset").and_then(|v| v.as_i64()).unwrap_or(0);
                let size = param("ReadSize").and_then(|v| v.as_i64()).unwrap_or(0);
                let start = usize::try_from(offset).unwrap_or(0).min(content.len());
                let end = start
                    .saturating_add(usize::try_from(size).unwrap_or(0))
                    .min(content.len());
                format!(r#""Log":"{}""#, base64(&content.as_bytes()[start..end]))
            }),
            _ => None,
        };
        self.say(match result {
            Some(body) => format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{{body}}}}}"#),
            None => rpc_error(id),
        });
    }

    // ------------------------------------------------------------------
    // The UEFI applications
    // ------------------------------------------------------------------

    fn uefi(&mut self, data: &[u8], mode: DemoMode) {
        // Any command but the question for the versions keeps a passing
        // boot manager where it is; the one that tells it so is `NOKD`.
        if data != b"NOKV" {
            self.passing = None;
        }
        if data.starts_with(b"NOKXCB") {
            self.switch(data.get(6).copied().unwrap_or(0), mode);
            return;
        }
        match data {
            b"NOKV" => {
                let answer = match mode {
                    DemoMode::BootManager => self.boot_manager_info(),
                    DemoMode::PhoneInfo => b"NOKV\0\x03\x02\x00\x02\x05\x00".to_vec(),
                    _ => self.flash_info(),
                };
                self.say(answer);
            }
            b"NOKI" => self.say(*b"NOKI"),
            b"NOKD" => self.say(*b"NOKD"),
            b"NOKZ" => self.say_and_leave(*b"NOKZ", OFF),
            b"NOKR" => {
                let leave = self.restart();
                self.leave_now(leave);
            }
            // The boot manager goes on to Windows, the phone info
            // application restarts.
            b"NOKA" if mode == DemoMode::BootManager => self.leave_now(Leave {
                away: TO_WINDOWS,
                next: Next::Into(DemoMode::Normal),
            }),
            b"NOKA" if mode == DemoMode::PhoneInfo => {
                let leave = self.restart();
                self.leave_now(leave);
            }
            // The boot manager starts the other applications without an
            // answer, on the open connection.
            b"NOKS" if mode == DemoMode::BootManager => self.state = State::In(DemoMode::Flash),
            b"NOKP" if mode == DemoMode::BootManager => {
                self.state = State::In(DemoMode::PhoneInfo);
            }
            b"NOKM" if mode == DemoMode::Flash && self.config.unlocked => self.say_and_leave(
                *b"NOKM\0\0\0\0",
                Leave {
                    away: TO_BOOT_LOADER,
                    next: Next::Into(DemoMode::MassStorage),
                },
            ),
            _ if mode == DemoMode::Flash && data.starts_with(b"NOKXFW") => {
                let name = String::from_utf8_lossy(data.get(7..11).unwrap_or_default())
                    .trim_matches('\0')
                    .to_owned();
                let value = data.get(15).copied();
                match (name.as_str(), value) {
                    ("UBF", Some(b'Y')) => self.boot_to = Some(DemoMode::Label),
                    ("UBF", Some(b'M')) if self.config.unlocked => {
                        self.boot_to = Some(DemoMode::MassStorage);
                    }
                    _ => {}
                }
                self.say(*b"NOKXFW\0\0");
            }
            b"NOKT" if mode == DemoMode::BootManager || self.config.unlocked => {
                self.say(gpt_answer());
            }
            _ if mode == DemoMode::Flash && data.starts_with(b"NOKXFR") => {
                let name = String::from_utf8_lossy(data.get(7..).unwrap_or_default())
                    .trim_matches('\0')
                    .to_owned();
                let answer = match self.param(&name) {
                    Some(value) => param_answer(&value),
                    None => b"NOKU".to_vec(),
                };
                self.say(answer);
            }
            _ if mode == DemoMode::Flash && data.starts_with(b"NOKXFS") => self.flash(data),
            _ if mode == DemoMode::PhoneInfo && data.starts_with(b"NOKXPH") => {
                let name = String::from_utf8_lossy(data.get(6..).unwrap_or_default())
                    .trim_matches('\0')
                    .to_owned();
                let value = match name.as_str() {
                    "TYPE" => Some(PRODUCT_TYPE),
                    "CTR" => Some(PRODUCT_CODE),
                    "IMEI" => Some(IMEI),
                    "HWID" => Some("6012"),
                    _ => None,
                };
                match value {
                    Some(value) => {
                        let mut answer = b"NOKXPH".to_vec();
                        answer.extend((value.len() as u16).to_be_bytes());
                        answer.extend(value.as_bytes());
                        self.say(answer);
                    }
                    None => self.say(*b"NOKU"),
                }
            }
            _ => self.say(*b"NOKU"),
        }
    }

    /// `NOKXCB` with the letter of a mode.
    fn switch(&mut self, letter: u8, mode: DemoMode) {
        const ACCEPTED: &[u8] = b"NOKXCB\0\0";
        const REFUSED: &[u8] = b"NOKXCB\0\x01";
        match letter {
            // The applications change places on the open connection.
            b'F' => self.become_now(ACCEPTED, DemoMode::Flash),
            b'B' => self.become_now(ACCEPTED, DemoMode::BootManager),
            b'P' => self.become_now(ACCEPTED, DemoMode::PhoneInfo),
            b'W' | b'R' => {
                let leave = self.restart();
                self.say_and_leave(ACCEPTED, leave);
            }
            b'M' if self.config.unlocked && mode != DemoMode::PhoneInfo => self.say_and_leave(
                ACCEPTED,
                Leave {
                    away: TO_BOOT_LOADER,
                    next: Next::Into(DemoMode::MassStorage),
                },
            ),
            b'M' => self.say(REFUSED),
            _ => self.say(*b"NOKU"),
        }
    }

    fn become_now(&mut self, answer: &[u8], mode: DemoMode) {
        self.say(answer.to_vec());
        self.payloads = 0;
        self.state = State::In(mode);
    }

    fn flash_info(&self) -> Vec<u8> {
        let mut blocks: Vec<(u8, Vec<u8>)> = vec![
            (0x01, 0x0010_0000u32.to_be_bytes().to_vec()),
            (0x02, 0x0010_0000u32.to_be_bytes().to_vec()),
            (0x03, EMMC_SECTORS.to_be_bytes().to_vec()),
            (0x05, self.config.platform_id.as_bytes().to_vec()),
            (0x0D, vec![1, 0]),
        ];
        let secure = !self.config.unlocked;
        blocks.push((
            0x0F,
            vec![
                1,
                1,                 // Platform Secure Boot
                1,                 // Secure FFU
                1,                 // JTAG disabled
                u8::from(!secure), // RDC
                0,                 // Authenticated
                u8::from(secure),  // UEFI Secure Boot
                1,                 // Secondary hardware key
            ],
        ));
        // Synchronous protocols version 1 and 2.
        blocks.push((0x10, vec![1, 0x00, 0x05]));
        blocks.push((0x1F, vec![0]));
        info_answer(2, (2, 0), (2, 27), &blocks)
    }

    fn boot_manager_info(&self) -> Vec<u8> {
        let blocks = [
            (0x01, 0x0010_0000u32.to_be_bytes().to_vec()),
            (0x04, vec![2, 0, 2, 27]),
        ];
        info_answer(1, (2, 0), (2, 3), &blocks)
    }

    fn param(&self, name: &str) -> Option<Vec<u8>> {
        let unlocked = self.config.unlocked;
        Some(match name {
            "FVER" => FIRMWARE.as_bytes().to_vec(),
            "RRKH" => ROOT_KEY_HASH.to_vec(),
            "DPI" => self.config.platform_id.as_bytes().to_vec(),
            "PID" => [&[0, 0, 0, 0][..], &PUBLIC_ID].concat(),
            "CID" => vec![0x00, 0x11, 0x01, 0x00, 0x30, 0x33, 0x32, 0x47, 0x45, 0x34],
            "EMS" => EMMC_SECTORS.to_be_bytes().to_vec(),
            // 77 % and 450 mA going in; the phone sends both a little odd.
            "CS" => [76u32.to_be_bytes(), (-450i32).to_be_bytes()].concat(),
            // Most fuses blown, SIM lock and fast boot not.
            "FCS" => 0x0000_07EFu32.to_be_bytes().to_vec(),
            "SS" => vec![0, 1, 1, 0, u8::from(unlocked), 0, u8::from(!unlocked), 1],
            "FAI" => vec![0, 2, 0, 2, 27, 0],
            "SFPI" => vec![0x00, 0x05],
            "BITL" => vec![0],
            _ => return None,
        })
    }

    /// A message of the secure flash command.
    fn flash(&mut self, data: &[u8]) {
        let subblock = data.get(0x0C..0x10).map_or(0, |bytes| {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        });
        match subblock {
            // The headers start a flash.
            0x0B | 0x21 => {
                self.payloads = 0;
                self.say(*b"NOKXFS\0\0");
            }
            // Payload.
            0x0C | 0x1B | 0x1D => {
                if self
                    .config
                    .fail_flash_after
                    .is_some_and(|limit| self.payloads >= limit)
                {
                    self.say(*b"NOKXFS\x10\x03");
                } else {
                    self.payloads += 1;
                    self.say(*b"NOKXFS\0\0");
                }
            }
            _ => self.say(*b"NOKXFS\x00\x08"),
        }
    }
}

impl SimPhone for DemoLumia {
    fn presence(&self) -> Option<Presence> {
        match self.state {
            State::In(mode) => Some(self.presence_of(mode)),
            State::Away { .. } | State::Off => None,
        }
    }

    fn eject(&mut self) -> Result<(), wpi_usb::Error> {
        if !matches!(self.state, State::In(DemoMode::MassStorage)) {
            return Err(wpi_usb::Error::EjectIgnored);
        }
        // With the patch of this tool: the phone restarts to Windows.
        self.leave_now(Leave {
            away: TO_BOOT_LOADER,
            next: Next::Windows,
        });
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        if let Some(leave) = self.leaving {
            // Restarting already; what was not read is lost.
            self.depart(leave);
            return Err(TransportError::Disconnected);
        }
        let State::In(mode) = self.state else {
            return Err(TransportError::Disconnected);
        };
        match mode {
            DemoMode::Normal => self.care_suite(data, false),
            DemoMode::Label => self.care_suite(data, true),
            // Only a disk, which takes nothing over a pipe.
            DemoMode::MassStorage => {}
            uefi => self.uefi(data, uefi),
        }
        Ok(())
    }

    fn read(&mut self, max: usize) -> TransferResult<Vec<u8>> {
        let Some(mut answer) = self.to_say.pop_front() else {
            if let Some(leave) = self.leaving {
                self.depart(leave);
                return Err(TransportError::Disconnected);
            }
            return Err(TransportError::Timeout);
        };
        if answer.len() > max {
            let rest = answer.split_off(max);
            self.to_say.push_front(rest);
        }
        if self.to_say.is_empty()
            && let Some(leave) = self.leaving
        {
            self.depart(leave);
        }
        Ok(answer)
    }

    fn advance(&mut self, by: Duration) {
        if let Some(leave) = self.leaving {
            self.depart(leave);
        }
        if let Some(left) = self.passing {
            if by >= left {
                // Nobody stopped the boot manager: on to Windows.
                self.depart(Leave {
                    away: TO_WINDOWS,
                    next: Next::Into(DemoMode::Normal),
                });
            } else {
                self.passing = Some(left - by);
            }
        }
        if let State::Away { left, next } = self.state {
            if by >= left {
                self.arrive(next);
            } else {
                self.state = State::Away {
                    left: left - by,
                    next,
                };
            }
        }
    }
}

/// Switched off: it does not come back.
const OFF: Leave = Leave {
    away: Duration::ZERO,
    next: Next::Off,
};

fn rpc_error(id: i64) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32601,"message":"Method not found"}}}}"#
    )
}

fn json_bytes(bytes: &[u8]) -> String {
    let numbers: Vec<String> = bytes.iter().map(u8::to_string).collect();
    format!("[{}]", numbers.join(","))
}

fn log_file(name: &Option<Value>) -> Option<&'static str> {
    let name = name.as_ref()?.as_str()?;
    LOG_FILES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, content)| *content)
}

/// Base64 with padding, as the phone sends log files.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in data.chunks(3) {
        let bytes = [
            group[0],
            group.get(1).copied().unwrap_or(0),
            group.get(2).copied().unwrap_or(0),
        ];
        let value = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= group.len() {
                out.push(char::from(
                    ALPHABET[(value >> (18 - 6 * index) & 0x3F) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What the phone answers to a terminal challenge in label mode: the root
/// node with the public ID (node 3) and the hash of the root key (node 7).
fn terminal_response() -> Vec<u8> {
    let mut nodes = Vec::new();
    for (number, data) in [(3i32, &PUBLIC_ID[..]), (7, &ROOT_KEY_HASH[..])] {
        nodes.extend(number.to_le_bytes());
        nodes.extend((data.len() as i32).to_le_bytes());
        nodes.extend_from_slice(data);
    }
    let mut response = 0x10000i32.to_le_bytes().to_vec();
    response.extend((nodes.len() as i32).to_le_bytes());
    response.extend(nodes);
    response
}

/// The answer to `NOKV`: application, versions and the blocks of values.
fn info_answer(
    app: u8,
    protocol: (u8, u8),
    version: (u8, u8),
    blocks: &[(u8, Vec<u8>)],
) -> Vec<u8> {
    let mut answer = b"NOKV\0".to_vec();
    answer.extend([app, protocol.0, protocol.1, version.0, version.1]);
    answer.push(blocks.len() as u8);
    for (id, payload) in blocks {
        answer.push(*id);
        answer.extend((payload.len() as u16).to_be_bytes());
        answer.extend(payload);
    }
    answer
}

/// The answer to a question for a parameter (`NOKXFR`).
fn param_answer(value: &[u8]) -> Vec<u8> {
    let mut answer = b"NOKXFR".to_vec();
    answer.resize(0x10, 0);
    answer.push(value.len() as u8);
    answer.extend_from_slice(value);
    answer
}

/// The partitions of the simulated phone: name and size in sectors.
const PARTITIONS: [(&str, u64); 19] = [
    ("DPP", 0x4000),
    ("MODEM_FSG", 0x1800),
    ("MODEM_FS1", 0x1800),
    ("MODEM_FS2", 0x1800),
    ("MODEM_FSC", 0x8),
    ("SSD", 0x10),
    ("SBL1", 0x400),
    ("SBL1_UPDATE", 0x400),
    ("RPM", 0x400),
    ("TZ", 0x400),
    ("WINSECAPP", 0x400),
    ("UEFI", 0xC00),
    ("UEFI_BS_NV", 0x100),
    ("UEFI_NV", 0x100),
    ("PLAT", 0x4000),
    ("EFIESP", 0x10000),
    ("MMOS", 0x15000),
    ("MainOS", 0x4B0000),
    ("Data", 0),
];

/// The answer of the boot manager to `NOKT`: a header, the protective MBR
/// and the 0x21 sectors of the partition table.
fn gpt_answer() -> Vec<u8> {
    let mut answer = b"NOKT\0\0\0\0".to_vec();
    answer.extend(protective_mbr());
    answer.extend(gpt_sectors(u64::from(EMMC_SECTORS), &PARTITIONS));
    answer
}

fn protective_mbr() -> Vec<u8> {
    let mut mbr = vec![0u8; 0x200];
    mbr[0x1FE] = 0x55;
    mbr[0x1FF] = 0xAA;
    mbr
}

/// The 0x21 sectors of a partition table from sector 1 on, for a disk of
/// `disk_sectors` with `partitions` (name and size in sectors; size 0 takes
/// the rest).
fn gpt_sectors(disk_sectors: u64, partitions: &[(&str, u64)]) -> Vec<u8> {
    let mut sectors = vec![0u8; 0x4200];
    sectors[..8].copy_from_slice(b"EFI PART");
    sectors[0x08..0x0C].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    sectors[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
    sectors[0x18..0x20].copy_from_slice(&1u64.to_le_bytes());
    sectors[0x20..0x28].copy_from_slice(&(disk_sectors - 1).to_le_bytes());
    sectors[0x28..0x30].copy_from_slice(&0x22u64.to_le_bytes());
    sectors[0x30..0x38].copy_from_slice(&(disk_sectors - 0x22).to_le_bytes());
    sectors[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
    sectors[0x50..0x54].copy_from_slice(&0x80u32.to_le_bytes());
    sectors[0x54..0x58].copy_from_slice(&0x80u32.to_le_bytes());

    let gpt = Gpt::parse(sectors).and_then(|mut gpt| {
        let mut first = 0x800u64;
        let last_usable = gpt.last_usable_sector();
        gpt.partitions = partitions
            .iter()
            .enumerate()
            .map(|(index, (name, size))| {
                let last = if *size == 0 {
                    last_usable
                } else {
                    first + size - 1
                };
                let mut partition = Partition::with_sectors(*name, first, last);
                let mut guid = [0u8; 16];
                guid[..8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
                guid[8..].copy_from_slice(&PUBLIC_ID[..8]);
                partition.partition_guid = wpi_bytes::Guid::read(&guid, 0).unwrap_or_default();
                partition.partition_type_guid =
                    wpi_bytes::Guid::read(&BASIC_DATA, 0).unwrap_or_default();
                first = last + 1;
                partition
            })
            .collect();
        gpt.rebuild()?;
        Ok(gpt.into_buffer())
    });
    gpt.unwrap_or_else(|_| vec![0; 0x4200])
}

/// The partitions of the disk that the simulated phone shows in mass
/// storage mode. It is far smaller than the eMMC of a real phone, so that
/// it fits in memory and a backup of it takes a moment only; the names are
/// those of the phone.
const DISK_PARTITIONS: [(&str, u64); 19] = [
    ("DPP", 0x80),
    ("MODEM_FSG", 0x10),
    ("MODEM_FS1", 0x10),
    ("MODEM_FS2", 0x10),
    ("MODEM_FSC", 0x8),
    ("SSD", 0x10),
    ("SBL1", 0x40),
    ("SBL1_UPDATE", 0x40),
    ("RPM", 0x40),
    ("TZ", 0x40),
    ("WINSECAPP", 0x40),
    ("UEFI", 0x80),
    ("UEFI_BS_NV", 0x40),
    ("UEFI_NV", 0x40),
    ("PLAT", 0x80),
    ("EFIESP", 0x2000),
    ("MMOS", 0x800),
    ("MainOS", 0x8000),
    ("Data", 0),
];

/// The size of that disk in sectors: 32 MiB.
const DISK_SECTORS: u64 = 0x10000;

/// The disk that the simulated phone shows in mass storage mode: a
/// partition table with the partitions of a phone, and nothing in them.
/// Operations that need the files of EFIESP or MainOS end with the error of
/// the library that reads them.
pub fn disk_image() -> Vec<u8> {
    let mut image = protective_mbr();
    image.extend(gpt_sectors(DISK_SECTORS, &DISK_PARTITIONS));
    image.resize(usize::try_from(DISK_SECTORS).unwrap_or(0) * 0x200, 0);
    image
}

/// The disks, the settings and the downloads of the demo: the disk of the
/// simulated phone while it is in mass storage mode, empty settings in
/// memory, and the made-up firmware of [`firmware`] in place of LumiaDB.
/// Nothing of the computer is opened and no network request is made; what
/// the demo downloads lands in a folder of its own in the temporary files.
pub fn environment(bus: &DemoBus) -> crate::model::Environment {
    let sim = bus.sim().clone();
    let present = move || {
        sim.clone().devices().is_ok_and(|devices| {
            devices
                .iter()
                .any(|device| device.product_id == MASS_STORAGE_PRODUCT)
        })
    };
    crate::model::Environment::simulated(
        bus,
        crate::model::Disks::new(crate::model::MemoryDisks::new(disk_image(), present)),
        crate::model::Settings::in_memory(wpi_repo::Config::default()),
    )
    .with_downloads(firmware::downloads())
}

/// The USB product ID of the phone in mass storage mode.
const MASS_STORAGE_PRODUCT: u16 = 0x9006;

/// The type of a basic data partition, EBD0A0A2-B9E5-4433-87C0-68B6B72699C7,
/// as it is stored.
const BASIC_DATA: [u8; 16] = [
    0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7,
];

/// A [`SimBus`] on the wall clock.
///
/// While the program waits for nothing, the simulated time follows the real
/// time; when an operation waits for the phone, the simulated time runs ten
/// times faster than the real one. A big transfer takes a moment, so that a
/// flash can be watched.
#[derive(Clone)]
pub struct DemoBus {
    inner: SimBus,
    last: Instant,
}

/// How much faster than real time the demo phone restarts.
const SPEED: u32 = 10;

impl DemoBus {
    /// A bus with one simulated phone of the default kind in socket `USB 1`.
    pub fn new() -> Self {
        Self::with(DemoConfig::default())
    }

    /// A bus with one simulated phone of this kind in socket `USB 1`.
    pub fn with(config: DemoConfig) -> Self {
        let bus = Self::empty();
        bus.inner.plug("USB 1", DemoLumia::new(config));
        bus
    }

    /// A bus without phones. Plug them in with [`sim`](Self::sim).
    pub fn empty() -> Self {
        let inner = SimBus::new();
        // A real program would hang; the demo gives up instead.
        inner.on_endless_wait(EndlessWait::GiveUp);
        DemoBus {
            inner,
            last: Instant::now(),
        }
    }

    /// The simulated bus, to plug and unplug phones.
    pub fn sim(&self) -> &SimBus {
        &self.inner
    }

    fn catch_up(&mut self) {
        let now = Instant::now();
        self.inner.pause(now - self.last);
        self.last = now;
    }
}

impl Default for DemoBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus for DemoBus {
    type Link = DemoLink;

    fn devices(&mut self) -> Result<Vec<BusDevice>, BusError> {
        self.catch_up();
        self.inner.devices()
    }

    fn open(&mut self, device: &BusDevice) -> Result<Self::Link, BusError> {
        Ok(DemoLink(self.inner.open(device)?))
    }

    fn release_disk(&mut self, device: &BusDevice) -> Result<(), BusError> {
        self.inner.release_disk(device)
    }

    fn eject(&mut self, device: &BusDevice) -> Result<(), BusError> {
        self.inner.eject(device)
    }

    fn pause(&mut self, duration: Duration) {
        thread::sleep((duration / SPEED).min(Duration::from_millis(500)));
        self.inner.pause(duration);
        self.last = Instant::now();
    }

    fn elapsed(&mut self) -> Duration {
        self.inner.elapsed()
    }
}

/// A connection to a phone on a [`DemoBus`].
pub struct DemoLink(SimLink);

impl Transport for DemoLink {
    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        if data.len() >= 0x10000 {
            // About 50 MB/s, a bit faster than a real phone.
            thread::sleep(Duration::from_micros(data.len() as u64 / 50));
        }
        self.0.write(data)
    }

    fn read(&mut self, buffer: &mut [u8]) -> TransferResult<usize> {
        self.0.read(buffer)
    }

    fn set_timeouts(
        &mut self,
        read: Option<Duration>,
        write: Option<Duration>,
    ) -> TransferResult<()> {
        self.0.set_timeouts(read, write)
    }

    fn flush_input(&mut self) -> TransferResult<()> {
        self.0.flush_input()
    }

    fn reset_pipes(&mut self) -> TransferResult<()> {
        self.0.reset_pipes()
    }

    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> TransferResult<()> {
        self.0
            .control_out(request_type, request, value, index, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_padded() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_partition_table_reads_back() {
        let answer = gpt_answer();
        let gpt = Gpt::parse(answer[0x208..].to_vec()).unwrap();
        assert_eq!(gpt.partitions.len(), PARTITIONS.len());
        assert_eq!(gpt.partitions[17].name, "MainOS");
    }
}
