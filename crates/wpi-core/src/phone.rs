//! A connected phone: which mode it is in and the protocol to talk to it.

use std::fmt;
use std::time::Duration;

use lumia_flashapp::{
    BootManager, FAST_PROBE_TIMEOUT, FlashApp, FlashAppType, NokiaUefi, PhoneInfoApp,
};
use lumia_ncsd::NokiaCareSuite;
use ms_simpleio::SimpleIo;
use ms_ufp::Ufp;
use qcom_edl::QualcommSerial;
use wpi_transport::Transport;
use wpi_usb::{PhoneMode, QualcommStage};

use crate::bus::{Bus, BusDevice};
use crate::error::Error;

/// The time limit this crate puts on each transfer of the protocols whose
/// original code sets none (Simple IO, the flashing platform and the Qualcomm
/// emergency protocols), so that a silent phone ends in an error and not in
/// a program that hangs.
pub const DEFAULT_TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);

/// The mode of a phone, as fine as this tool tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Windows is running.
    Normal,
    /// The manufacturing operating system (MMOS) is running.
    Label,
    /// The boot manager is waiting for commands.
    BootManager,
    /// The flash application is running.
    Flash,
    /// The phone info application is running.
    PhoneInfo,
    /// The Unified Flashing Platform application is running.
    Ufp,
    /// The phone speaks Simple IO.
    SimpleIo,
    /// Qualcomm emergency mode: the boot ROM waits for a flash programmer.
    QualcommDownload,
    /// Qualcomm emergency mode: a flash programmer is running.
    QualcommFlash,
    /// The storage of the phone shows as a disk.
    MassStorage,
}

impl Mode {
    /// A short name for people.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Label => "label",
            Mode::BootManager => "boot manager",
            Mode::Flash => "flash",
            Mode::PhoneInfo => "phone info",
            Mode::Ufp => "Unified Flashing Platform",
            Mode::SimpleIo => "Simple IO",
            Mode::QualcommDownload => "Qualcomm emergency download",
            Mode::QualcommFlash => "Qualcomm emergency flash",
            Mode::MassStorage => "mass storage",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A connected phone with the protocol of its mode.
pub enum Phone<L> {
    /// Windows is running.
    Normal(NokiaCareSuite<L>),
    /// The manufacturing operating system is running.
    Label(NokiaCareSuite<L>),
    /// The boot manager.
    BootManager(BootManager<L>),
    /// The flash application.
    Flash(FlashApp<L>),
    /// The phone info application.
    PhoneInfo(PhoneInfoApp<L>),
    /// The Unified Flashing Platform application.
    Ufp(Ufp<L>),
    /// Simple IO.
    SimpleIo(SimpleIo<L>),
    /// The Qualcomm boot ROM, waiting for a flash programmer.
    QualcommDownload(QualcommSerial<L>),
    /// A Qualcomm flash programmer.
    QualcommFlash(QualcommSerial<L>),
    /// The storage of the phone shows as a disk. There is nothing to talk
    /// to over USB pipes; the disk is reached through the operating system.
    MassStorage,
}

impl<L> Phone<L> {
    /// The mode the phone is in.
    pub fn mode(&self) -> Mode {
        match self {
            Phone::Normal(_) => Mode::Normal,
            Phone::Label(_) => Mode::Label,
            Phone::BootManager(_) => Mode::BootManager,
            Phone::Flash(_) => Mode::Flash,
            Phone::PhoneInfo(_) => Mode::PhoneInfo,
            Phone::Ufp(_) => Mode::Ufp,
            Phone::SimpleIo(_) => Mode::SimpleIo,
            Phone::QualcommDownload(_) => Mode::QualcommDownload,
            Phone::QualcommFlash(_) => Mode::QualcommFlash,
            Phone::MassStorage => Mode::MassStorage,
        }
    }
}

impl<L> fmt::Debug for Phone<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Phone({})", self.mode())
    }
}

/// A phone that was just recognised.
#[derive(Debug)]
pub struct Recognised<L> {
    /// The phone with the protocol of its mode.
    pub phone: Phone<L>,
    /// False when the phone showed up but did not answer the first
    /// questions. For a UEFI application this means that the flash
    /// application was assumed, as the original program does; the phone may
    /// be stalled.
    pub responsive: bool,
}

/// Opens a device and finds out what is listening there.
///
/// `previous` is the mode the phone was in before it reconnected, if it was
/// seen before. It decides what a device in Qualcomm emergency mode without
/// a name is running.
///
/// This is what the original does when a device arrives: a UEFI application
/// is asked which of the three it is, with a short time limit, and the flash
/// and phone info applications are told not to restart by themselves.
pub fn recognise<B>(
    bus: &mut B,
    device: &BusDevice,
    previous: Option<Mode>,
) -> Result<Recognised<B::Link>, Error>
where
    B: Bus + ?Sized,
{
    let ready = |phone| Recognised {
        phone,
        responsive: true,
    };
    match device.mode {
        PhoneMode::MassStorage => Ok(ready(Phone::MassStorage)),
        PhoneMode::Normal => {
            let link = bus.open(device)?;
            Ok(ready(Phone::Normal(NokiaCareSuite::new(link)?)))
        }
        PhoneMode::Label => {
            let link = bus.open(device)?;
            Ok(ready(Phone::Label(NokiaCareSuite::new(link)?)))
        }
        PhoneMode::Uefi => recognise_uefi(bus.open(device)?),
        PhoneMode::Ufp => {
            let mut link = bus.open(device)?;
            link.set_timeout(DEFAULT_TRANSFER_TIMEOUT)?;
            Ok(ready(Phone::Ufp(Ufp::new(link))))
        }
        PhoneMode::SimpleIo => {
            let mut link = bus.open(device)?;
            link.set_timeout(DEFAULT_TRANSFER_TIMEOUT)?;
            Ok(ready(Phone::SimpleIo(SimpleIo::new(link)?)))
        }
        PhoneMode::QualcommEmergency => {
            let before = match previous {
                Some(Mode::QualcommDownload) => Some(QualcommStage::Download),
                Some(Mode::QualcommFlash) => Some(QualcommStage::Flash),
                _ => None,
            };
            let stage = wpi_usb::mode::qualcomm_stage(device.product.as_deref(), before)
                .ok_or_else(|| {
                    Error::UnknownEmergencyName(device.product.clone().unwrap_or_default())
                })?;
            let mut link = bus.open(device)?;
            link.set_timeout(DEFAULT_TRANSFER_TIMEOUT)?;
            let serial = QualcommSerial::new(link);
            Ok(ready(match stage {
                QualcommStage::Download => Phone::QualcommDownload(serial),
                QualcommStage::Flash => Phone::QualcommFlash(serial),
            }))
        }
    }
}

/// Asks a UEFI application which of the three it is.
fn recognise_uefi<L: Transport>(link: L) -> Result<Recognised<L>, Error> {
    let mut probe = NokiaUefi::new(link)?;
    probe.set_transfer_timeout(FAST_PROBE_TIMEOUT)?;
    let (kind, responsive) = match probe.flash_app_type() {
        Ok(kind) => (kind, true),
        // A phone that does not answer is taken for the flash application,
        // as the original does. It may be stalled.
        Err(lumia_flashapp::Error::BadConnection(_)) => (FlashAppType::FlashApp, false),
        // So is a phone whose answer cannot be read.
        Err(_) => (FlashAppType::FlashApp, true),
    };
    let link = probe.into_inner();
    match kind {
        FlashAppType::BootManager => Ok(Recognised {
            phone: Phone::BootManager(BootManager::new(link)?),
            responsive,
        }),
        FlashAppType::FlashApp => {
            let mut app = FlashApp::new(link)?;
            let responsive = responsive && keep_awake(&mut app)?;
            Ok(Recognised {
                phone: Phone::Flash(app),
                responsive,
            })
        }
        FlashAppType::PhoneInfoApp => {
            let mut app = PhoneInfoApp::new(link)?;
            let responsive = responsive && keep_awake(&mut app)?;
            Ok(Recognised {
                phone: Phone::PhoneInfo(app),
                responsive,
            })
        }
        FlashAppType::Other(value) => Err(Error::UnknownApplication(value)),
    }
}

/// Builds the protocol of the UEFI application that took over on a
/// connection that is open, after a command that ended in
/// [`ModeChange::SameConnection`](lumia_flashapp::ModeChange::SameConnection).
///
/// This is what the original does when a UEFI application reports that
/// another one took its place: the boot manager is only given its type; the
/// flash and the phone info application are also told not to restart the
/// phone by themselves, with the short time limit. Anything else is taken
/// for the flash application.
pub fn take_over<L: Transport>(link: L, app: FlashAppType) -> Result<Recognised<L>, Error> {
    match app {
        FlashAppType::BootManager => Ok(Recognised {
            phone: Phone::BootManager(BootManager::new(link)?),
            responsive: true,
        }),
        FlashAppType::PhoneInfoApp => {
            let mut app = PhoneInfoApp::new(link)?;
            let responsive = keep_awake(&mut app)?;
            Ok(Recognised {
                phone: Phone::PhoneInfo(app),
                responsive,
            })
        }
        FlashAppType::FlashApp | FlashAppType::Other(_) => {
            let mut app = FlashApp::new(link)?;
            let responsive = keep_awake(&mut app)?;
            Ok(Recognised {
                phone: Phone::Flash(app),
                responsive,
            })
        }
    }
}

/// Tells a UEFI application not to restart the phone by itself, with the
/// short time limit, and puts the normal limit back. Returns whether the
/// phone answered.
fn keep_awake<L: Transport>(app: &mut NokiaUefi<L>) -> Result<bool, Error> {
    app.set_transfer_timeout(FAST_PROBE_TIMEOUT)?;
    let answered = app.disable_reboot_timeout().is_ok();
    app.set_transfer_timeout(lumia_flashapp::DEFAULT_TRANSFER_TIMEOUT)?;
    Ok(answered)
}
