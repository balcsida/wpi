//! A simulated Lumia that goes from mode to mode as a real one does, for
//! tests and to show the screens of a program without a phone.
//!
//! [`SimLumia`] is a [`SimPhone`]: plug it into a [`SimBus`](crate::sim::SimBus).
//! It answers the commands that the mode switch and the operations of this
//! crate send, in the formats of the protocol crates (and of the recorded
//! conversations of the original): the three UEFI applications, Nokia Care
//! Suite in normal and label mode, the flashing platform (UFP), Simple IO,
//! Sahara and Firehose in emergency download mode, and the diagnostic
//! channel of mass storage mode.
//!
//! Unlike a [`StagedPhone`](crate::sim::StagedPhone), it can answer a
//! command and then leave the bus, as real phones do with the switch to
//! emergency mode or the end of a programmer, and its boot manager goes on
//! to Windows unless it is told to wait (`NOKD`), whatever else it is asked.
//! Everything the computer sends is kept in a [`LumiaJournal`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wpi_transport::{Result as TransferResult, TransportError};

use crate::phone::Mode;
use crate::sim::{Presence, SimPhone};
use crate::switch::MASS_STORAGE_REBOOT_PACKETS;

/// What the computer sent to a [`SimLumia`]: the mode the phone was in, and
/// the transfer.
pub type LumiaJournal = Arc<Mutex<Vec<(Mode, Vec<u8>)>>>;

/// What a phone in mass storage mode does on [`Bus::eject`](crate::Bus::eject).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnEject {
    /// Restarts, as with the patch of this tool.
    Restart,
    /// Answers that it does not know the command, as without the patch.
    Refuse,
    /// Gives no answer and stays.
    Hang,
}

/// What kind of Lumia is simulated, and how long it takes for what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LumiaProfile {
    /// The UEFI applications are of version 2 or later (protocol and
    /// application): they change places on the open connection. Older ones
    /// restart the phone for that. Also decides which of the two restart
    /// packets of mass storage mode the phone takes.
    pub modern: bool,
    /// The flash application insists on signed images, so it gives the
    /// partition table only in the boot manager.
    pub secure_boot_loader: bool,
    /// The boot loader was unlocked by this tool (the newer generation):
    /// the partition table has `IS_UNLOCKED` and `BACKUP_BS_NV`, and UEFI
    /// Secure Boot is off. The flash application still insists on signed
    /// images, as a Lumia 640 does.
    pub unlocked: bool,
    /// An older phone that was unlocked by this tool (Bootloader Spec A):
    /// the partition table has `HACK`.
    pub unlocked_spec_a: bool,
    /// The unlock of an older phone put an engineering SBL3 in place: the
    /// partition table has `IS_UNLOCKED_SBL3`.
    pub engineering_sbl3: bool,
    /// The flash application knows the restart to mass storage mode
    /// (`NOKM`). Without it, it answers that it does not know the command.
    /// The flashing platform (UFP) takes the command all the same, but then
    /// the phone starts Windows.
    pub mass_storage_command: bool,
    /// Mass storage mode is that of the phone itself, which has only a disk
    /// (045E:9006), and this is what an eject does. `None`: it is that of
    /// the boot loader, with the diagnostic channel (05C6:9006).
    pub on_eject: Option<OnEject>,
    /// The phone loads the manufacturing operating system (label mode)
    /// over USB.
    pub mmos_over_usb: bool,
    /// The type of the phone, as the phone info application tells it.
    pub phone_type: String,
    /// The firmware version, as the flash application tells it.
    pub firmware: String,
    /// The platform, as the boot loader tells it in Simple IO and UFP mode.
    pub platform_id: String,
    /// The first sector of the partition `UEFI_BS_NV`.
    pub nv_first_sector: u64,
    /// How many bytes the boot ROM asks of a programmer.
    pub programmer_size: u32,
    /// How long the phone is off the bus when it restarts into a boot
    /// loader mode.
    pub restart: Duration,
    /// How long it is off the bus while Windows or the manufacturing
    /// operating system starts.
    pub os_start: Duration,
    /// How long the boot manager waits for a command (`NOKD`) before it
    /// goes on to Windows.
    pub boot_manager_wait: Duration,
}

impl Default for LumiaProfile {
    /// A Lumia 950 of the newer generation with a locked boot loader.
    fn default() -> Self {
        LumiaProfile {
            modern: true,
            secure_boot_loader: true,
            unlocked: false,
            unlocked_spec_a: false,
            engineering_sbl3: false,
            mass_storage_command: true,
            on_eject: None,
            mmos_over_usb: false,
            phone_type: "RM-1085".to_owned(),
            firmware: "01078.00053.16236.35020".to_owned(),
            platform_id: "Microsoft.MSM8994.P6211.1.1".to_owned(),
            nv_first_sector: 0x1000,
            programmer_size: 0x50,
            restart: Duration::from_secs(8),
            os_start: Duration::from_secs(30),
            boot_manager_wait: Duration::from_secs(4),
        }
    }
}

impl LumiaProfile {
    /// A Lumia of the older generation (UEFI applications of version 1),
    /// with an engineering boot loader: not secure, not unlocked by this
    /// tool.
    pub fn legacy() -> Self {
        LumiaProfile {
            modern: false,
            secure_boot_loader: false,
            phone_type: "RM-885".to_owned(),
            firmware: "02540.00019.14484.37002".to_owned(),
            platform_id: "Nokia.MSM8227.P6036.1.2".to_owned(),
            ..LumiaProfile::default()
        }
    }
}

/// How a mode of the phone shows on the bus.
pub fn presence_of(mode: Mode) -> Presence {
    match mode {
        Mode::Normal => Presence::new(0x0421, 0x0661),
        Mode::Label => Presence::new(0x0421, 0x0660),
        Mode::BootManager | Mode::Flash | Mode::PhoneInfo => Presence::new(0x0421, 0x066E),
        Mode::Ufp => Presence::new(0x045E, 0x0658),
        Mode::SimpleIo => Presence::new(0x045E, 0x062A),
        Mode::QualcommDownload => Presence::new(0x05C6, 0x9008).named("QHSUSB__BULK"),
        Mode::QualcommFlash => Presence::new(0x05C6, 0x9008).named("QHSUSB_ARMPRG"),
        Mode::MassStorage => Presence::new(0x05C6, 0x9006),
    }
}

/// Where the phone is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    In(Mode),
    Away { left: Duration, to: Mode },
    Off,
}

/// Where the phone goes when it leaves: back after `away` in `to`, or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Departure {
    away: Duration,
    to: Option<Mode>,
}

/// What the phone does after it answered.
enum Effect {
    Stay,
    /// Another application takes over on the same connection.
    Become(Mode),
    /// It leaves the bus once its answers are read.
    Leave(Departure),
}

/// A simulated Lumia; see the [module](self).
pub struct SimLumia {
    profile: LumiaProfile,
    place: Place,
    to_say: VecDeque<Vec<u8>>,
    leaving: Option<Departure>,
    journal: LumiaJournal,
    /// How long the boot manager has been waiting, and whether it was told
    /// to stay.
    quiet: Duration,
    held: bool,
    /// The boot parameter `UBF`: where the next restart goes.
    boot_flag: Option<u8>,
    mmos_loaded: bool,
    awaiting_programmer: bool,
    /// The packet of an image that comes in over Simple IO, as far as it is
    /// there.
    packet: Option<Vec<u8>>,
    /// The application that started the phone info application.
    phone_info_from: Mode,
}

/// An answer to a mode switch or a command of the flash application that
/// was taken: the signature and a result code of zero.
fn accepted(signature: &[u8]) -> Vec<u8> {
    let mut answer = signature.to_vec();
    answer.resize(8, 0);
    answer
}

fn ascii_field(data: &[u8], start: usize, length: usize) -> String {
    let end = (start + length).min(data.len());
    data.get(start..end)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| char::from(*byte))
        .collect()
}

fn ack_xml() -> Vec<u8> {
    b"<?xml version=\"1.0\" encoding=\"UTF-8\" ?><data><response value=\"ACK\" /></data>".to_vec()
}

impl SimLumia {
    /// A phone of this profile, in `mode`. A phone in emergency download
    /// mode greets with the hello of Sahara.
    pub fn new(profile: LumiaProfile, mode: Mode) -> Self {
        let mut phone = SimLumia {
            profile,
            place: Place::Off,
            to_say: VecDeque::new(),
            leaving: None,
            journal: LumiaJournal::default(),
            quiet: Duration::ZERO,
            held: false,
            boot_flag: None,
            mmos_loaded: false,
            awaiting_programmer: false,
            packet: None,
            phone_info_from: Mode::BootManager,
        };
        phone.enter(mode);
        phone
    }

    /// Everything the computer sends, as a handle that stays readable after
    /// the phone was plugged into a bus.
    pub fn journal(&self) -> LumiaJournal {
        Arc::clone(&self.journal)
    }

    /// The mode the phone is in; `None` while it is off the bus.
    pub fn mode(&self) -> Option<Mode> {
        match self.place {
            Place::In(mode) => Some(mode),
            Place::Away { .. } | Place::Off => None,
        }
    }

    fn enter(&mut self, mode: Mode) {
        self.place = Place::In(mode);
        self.quiet = Duration::ZERO;
        self.held = false;
        self.leaving = None;
        if mode == Mode::QualcommDownload {
            self.to_say.clear();
            self.to_say.push_back(self.sahara_hello());
            self.awaiting_programmer = false;
        }
    }

    fn depart(&mut self, departure: Departure) {
        self.to_say.clear();
        self.leaving = None;
        self.place = match departure.to {
            Some(to) => Place::Away {
                left: departure.away,
                to,
            },
            None => Place::Off,
        };
    }

    fn restart_to(&self, to: Mode) -> Effect {
        let away = match to {
            Mode::Normal | Mode::Label => self.profile.os_start,
            _ => self.profile.restart,
        };
        Effect::Leave(Departure { away, to: Some(to) })
    }

    fn versions(&self) -> [u8; 4] {
        if self.profile.modern {
            [2, 0, 2, 7]
        } else {
            [1, 15, 1, 28]
        }
    }

    /// The answer to `NOKV` of an application.
    fn info(&self, app: Mode) -> Vec<u8> {
        let kind = match app {
            Mode::BootManager => 1,
            Mode::Flash | Mode::Ufp => 2,
            _ => 3,
        };
        let mut answer = vec![b'N', b'O', b'K', b'V', 0, kind];
        answer.extend(self.versions());
        // Security: platform secure boot, secure FFU, JTAG off, no RDC, not
        // authenticated, UEFI secure boot, SHK.
        let secure = u8::from(self.profile.secure_boot_loader);
        let uefi = u8::from(!self.profile.unlocked);
        let security = [
            0x0F, 0x00, 0x08, 0x01, 0x01, secure, 0x01, 0x00, 0x00, uefi, 0x01,
        ];
        match app {
            Mode::BootManager => {
                answer.push(2);
                // The versions of the flash application.
                answer.extend([0x04, 0x00, 0x04]);
                answer.extend(self.versions());
                answer.extend([0x1F, 0x00, 0x01, u8::from(self.profile.mmos_over_usb)]);
            }
            Mode::Flash => {
                answer.push(4);
                // The write buffer.
                answer.extend([0x02, 0x00, 0x04]);
                answer.extend(0x0002_0000u32.to_be_bytes());
                answer.extend(security);
                // Synchronous flashing, versions 1 and 2.
                answer.extend([0x10, 0x00, 0x03, 0x01, 0x00, 0x05]);
                answer.extend([0x1F, 0x00, 0x01, u8::from(self.profile.mmos_over_usb)]);
            }
            Mode::Ufp => {
                answer.push(4);
                // The write buffer.
                answer.extend([0x02, 0x00, 0x04]);
                answer.extend(0x0024_0000u32.to_be_bytes());
                let platform_id = self.profile.platform_id.as_bytes();
                answer.extend([0x05, 0x00, platform_id.len() as u8]);
                answer.extend(platform_id);
                answer.extend(security);
                // Every flash protocol.
                answer.extend([0x10, 0x00, 0x03, 0x01, 0x00, 0x1F]);
            }
            _ => answer.push(0),
        }
        answer
    }

    /// The answer to `NOKT`: the header of the answer, the sector with the
    /// MBR and the partition table.
    fn gpt(&self) -> Vec<u8> {
        let nv = self.profile.nv_first_sector;
        let mut partitions = vec![
            ("EFIESP", 0x800, 0xFFF),
            ("UEFI_BS_NV", nv, nv + 0x1FF),
            ("MainOS", 0x8000, 0x3FFFF),
            ("Data", 0x40000, 0xFFFFF),
        ];
        if self.profile.unlocked {
            partitions.push(("IS_UNLOCKED", 0x2000, 0x2007));
            partitions.push(("BACKUP_BS_NV", 0x2008, 0x2207));
        }
        if self.profile.unlocked_spec_a {
            partitions.push(("HACK", 0x7FF, 0x7FF));
        }
        if self.profile.engineering_sbl3 {
            partitions.push(("IS_UNLOCKED_SBL3", 0x2208, 0x2247));
        }
        let mut answer = b"NOKT".to_vec();
        answer.resize(0x208, 0);
        answer[0x206] = 0x55;
        answer[0x207] = 0xAA;
        let mut table = vec![0u8; 0x4200];
        table[..8].copy_from_slice(b"EFI PART");
        table[0x0C..0x10].copy_from_slice(&0x5Cu32.to_le_bytes());
        table[0x28..0x30].copy_from_slice(&0x22u64.to_le_bytes());
        table[0x30..0x38].copy_from_slice(&0xFFFFFu64.to_le_bytes());
        table[0x50..0x54].copy_from_slice(&0x80u32.to_le_bytes());
        table[0x54..0x58].copy_from_slice(&0x80u32.to_le_bytes());
        for (index, (name, first, last)) in partitions.iter().enumerate() {
            let entry = 0x200 + index * 0x80;
            table[entry..entry + 0x10].fill(0xEB);
            table[entry + 0x10..entry + 0x20].fill(index as u8 + 1);
            table[entry + 0x20..entry + 0x28].copy_from_slice(&first.to_le_bytes());
            table[entry + 0x28..entry + 0x30].copy_from_slice(&last.to_le_bytes());
            for (offset, unit) in name.encode_utf16().enumerate() {
                let at = entry + 0x38 + 2 * offset;
                table[at..at + 2].copy_from_slice(&unit.to_le_bytes());
            }
        }
        answer.extend(table);
        answer
    }

    fn sahara_hello(&self) -> Vec<u8> {
        let mut hello = vec![0u8; 0x30];
        hello[0] = 0x01;
        hello[4] = 0x30;
        hello[8] = 0x02;
        hello[12] = 0x01;
        hello[17] = 0x04;
        hello
    }

    fn respond(&mut self, mode: Mode, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        match mode {
            Mode::BootManager | Mode::Flash | Mode::PhoneInfo => self.uefi(mode, data),
            Mode::Normal | Mode::Label => self.care_suite(data),
            Mode::Ufp => match data {
                b"NOKV" => (vec![self.info(mode)], Effect::Stay),
                b"NOKM\0\0\0" if self.profile.mass_storage_command => {
                    (Vec::new(), self.restart_to(Mode::MassStorage))
                }
                b"NOKR" | b"NOKM\0\0\0" => (Vec::new(), self.restart_to(Mode::BootManager)),
                b"NOKZ" => (
                    Vec::new(),
                    Effect::Leave(Departure {
                        away: Duration::ZERO,
                        to: None,
                    }),
                ),
                b"NOKI" => (vec![b"NOKI".to_vec()], Effect::Stay),
                _ if data.starts_with(b"NOKXFS") => (vec![accepted(b"NOKXFS")], Effect::Stay),
                _ => (vec![b"NOKU".to_vec()], Effect::Stay),
            },
            Mode::SimpleIo => self.simple_io(data),
            Mode::MassStorage => {
                let packet = if self.profile.modern {
                    MASS_STORAGE_REBOOT_PACKETS[0]
                } else {
                    MASS_STORAGE_REBOOT_PACKETS[1]
                };
                if data == packet {
                    (Vec::new(), self.restart_to(Mode::BootManager))
                } else {
                    (Vec::new(), Effect::Stay)
                }
            }
            Mode::QualcommDownload | Mode::QualcommFlash => self.emergency(data),
        }
    }

    fn care_suite(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        let text = String::from_utf8_lossy(data);
        if text.contains("\"SetDeviceMode\"") {
            let effect = if text.contains("\"DeviceMode\":\"Flash\"") {
                self.restart_to(Mode::Flash)
            } else if text.contains("\"DeviceMode\":\"PowerOff\"") {
                Effect::Leave(Departure {
                    away: Duration::ZERO,
                    to: None,
                })
            } else {
                self.restart_to(Mode::BootManager)
            };
            return (Vec::new(), effect);
        }
        // The model name carries the variant after the type, as a real
        // phone answers (`RM-821_eu_denmark_251`); the product code is the
        // one of the phone info application.
        let element = if text.contains("\"ReadManufacturerModelName\"") {
            Some((
                "ManufacturerModelName",
                format!("{}_eu_euro_1", self.profile.phone_type),
            ))
        } else if text.contains("\"ReadProductCode\"") {
            Some(("ProductCode", "059X2P1".to_owned()))
        } else {
            None
        };
        if let Some((name, value)) = element {
            let answer =
                format!("{{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{{\"{name}\":\"{value}\"}}}}");
            return (vec![answer.into_bytes()], Effect::Stay);
        }
        let error = b"{\"jsonrpc\":\"2.0\",\"id\":0,\"error\":{\"code\":-32601,\"message\":\"Method not found\"}}";
        (vec![error.to_vec()], Effect::Stay)
    }

    fn uefi(&mut self, app: Mode, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        let modern = self.profile.modern;
        let answer = |data: &[u8]| vec![data.to_vec()];
        match data {
            b"NOKV" => return (vec![self.info(app)], Effect::Stay),
            b"NOKD" => {
                self.held = true;
                return (answer(b"NOKD"), Effect::Stay);
            }
            b"NOKI" => return (answer(b"NOKI"), Effect::Stay),
            b"NOKZ" => {
                return (
                    answer(b"NOKZ"),
                    Effect::Leave(Departure {
                        away: Duration::ZERO,
                        to: None,
                    }),
                );
            }
            b"NOKR" => {
                let to = match (app, self.boot_flag.take()) {
                    (Mode::Flash, Some(b'M')) => Mode::MassStorage,
                    (Mode::Flash, Some(b'Y')) => Mode::Label,
                    _ => Mode::BootManager,
                };
                return (Vec::new(), self.restart_to(to));
            }
            _ => {}
        }
        if data.len() == 7 && data.starts_with(b"NOKXCB") {
            let to = match data[6] {
                // As a Lumia 820 with a boot manager of protocol 1.
                b'F' if app == Mode::BootManager && !modern => {
                    return (answer(b"NOKU"), Effect::Stay);
                }
                b'F' => Mode::Flash,
                b'P' => Mode::PhoneInfo,
                b'B' => Mode::BootManager,
                b'E' => Mode::QualcommDownload,
                b'M' => Mode::MassStorage,
                b'W' => Mode::Normal,
                b'R' => Mode::BootManager,
                b'A' if self.mmos_loaded => Mode::Label,
                b'A' => return (answer(b"NOKXCB\0\x01"), Effect::Stay),
                _ => return (answer(b"NOKU"), Effect::Stay),
            };
            let same_connection =
                matches!(to, Mode::Flash | Mode::PhoneInfo | Mode::BootManager) && data[6] != b'R';
            let effect = if same_connection && modern {
                Effect::Become(to)
            } else {
                self.restart_to(to)
            };
            return (vec![accepted(b"NOKXCB")], effect);
        }
        match app {
            Mode::BootManager => match data {
                b"NOKT" => (vec![self.gpt()], Effect::Stay),
                b"NOKM" => (vec![accepted(b"NOKM")], self.restart_to(Mode::MassStorage)),
                b"NOKA" => (Vec::new(), self.restart_to(Mode::Normal)),
                b"NOKS" if modern => (Vec::new(), Effect::Become(Mode::Flash)),
                b"NOKS" => (Vec::new(), self.restart_to(Mode::Flash)),
                b"NOKP" if modern => (Vec::new(), Effect::Become(Mode::PhoneInfo)),
                b"NOKP" => (Vec::new(), self.restart_to(Mode::PhoneInfo)),
                _ => (answer(b"NOKU"), Effect::Stay),
            },
            Mode::Flash => self.flash(data),
            _ => self.phone_info(data),
        }
    }

    fn flash(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        if data.starts_with(b"NOKXFR") {
            let value = match ascii_field(data, 7, 4).as_str() {
                "FVER" => self.profile.firmware.as_bytes().to_vec(),
                "RRKH" => vec![0xAB; 32],
                _ => return (vec![b"NOKU".to_vec()], Effect::Stay),
            };
            let mut answer = b"NOKXFR".to_vec();
            answer.resize(0x10, 0);
            answer.push(value.len() as u8);
            answer.extend(value);
            return (vec![answer], Effect::Stay);
        }
        if data.starts_with(b"NOKXFW") {
            if ascii_field(data, 7, 4) == "UBF" {
                self.boot_flag = data.get(15).copied();
            }
            return (vec![accepted(b"NOKXFW")], Effect::Stay);
        }
        if data.starts_with(b"NOKXFS") {
            return (vec![accepted(b"NOKXFS")], Effect::Stay);
        }
        if data.starts_with(b"NOKXFL") {
            self.mmos_loaded = true;
            return (vec![accepted(b"NOKXFL")], Effect::Stay);
        }
        match data {
            b"NOKT" if !self.profile.secure_boot_loader => (vec![self.gpt()], Effect::Stay),
            b"NOKT" => (vec![b"NOKT\0\0\x00\x10".to_vec()], Effect::Stay),
            // A phone that takes this restarts before it answers.
            b"NOKM" if self.profile.mass_storage_command => {
                (Vec::new(), self.restart_to(Mode::MassStorage))
            }
            b"NOKP" => (Vec::new(), self.restart_to(Mode::PhoneInfo)),
            _ => (vec![b"NOKU".to_vec()], Effect::Stay),
        }
    }

    fn phone_info(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        if data.starts_with(b"NOKXPH") {
            let value = match ascii_field(data, 6, 10).as_str() {
                "TYPE" => self.profile.phone_type.clone(),
                "CTR" => "059X2P1".to_owned(),
                "IMEI" => "351234567890123".to_owned(),
                _ => return (vec![b"NOKU".to_vec()], Effect::Stay),
            };
            let mut answer = b"NOKXPH".to_vec();
            answer.extend((value.len() as u16).to_be_bytes());
            answer.extend(value.as_bytes());
            return (vec![answer], Effect::Stay);
        }
        match data {
            b"NOKH" => {
                let text = format!(
                    "TYPE: {}\nCTR: 059X2P1\nIMEI: 351234567890123\n",
                    self.profile.phone_type
                );
                let mut answer = b"NOKH".to_vec();
                answer.extend((text.len() as u16).to_be_bytes());
                answer.extend([0, 0]);
                answer.extend(text.as_bytes());
                (vec![answer], Effect::Stay)
            }
            // On to Windows, or back to the flash application when that
            // started this one, as the original notes.
            b"NOKA" if self.phone_info_from == Mode::Flash => {
                (Vec::new(), self.restart_to(Mode::Flash))
            }
            b"NOKA" => (Vec::new(), self.restart_to(Mode::Normal)),
            _ => (vec![b"NOKU".to_vec()], Effect::Stay),
        }
    }

    /// The boot loader in Simple IO mode: a command of one byte, or a part of
    /// the image after the command that starts a flash. Nothing is checked;
    /// the tests of `ms-simpleio` have a phone that does.
    fn simple_io(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        // The data of a packet. Its length, number and checksum follow.
        const DATA: usize = 0x4_0000;
        if let Some(packet) = &mut self.packet {
            packet.extend_from_slice(data);
            if packet.len() < DATA + 12 {
                return (Vec::new(), Effect::Stay);
            }
            if packet[DATA..DATA + 4] == (DATA as u32).to_le_bytes() {
                packet.clear();
                return (vec![vec![3]], Effect::Stay);
            }
            // The last packet, and the end of the image.
            self.packet = None;
            return (vec![vec![3], vec![3]], self.restart_to(Mode::Normal));
        }
        match data {
            [1] => {
                // The place in the image, two numbers and the name.
                let mut answer = vec![0u8; 40];
                answer.push(self.profile.platform_id.len() as u8);
                answer.extend(self.profile.platform_id.as_bytes());
                (vec![answer], Effect::Stay)
            }
            [2] => {
                self.packet = Some(Vec::new());
                (Vec::new(), Effect::Stay)
            }
            [7] => (vec![vec![3]], self.restart_to(Mode::Normal)),
            [11] => (vec![vec![3]], self.restart_to(Mode::MassStorage)),
            _ => (Vec::new(), Effect::Stay),
        }
    }

    /// Sahara in the boot ROM, then Firehose in the programmer.
    fn emergency(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Effect) {
        let le = |values: &[u32]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect()
        };
        if self.awaiting_programmer && data.len() == self.profile.programmer_size as usize {
            self.awaiting_programmer = false;
            return (vec![le(&[0x04, 0x10, 0x0D, 0x00])], Effect::Stay);
        }
        if data.len() == 0x30 && data.starts_with(&[0x02, 0, 0, 0]) {
            self.awaiting_programmer = true;
            let size = self.profile.programmer_size;
            return (vec![le(&[0x03, 0x14, 0x0D, 0x00, size])], Effect::Stay);
        }
        if data == [0x05, 0, 0, 0, 0x08, 0, 0, 0] {
            return (vec![le(&[0x06, 0x0C, 0x00])], Effect::Stay);
        }
        if data.len() == 0x20C {
            return (vec![ack_xml()], Effect::Stay);
        }
        if String::from_utf8_lossy(data).contains("<power value=\"reset\"/>") {
            return (vec![ack_xml()], self.restart_to(Mode::BootManager));
        }
        (Vec::new(), Effect::Stay)
    }
}

impl SimPhone for SimLumia {
    fn presence(&self) -> Option<Presence> {
        self.mode().map(|mode| match mode {
            Mode::MassStorage if self.profile.on_eject.is_some() => Presence::new(0x045E, 0x9006),
            mode => presence_of(mode),
        })
    }

    fn eject(&mut self) -> Result<(), wpi_usb::Error> {
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((Mode::MassStorage, vec![0x1B, 0, 0, 0, 2, 0]));
        match self.profile.on_eject {
            Some(OnEject::Restart) => {
                if let Effect::Leave(departure) = self.restart_to(Mode::BootManager) {
                    self.depart(departure);
                }
                Ok(())
            }
            Some(OnEject::Hang) => Ok(()),
            Some(OnEject::Refuse) | None => Err(wpi_usb::Error::EjectIgnored),
        }
    }

    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        let Place::In(mode) = self.place else {
            return Err(TransportError::Disconnected);
        };
        self.journal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((mode, data.to_vec()));
        if self.leaving.is_some() {
            // On its way out it listens no more.
            return Ok(());
        }
        if mode == Mode::BootManager {
            self.quiet = Duration::ZERO;
        }
        let (answers, effect) = self.respond(mode, data);
        self.to_say.extend(answers);
        match effect {
            Effect::Stay => {}
            Effect::Become(to) => {
                if to == Mode::PhoneInfo {
                    self.phone_info_from = mode;
                }
                self.enter(to);
            }
            Effect::Leave(departure) => {
                if departure.to == Some(Mode::PhoneInfo) {
                    self.phone_info_from = mode;
                }
                if self.to_say.is_empty() {
                    self.depart(departure);
                } else {
                    self.leaving = Some(departure);
                }
            }
        }
        Ok(())
    }

    fn read(&mut self, max: usize) -> TransferResult<Vec<u8>> {
        let Some(mut transfer) = self.to_say.pop_front() else {
            return Err(TransportError::Timeout);
        };
        if transfer.len() > max {
            let rest = transfer.split_off(max);
            self.to_say.push_front(rest);
        }
        if self.to_say.is_empty()
            && let Some(departure) = self.leaving.take()
        {
            self.depart(departure);
        }
        Ok(transfer)
    }

    fn advance(&mut self, by: Duration) {
        if by.is_zero() {
            return;
        }
        if let Some(departure) = self.leaving.take() {
            // What was not read is lost.
            self.depart(departure);
        }
        match self.place {
            Place::Away { left, to } => {
                if by >= left {
                    self.enter(to);
                } else {
                    self.place = Place::Away {
                        left: left - by,
                        to,
                    };
                }
            }
            Place::In(Mode::BootManager) if !self.held => {
                self.quiet += by;
                if self.quiet >= self.profile.boot_manager_wait {
                    let effect = self.restart_to(Mode::Normal);
                    if let Effect::Leave(departure) = effect {
                        self.depart(departure);
                    }
                }
            }
            Place::In(_) | Place::Off => {}
        }
    }
}

/// The commands in a journal, in a short form for tests and logs: the mode
/// (`N`, `L`, `BM`, `F`, `PI`, `MS`, `EDL`, `UFP`, `SIO`), a colon and the
/// command, such as `F:NOKXCBP`, `F:NOKXFW UBF=M` or `N:SetDeviceMode Flash`.
pub fn commands(journal: &LumiaJournal) -> Vec<String> {
    journal
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .map(|(mode, data)| describe(*mode, data))
        .collect()
}

/// One command in the form of [`commands`].
pub fn describe(mode: Mode, data: &[u8]) -> String {
    let tag = match mode {
        Mode::Normal => "N",
        Mode::Label => "L",
        Mode::BootManager => "BM",
        Mode::Flash => "F",
        Mode::PhoneInfo => "PI",
        Mode::MassStorage => "MS",
        Mode::QualcommDownload | Mode::QualcommFlash => "EDL",
        Mode::Ufp => "UFP",
        Mode::SimpleIo => "SIO",
    };
    let command = match mode {
        Mode::Normal | Mode::Label => {
            let text = String::from_utf8_lossy(data);
            let field = |name: &str| {
                let key = format!("\"{name}\":\"");
                text.find(&key).map(|at| {
                    let rest = &text[at + key.len()..];
                    rest[..rest.find('"').unwrap_or(rest.len())].to_owned()
                })
            };
            match (field("method"), field("DeviceMode")) {
                (Some(method), Some(mode)) => format!("{method} {mode}"),
                (Some(method), None) => method,
                _ => format!("{} bytes", data.len()),
            }
        }
        Mode::BootManager | Mode::Flash | Mode::PhoneInfo | Mode::Ufp => {
            let signature: String = data
                .iter()
                .take_while(|byte| byte.is_ascii_uppercase())
                .map(|byte| char::from(*byte))
                .collect();
            match signature.get(..6) {
                Some("NOKXFR") => format!("NOKXFR {}", ascii_field(data, 7, 4)),
                Some("NOKXPH") => format!("NOKXPH {}", ascii_field(data, 6, 10)),
                Some("NOKXFW") => format!(
                    "NOKXFW {}={}",
                    ascii_field(data, 7, 4),
                    ascii_field(data, 15, data.len().saturating_sub(15))
                ),
                Some("NOKXCB") => signature,
                Some(other) if other.starts_with("NOKX") => other.to_owned(),
                _ => signature,
            }
        }
        _ => {
            let shown: String = data
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02X}"))
                .collect();
            if data.len() > 8 {
                format!("{shown}.. ({} bytes)", data.len())
            } else {
                shown
            }
        }
    };
    format!("{tag}:{command}")
}
