//! Brings a phone from the mode it is in to the mode an operation needs.
//!
//! Port of `SwitchModeViewModel` of WPinternals (`StartSwitch` with its table
//! of transitions, the handlers that go on each time the phone comes back,
//! and `SwitchTo`), Copyright (c) 2018, Rene Lergner - @Heathcliff74xda, MIT
//! licensed.
//!
//! The original reacts to events: it sends a command, and a handler goes on
//! when the phone arrives in its next mode. Here the same steps run one
//! after the other, and every wait for the phone has a time limit from
//! [`SwitchOptions`]. Where the original hangs, throws "Unexpected Mode" or
//! cannot work, the port does what was evidently meant or refuses the
//! switch with [`Error::NoRoute`]; the comments at those places say which.
//!
//! Two steps are left to the caller (see [`SwitchOptions`]): the custom
//! flash that prepares mass storage mode on a phone with an unlocked boot
//! loader of the newer generation, and sending on the diagnostic channel of a
//! phone in mass storage mode. Loading the Test Mode package for label mode
//! needs a file that the caller names.

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read};
use std::ops::DerefMut;
use std::path::PathBuf;
use std::time::Duration;

use lumia_flashapp::{
    BootManager, FlashApp, FlashAppPhoneInfo, ModeChange, NokiaUefi, PhoneInfoApp,
    PhoneInfoAppPhoneInfo, Progress,
};
use lumia_ncsd::{DeviceMode, NokiaCareSuite};
use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::Gpt;
use wpi_transport::Transport;

use crate::bus::{Bus, BusDevice, BusError};
use crate::erased::{DynBus, DynLink};
use crate::error::{Error, HookError};
use crate::phone::{Mode, Phone, take_over};
use crate::session::{
    BOOT_LOADER_TIMEOUT, LEAVE_NORMAL_TIMEOUT, LEAVE_TIMEOUT, OPERATING_SYSTEM_TIMEOUT, Session,
};

#[cfg(test)]
mod tests;

/// The two packets that make a phone in mass storage mode restart
/// (`MassStorage.Reboot`). They go unframed to the diagnostic channel of the
/// Qualcomm device 9006 that the phone shows next to its disk. The first one
/// works on newer phones, the second one on older ones; the original sends
/// both, in this order.
pub const MASS_STORAGE_REBOOT_PACKETS: [&[u8]; 2] = [
    &[0x07, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00],
    &[0x7E, 0x0A, 0x00, 0x00, 0xB6, 0xB5, 0x7E],
];

/// How long a phone gets to leave when the eject failed or was answered: it
/// may have reached the phone before the system saw a failure.
const LEAVE_AFTER_FAILED_EJECT: Duration = Duration::from_secs(3);

/// The resource `SBMSM` of the original: a compressed NV variable partition
/// in which Secure Boot is off and a variable asks the phone to start mass
/// storage mode on its next start.
const SBMSM: &[u8] = include_bytes!("switch/sbmsm.bin");

/// The partition that the image from [`mass_storage_nv_image`] goes to.
pub const MASS_STORAGE_NV_PARTITION: &str = "UEFI_BS_NV";

/// The partition that the unlock of an older phone (Bootloader Spec A) adds
/// when it puts an engineering SBL3 on the phone. Only that SBL3 has mass
/// storage mode.
pub const ENGINEERING_SBL3_PARTITION: &str = "IS_UNLOCKED_SBL3";

/// The partition that every unlock of an older phone (Bootloader Spec A) by
/// this tool adds: the last sector of SBL1, loaded in place of SBL2.
pub const SPEC_A_HACK_PARTITION: &str = "HACK";

/// The partitions that only a boot loader unlocked by this tool (the newer
/// generation) has. One of them is enough.
const UNLOCKED_NEW_PARTITIONS: [&str; 3] = ["IS_UNLOCKED", "BACKUP_EFIESP", "BACKUP_BS_NV"];

/// How often the phone may come back in a mode that is passed on the way
/// (the boot manager on its way to Windows) before a switch gives up. The
/// original waits without end.
const MAX_ARRIVALS: usize = 6;

/// How long Windows on the phone gets to finish starting before it is used
/// anyway, because some phones may have no product code.
const WINDOWS_TIMEOUT: Duration = Duration::from_secs(90);

/// How often a phone whose Windows is starting is asked again.
const WINDOWS_INTERVAL: Duration = Duration::from_secs(2);

const WARNING_OLD: &str = "Switching to Mass Storage mode should take about 10 seconds. The phone should be unlocked using an Engineering SBL3 to enable Mass Storage mode. When you unlocked the bootloader, but you did not use an Engineering SBL3, an attempt to boot to Mass Storage mode may result in an unresponsive state. Installing drivers for this interface may also cause to hang the PC. So when this switch is taking too long, you should reboot both the PC and the phone. To reboot the phone, you have to perform a soft-reset. Press and hold the volume-down-button and the power-button at the same time for at least 10 seconds. This will trigger a power-cycle and the phone will reboot. Once fully booted, the phone may show strange behavior, like complaining about mail-accounts, showing old text-messages, inability to load https-websites, etc. This is expected behavior, because the time-settings of the phone are incorrect. Just wait a few seconds for the phone to get a data-connection and have the date/time synced. After that the strange behavior will stop automatically and normal operation is resumed.";

const WARNING_NEW: &str = "When the screen of the phone is black for a while, it could be that the phone is already in Mass Storage Mode, but there is no drive-letter assigned. To resolve this issue, open Device Manager and manually assign a drive-letter to the MainOS partition of your phone, or open a command-prompt and type: diskpart automount enable.";

const WARNING_NO_EVENT_LOG: &str = " It is also possible that the phone is in Mass Storage mode, but the Mass Storage driver on this PC failed. Your PC does not have an eventlog to detect this misbehaviour. But in this case you will see a device with an exclamation mark in Device Manager and then you need to manually reset the phone by pressing and holding the power-button for at least 10 seconds until it vibrates and reboots. After that Windows Phone Internals will revert the changes. After the phone has rebooted to the OS, you can retry to unlock the bootloader.";

const MMOS_HINT: &str = "If the phone stays on the lightning cog screen for a while, you may need to unplug and replug the phone to continue the boot process.";

/// Writes a small image to a partition of a phone in flash mode with the
/// custom flash of the boot loader unlock (`LumiaV2CustomFlash` of the
/// original), and lets the phone restart.
///
/// The mode switch calls this on the way to mass storage mode on a phone
/// whose boot loader was unlocked by this tool (the newer generation): the
/// image keeps Secure Boot off and makes the phone start mass storage mode.
pub trait CustomFlash {
    /// Writes `job.data` at `job.start_sector`, the way `LumiaV2CustomFlash`
    /// does with the arguments in `job`.
    ///
    /// `phone` is in flash mode and `session` follows it on the same bus as
    /// the switch; the switch goes on from what `session` knows at the end.
    /// The phone is expected to restart; the switch then waits for it to
    /// show up in mass storage mode.
    fn custom_flash<'b>(
        &mut self,
        session: &mut Session<DynBus<'b>>,
        phone: Phone<DynLink<'b>>,
        job: &CustomFlashJob<'_>,
    ) -> Result<(), Error>;
}

/// What the mode switch asks of a [`CustomFlash`]: the arguments that the
/// original passes to `LumiaV2CustomFlash`. No reference FFU image is named,
/// so the custom flash picks one itself.
#[derive(Debug, Clone, Copy)]
pub struct CustomFlashJob<'a> {
    /// The first sector of [`MASS_STORAGE_NV_PARTITION`].
    pub start_sector: u32,
    /// The image to write there, see [`mass_storage_nv_image`].
    pub data: &'a [u8],
    /// Always false: no full flash first.
    pub perform_full_flash_first: bool,
    /// Always false: the image is written.
    pub skip_write: bool,
    /// Always true: the phone is restarted before the flash, "to be sure
    /// that memory maps are the same" after the partition table was read.
    pub do_reset_first: bool,
    /// Always false: the flashing status is kept.
    pub clear_flashing_status_at_end: bool,
    /// Always false: no progress is shown on the phone.
    pub show_progress: bool,
    /// The message that the original shows again when the custom flash
    /// stops scanning or waiting for a manual reset.
    pub progress_text: &'a str,
    /// The warning that goes with it.
    pub warning: &'a str,
}

/// Sends one packet unframed on the diagnostic channel (the serial
/// interface of the Qualcomm device 9006) of a phone in mass storage mode.
/// The device is the phone as the bus shows it.
pub type DiagnosticSend<'a> = dyn FnMut(&BusDevice, &[u8]) -> Result<(), HookError> + 'a;

/// A [`DiagnosticSend`] over a bus: `MassStorage.AttachQualcommSerial` and
/// `MassStorage.Reboot` of the original.
///
/// The diagnostic channel is opened through [`Bus::open`] (on
/// [`UsbBus`](crate::UsbBus) the serial port of the Qualcomm driver on
/// Windows, the vendor-specific USB interface elsewhere) and spoken to the
/// way `QualcommSerial` does with `EncodeCommands` off: each packet is
/// written as it is, in one write, and no answer is read. As in the
/// original, one connection carries both of
/// [`MASS_STORAGE_REBOOT_PACKETS`]; it is closed after the last of them, after
/// a failure, and when the bus shows another device.
pub struct MassStorageDiagnostic<B: Bus> {
    bus: B,
    open: Option<OpenDiagnostic<B::Link>>,
}

struct OpenDiagnostic<L> {
    device: BusDevice,
    serial: qcom_edl::QualcommSerial<L>,
    sent: usize,
}

impl<B: Bus> MassStorageDiagnostic<B> {
    /// Sends over `bus`. Nothing is opened yet.
    pub fn new(bus: B) -> Self {
        MassStorageDiagnostic { bus, open: None }
    }

    /// Whether a connection is open.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Sends one packet to `device`, opening its diagnostic channel first
    /// when it is not open yet.
    pub fn send(&mut self, device: &BusDevice, packet: &[u8]) -> Result<(), HookError> {
        if self
            .open
            .as_ref()
            .is_some_and(|open| !open.device.is_same_connection(device))
        {
            self.open = None;
        }
        let mut open = match self.open.take() {
            Some(open) => open,
            None => {
                let link = self.bus.open(device)?;
                let mut serial = qcom_edl::QualcommSerial::new(link);
                serial.set_encode_commands(false);
                OpenDiagnostic {
                    device: device.clone(),
                    serial,
                    sent: 0,
                }
            }
        };
        // On a failure the connection is dropped, which closes it.
        open.serial.send_data(packet)?;
        open.sent += 1;
        if open.sent < MASS_STORAGE_REBOOT_PACKETS.len() {
            self.open = Some(open);
        }
        Ok(())
    }

    /// Closes the connection, if one is open.
    pub fn close(&mut self) {
        self.open = None;
    }

    /// The bus, for a look at it.
    pub fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }
}

/// Whether a phone in mass storage mode has only its disk. That mode of the
/// phone itself (045E:9006) has no diagnostic channel; the one of the boot
/// loader (05C6:9006) has.
pub fn has_only_a_disk(device: &BusDevice) -> bool {
    device.mode == wpi_usb::PhoneMode::MassStorage
        && device.vendor_id == wpi_usb::mode::VENDOR_MICROSOFT
}

/// Shows a message with the second line that the original shows under it.
pub type ProgressDetail<'a> = dyn FnMut(&str, &str) + 'a;

/// Finds the Test Mode package for a phone type and a firmware version.
pub type FindTestModePackage<'a> = dyn FnMut(&str, &str) -> Option<PathBuf> + 'a;

/// How a mode switch is run: who hears about its progress, how long the
/// phone gets for each step, and the steps that the caller supplies.
pub struct SwitchOptions<'a> {
    /// Called with a line for the user whenever a step begins, such as
    /// "Rebooting phone to Flash mode...".
    pub progress: Option<&'a mut dyn FnMut(&str)>,
    /// How long the phone gets to leave the bus after it was told to. In
    /// normal mode it gets at least [`LEAVE_NORMAL_TIMEOUT`].
    pub leave_within: Duration,
    /// How long the phone gets to come back in a boot loader mode.
    pub boot_loader_within: Duration,
    /// How long the phone gets to come back with its operating system
    /// running.
    pub operating_system_within: Duration,
    /// Called, after [`progress`](Self::progress) with the same message,
    /// when the original shows a second line under it: the message and that
    /// line. The mass storage switch has a long warning there.
    pub progress_detail: Option<&'a mut ProgressDetail<'a>>,
    /// The custom flash for mass storage mode on a phone with an unlocked
    /// boot loader of the newer generation. Without it that switch fails
    /// with [`Error::NotSupplied`].
    pub custom_flash: Option<&'a mut dyn CustomFlash>,
    /// Sends on the diagnostic channel of a phone in mass storage mode,
    /// which is how a phone that has one leaves that mode. Without it the
    /// switch of such a phone fails with [`Error::NotSupplied`].
    pub diagnostic: Option<&'a mut DiagnosticSend<'a>>,
    /// Finds the Test Mode package (Secure WIM) for a phone, by its type
    /// (such as "RM-1085") and its firmware version, for phones that load
    /// label mode over USB. The original looks in its repository and asks
    /// the user. `None` from it, and a missing function, end such a switch
    /// with [`Error::NoTestModePackage`] and [`Error::NotSupplied`].
    pub test_mode_package: Option<&'a mut FindTestModePackage<'a>>,
    /// Called with the parts of the Test Mode package sent and their number
    /// while it is loaded.
    pub flash_progress: Option<&'a mut dyn FnMut(u64, u64)>,
    /// Whether this computer has no event log for Plug and Play, so that a
    /// failed mass storage driver cannot be noticed. The original then adds
    /// a sentence to the mass storage warning.
    pub no_pnp_event_log: bool,
}

impl Default for SwitchOptions<'_> {
    fn default() -> Self {
        SwitchOptions {
            progress: None,
            leave_within: LEAVE_TIMEOUT,
            boot_loader_within: BOOT_LOADER_TIMEOUT,
            operating_system_within: OPERATING_SYSTEM_TIMEOUT,
            progress_detail: None,
            custom_flash: None,
            diagnostic: None,
            test_mode_package: None,
            flash_progress: None,
            no_pnp_event_log: false,
        }
    }
}

/// Whether there is a way from mode `from` to mode `to`: the table of
/// `StartSwitch`, with the gaps filled where the original evidently meant a
/// way (see [`switch_to`]). A mode leads to itself.
pub fn route_exists(from: Mode, to: Mode) -> bool {
    use Mode::*;
    if from == to {
        return true;
    }
    match from {
        Ufp => matches!(to, Normal | BootManager | MassStorage),
        SimpleIo => matches!(to, Normal | MassStorage),
        Normal | Label => matches!(
            to,
            Normal | BootManager | Flash | Label | MassStorage | QualcommDownload
        ),
        Flash => matches!(
            to,
            Normal | BootManager | PhoneInfo | Label | MassStorage | QualcommDownload
        ),
        // To the boot manager only from a phone info application of
        // version 2 or later; that is found out on the way.
        PhoneInfo => matches!(
            to,
            Normal | BootManager | Flash | Label | MassStorage | QualcommDownload
        ),
        BootManager => matches!(to, Normal | Label | Flash | MassStorage | QualcommDownload),
        MassStorage => matches!(to, Normal | Label | Flash | BootManager),
        QualcommDownload | QualcommFlash => false,
    }
}

/// Whether a phone in mode `from` can be switched off with [`switch_off`].
pub fn can_switch_off(from: Mode) -> bool {
    matches!(
        from,
        Mode::Ufp | Mode::Flash | Mode::BootManager | Mode::MassStorage
    )
}

/// The image that prepares mass storage mode: the resource `SBMSM` of the
/// original, decompressed. It is written to [`MASS_STORAGE_NV_PARTITION`].
pub fn mass_storage_nv_image() -> io::Result<Vec<u8>> {
    let mut reader = PartitionImageReader::new(Cursor::new(SBMSM)).map_err(io::Error::other)?;
    let mut image = Vec::new();
    reader.read_to_end(&mut image)?;
    if reader.decompressed_len() != Some(image.len() as u64) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the built-in image has another length than its header says",
        ));
    }
    Ok(image)
}

/// Brings the phone into `target` mode and returns it in that mode. A phone
/// that is in that mode already is given back as it is.
///
/// The connection to the phone is closed and opened again as often as the
/// phone restarts on the way; after a change of the UEFI application on the
/// open connection, the protocol of the new one is built on it (see
/// [`take_over`]). The commands are those of the original, in its order.
/// Unlike the original, this waits until Windows on a phone in normal mode
/// has finished starting, before it tells the phone to restart and before it
/// gives the phone back.
///
/// Fails with [`Error::NoRoute`] before anything is sent when there is no
/// way, and with [`Error::OtherPhoneDisk`] when another phone is in mass
/// storage mode already and this one is to go there; with [`Error::WrongMode`] when the phone comes back in a mode that
/// the way does not pass, and with [`Error::StillThere`] or
/// [`Error::NoPhone`] when it does not leave or does not come back in time.
///
/// Where the original has no way or a broken one, this does what it
/// evidently meant:
///
/// - From the boot manager to label mode the original calls the switch
///   from flash mode, which throws "Unexpected Mode" at once. Here the boot
///   manager is told to start the flash application first, as for the
///   switch to flash mode.
/// - From mass storage mode to the boot manager the original has no entry
///   and waits forever, although its handler for the restart from mass
///   storage mode knows this target. Here the phone is restarted and kept
///   in the boot manager.
/// - From the boot manager to flash mode on an old boot manager, the
///   original reports success while the phone restarts. Here the switch
///   waits for the flash application.
/// - From the phone info application to mass storage mode the original
///   waits for an arrival that already happened and looks at a mode it never
///   updates. Here the phone goes on from whichever of flash mode and the
///   boot manager it arrives in, as the code there is written for.
/// - From the flashing platform (UFP) to mass storage mode the original has
///   no entry, although its class for the platform has the command. Here the
///   phone is sent that command. A phone whose boot loader does not allow
///   mass storage mode starts Windows after it.
/// - Where the original posts the last step of the switch to label mode to
///   the user interface, which never runs it from the command line, the
///   step runs here.
pub fn switch_to<B: Bus>(
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    target: Mode,
    options: &mut SwitchOptions<'_>,
) -> Result<Phone<B::Link>, Error> {
    Run::new(session, options).start(phone, target)
}

/// Switches the phone off, from the flash application, the boot manager,
/// the flashing platform (UFP) or mass storage mode (through the boot
/// manager), and waits until it has left the bus.
///
/// This is `SwitchTo(null)` of the original, which reports "Phone
/// disconnected" as an error once the phone is off; here that is success.
pub fn switch_off<B: Bus>(
    session: &mut Session<B>,
    phone: Phone<B::Link>,
    options: &mut SwitchOptions<'_>,
) -> Result<(), Error> {
    Run::new(session, options).off(phone)
}

/// See [`Lumia::wait_for_windows`](crate::Lumia::wait_for_windows).
pub(crate) fn wait_for_windows<B: Bus>(
    session: &mut Session<B>,
    care: &mut NokiaCareSuite<B::Link>,
    options: &mut SwitchOptions<'_>,
) -> Result<(), Error> {
    Run::new(session, options).wait_for_windows(care)
}

/// What the original shows when it tells the phone to restart into a mode.
fn rebooting_to(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "Rebooting phone to Normal mode...",
        Mode::BootManager => "Rebooting phone to Bootloader mode...",
        Mode::Flash => "Rebooting phone to Flash mode...",
        Mode::PhoneInfo => "Rebooting phone to Phone Info mode...",
        Mode::Label => "Rebooting phone to Label mode...",
        Mode::MassStorage => "Rebooting phone to Mass Storage mode...",
        Mode::QualcommDownload => "Rebooting phone to Qualcomm Download mode...",
        Mode::Ufp | Mode::SimpleIo | Mode::QualcommFlash => "Rebooting phone...",
    }
}

/// Turns a refusal of the phone into the message that the original shows
/// for it. A phone that did not answer keeps its own error.
fn refused(message: &'static str) -> impl FnOnce(lumia_flashapp::Error) -> Error {
    move |error| match error {
        lumia_flashapp::Error::NotSupported | lumia_flashapp::Error::Refused { .. } => {
            Error::SwitchRefused {
                message,
                source: Box::new(Error::Uefi(error)),
            }
        }
        other => Error::Uefi(other),
    }
}

/// Whether Windows on the phone has started far enough for a command. Other
/// values are there at once; the product code comes about 2 seconds later.
fn windows_started<L: Transport>(care: &mut NokiaCareSuite<L>) -> Result<bool, Error> {
    match care.product_code() {
        Ok(code) => Ok(!code.is_empty()),
        Err(error) if error.is_not_reported() => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn wrong<L>(wanted: Mode, found: &Phone<L>) -> Error {
    Error::WrongMode {
        wanted,
        found: found.mode(),
    }
}

/// One mode switch: the session, the options, how often the phone came back
/// so far, and when it left last (at first: when the switch began).
struct Run<'r, 'a, B: Bus> {
    session: &'r mut Session<B>,
    options: &'r mut SwitchOptions<'a>,
    arrivals: usize,
    left: Duration,
}

impl<'r, 'a, B: Bus> Run<'r, 'a, B> {
    fn new(session: &'r mut Session<B>, options: &'r mut SwitchOptions<'a>) -> Self {
        let left = session.bus_mut().elapsed();
        Run {
            session,
            options,
            arrivals: 0,
            left,
        }
    }

    fn say(&mut self, message: &str) {
        if let Some(progress) = self.options.progress.as_deref_mut() {
            progress(message);
        }
    }

    fn say_with(&mut self, message: &str, detail: &str) {
        self.say(message);
        if let Some(progress) = self.options.progress_detail.as_deref_mut() {
            progress(message, detail);
        }
    }

    /// How long the phone gets to come back in `mode`.
    fn limit(&self, mode: Mode) -> Duration {
        match mode {
            Mode::Normal | Mode::Label => self.options.operating_system_within,
            _ => self.options.boot_loader_within,
        }
    }

    /// Waits until the phone has left and is back, expected in `mode`
    /// (`WaitForArrival`). The connection has to be closed before.
    fn wait_back(&mut self, mode: Mode) -> Result<Phone<B::Link>, Error> {
        let leave = match self.session.last_mode() {
            Some(Mode::Normal) => self.options.leave_within.max(LEAVE_NORMAL_TIMEOUT),
            _ => self.options.leave_within,
        };
        self.session.wait_until_gone(leave)?;
        self.wait_arrival(mode)
    }

    /// Waits until the phone, which has just left, is back, expected in
    /// `mode`.
    fn wait_arrival(&mut self, mode: Mode) -> Result<Phone<B::Link>, Error> {
        self.left = self.session.bus_mut().elapsed();
        Ok(self.session.connect(self.limit(mode))?.phone)
    }

    /// Goes on after a command that changed the mode of a UEFI application:
    /// builds the new application on the open connection, as the
    /// `InterfaceChanged` handler of the original does, or waits for the
    /// phone to come back, expected in `mode`.
    fn next(
        &mut self,
        link: B::Link,
        change: ModeChange,
        mode: Mode,
    ) -> Result<Phone<B::Link>, Error> {
        match change {
            ModeChange::SameConnection(app) => {
                let phone = take_over(link, app)?.phone;
                self.session.note_mode(phone.mode());
                Ok(phone)
            }
            ModeChange::Reconnect(_) => {
                drop(link);
                self.wait_back(mode)
            }
        }
    }

    /// Waits until Windows on the phone has finished starting. A restart
    /// command that comes earlier can make the phone deaf until it is
    /// unplugged. Fails when the phone does not answer.
    fn wait_for_windows(&mut self, care: &mut NokiaCareSuite<B::Link>) -> Result<(), Error> {
        if windows_started(care)? {
            return Ok(());
        }
        self.say("Waiting for Windows on the phone to finish starting...");
        let back_by = self
            .left
            .saturating_add(self.options.operating_system_within);
        let end = back_by.min(self.session.bus_mut().elapsed() + WINDOWS_TIMEOUT);
        while self.session.bus_mut().elapsed() < end {
            self.session.bus_mut().pause(WINDOWS_INTERVAL);
            if windows_started(care)? {
                break;
            }
        }
        Ok(())
    }

    /// Gives back a phone that is in the mode that was asked for, in normal
    /// mode once Windows is ready. A phone that does not answer is in normal
    /// mode all the same (one in a virtual machine may never answer), so
    /// that is only a warning.
    fn ready(&mut self, mut phone: Phone<B::Link>) -> Phone<B::Link> {
        if let Phone::Normal(care) = &mut phone
            && let Err(error) = self.wait_for_windows(care)
        {
            self.say(&format!(
                "WARNING: Windows on the phone may not be ready: {error}"
            ));
        }
        phone
    }

    // ------------------------------------------------------------------
    // StartSwitch
    // ------------------------------------------------------------------

    fn start(&mut self, phone: Phone<B::Link>, to: Mode) -> Result<Phone<B::Link>, Error> {
        let from = phone.mode();
        if from == to {
            return Ok(self.ready(phone));
        }
        if !route_exists(from, to) {
            // The original returns without a word and its caller waits
            // forever.
            return Err(Error::NoRoute { from, to });
        }
        if to == Mode::MassStorage {
            self.session.refuse_other_phone_disk()?;
        }
        match phone {
            Phone::Ufp(mut ufp) if to == Mode::MassStorage => {
                ufp.mass_storage()?;
                self.say(rebooting_to(to));
                drop(ufp);
                self.wait_for_mass_storage()
            }
            Phone::Ufp(mut ufp) => {
                // The original takes a failure for a phone that is
                // restarting already.
                let _ = ufp.reset();
                self.say(rebooting_to(to));
                drop(ufp);
                let phone = self.wait_back(to)?;
                self.arrived(phone, to)
            }
            Phone::SimpleIo(mut simple_io) => {
                // The original does not look at the answer either way.
                if to == Mode::Normal {
                    simple_io.continue_boot()?;
                } else {
                    simple_io.enter_mass_storage()?;
                }
                self.say(rebooting_to(to));
                drop(simple_io);
                let phone = self.wait_back(to)?;
                self.arrived(phone, to)
            }
            Phone::Normal(mut care) | Phone::Label(mut care) => {
                let (mode, message) = match to {
                    Mode::Normal | Mode::BootManager => (DeviceMode::Normal, rebooting_to(to)),
                    Mode::Flash => (DeviceMode::Flash, rebooting_to(to)),
                    _ => (DeviceMode::Flash, "First rebooting phone to Flash mode..."),
                };
                if from == Mode::Normal {
                    self.wait_for_windows(&mut care)?;
                }
                self.say(message);
                // The original reports any failure here as "Failed to switch
                // to Qualcomm Download mode", whatever the target.
                care.set_device_mode(mode)?;
                drop(care);
                let expect = if mode == DeviceMode::Flash {
                    Mode::Flash
                } else {
                    to
                };
                let phone = self.wait_back(expect)?;
                self.arrived(phone, to)
            }
            Phone::Flash(app) => self.start_from_flash(app, to),
            Phone::PhoneInfo(app) => self.start_from_phone_info(app, to),
            Phone::BootManager(manager) => self.start_from_boot_manager(manager, to),
            Phone::MassStorage => self.start_from_mass_storage(to),
            Phone::QualcommDownload(_) | Phone::QualcommFlash(_) => {
                Err(Error::NoRoute { from, to })
            }
        }
    }

    fn start_from_flash(
        &mut self,
        mut app: FlashApp<B::Link>,
        to: Mode,
    ) -> Result<Phone<B::Link>, Error> {
        match to {
            Mode::Normal | Mode::BootManager => {
                // The phone passes the boot manager on its way to Windows.
                let _ = app.reset_phone();
                self.say(rebooting_to(to));
                drop(app);
                let phone = self.wait_back(to)?;
                self.arrived(phone, to)
            }
            Mode::PhoneInfo => {
                let modern = app.read_phone_info(true)?.flash_app_protocol_version_major >= 2;
                let change = if modern {
                    app.switch_to_phone_info_app()?
                } else {
                    app.switch_to_phone_info_app_legacy()?
                };
                self.say(rebooting_to(to));
                let phone = self.next(app.into_inner(), change, Mode::PhoneInfo)?;
                self.arrived(phone, to)
            }
            Mode::Label => self.flash_to_label(app, false),
            Mode::MassStorage => self.flash_to_mass_storage(app, false),
            _ => self.emergency(app, FlashApp::into_inner, to),
        }
    }

    fn start_from_phone_info(
        &mut self,
        mut app: PhoneInfoApp<B::Link>,
        to: Mode,
    ) -> Result<Phone<B::Link>, Error> {
        match to {
            Mode::Normal => {
                // The original notes that this returns to the application
                // before, which it does not handle.
                let change = app.continue_boot()?;
                self.say(rebooting_to(to));
                let phone = self.next(app.into_inner(), change, Mode::Normal)?;
                self.arrived(phone, to)
            }
            Mode::BootManager => {
                let modern = app.read_phone_info(true)?.phone_info_app_version_major >= 2;
                if !modern {
                    // The original sends nothing to an old phone info
                    // application and waits forever.
                    return Err(Error::NoRoute {
                        from: Mode::PhoneInfo,
                        to,
                    });
                }
                let change = app.switch_to_boot_manager()?;
                self.say(rebooting_to(to));
                let phone = self.next(app.into_inner(), change, Mode::BootManager)?;
                self.arrived(phone, to)
            }
            Mode::Flash => {
                let modern = app.read_phone_info(true)?.phone_info_app_version_major >= 2;
                let change = if modern {
                    app.switch_to_flash_app()?
                } else {
                    app.continue_boot()?
                };
                self.say(rebooting_to(to));
                let phone = self.next(app.into_inner(), change, Mode::Flash)?;
                self.arrived(phone, to)
            }
            Mode::Label => self.phone_info_to_label(app),
            Mode::MassStorage => self.phone_info_to_mass_storage(app),
            _ => self.emergency(app, PhoneInfoApp::into_inner, to),
        }
    }

    fn start_from_boot_manager(
        &mut self,
        mut manager: BootManager<B::Link>,
        to: Mode,
    ) -> Result<Phone<B::Link>, Error> {
        match to {
            Mode::Normal => {
                let _ = manager.reset_phone();
                self.say(rebooting_to(to));
                drop(manager);
                let phone = self.wait_back(to)?;
                self.arrived(phone, to)
            }
            Mode::Flash => {
                let change = manager.reset_phone_to_flash_mode()?;
                self.say(rebooting_to(to));
                let phone = self.next(manager.into_inner(), change, Mode::Flash)?;
                self.arrived(phone, to)
            }
            Mode::Label => {
                // The original calls the switch from flash mode here, which
                // throws "Unexpected Mode" at once. Start the flash
                // application first, as for the switch to flash mode.
                let change = manager.reset_phone_to_flash_mode()?;
                self.say("First rebooting phone to Flash mode...");
                match self.next(manager.into_inner(), change, Mode::Flash)? {
                    Phone::Flash(app) => self.flash_to_label(app, true),
                    other => Err(wrong(Mode::Flash, &other)),
                }
            }
            Mode::MassStorage => self.boot_manager_to_mass_storage(manager, false),
            _ => self.emergency(manager, BootManager::into_inner, to),
        }
    }

    fn start_from_mass_storage(&mut self, to: Mode) -> Result<Phone<B::Link>, Error> {
        if to == Mode::Normal {
            let phone = self.restart_mass_storage(rebooting_to(to), to)?;
            return self.arrived(phone, to);
        }
        // The original has no message for the boot manager: it has no entry
        // for it at all.
        let phone = self.restart_mass_storage(rebooting_to(to), Mode::BootManager)?;
        // After this restart the phone must be in the boot manager; from
        // there the original starts a switch of its own.
        match phone {
            Phone::BootManager(mut manager) if to == Mode::BootManager => {
                // What the original does on every arrival in the boot
                // manager that was the target: keep it there.
                let _ = manager.disable_reboot_timeout();
                Ok(Phone::BootManager(manager))
            }
            Phone::BootManager(manager) => {
                self.arrivals = 0;
                self.start(Phone::BootManager(manager), to)
            }
            other => Err(wrong(Mode::BootManager, &other)),
        }
    }

    /// The switch to emergency download mode, from any of the three UEFI
    /// applications.
    fn emergency<A>(
        &mut self,
        mut app: A,
        into_inner: fn(A) -> B::Link,
        to: Mode,
    ) -> Result<Phone<B::Link>, Error>
    where
        A: DerefMut<Target = NokiaUefi<B::Link>>,
    {
        let change = app
            .switch_to_emergency_mode()
            .map_err(refused("Failed to switch to Qualcomm Download mode"))?;
        self.say(rebooting_to(Mode::QualcommDownload));
        let phone = self.next(into_inner(app), change, Mode::QualcommDownload)?;
        self.arrived(phone, to)
    }

    // ------------------------------------------------------------------
    // NewDeviceArrived
    // ------------------------------------------------------------------

    /// What the original does each time the phone arrives while a switch
    /// waits for it.
    fn arrived(&mut self, mut phone: Phone<B::Link>, to: Mode) -> Result<Phone<B::Link>, Error> {
        loop {
            self.arrivals += 1;
            if self.arrivals > MAX_ARRIVALS {
                return Err(wrong(to, &phone));
            }
            phone = match (phone, to) {
                (Phone::BootManager(mut manager), Mode::Flash) => {
                    // From the boot manager to the real flash application,
                    // which charges the phone, unlike the switch of context.
                    let change = manager
                        .reset_phone_to_flash_mode()
                        .map_err(refused("Failed to switch to Flash mode"))?;
                    self.next(manager.into_inner(), change, Mode::Flash)?
                }
                (Phone::BootManager(mut manager), Mode::BootManager) => {
                    // The original does not look at the answer.
                    let _ = manager.disable_reboot_timeout();
                    return Ok(Phone::BootManager(manager));
                }
                (phone, to) if phone.mode() == to => return Ok(self.ready(phone)),
                (Phone::BootManager(manager), Mode::Normal) => {
                    // A phone on its way to Windows passes the boot manager.
                    drop(manager);
                    self.wait_back(Mode::Normal)?
                }
                (Phone::Flash(app), Mode::MassStorage) => {
                    return self.flash_to_mass_storage(app, true);
                }
                (Phone::Flash(app), Mode::Label) => return self.flash_to_label(app, true),
                (Phone::Flash(mut app), Mode::QualcommDownload) => {
                    let change = app
                        .switch_to_emergency_mode()
                        .map_err(refused("Failed to switch to Qualcomm Download mode"))?;
                    self.say("And now rebooting phone to Qualcomm Download mode...");
                    self.next(app.into_inner(), change, Mode::QualcommDownload)?
                }
                (phone, to) => return Err(wrong(to, &phone)),
            };
        }
    }

    // ------------------------------------------------------------------
    // Label mode
    // ------------------------------------------------------------------

    /// `SwitchFromFlashToLabelMode`: through the phone info application,
    /// which knows the type of the phone, and back to flash mode.
    fn flash_to_label(
        &mut self,
        mut app: FlashApp<B::Link>,
        continuation: bool,
    ) -> Result<Phone<B::Link>, Error> {
        let text = if continuation {
            "And now preparing to boot the phone to Label mode..."
        } else {
            "Preparing to boot the phone to Label mode..."
        };
        let info = app.read_phone_info(true)?;
        let change = if info.flash_app_protocol_version_major >= 2 {
            app.switch_to_phone_info_app()?
        } else {
            app.switch_to_phone_info_app_legacy()?
        };
        let mut phone_info = match self.next(app.into_inner(), change, Mode::PhoneInfo)? {
            Phone::PhoneInfo(phone_info) => phone_info,
            other => return Err(wrong(Mode::PhoneInfo, &other)),
        };
        let phone_info_info = phone_info.read_phone_info(true)?;
        let change = if phone_info_info.phone_info_app_version_major >= 2 {
            phone_info.switch_to_flash_app()?
        } else {
            phone_info.continue_boot()?
        };
        let app = match self.next(phone_info.into_inner(), change, Mode::Flash)? {
            Phone::Flash(app) => app,
            other => return Err(wrong(Mode::Flash, &other)),
        };
        self.finish_label(app, &info, &phone_info_info, text)
    }

    /// `SwitchFromPhoneInfoToLabelMode`.
    fn phone_info_to_label(
        &mut self,
        mut phone_info: PhoneInfoApp<B::Link>,
    ) -> Result<Phone<B::Link>, Error> {
        let phone_info_info = phone_info.read_phone_info(true)?;
        let change = if phone_info_info.phone_info_app_version_major >= 2 {
            phone_info.switch_to_flash_app()?
        } else {
            phone_info.continue_boot()?
        };
        let mut app = match self.next(phone_info.into_inner(), change, Mode::Flash)? {
            Phone::Flash(app) => app,
            other => return Err(wrong(Mode::Flash, &other)),
        };
        let info = app.read_phone_info(true)?;
        self.finish_label(
            app,
            &info,
            &phone_info_info,
            "Preparing to boot the phone to Label mode...",
        )
    }

    /// The end of both switches to label mode: load the manufacturing
    /// operating system over USB, or ask the phone to start it.
    fn finish_label(
        &mut self,
        mut app: FlashApp<B::Link>,
        info: &FlashAppPhoneInfo,
        phone_info: &PhoneInfoAppPhoneInfo,
        text: &str,
    ) -> Result<Phone<B::Link>, Error> {
        if info.mmos_over_usb_supported {
            self.say(text);
            let phone_type = phone_info.phone_type.as_deref().unwrap_or_default();
            let firmware = info.firmware.as_deref().unwrap_or_default();
            return self.boot_mmos(app, phone_type, firmware);
        }
        app.write_param("UBF", b"Y")?;
        let _ = app.reset_phone();
        self.say("Rebooting phone to Label mode");
        drop(app);
        let phone = self.wait_back(Mode::Label)?;
        self.arrived(phone, Mode::Label)
    }

    /// `BootMMOSFromLocalPackage` and `BootMMOS`: sends the Test Mode
    /// package and starts it.
    fn boot_mmos(
        &mut self,
        mut app: FlashApp<B::Link>,
        phone_type: &str,
        firmware: &str,
    ) -> Result<Phone<B::Link>, Error> {
        let find = self
            .options
            .test_mode_package
            .as_deref_mut()
            .ok_or(Error::NotSupplied {
                what: "a way to find the Test Mode package (SwitchOptions::test_mode_package)",
                needed_for: "label mode on this phone",
            })?;
        let path = find(phone_type, firmware).ok_or(Error::NoTestModePackage)?;

        self.say("Initializing Flash...");
        let open = |path: &PathBuf| -> io::Result<(File, u32)> {
            let file = File::open(path)?;
            let length = u32::try_from(file.metadata()?.len())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "larger than 4 GiB"))?;
            Ok((file, length))
        };
        let (file, length) = open(&path).map_err(|source| Error::File {
            path: path.clone(),
            source,
        })?;
        let info = app.read_phone_info(true)?;
        // The original counts the parts that fit whole, and one more.
        let parts = u64::from(length)
            .checked_div(u64::from(info.write_buffer_size))
            .unwrap_or(0)
            + 1;
        self.say("Flashing Test Mode package...");

        let change = {
            let report = self.options.flash_progress.as_deref_mut();
            let mut counter = report.map(|report| Progress::with_report(parts, report));
            app.flash_mmos(BufReader::new(file), length, counter.as_mut())
        }
        .map_err(|error| match error {
            lumia_flashapp::Error::Io(source) => Error::File { path, source },
            other => Error::Uefi(other),
        })?;
        self.say_with("And now booting phone to MMOS...", MMOS_HINT);
        let phone = self.next(app.into_inner(), change, Mode::Label)?;
        self.arrived(phone, Mode::Label)
    }

    // ------------------------------------------------------------------
    // Mass storage mode
    // ------------------------------------------------------------------

    fn mass_storage_warning(&self, modern: bool) -> String {
        if !modern {
            return WARNING_OLD.to_owned();
        }
        let mut warning = WARNING_NEW.to_owned();
        if self.options.no_pnp_event_log {
            warning.push_str(WARNING_NO_EVENT_LOG);
        }
        warning
    }

    /// `SwitchFromFlashToMassStorageMode`.
    fn flash_to_mass_storage(
        &mut self,
        mut app: FlashApp<B::Link>,
        continuation: bool,
    ) -> Result<Phone<B::Link>, Error> {
        let modern = app.read_phone_info(false)?.flash_app_protocol_version_major >= 2;
        let warning = self.mass_storage_warning(modern);
        // The original reads it only on the newer phones; on the older ones
        // it tells whether the phone has mass storage mode at all.
        let (gpt, back) = self.read_gpt_from_flash(app)?;
        app = back;
        self.mass_storage_from_flash(app, modern, Some(gpt), continuation, &warning)
    }

    /// `SwitchFromBootloaderToMassStorageMode`.
    fn boot_manager_to_mass_storage(
        &mut self,
        mut manager: BootManager<B::Link>,
        continuation: bool,
    ) -> Result<Phone<B::Link>, Error> {
        let modern = manager
            .read_phone_info()?
            .boot_manager_protocol_version_major
            >= 2;
        let warning = self.mass_storage_warning(modern);
        let gpt = Some(manager.read_gpt()?);
        let change = if modern {
            manager.switch_to_flash_app()?
        } else {
            manager.reset_phone_to_flash_mode()?
        };
        let app = match self.next(manager.into_inner(), change, Mode::Flash)? {
            Phone::Flash(app) => app,
            other => return Err(wrong(Mode::Flash, &other)),
        };
        self.mass_storage_from_flash(app, modern, gpt, continuation, &warning)
    }

    /// `SwitchFromPhoneInfoToMassStorageMode`: to flash mode first. The
    /// original then waits for an arrival that has already happened when
    /// the application changed on the open connection, and decides by a
    /// mode that it never updates; both are taken as evidently meant here.
    fn phone_info_to_mass_storage(
        &mut self,
        mut phone_info: PhoneInfoApp<B::Link>,
    ) -> Result<Phone<B::Link>, Error> {
        let change = if phone_info
            .read_phone_info(true)?
            .phone_info_app_version_major
            >= 2
        {
            phone_info.switch_to_flash_app()?
        } else {
            phone_info.continue_boot()?
        };
        match self.next(phone_info.into_inner(), change, Mode::Flash)? {
            Phone::Flash(app) => self.flash_to_mass_storage(app, false),
            Phone::BootManager(manager) => self.boot_manager_to_mass_storage(manager, false),
            other => Err(wrong(Mode::Flash, &other)),
        }
    }

    /// The common end of the switches to mass storage mode, with the phone
    /// in flash mode.
    fn mass_storage_from_flash(
        &mut self,
        mut app: FlashApp<B::Link>,
        modern: bool,
        gpt: Option<Gpt>,
        continuation: bool,
        warning: &str,
    ) -> Result<Phone<B::Link>, Error> {
        let text = if continuation {
            "And now rebooting phone to Mass Storage mode..."
        } else {
            "Rebooting phone to Mass Storage mode..."
        };
        let info = app.read_phone_info(false)?;
        // An older phone has mass storage mode only with an engineering
        // boot loader: one from the factory, or an engineering SBL3 that its
        // unlock put in place. Asked for mass storage mode without one, the
        // phone stops answering (a Lumia 820 fell to emergency download
        // mode), so it is not asked. The original asks anyway and warns.
        // What the flash application says about its security does not tell
        // this: after an unlock by this tool it may say that it is off.
        if !modern && let Some(gpt) = &gpt {
            let unlocked_here = gpt.partition(SPEC_A_HACK_PARTITION).is_some();
            if unlocked_here && gpt.partition(ENGINEERING_SBL3_PARTITION).is_none() {
                return Err(Error::NoMassStorageMode);
            }
            if !unlocked_here && info.is_bootloader_secure {
                return Err(Error::NotUnlocked);
            }
        }
        let unlocked_new = gpt.as_ref().is_some_and(|gpt| {
            UNLOCKED_NEW_PARTITIONS
                .iter()
                .any(|name| gpt.partition(name).is_some())
        });
        let engineering = !info.is_bootloader_secure && !unlocked_new;

        if !modern || engineering {
            let change = match app.reset_to_mass_storage_mode() {
                Ok(change) => Some(change),
                // The phone does not know the command: ask for mass storage
                // mode with a parameter and restart it.
                Err(lumia_flashapp::Error::NotSupported) => None,
                // The original crashes on any answer but `NOKU`, which a
                // phone that takes the command does not give; a phone that
                // refuses it is reported here.
                Err(error) => return Err(error.into()),
            };
            let phone = match change {
                Some(change) => {
                    self.say_with(text, warning);
                    self.next(app.into_inner(), change, Mode::MassStorage)?
                }
                None => {
                    app.write_param("UBF", b"M")
                        .map_err(refused("Failed to switch to Mass Storage mode"))?;
                    let _ = app.reset_phone();
                    self.say_with(text, warning);
                    drop(app);
                    self.wait_back(Mode::MassStorage)?
                }
            };
            return self.arrived(phone, Mode::MassStorage);
        }
        let Some(gpt) = gpt.filter(|_| unlocked_new) else {
            return Err(Error::NotUnlocked);
        };

        self.say_with(text, warning);
        let partition = gpt
            .partition(MASS_STORAGE_NV_PARTITION)
            .ok_or(Error::MissingPartition(MASS_STORAGE_NV_PARTITION))?;
        let start_sector = u32::try_from(partition.first_sector())
            .map_err(|_| Error::MissingPartition(MASS_STORAGE_NV_PARTITION))?;
        let image = mass_storage_nv_image().map_err(|source| Error::File {
            path: PathBuf::from("SBMSM (built in)"),
            source,
        })?;
        let job = CustomFlashJob {
            start_sector,
            data: &image,
            perform_full_flash_first: false,
            skip_write: false,
            do_reset_first: true,
            clear_flashing_status_at_end: false,
            show_progress: false,
            progress_text: text,
            warning,
        };
        self.custom_flash(app, &job)?;
        self.wait_for_mass_storage()
    }

    /// Hands the phone to the custom flash of the caller, on a view of the
    /// same bus without its type, and takes over what that session knows
    /// at the end.
    fn custom_flash(
        &mut self,
        app: FlashApp<B::Link>,
        job: &CustomFlashJob<'_>,
    ) -> Result<(), Error> {
        let Some(flash) = self.options.custom_flash.as_deref_mut() else {
            return Err(Error::NotSupplied {
                what: "the custom flash of the boot loader unlock (SwitchOptions::custom_flash)",
                needed_for: "mass storage mode on a phone with an unlocked boot loader of the newer generation",
            });
        };
        let following = self.session.following();
        let (result, following) = {
            let mut session = Session::new(DynBus::new(self.session.bus_mut()));
            session.set_following(following);
            let link: DynLink<'_> = Box::new(app.into_inner());
            // What the old type had read about the phone is not carried
            // over; the custom flash asks again where it needs to.
            let result = FlashApp::new(link)
                .map_err(Error::from)
                .and_then(|app| flash.custom_flash(&mut session, Phone::Flash(app), job));
            (result, session.following())
        };
        self.session.set_following(following);
        result
    }

    /// After the custom flash or the command of the flashing platform: the
    /// phone may be in mass storage mode already, or come back in it after
    /// at most two arrivals.
    fn wait_for_mass_storage(&mut self) -> Result<Phone<B::Link>, Error> {
        if self.session.last_mode() == Some(Mode::MassStorage)
            && let Ok(found) = self.session.connect(Duration::ZERO)
            && found.phone.mode() == Mode::MassStorage
        {
            return Ok(found.phone);
        }
        let mut found = self.session.last_mode().unwrap_or(Mode::Flash);
        for _ in 0..2 {
            let phone = self.wait_back(Mode::MassStorage)?;
            if phone.mode() == Mode::MassStorage {
                return Ok(phone);
            }
            found = phone.mode();
            // A phone that has started Windows stays there.
            if found == Mode::Normal {
                break;
            }
        }
        Err(Error::WrongMode {
            wanted: Mode::MassStorage,
            found,
        })
    }

    /// `ReadGPTFromFlashOrBootMgr` from flash mode: a phone whose boot
    /// loader is secure gives the partition table only in the boot
    /// manager, so it is switched there and back.
    fn read_gpt_from_flash(
        &mut self,
        mut app: FlashApp<B::Link>,
    ) -> Result<(Gpt, FlashApp<B::Link>), Error> {
        let info = app.read_phone_info(false)?;
        if !info.is_bootloader_secure {
            return Ok((app.read_gpt()?, app));
        }
        let modern = info.flash_app_protocol_version_major >= 2;
        let phone = if modern {
            let change = app.switch_to_boot_manager()?;
            self.next(app.into_inner(), change, Mode::BootManager)?
        } else {
            let _ = app.reset_phone();
            drop(app);
            self.wait_back(Mode::BootManager)?
        };
        let mut manager = match phone {
            Phone::BootManager(manager) => manager,
            other => return Err(wrong(Mode::BootManager, &other)),
        };
        let gpt = manager.read_gpt()?;
        let change = if modern {
            manager.switch_to_flash_app()?
        } else {
            manager.reset_phone_to_flash_mode()?
        };
        match self.next(manager.into_inner(), change, Mode::Flash)? {
            Phone::Flash(app) => Ok((gpt, app)),
            other => Err(wrong(Mode::Flash, &other)),
        }
    }

    // ------------------------------------------------------------------
    // Leaving mass storage mode, and switching off
    // ------------------------------------------------------------------

    /// `MassStorage.Reboot`: sends the two packets through the caller.
    /// Like the original, the first failure ends the attempt; it is kept
    /// for the case that the phone then stays.
    ///
    /// The original has nothing for a phone without the diagnostic channel.
    /// Here it is asked with an eject, see [`Bus::eject`].
    fn send_reboot_packets(&mut self) -> Result<Option<HookError>, Error> {
        let Some(device) = self.session.device().cloned() else {
            return Err(Error::NoPhone {
                waited: Duration::ZERO,
            });
        };
        if has_only_a_disk(&device) {
            return Ok(self
                .session
                .bus_mut()
                .eject(&device)
                .err()
                .map(HookError::from));
        }
        let send = self
            .options
            .diagnostic
            .as_deref_mut()
            .ok_or(Error::NotSupplied {
                what: "a way to send on the diagnostic channel of the phone (SwitchOptions::diagnostic)",
                needed_for: "leaving mass storage mode",
            })?;
        match self.session.bus_mut().release_disk(&device) {
            // The phone has left: what follows finds that out.
            Ok(()) | Err(BusError::Gone(_)) => {}
            Err(error) => return Err(Error::Supplied(error.into())),
        }
        for packet in MASS_STORAGE_REBOOT_PACKETS {
            if let Err(error) = send(&device, packet) {
                // A newer phone may have left after the first packet, so a
                // failure is no reason to stop here.
                return Ok(Some(error));
            }
        }
        Ok(None)
    }

    /// Restarts a phone in mass storage mode and waits for it, expected in
    /// `back`.
    fn restart_mass_storage(&mut self, text: &str, back: Mode) -> Result<Phone<B::Link>, Error> {
        let failure = self.send_reboot_packets()?;
        self.say(text);
        let not_sent = failure.is_some();
        self.leave_mass_storage(failure)?;
        let phone = self.wait_arrival(back)?;
        // A phone can drop off the bus and be back a moment later. What went to
        // the connection from before did not reach it; an eject cannot tell.
        let ask_again = not_sent || self.session.device().is_some_and(has_only_a_disk);
        if phone.mode() != Mode::MassStorage || !ask_again {
            return Ok(phone);
        }
        let failure = self.send_reboot_packets()?;
        self.leave_mass_storage(failure)?;
        self.wait_arrival(back)
    }

    /// Waits until the phone has left mass storage mode. A phone that stays
    /// after a packet could not be sent reports why.
    fn leave_mass_storage(&mut self, failure: Option<HookError>) -> Result<(), Error> {
        let ejected = self.session.device().is_some_and(has_only_a_disk);
        let mut limit = self.options.leave_within;
        if ejected && failure.is_some() {
            limit = limit.min(LEAVE_AFTER_FAILED_EJECT);
        }
        match (self.session.wait_until_gone(limit), failure) {
            (Err(Error::StillThere { .. }), Some(failure)) => Err(Error::Supplied(failure)),
            (Err(Error::StillThere { .. }), None) if ejected => {
                Err(Error::Supplied(wpi_usb::Error::EjectIgnored.into()))
            }
            (result, _) => result,
        }
    }

    fn off(&mut self, phone: Phone<B::Link>) -> Result<(), Error> {
        match phone {
            Phone::Ufp(mut ufp) => {
                ufp.shutdown()?;
            }
            Phone::Flash(mut app) => {
                // The original does not care whether an answer comes.
                let _ = app.shutdown();
            }
            Phone::BootManager(mut manager) => {
                let _ = manager.shutdown();
            }
            Phone::MassStorage => {
                // Sic: the original says flash mode and goes to the boot
                // manager.
                let text = "First rebooting phone to Flash mode...";
                let phone = self.restart_mass_storage(text, Mode::BootManager)?;
                return match phone {
                    Phone::BootManager(_) => self.off(phone),
                    other => Err(wrong(Mode::BootManager, &other)),
                };
            }
            other => {
                return Err(Error::CannotSwitchOff { from: other.mode() });
            }
        }
        self.say("Please disconnect your device. Waiting...");
        self.session.wait_until_gone(self.options.leave_within)
    }
}
