//! The patch definitions that ship with Windows Phone Internals, and the
//! names under which the flows use them.

use wpi_patch::PatchEngine;

use crate::Result;

/// The text of `PatchDefinitions.xml` as it ships with the original, with one
/// addition: see [`SECURE_BOOT_HACK_V2_EFIESP`].
///
/// The original reads `Assets\PatchDefintions.xml` (sic) next to its
/// executable when that file exists, and falls back to this text. A caller
/// that wants the same builds its engine from that file with
/// [`PatchEngine::from_xml`].
pub const PATCH_DEFINITIONS_XML: &str = include_str!("../../../assets/PatchDefinitions.xml");

/// The boot loader patch on EFIESP for phones with Bootloader Spec B, and
/// the one the image commands apply: `mobilestartup.efi`.
///
/// For the versions whose machine code was read (see `tests/eject.rs`) it
/// also makes a phone in mass storage mode restart when its disk is ejected
/// or a USB request asks for it. The original does not have that and does not
/// know the patched file. The file as the original patches it is the obsolete
/// entry of the version, so that it is still found, restored, and brought up
/// to date.
pub const SECURE_BOOT_HACK_V2_EFIESP: &str = "SecureBootHack-V2-EFIESP";

/// The boot loader patch on EFIESP for phones with Bootloader Spec A:
/// `mobilestartup.efi`.
pub const SECURE_BOOT_HACK_V1_1_EFIESP: &str = "SecureBootHack-V1.1-EFIESP";

/// The first boot loader patch on EFIESP: `bootarm.efi` and
/// `mobilestartup.efi`. Enabling root access on an old phone applies it.
pub const SECURE_BOOT_HACK_V1_EFIESP: &str = "SecureBootHack-V1-EFIESP";

/// The patch of `winload.efi` and `ci.dll` on MainOS.
pub const SECURE_BOOT_HACK_MAIN_OS: &str = "SecureBootHack-MainOS";

/// The patch of ten system files on MainOS that gives root access.
pub const ROOT_ACCESS_MAIN_OS: &str = "RootAccess-MainOS";

/// The EFIESP definitions in the order in which the relock restores them.
pub const EFIESP_DEFINITIONS: [&str; 3] = [
    SECURE_BOOT_HACK_V2_EFIESP,
    SECURE_BOOT_HACK_V1_1_EFIESP,
    SECURE_BOOT_HACK_V1_EFIESP,
];

/// The MainOS definitions in the order in which the relock restores them.
pub const MAIN_OS_DEFINITIONS: [&str; 2] = [SECURE_BOOT_HACK_MAIN_OS, ROOT_ACCESS_MAIN_OS];

/// The path of the boot application that the boot loader patches change.
pub const MOBILE_STARTUP_PATH: &str = r"Windows\System32\Boot\mobilestartup.efi";

/// The path of the BCD store on EFIESP.
pub const BCD_PATH: &str = r"efi\Microsoft\Boot\BCD";

/// Returns a patch engine with the definitions that ship with the original.
pub fn default_engine() -> Result<PatchEngine> {
    Ok(PatchEngine::from_xml(PATCH_DEFINITIONS_XML)?)
}

/// The EFIESP definition that the unlock applies: V2 for Bootloader Spec B,
/// V1.1 otherwise.
pub fn unlock_definition(spec_b: bool) -> &'static str {
    if spec_b {
        SECURE_BOOT_HACK_V2_EFIESP
    } else {
        SECURE_BOOT_HACK_V1_1_EFIESP
    }
}

/// Returns whether a version of `definition` is written for the operating
/// system version `os_version`, as `LumiaUnlockUEFI` checks before it picks
/// the FFU image whose `mobilestartup.efi` it patches.
///
/// The original compares the description of each version with
/// `FFU.GetOSVersion()` exactly; `os_version` has to be in that form, like
/// `10.0.10586.318`.
pub fn supports_os_version(
    engine: &PatchEngine,
    definition: &str,
    os_version: &str,
) -> Result<bool> {
    Ok(engine
        .definition(definition)?
        .target_versions
        .iter()
        .any(|version| version.description == os_version))
}
