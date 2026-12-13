//! Which mode a phone is in, judged from its USB identity alone.
//!
//! A Lumia shows up as a different USB device in every mode. The table here
//! is the one the original tool applies to the device paths that Windows
//! reports; nothing in this module talks to a device.

/// USB vendor ID of Nokia.
pub const VENDOR_NOKIA: u16 = 0x0421;
/// USB vendor ID of Microsoft.
pub const VENDOR_MICROSOFT: u16 = 0x045E;
/// USB vendor ID of Qualcomm.
pub const VENDOR_QUALCOMM: u16 = 0x05C6;

/// The mode of a phone as far as its USB identity tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhoneMode {
    /// Windows Phone is running. The phone answers JSON-RPC requests.
    Normal,
    /// Label mode, a factory mode. Same protocol as [`PhoneMode::Normal`].
    Label,
    /// One of the UEFI applications is running: the boot manager, the flash
    /// application or the phone info application. Which one has to be asked
    /// from the phone.
    Uefi,
    /// The Unified Flashing Platform application of newer devices.
    Ufp,
    /// The Simple IO protocol of the Windows Phone boot loader.
    SimpleIo,
    /// Qualcomm emergency download mode: the boot ROM, or a flash programmer
    /// that was sent to it. See [`QualcommStage`].
    QualcommEmergency,
    /// The storage of the phone is offered as a USB disk.
    MassStorage,
}

impl PhoneMode {
    /// A short name for people.
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal mode",
            Self::Label => "label mode",
            Self::Uefi => "boot manager or flash mode",
            Self::Ufp => "Unified Flashing Platform mode",
            Self::SimpleIo => "Simple IO mode",
            Self::QualcommEmergency => "Qualcomm emergency mode",
            Self::MassStorage => "mass storage mode",
        }
    }
}

/// Which interface of the USB device carries the protocol of a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceChoice {
    /// The device has one function. Its first interface is used.
    Whole,
    /// A fixed interface of a composite device.
    Number(u8),
    /// The "care connectivity" interface of a running phone. Its number
    /// differs between models: the numbers that are known for the model are
    /// tried first, then every vendor-specific interface that has a bulk pipe
    /// in each direction.
    Care {
        /// Interface numbers to try first.
        preferred: &'static [u8],
    },
}

/// Which pipes of the interface are used when it has more than one per
/// direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeChoice {
    /// The first bulk pipe of each direction.
    First,
    /// The last bulk pipe of each direction.
    Last,
}

/// How to reach the protocol of a mode on a USB device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeProfile {
    /// The mode.
    pub mode: PhoneMode,
    /// The interface that carries the protocol.
    pub interface: InterfaceChoice,
    /// The pipes that carry the protocol.
    pub pipes: PipeChoice,
}

impl ModeProfile {
    const fn new(mode: PhoneMode, interface: InterfaceChoice, pipes: PipeChoice) -> Self {
        Self {
            mode,
            interface,
            pipes,
        }
    }
}

/// Looks up the mode that a vendor and product ID stand for.
///
/// Returns `None` for a device that is not a phone in a mode this tool knows.
pub fn profile(vendor_id: u16, product_id: u16) -> Option<ModeProfile> {
    use InterfaceChoice::{Care, Number, Whole};
    use PhoneMode::{Label, MassStorage, Normal, QualcommEmergency, SimpleIo, Uefi, Ufp};
    use PipeChoice::{First, Last};

    match (vendor_id, product_id) {
        // Like the original, the product ID decides for both vendors.
        (VENDOR_NOKIA | VENDOR_MICROSOFT, product) => match product {
            0x0658 => Some(ModeProfile::new(Ufp, Whole, Last)),
            0x062A => Some(ModeProfile::new(SimpleIo, Whole, Last)),
            // 0x0713 is Bootloader Spec B, 0x0A01 the Lumia 650 and 950.
            0x0660 | 0x0713 | 0x0A01 => Some(ModeProfile::new(Label, Number(4), First)),
            0x0661 => Some(ModeProfile::new(Normal, Care { preferred: &[2] }, First)),
            // The Lumia 930.
            0x06FC => Some(ModeProfile::new(Normal, Care { preferred: &[] }, First)),
            // The Lumia 950 and 950 XL.
            0x0A00 => Some(ModeProfile::new(Normal, Care { preferred: &[3] }, First)),
            // 0x0714 is the Lumia 930, 0x0A02 the Lumia 950, 0x05EE early RX-100 hardware.
            0x066E | 0x0714 | 0x0A02 | 0x05EE => Some(ModeProfile::new(Uefi, Whole, First)),
            0x9006 if vendor_id == VENDOR_MICROSOFT => {
                Some(ModeProfile::new(MassStorage, Whole, First))
            }
            _ => None,
        },
        (VENDOR_QUALCOMM, 0x9008) => Some(ModeProfile::new(QualcommEmergency, Whole, First)),
        (VENDOR_QUALCOMM, 0x9006) => Some(ModeProfile::new(MassStorage, Whole, First)),
        _ => None,
    }
}

/// What is listening in Qualcomm emergency mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QualcommStage {
    /// The boot ROM or primary boot loader, waiting for a flash programmer.
    Download,
    /// A flash programmer that was sent before.
    Flash,
}

/// Tells the stage of a device in Qualcomm emergency mode from the name it
/// reports (its USB product string) and from the stage it was in before it
/// reconnected, if it was seen before.
///
/// Returns `None` when the name is not one of the known ones.
pub fn qualcomm_stage(
    reported_name: Option<&str>,
    previous: Option<QualcommStage>,
) -> Option<QualcommStage> {
    match reported_name.unwrap_or_default() {
        "QHSUSB_DLOAD" | "QHSUSB__BULK" => Some(QualcommStage::Download),
        "QHSUSB_ARMPRG" => Some(QualcommStage::Flash),
        // No name: a device that reconnects after it was given a programmer
        // is running that programmer.
        "" if previous == Some(QualcommStage::Download) => Some(QualcommStage::Flash),
        "" => Some(QualcommStage::Download),
        _ => None,
    }
}

/// Says in words what an interface is for, when its class is a well-known
/// one. Used to describe devices that are not in a mode of this tool.
pub fn interface_purpose(class: u8, subclass: u8, protocol: u8) -> Option<&'static str> {
    match (class, subclass, protocol) {
        (0xFF, 0x42, 0x01) => Some("Android debug bridge (adb)"),
        (0xFF, 0x42, 0x03) => Some("Android fastboot"),
        (0x08, _, _) => Some("mass storage"),
        (0x06, 0x01, 0x01) => Some("media transfer (MTP/PTP)"),
        (0x02, _, _) | (0x0A, _, _) => Some("serial or modem"),
        (0x03, _, _) => Some("human interface device"),
        (0xE0, 0x01, 0x03) => Some("network (RNDIS)"),
        (0xFF, 0xFF, 0xFF) | (0xFF, 0xFF, 0x00) | (0xFF, 0x00, 0x00) => Some("vendor specific"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(vendor: u16, product: u16) -> Option<PhoneMode> {
        profile(vendor, product).map(|profile| profile.mode)
    }

    #[test]
    fn the_modes_of_the_original_are_recognised() {
        assert_eq!(mode(0x045E, 0x0658), Some(PhoneMode::Ufp));
        assert_eq!(mode(0x045E, 0x062A), Some(PhoneMode::SimpleIo));
        for product in [0x0660, 0x0713] {
            assert_eq!(mode(0x0421, product), Some(PhoneMode::Label));
        }
        assert_eq!(mode(0x045E, 0x0A01), Some(PhoneMode::Label));
        for product in [0x0661, 0x06FC] {
            assert_eq!(mode(0x0421, product), Some(PhoneMode::Normal));
        }
        assert_eq!(mode(0x045E, 0x0A00), Some(PhoneMode::Normal));
        for product in [0x066E, 0x0714, 0x05EE] {
            assert_eq!(mode(0x0421, product), Some(PhoneMode::Uefi));
        }
        assert_eq!(mode(0x045E, 0x0A02), Some(PhoneMode::Uefi));
        assert_eq!(mode(0x05C6, 0x9008), Some(PhoneMode::QualcommEmergency));
        assert_eq!(mode(0x05C6, 0x9006), Some(PhoneMode::MassStorage));
        assert_eq!(mode(0x045E, 0x9006), Some(PhoneMode::MassStorage));
    }

    #[test]
    fn other_devices_are_not_phones() {
        // A Lumia 930 that runs something else than Windows Phone.
        assert_eq!(mode(0x05C6, 0x6769), None);
        // Another Qualcomm composition and a Microsoft mouse.
        assert_eq!(mode(0x05C6, 0xF006), None);
        assert_eq!(mode(0x045E, 0x0040), None);
        assert_eq!(mode(0x1234, 0x066E), None);
        // Only Qualcomm has the emergency mode ID.
        assert_eq!(mode(0x0421, 0x9008), None);
    }

    #[test]
    fn interfaces_and_pipes_follow_the_original() {
        assert_eq!(
            profile(0x0421, 0x0660).unwrap().interface,
            InterfaceChoice::Number(4)
        );
        assert_eq!(
            profile(0x0421, 0x0661).unwrap().interface,
            InterfaceChoice::Care { preferred: &[2] }
        );
        assert_eq!(
            profile(0x045E, 0x0A00).unwrap().interface,
            InterfaceChoice::Care { preferred: &[3] }
        );
        assert_eq!(profile(0x0421, 0x066E).unwrap().pipes, PipeChoice::First);
        assert_eq!(profile(0x045E, 0x0658).unwrap().pipes, PipeChoice::Last);
        assert_eq!(profile(0x045E, 0x062A).unwrap().pipes, PipeChoice::Last);
    }

    #[test]
    fn qualcomm_stage_follows_the_reported_name() {
        use QualcommStage::{Download, Flash};
        assert_eq!(qualcomm_stage(Some("QHSUSB_DLOAD"), None), Some(Download));
        assert_eq!(
            qualcomm_stage(Some("QHSUSB__BULK"), Some(Flash)),
            Some(Download)
        );
        assert_eq!(qualcomm_stage(Some("QHSUSB_ARMPRG"), None), Some(Flash));
        assert_eq!(qualcomm_stage(None, None), Some(Download));
        assert_eq!(qualcomm_stage(Some(""), Some(Flash)), Some(Download));
        assert_eq!(qualcomm_stage(None, Some(Download)), Some(Flash));
        assert_eq!(qualcomm_stage(Some("Something else"), None), None);
    }

    #[test]
    fn well_known_interfaces_are_named() {
        assert_eq!(
            interface_purpose(0xFF, 0x42, 0x01),
            Some("Android debug bridge (adb)")
        );
        assert_eq!(interface_purpose(0x08, 0x06, 0x50), Some("mass storage"));
        assert_eq!(interface_purpose(0x0B, 0, 0), None);
    }
}
