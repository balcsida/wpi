//! What the Manual mode screen offers: the modes a phone can be sent to from
//! the mode it is in, with the words of the original.

use serde::{Deserialize, Serialize};
use wpi_core::Mode;

/// Something that takes the phone off the bus without a mode to arrive in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerAction {
    /// Restart Windows.
    Restart,
    /// Switch the phone off.
    Off,
}

/// Where a choice on the Manual mode screen takes the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// Another mode.
    Mode(#[serde(with = "ModeName")] Mode),
    /// A restart, or off.
    Power(PowerAction),
}

/// How a [`Mode`] is written in the data for a front end. `wpi-core` has no
/// serde in it, so the names are given here.
#[derive(Serialize, Deserialize)]
#[serde(remote = "Mode", rename_all = "snake_case")]
enum ModeName {
    Normal,
    Label,
    BootManager,
    Flash,
    PhoneInfo,
    Ufp,
    SimpleIo,
    QualcommDownload,
    QualcommFlash,
    MassStorage,
}

/// One choice on the Manual mode screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Where it takes the phone.
    pub target: Target,
    /// The text of the link, for example `Switch to Flash-mode`.
    pub title: &'static str,
    /// What the original writes under the link.
    pub description: String,
}

/// Everything the Manual mode screen shows for a phone in one mode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModeScreen {
    /// The choices, in the order of the original.
    pub choices: Vec<Choice>,
    /// Shown in place of choices when the mode has none.
    pub no_choices: Option<&'static str>,
    /// The warnings under the choices.
    pub warnings: Vec<(&'static str, &'static str)>,
}

const TO_NORMAL: &str = "This will switch back to Windows Phone OS.";
const TO_FLASH: &str = "This is the interface that can be used to flash a new ROM image. It can \
                        also be used to retrieve additional info and security status.";
const TO_LABEL: &str = "This interface is meant for querying and provisioning the phone. This is \
                        normally used for configuring the phone during manufacturing.";
const TO_PHONE_INFO: &str = "This will switch to Phone Info Mode.";
const TO_BOOT_MANAGER: &str = "This will switch to Boot Manager Mode.";
const TO_MASS_STORAGE: &str =
    "This mode allows you to access the complete file-system of the phone.";
const VIA_FLASH: &str = "To enter this mode the phone will first be booted to Flash mode. After \
                         that this tool will immediately attempt to boot the phone to Mass \
                         Storage mode. So you may see your phone reboot multiple times.";
const IF_ALLOWED: &str = "This switch will only succeed if the boot loader of the phone allows Mass \
                          Storage mode. If it does not, the phone will start Windows.";
const PROHIBITED: &str = "Your security flags indicate that this mode is prohibited on this phone.";
const PERMITTED: &str = "Your security flags indicate the this mode can be accessed. But this \
                         switch will only succeed if you took all measures to unlock Mass Storage \
                         mode.";
const SHUTDOWN: &str = "This will shutdown your phone. After selecting this option, you'll need \
                        to unplug your phone from your computer.";

const MASS_STORAGE_WARNINGS: [(&str, &str); 3] = [
    (
        "Warning 1:",
        "Once you've entered Mass Storage mode, be very careful with altering files. You can \
         easily brick your phone, when you make invalid changes to the file-system of the phone.",
    ),
    (
        "Warning 2:",
        "Before switching to Mass Storage Mode, verify that you do not have any other Windows \
         Phone disks or partitions mounted. The partitions may have equal identifiers, which \
         will result in a conflict. The phone partitions will be mounted \"offline\" and if you \
         try to switch them \"online\" in the Disk Manager, it will corrupt the partitions on \
         the phone. Unmount any Windows Phone partitions before you continue.",
    ),
    (
        "Warning 3:",
        "Switching to Mass Storage mode should take about 10 seconds. Phones with Bootloader \
         Spec A should be unlocked using an Engineering SBL3 to enable Mass Storage mode. When \
         you unlocked the bootloader, but you did not use an Engineering SBL3, an attempt to \
         boot to Mass Storage mode may result in an unresponsive state. Installing drivers for \
         this interface may also cause to hang the PC. So when this switch is taking too long, \
         you should reboot both the PC and the phone.",
    ),
];

const IN_MASS_STORAGE_WARNINGS: [(&str, &str); 4] = [
    (
        "Warning 1:",
        "Be very careful with altering files. You can easily brick your phone, when you make \
         invalid changes to the file-system of the phone.",
    ),
    (
        "Warning 2:",
        "If you try to access a partition and it cannot be accessed, then DO NOT FORMAT IT! Also \
         when you are asked to format it, DON'T DO THAT!",
    ),
    (
        "Warning 3:",
        "While in Mass Storage Mode the phone-battery will not charge. When battery is low, the \
         phone will automatically reboot to Normal Mode.",
    ),
    (
        "Warning 4:",
        "Never format or delete the boot-partitions! Take special care with the DPP partition. \
         Do not format or delete this partition, because there is no known method to recover the \
         phone after that (except with special equipment to access eMMC directly).",
    ),
];

fn to(mode: Mode, title: &'static str, description: &str) -> Choice {
    Choice {
        target: Target::Mode(mode),
        title,
        description: description.to_owned(),
    }
}

fn normal() -> Choice {
    to(Mode::Normal, "Switch to Normal-mode", TO_NORMAL)
}

fn flash() -> Choice {
    to(Mode::Flash, "Switch to Flash-mode", TO_FLASH)
}

fn label() -> Choice {
    to(Mode::Label, "Switch to Label-mode", TO_LABEL)
}

fn phone_info() -> Choice {
    to(Mode::PhoneInfo, "Switch to Phone-Info-mode", TO_PHONE_INFO)
}

fn boot_manager() -> Choice {
    to(
        Mode::BootManager,
        "Switch to Boot-Manager-mode",
        TO_BOOT_MANAGER,
    )
}

fn mass_storage(more: Option<&str>) -> Choice {
    let description = match more {
        Some(more) => format!("{TO_MASS_STORAGE} {more}"),
        None => TO_MASS_STORAGE.to_owned(),
    };
    Choice {
        target: Target::Mode(Mode::MassStorage),
        title: "Switch to Mass-Storage-mode",
        description,
    }
}

fn shutdown() -> Choice {
    Choice {
        target: Target::Power(PowerAction::Off),
        title: "Shutdown the phone",
        description: SHUTDOWN.to_owned(),
    }
}

/// What the security flags of the phone say about mass storage mode, when
/// they were read.
fn by_security(bootloader_security: Option<bool>) -> Option<&'static str> {
    bootloader_security.map(|enabled| if enabled { PROHIBITED } else { PERMITTED })
}

/// The choices for a phone in `mode`.
///
/// `bootloader_security` is what the info of the phone says about its boot
/// loader security, when the mode tells it (see
/// [`InfoPage::bootloader_security`](super::info::InfoPage::bootloader_security)).
pub fn screen(mode: Mode, bootloader_security: Option<bool>) -> ModeScreen {
    let with_warnings = |choices| ModeScreen {
        choices,
        no_choices: None,
        warnings: MASS_STORAGE_WARNINGS.to_vec(),
    };
    match mode {
        Mode::Normal => with_warnings(vec![
            flash(),
            label(),
            Choice {
                target: Target::Power(PowerAction::Restart),
                title: "Restart",
                description: "Restarts the phone to the normal Windows Phone OS.".to_owned(),
            },
            Choice {
                target: Target::Power(PowerAction::Off),
                title: "Power off",
                description: "Switches the phone off.".to_owned(),
            },
            mass_storage(Some(VIA_FLASH)),
        ]),
        Mode::Flash => with_warnings(vec![
            normal(),
            phone_info(),
            boot_manager(),
            label(),
            shutdown(),
            mass_storage(by_security(bootloader_security)),
        ]),
        Mode::BootManager => with_warnings(vec![
            normal(),
            label(),
            mass_storage(by_security(bootloader_security)),
            shutdown(),
        ]),
        Mode::Label => with_warnings(vec![normal(), flash(), mass_storage(Some(VIA_FLASH))]),
        // The original also offers a shutdown here, but has no code behind
        // that link, so it is left out.
        Mode::PhoneInfo => with_warnings(vec![
            normal(),
            flash(),
            boot_manager(),
            label(),
            mass_storage(by_security(bootloader_security)),
        ]),
        Mode::SimpleIo => with_warnings(vec![normal(), mass_storage(None)]),
        Mode::Ufp => with_warnings(vec![normal(), shutdown(), mass_storage(Some(IF_ALLOWED))]),
        // Out of mass storage mode through the diagnostic channel of the
        // phone, as the original does when the phone supports it, or with
        // the patch of this tool.
        Mode::MassStorage => ModeScreen {
            choices: vec![normal(), label(), flash(), shutdown()],
            no_choices: None,
            warnings: IN_MASS_STORAGE_WARNINGS.to_vec(),
        },
        Mode::QualcommDownload | Mode::QualcommFlash => ModeScreen {
            no_choices: Some(
                "A phone in the emergency mode of its Qualcomm chipset cannot be switched to \
                 another mode from here. Press and hold the power-button until the phone \
                 vibrates to restart it.",
            ),
            ..ModeScreen::default()
        },
    }
}

/// The name of a target for messages, for example `Flash` in
/// `Failed to switch to Flash mode`.
pub fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "Normal",
        Mode::Label => "Label",
        Mode::BootManager => "Boot Manager",
        Mode::Flash => "Flash",
        Mode::PhoneInfo => "Phone Info",
        Mode::Ufp => "Unified Flashing Platform",
        Mode::SimpleIo => "SimpleIO",
        Mode::QualcommDownload => "Qualcomm Emergency Download",
        Mode::QualcommFlash => "Qualcomm Emergency Flash",
        Mode::MassStorage => "Mass Storage",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(mode: Mode) -> Vec<Target> {
        screen(mode, None)
            .choices
            .iter()
            .map(|choice| choice.target)
            .collect()
    }

    #[test]
    fn every_mode_offers_what_the_original_offers() {
        use Mode::*;
        let off = Target::Power(PowerAction::Off);
        assert_eq!(
            targets(Normal),
            [
                Target::Mode(Flash),
                Target::Mode(Label),
                Target::Power(PowerAction::Restart),
                off,
                Target::Mode(MassStorage),
            ]
        );
        assert_eq!(
            targets(Flash),
            [
                Target::Mode(Normal),
                Target::Mode(PhoneInfo),
                Target::Mode(BootManager),
                Target::Mode(Label),
                off,
                Target::Mode(MassStorage),
            ]
        );
        assert_eq!(
            targets(BootManager),
            [
                Target::Mode(Normal),
                Target::Mode(Label),
                Target::Mode(MassStorage),
                off
            ]
        );
        assert_eq!(
            targets(Label),
            [
                Target::Mode(Normal),
                Target::Mode(Flash),
                Target::Mode(MassStorage)
            ]
        );
        assert_eq!(
            targets(Ufp),
            [Target::Mode(Normal), off, Target::Mode(MassStorage)]
        );
        assert_eq!(
            targets(SimpleIo),
            [Target::Mode(Normal), Target::Mode(MassStorage)]
        );
        assert_eq!(
            targets(MassStorage),
            [
                Target::Mode(Normal),
                Target::Mode(Label),
                Target::Mode(Flash),
                off
            ]
        );
        assert_eq!(screen(MassStorage, None).warnings.len(), 4);
    }

    #[test]
    fn no_mode_offers_itself() {
        for mode in [
            Mode::Normal,
            Mode::Label,
            Mode::BootManager,
            Mode::Flash,
            Mode::PhoneInfo,
            Mode::Ufp,
            Mode::SimpleIo,
            Mode::MassStorage,
        ] {
            assert!(!targets(mode).contains(&Target::Mode(mode)), "{mode}");
        }
    }

    #[test]
    fn the_security_flags_decide_what_is_said_about_mass_storage_in_flash_mode() {
        let said = |security| {
            screen(Mode::Flash, security)
                .choices
                .into_iter()
                .find(|choice| choice.target == Target::Mode(Mode::MassStorage))
                .unwrap()
                .description
        };
        assert!(said(Some(true)).contains("prohibited"));
        assert!(said(Some(false)).contains("can be accessed"));
        assert_eq!(said(None), TO_MASS_STORAGE);
    }

    #[test]
    fn only_a_phone_that_goes_through_flash_mode_is_said_to() {
        let said = |mode| {
            screen(mode, None)
                .choices
                .into_iter()
                .find(|choice| choice.target == Target::Mode(Mode::MassStorage))
                .unwrap()
                .description
        };
        assert!(said(Mode::Normal).ends_with(VIA_FLASH));
        assert!(said(Mode::Label).ends_with(VIA_FLASH));
        assert_eq!(said(Mode::SimpleIo), TO_MASS_STORAGE);
        assert!(said(Mode::Ufp).ends_with(IF_ALLOWED));
    }
}
