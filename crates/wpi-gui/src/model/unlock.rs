//! The unlock and the restore of the boot loader, and Root Access: the
//! operations behind the pages Unlock bootloader, Restore bootloader,
//! Enable Root Access and Disable Root Access.
//!
//! What the original view models decide is in `wpi-unlock`: which flow fits
//! the phone ([`wpi_unlock::inspect`]), which files of the repository it
//! gets, and the flows themselves. These operations hand the choices of the
//! user over and report what the flows say.

use std::path::{Path, PathBuf};

use wpi_core::{Bus, Mode};
use wpi_imagepatch::{Donor, ImageCommand, VolumeAccess};
use wpi_unlock::{Generation, ProfileStore};

use super::env::Environment;
use super::event::{Event, Outcome, Severity};
use super::operation::{Context, Operation, flow_failure, flow_success};

/// What the unlock and the restore of the boot loader know of the phone, as
/// the "General info" of the original shows it, with the files that the
/// repository has for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockFacts {
    /// The mode the phone was looked at in: flash mode, or emergency mode.
    pub mode: Mode,
    /// Bootloader Spec B, with SecureBoot Unlock V2; else Spec A, with V1.
    pub spec_b: bool,
    /// The platform ID, which the profile FFU has to fit.
    pub platform_id: Option<String>,
    /// The hash of the root key, as hexadecimal digits.
    pub root_key_hash: Option<String>,
    /// The boot loader takes unsigned data.
    pub boot_loader_unlocked: bool,
    /// The unlock was done before, and runs as a re-unlock.
    pub already_unlocked: bool,
    /// The profile FFU of the repository for this phone.
    pub profile_ffu: Option<PathBuf>,
    /// Whether the unlock supports the OS of that profile FFU; when not, it
    /// needs a donor FFU.
    pub profile_supported: Option<bool>,
    /// A donor FFU of the repository, when one is needed.
    pub donor_ffu: Option<PathBuf>,
    /// The emergency programmer of the repository for this phone.
    pub programmer: Option<PathBuf>,
}

/// What an FFU image chosen for an unlock or a restore is good for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfuCheck {
    /// The image.
    pub path: PathBuf,
    /// Whether the image is for the phone, or why that is not known.
    pub fits: Result<bool, String>,
    /// Whether the unlock supports the OS version of the image.
    pub supported: Result<bool, String>,
}

/// Looks at an FFU image for an unlock or a restore. Reads the file only.
pub fn check_ffu(path: &Path, platform_id: Option<&str>, spec_b: bool) -> FfuCheck {
    let fits = match platform_id {
        Some(platform) => {
            wpi_unlock::ffu_fits_phone(path, platform).map_err(|error| error.to_string())
        }
        None => Err("the platform of the phone is not known".to_owned()),
    };
    FfuCheck {
        path: path.to_owned(),
        fits,
        supported: wpi_unlock::ffu_supported_for_unlock(path, spec_b)
            .map_err(|error| error.to_string()),
    }
}

/// What the unlock of the boot loader gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockPlan {
    /// Bootloader Spec B ([`wpi_unlock::unlock_uefi_and_boot`]); else Spec A
    /// ([`wpi_unlock::unlock_firmware_v1`]).
    pub spec_b: bool,
    /// The FFU image of the phone (the profile FFU).
    pub profile_ffu: PathBuf,
    /// An FFU image whose OS version the unlock supports, when the one of
    /// the profile FFU is not supported.
    pub donor_ffu: Option<PathBuf>,
    /// Spec B: the emergency programmer. `None`: the repository picks one.
    pub programmer: Option<PathBuf>,
    /// Spec A: the folder with the emergency flash loaders.
    pub loaders: Option<PathBuf>,
    /// Spec A: an image with an engineering SBL3.
    pub sbl3: Option<PathBuf>,
    /// Spec B: the phone was unlocked before.
    pub re_unlock: bool,
    /// The folder where the system mounts the volumes of the phone in mass
    /// storage mode; `None` reads them from the partitions of the disk.
    pub mounted: Option<PathBuf>,
}

/// What the restore of the boot loader gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelockPlan {
    /// Bootloader Spec B ([`wpi_unlock::relock_uefi_and_boot`]); else Spec A
    /// ([`wpi_unlock::relock_firmware_v1`]).
    pub spec_b: bool,
    /// The FFU image of the phone.
    pub profile_ffu: PathBuf,
    /// Spec A: the folder with the emergency flash loaders.
    pub loaders: Option<PathBuf>,
    /// As in [`UnlockPlan::mounted`].
    pub mounted: Option<PathBuf>,
}

/// What a change of ROM images gets: dumped images of EFIESP and MainOS, or
/// the folders where they are mounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePlan {
    /// Unlock the boot loader only, or enable Root Access as well.
    pub root_access: bool,
    /// The image of EFIESP, or the folder where it is mounted.
    pub efiesp: PathBuf,
    /// The image of MainOS, or the folder where it is mounted.
    pub main_os: Option<PathBuf>,
    /// An FFU image whose `mobilestartup.efi` replaces the one of EFIESP.
    pub donor_ffu: Option<PathBuf>,
}

fn volumes(mounted: &Option<PathBuf>) -> VolumeAccess {
    match mounted {
        Some(root) => VolumeAccess::Mounted(root.clone()),
        None => VolumeAccess::Partitions,
    }
}

/// Brings the phone to flash mode, where the unlock, the restore and the
/// look at the phone start, as the original view models do. A phone in
/// emergency mode is taken where it is; the flows of Spec A start there.
fn to_flash_mode<B: Bus>(
    hooks: &mut wpi_unlock::SwitchHooks<'_>,
    session: &mut wpi_core::Session<B>,
    phone: wpi_core::Phone<B::Link>,
) -> Result<wpi_core::Phone<B::Link>, wpi_unlock::Error> {
    match phone.mode() {
        Mode::QualcommDownload | Mode::QualcommFlash | Mode::Flash => Ok(phone),
        _ => {
            let mut options = hooks.options();
            Ok(wpi_core::switch_to(
                session,
                phone,
                Mode::Flash,
                &mut options,
            )?)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The files of the repository for the phone, as the view models look for
/// them.
fn repository_files(environment: &Environment, facts: &mut UnlockFacts, rkh: Option<&[u8]>) {
    let mut store = environment.settings.store();
    if let Some(platform) = &facts.platform_id {
        facts.profile_ffu = wpi_unlock::find_profile_ffu(&mut store, platform).ok();
    }
    if let Some(profile) = &facts.profile_ffu {
        facts.profile_supported = wpi_unlock::ffu_supported_for_unlock(profile, facts.spec_b).ok();
    }
    if facts.profile_supported != Some(true) {
        facts.donor_ffu = wpi_unlock::find_donor_ffu(&mut store, facts.spec_b).ok();
    }
    facts.programmer = store.programmer(rkh, None);
}

/// Brings the phone to flash mode and looks at it ([`wpi_unlock::inspect`]).
pub(crate) struct ReadFacts;

impl<B: Bus> Operation<B> for ReadFacts {
    fn title(&self) -> String {
        "Reading the phone...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let inspected = context.run_flow(None, |hooks, session, phone| {
            let phone = to_flash_mode(hooks, session, phone)?;
            wpi_unlock::inspect(hooks, session, phone).map(|(facts, _)| facts)
        });
        let found = match inspected {
            Ok(found) => found,
            Err(error) => return flow_failure("The phone could not be read", &error),
        };
        let mut facts = UnlockFacts {
            mode: found.mode,
            spec_b: found.generation == Generation::SpecB,
            platform_id: found.platform_id.clone(),
            root_key_hash: found.root_key_hash.as_deref().map(hex),
            boot_loader_unlocked: found.boot_loader_unlocked,
            already_unlocked: found.already_unlocked,
            profile_ffu: None,
            profile_supported: None,
            donor_ffu: None,
            programmer: None,
        };
        repository_files(
            context.environment(),
            &mut facts,
            found.root_key_hash.as_deref(),
        );
        (context.sink())(Event::UnlockFacts(Box::new(facts)));
        Outcome::success("The phone was read.").quietly()
    }
}

/// Unlocks the boot loader.
pub(crate) struct Unlock(pub(crate) UnlockPlan);

impl<B: Bus> Operation<B> for Unlock {
    fn title(&self) -> String {
        "Unlocking bootloader...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let plan = self.0;
        let disks = context.environment().disks.clone();
        let done = context.run_flow(None, |hooks, session, phone| {
            let phone = to_flash_mode(hooks, session, phone)?;
            if plan.spec_b {
                let args = wpi_unlock::UnlockUefi {
                    profile_ffu: &plan.profile_ffu,
                    programmer: plan.programmer.as_deref(),
                    donor_ffu: plan.donor_ffu.as_deref(),
                    re_unlock: plan.re_unlock,
                    volumes: volumes(&plan.mounted),
                };
                wpi_unlock::unlock_uefi_and_boot(hooks, session, phone, &disks, &args)
                    .map(|done| flow_success(&done))
            } else {
                let args = wpi_unlock::UnlockFirmware {
                    ffu: &plan.profile_ffu,
                    loaders: plan.loaders.as_deref(),
                    sbl3: plan.sbl3.as_deref(),
                    donor_ffu: plan.donor_ffu.as_deref(),
                    volumes: volumes(&plan.mounted),
                };
                wpi_unlock::unlock_firmware_v1(hooks, session, phone, &disks, &args)
                    .map(|done| flow_success(&done))
            }
        });
        done.unwrap_or_else(|error| flow_failure("Failed to unlock the bootloader", &error))
    }
}

/// Restores the boot loader.
pub(crate) struct Relock(pub(crate) RelockPlan);

impl<B: Bus> Operation<B> for Relock {
    fn title(&self) -> String {
        "Restoring bootloader...".to_owned()
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let plan = self.0;
        let disks = context.environment().disks.clone();
        let done = context.run_flow(None, |hooks, session, phone| {
            let phone = to_flash_mode(hooks, session, phone)?;
            if plan.spec_b {
                let args = wpi_unlock::RelockUefi {
                    profile_ffu: &plan.profile_ffu,
                    do_reset_first: true,
                    volumes: volumes(&plan.mounted),
                };
                wpi_unlock::relock_uefi_and_boot(hooks, session, phone, &disks, &args)
                    .map(|done| flow_success(&done))
            } else {
                let args = wpi_unlock::RelockFirmware {
                    ffu: &plan.profile_ffu,
                    loaders: plan.loaders.as_deref(),
                    volumes: volumes(&plan.mounted),
                };
                wpi_unlock::relock_firmware_v1(hooks, session, phone, &disks, &args)
                    .map(|done| flow_success(&done))
            }
        });
        done.unwrap_or_else(|error| flow_failure("Failed to restore the bootloader", &error))
    }
}

/// Enables or disables Root Access on the phone in mass storage mode.
pub(crate) struct RootAccess {
    pub(crate) enable: bool,
    pub(crate) mounted: Option<PathBuf>,
}

impl<B: Bus> Operation<B> for RootAccess {
    fn title(&self) -> String {
        if self.enable {
            "Enabling Root Access...".to_owned()
        } else {
            "Disabling Root Access...".to_owned()
        }
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let disks = context.environment().disks.clone();
        let access = volumes(&self.mounted);
        let enable = self.enable;
        let done = context.run_flow(None, |hooks, session, phone| {
            let done = if enable {
                wpi_unlock::enable_root_access(hooks, session, phone, &disks, &access)?
            } else {
                wpi_unlock::disable_root_access(hooks, session, phone, &disks, &access)?
            };
            Ok(flow_success(&done))
        });
        let headline = if enable {
            "Failed to enable Root Access"
        } else {
            "Failed to disable Root Access"
        };
        done.unwrap_or_else(|error| flow_failure(headline, &error))
    }
}

/// Changes ROM images: dumped image files or mounted folders.
pub(crate) struct RootOnImages(pub(crate) ImagePlan);

impl<B: Bus> Operation<B> for RootOnImages {
    fn title(&self) -> String {
        if self.0.root_access {
            "Enabling Root Access on the images...".to_owned()
        } else {
            "Unlocking the bootloader on the images...".to_owned()
        }
    }

    fn run(self: Box<Self>, context: &mut Context<'_, B>) -> Outcome {
        let plan = self.0;
        let command = if plan.root_access {
            ImageCommand::EnableRootAccess
        } else {
            ImageCommand::UnlockBootloader
        };
        context.step("Patching the images...");
        match patch_images(&plan, command) {
            Ok(report) => {
                for (definition, patched) in &report.main_os {
                    context.log(
                        Severity::Info,
                        format!("{definition}: {}", patched.description),
                    );
                }
                if report.changed() {
                    Outcome::success("The images were patched successfully!")
                } else {
                    Outcome::success("The images were patched already; nothing was changed.")
                }
            }
            Err(error) => image_failure(&error),
        }
    }
}

fn patch_images(
    plan: &ImagePlan,
    command: ImageCommand,
) -> Result<wpi_imagepatch::ImageReport, wpi_imagepatch::Error> {
    let engine = wpi_imagepatch::default_engine()?;
    let donor = plan.donor_ffu.as_deref().map(Donor::Ffu);
    if plan.efiesp.is_dir() {
        let mut efiesp = wpi_imagepatch::DirVolume::new(&plan.efiesp);
        let mut main_os = plan.main_os.as_deref().map(main_os_folder);
        wpi_imagepatch::run_image_command(
            &engine,
            command,
            &mut efiesp,
            main_os
                .as_mut()
                .map(|target| target.as_mut() as &mut dyn wpi_patch::PatchTarget),
            donor.as_ref(),
        )
    } else {
        wpi_imagepatch::run_image_command_on_files(
            &engine,
            command,
            &plan.efiesp,
            plan.main_os.as_deref(),
            donor.as_ref(),
        )
    }
}

/// The files of a mounted MainOS. On Windows they belong to TrustedInstaller,
/// so each one is taken over while it is written and given back afterwards,
/// as the original does.
fn main_os_folder(root: &Path) -> Box<dyn wpi_patch::PatchTarget> {
    #[cfg(windows)]
    {
        Box::new(wpi_imagepatch::OwnershipTarget::new(
            wpi_patch::DirTarget::new(root),
        ))
    }
    #[cfg(not(windows))]
    {
        Box::new(wpi_patch::DirTarget::new(root))
    }
}

fn image_failure(error: &wpi_imagepatch::Error) -> Outcome {
    match error {
        wpi_imagepatch::Error::Failed {
            message,
            sub_message,
        } => Outcome::failure(*message).with_detail(*sub_message),
        other => Outcome::failure("Failed to patch the images").with_detail(other.to_string()),
    }
}
