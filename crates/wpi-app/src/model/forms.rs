//! What the pages Unlock bootloader, Restore bootloader, Enable and Disable
//! Root Access, Backup, the custom flashes of the Flash page, Download and
//! the Test Mode package of Manual mode hold, and the commands they give.
//!
//! Each command goes through [`AppState::command`]; the operations that
//! change the phone or files first ask through a [`Confirmation`].

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use wpi_backup::{FileTargets, Job};
use wpi_core::{Mode, route_exists};

use super::download::LumiadbCommand;
use super::event::Severity;
use super::modes::mode_name;
use super::operation::Request;
use super::platform::{PartitionPlan, RepoChange, RepositoryList};
use super::state::{AppState, CONNECT_FIRST};
use super::unlock::{FfuCheck, ImagePlan, RelockPlan, UnlockFacts, UnlockPlan};

/// A question before an operation that changes the phone or files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    /// The headline, such as `Unlock the bootloader?`.
    pub title: String,
    /// What is going to happen, one change per line.
    pub lines: Vec<String>,
    /// The text of the button that goes on.
    pub button: String,
    /// What goes to the background thread when the user goes on.
    pub request: Request,
}

/// One of the partitions that the pages take files for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// EFIESP.
    Efiesp,
    /// MainOS.
    MainOs,
    /// Data.
    Data,
}

impl Part {
    /// The name of the partition.
    pub fn name(self) -> &'static str {
        match self {
            Part::Efiesp => "EFIESP",
            Part::MainOs => "MainOS",
            Part::Data => "Data",
        }
    }
}

/// Three files, one per partition, each of which may be left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartFiles {
    /// The file for EFIESP.
    pub efiesp: Option<PathBuf>,
    /// The file for MainOS.
    pub main_os: Option<PathBuf>,
    /// The file for Data.
    pub data: Option<PathBuf>,
}

impl PartFiles {
    /// The file for a partition.
    pub fn get(&self, part: Part) -> Option<&PathBuf> {
        match part {
            Part::Efiesp => self.efiesp.as_ref(),
            Part::MainOs => self.main_os.as_ref(),
            Part::Data => self.data.as_ref(),
        }
    }

    fn set(&mut self, part: Part, path: Option<PathBuf>) {
        match part {
            Part::Efiesp => self.efiesp = path,
            Part::MainOs => self.main_os = path,
            Part::Data => self.data = path,
        }
    }

    /// The partitions with their files.
    pub fn chosen(&self) -> Vec<(Part, &Path)> {
        [Part::Efiesp, Part::MainOs, Part::Data]
            .into_iter()
            .filter_map(|part| self.get(part).map(|path| (part, path.as_path())))
            .collect()
    }
}

/// What the pages Unlock bootloader and Restore bootloader hold. They share
/// it, as the original view model does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnlockForm {
    /// What was found out about the phone.
    pub facts: Option<UnlockFacts>,
    /// The FFU image for the phone that the user chose, in place of the one
    /// of the repository.
    pub profile: Option<PathBuf>,
    /// What was found in that image.
    pub profile_check: Option<FfuCheck>,
    /// The donor FFU that the user chose.
    pub donor: Option<PathBuf>,
    /// What was found in that image.
    pub donor_check: Option<FfuCheck>,
    /// Spec B: the emergency programmer that the user chose.
    pub programmer: Option<PathBuf>,
    /// Spec A: the folder with the emergency flash loaders.
    pub loaders: Option<PathBuf>,
    /// Spec A: an image with an engineering SBL3.
    pub sbl3: Option<PathBuf>,
    /// The folder where the system mounts the volumes of the phone in mass
    /// storage mode. Shared with the Root Access pages.
    pub mounted: Option<PathBuf>,
    /// The bootloader unlock on ROM images.
    pub images: ImageForm,
}

/// ROM images to change: dumped images of EFIESP and MainOS, or the folders
/// where they are mounted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageForm {
    /// The image of EFIESP or its folder.
    pub efiesp: Option<PathBuf>,
    /// The image of MainOS or its folder.
    pub main_os: Option<PathBuf>,
    /// An FFU image to take `mobilestartup.efi` from.
    pub donor: Option<PathBuf>,
}

/// What the Backup page holds besides the partition table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackupFiles {
    /// The archive for a backup of the whole operating system.
    pub archive: Option<PathBuf>,
    /// The files for single partitions.
    pub parts: PartFiles,
    /// The archive for the provisioning partitions.
    pub provisioning: Option<PathBuf>,
}

/// What the custom flashes of the Flash page hold.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CustomFlashForm {
    /// The custom ROM archive.
    pub rom: Option<PathBuf>,
    /// The images for single partitions.
    pub parts: PartFiles,
}

/// What the repository part of the Download page holds. The firmware
/// downloads are in [`LumiadbForm`](super::LumiadbForm).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DownloadForm {
    /// The repository, once it was listed.
    pub list: Option<RepositoryList>,
}

/// The kinds of backup of the Backup page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    /// The operating system into one archive.
    Archive,
    /// EFIESP, MainOS and Data into files of their own.
    Files,
    /// The provisioning partitions into one archive.
    Provisioning,
}

/// Which page an [`ImageForm`] is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageCard {
    /// Unlock bootloader: the bootloader patch only.
    Unlock,
    /// Enable Root Access: the bootloader patch and Root Access.
    Root,
}

/// Which file of an [`ImageForm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFile {
    /// EFIESP.
    Efiesp,
    /// MainOS.
    MainOs,
    /// The donor FFU.
    Donor,
}

/// What the user did on one of the pages of this module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageCommand {
    /// Unlock and Restore: switch the phone to flash mode and read it.
    ReadPhone,
    /// The FFU image for the phone.
    ChooseProfile(PathBuf),
    /// The donor FFU.
    ChooseDonor(PathBuf),
    /// The emergency programmer.
    ChooseProgrammer(PathBuf),
    /// The folder with the emergency flash loaders.
    ChooseLoaders(PathBuf),
    /// The image with an engineering SBL3, or none.
    ChooseSbl3(Option<PathBuf>),
    /// The folder where the volumes of the phone are mounted, or none.
    ChooseMounted(Option<PathBuf>),
    /// Unlock the bootloader.
    StartUnlock,
    /// Restore the bootloader.
    StartRestore,
    /// Enable Root Access on the phone.
    EnableRoot,
    /// Disable Root Access on the phone.
    DisableRoot,
    /// A file of the ROM images.
    ChooseImage(ImageCard, ImageFile, Option<PathBuf>),
    /// Change the ROM images.
    StartImages(ImageCard),
    /// The archive of a backup.
    ChooseBackupArchive(PathBuf),
    /// The file for the backup of a partition, or none.
    ChooseBackupPart(Part, Option<PathBuf>),
    /// The archive of a backup of the provisioning partitions.
    ChooseProvisioningArchive(PathBuf),
    /// Back up.
    StartBackup(BackupKind),
    /// The custom ROM archive.
    ChooseRom(PathBuf),
    /// The image to flash to a partition, or none.
    ChooseFlashPart(Part, Option<PathBuf>),
    /// Flash the custom ROM.
    StartRom,
    /// Flash the partition images.
    StartPartitions,
    /// List the repository again.
    ListRepository,
    /// Add to the repository or remove from it.
    ChangeRepository(RepoChange),
    /// The firmware downloads of the Download page.
    Lumiadb(LumiadbCommand),
    /// The Test Mode package for label mode, or none.
    ChooseTestModePackage(Option<PathBuf>),
    /// Unlock and Restore: download the needed part of the stock FFU image
    /// of the phone and its emergency files from LumiaDB, by the product
    /// type and code that the phone told.
    DownloadStockFfu,
    /// Unlock: find a donor FFU on LumiaDB for the phone that was read, and
    /// download the needed part of it.
    FindDonor,
}

/// What a page says about whether its operation can start.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Readiness {
    /// What is missing.
    pub blockers: Vec<String>,
    /// What the user should know.
    pub notes: Vec<String>,
}

impl Readiness {
    /// Whether the operation can start.
    pub fn ready(&self) -> bool {
        self.blockers.is_empty()
    }
}

/// What the original says when no profile FFU is found.
pub const PROFILE_MISSING: &str = "No profile FFU has been found in the repository for your \
     device. Select the FFU-image of your phone, or add one to the repository on the Download \
     page.";

/// What the original says when the donor FFU is missing.
pub const DONOR_MISSING: &str = "The OS version of the selected FFU is not supported. Select a donor-FFU with a supported OS version.";

/// What a front end that can get administrator rights says in place of
/// [`wpi_storage::access_hint`].
pub const ELEVATE_HINT: &str = "choose \"Use administrator rights...\", which restarts the part \
                                of this program that talks to the phone with administrator rights";

/// What to do when this program may not open disks, as part of a sentence:
/// [`ELEVATE_HINT`] when the front end can get administrator rights, the
/// hint for this operating system otherwise.
pub fn rights_hint(can_elevate: bool) -> &'static str {
    if can_elevate {
        ELEVATE_HINT
    } else {
        wpi_storage::access_hint()
    }
}

/// A text of the program with the hint for this operating system worded
/// for a front end that can get administrator rights.
pub(crate) fn with_rights_hint(text: String, can_elevate: bool) -> String {
    if can_elevate && text.contains(wpi_storage::access_hint()) {
        text.replace(wpi_storage::access_hint(), ELEVATE_HINT)
    } else {
        text
    }
}

/// The line that the backup pages show: they only read the disk of the
/// phone, so a refusal changes nothing.
pub fn raw_disk_note(can_elevate: bool) -> String {
    format!(
        "The disk of the phone is opened directly in Mass Storage mode. That needs the right to \
         open disks: {}. When it is refused, the error says so and nothing is changed.",
        rights_hint(can_elevate)
    )
}

/// The line that the pages show whose operations change the phone and open
/// its disk on the way. The right is checked before the first change, but
/// the disk itself only shows up after the phone has been changed and
/// restarted.
pub fn raw_disk_write_note(can_elevate: bool) -> String {
    format!(
        "The disk of the phone is opened directly in Mass Storage mode. That needs the right to \
         open disks: {}. Without it the operation does not start. When the disk does not show up \
         later, you are asked to try again.",
        rights_hint(can_elevate)
    )
}

/// What the unlock confirmation says about the point after which the phone
/// is not simply as it was.
pub const NO_EASY_RETURN: &str = "After the first step the boot configuration of the phone is \
     changed. If a later step fails, the phone may not start Windows until the bootloader is \
     restored or its stock FFU image is flashed in flash mode.";

/// The line about where the volumes of the phone are reached.
fn volumes_line(mounted: &Option<PathBuf>, can_elevate: bool) -> String {
    match mounted {
        Some(root) => format!(
            "The volumes of the phone are reached where the system mounted them: {}",
            root.display()
        ),
        None => raw_disk_write_note(can_elevate),
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

impl AppState {
    /// What to tell about a phone that cannot go to `mode` from the mode it
    /// is in, but can start Windows: SimpleIO mode and the flashing platform
    /// (UFP), where the boot loader only takes an image. `None` when there is
    /// a way, and for a phone in emergency mode, which some operations take
    /// where it is.
    pub fn no_way_to(&self, mode: Mode) -> Option<String> {
        let current = self.mode()?;
        (!route_exists(current, mode) && route_exists(current, Mode::Normal)).then(|| {
            format!(
                "The phone is in {} mode and cannot be switched to {} mode from there. Start \
                 Windows on it first: switch it to Normal mode.",
                mode_name(current),
                mode_name(mode)
            )
        })
    }

    /// The line that the original shows about the phone above the button
    /// of an operation: `action` is what happens once the phone is in
    /// `mode`, such as "a backup will be made".
    pub fn phone_line(&self, mode: Mode, action: &str, ready: &str) -> String {
        match self.mode() {
            None => CONNECT_FIRST.to_owned(),
            Some(current) if current == mode => format!(
                "The phone is in {} mode. You can continue to {ready}.",
                mode_name(mode)
            ),
            Some(_) => self.no_way_to(mode).unwrap_or_else(|| {
                format!(
                    "When you continue, the phone will be switched to {} mode and then {action}.",
                    mode_name(mode)
                )
            }),
        }
    }

    /// The FFU image for the phone: the one the user chose, else the one of
    /// the repository.
    pub fn profile_ffu(&self) -> Option<&PathBuf> {
        self.unlock.profile.as_ref().or_else(|| {
            self.unlock
                .facts
                .as_ref()
                .and_then(|facts| facts.profile_ffu.as_ref())
        })
    }

    /// The donor FFU: the one the user chose, else the one of the
    /// repository.
    pub fn donor_ffu(&self) -> Option<&PathBuf> {
        self.unlock.donor.as_ref().or_else(|| {
            self.unlock
                .facts
                .as_ref()
                .and_then(|facts| facts.donor_ffu.as_ref())
        })
    }

    /// The emergency programmer: the one the user chose, else the one of
    /// the repository.
    pub fn programmer(&self) -> Option<&PathBuf> {
        self.unlock.programmer.as_ref().or_else(|| {
            self.unlock
                .facts
                .as_ref()
                .and_then(|facts| facts.programmer.as_ref())
        })
    }

    /// Spec A: the folder with the emergency flash loaders: the one the
    /// user chose, else the one the firmware download filled.
    pub fn loaders(&self) -> Option<&PathBuf> {
        self.unlock.loaders.as_ref().or_else(|| {
            self.unlock
                .facts
                .as_ref()
                .and_then(|facts| facts.loaders.as_ref())
        })
    }

    /// Whether the unlock supports the OS of the profile FFU: `None` while
    /// that is not known.
    pub fn profile_supported(&self) -> Option<bool> {
        match &self.unlock.profile {
            Some(path) => self
                .unlock
                .profile_check
                .as_ref()
                .filter(|check| &check.path == path)
                .map(|check| check.supported.as_ref().is_ok_and(|supported| *supported)),
            None => self
                .unlock
                .facts
                .as_ref()
                .and_then(|facts| facts.profile_supported),
        }
    }

    /// Whether a donor FFU is needed.
    pub fn needs_donor(&self) -> bool {
        self.profile_ffu().is_some() && self.profile_supported() == Some(false)
    }

    /// What the unlock (`restore` false) or the restore of the bootloader
    /// still needs.
    pub fn unlock_readiness(&self, restore: bool) -> Readiness {
        let mut readiness = Readiness::default();
        if self.mode().is_none() {
            readiness.blockers.push(CONNECT_FIRST.to_owned());
        }
        readiness.blockers.extend(self.no_way_to(Mode::Flash));
        let Some(facts) = &self.unlock.facts else {
            readiness
                .blockers
                .push("Read the phone first: it is switched to Flash mode for that.".to_owned());
            return readiness;
        };
        match (self.profile_ffu(), &self.unlock.profile) {
            (None, _) => readiness.blockers.push(PROFILE_MISSING.to_owned()),
            (Some(_), Some(chosen)) => match self
                .unlock
                .profile_check
                .as_ref()
                .filter(|check| &check.path == chosen)
            {
                None => readiness
                    .blockers
                    .push("The FFU-image is being read.".to_owned()),
                Some(check) => match &check.fits {
                    Ok(true) => {}
                    Ok(false) => readiness.blockers.push(format!(
                        "This FFU-image is not for this phone (platform {}).",
                        facts.platform_id.as_deref().unwrap_or("unknown")
                    )),
                    Err(error) => readiness
                        .blockers
                        .push(format!("This FFU-image cannot be used: {error}")),
                },
            },
            (Some(_), None) => {}
        }
        if !restore && self.needs_donor() {
            match (self.donor_ffu(), &self.unlock.donor) {
                (None, _) => readiness.blockers.push(DONOR_MISSING.to_owned()),
                (Some(_), Some(chosen)) => {
                    let check = self
                        .unlock
                        .donor_check
                        .as_ref()
                        .filter(|check| &check.path == chosen);
                    match check.map(|check| &check.supported) {
                        None => readiness
                            .blockers
                            .push("The donor-FFU is being read.".to_owned()),
                        Some(Ok(true)) => {}
                        Some(Ok(false)) => readiness.blockers.push(DONOR_MISSING.to_owned()),
                        Some(Err(error)) => readiness
                            .blockers
                            .push(format!("The donor-FFU cannot be used: {error}")),
                    }
                }
                (Some(_), None) => {}
            }
        }
        if facts.spec_b {
            if !restore && self.programmer().is_none() {
                readiness.notes.push(
                    "No emergency programmer for this phone: the phone may pause for up to 30 \
                     seconds between reboots, and you may have to restart it by hand."
                        .to_owned(),
                );
            }
        } else if self.loaders().is_none() && !facts.boot_loader_unlocked {
            readiness
                .blockers
                .push("Select the folder with Lumia Emergency Flash Loaders.".to_owned());
        }
        readiness
            .notes
            .push(volumes_line(&self.unlock.mounted, self.can_elevate));
        readiness
    }

    /// What the ROM images of a card still need.
    pub fn image_readiness(&self, card: ImageCard) -> Readiness {
        let form = self.image_form(card);
        let mut readiness = Readiness::default();
        match &form.efiesp {
            None => readiness.blockers.push(
                "Select the EFIESP partition: its image, or the folder where it is mounted."
                    .to_owned(),
            ),
            Some(efiesp) => {
                if let Some(main_os) = &form.main_os
                    && efiesp.is_dir() != main_os.is_dir()
                {
                    readiness.blockers.push(
                        "Select two images or two mounted folders, not one of each.".to_owned(),
                    );
                }
            }
        }
        if card == ImageCard::Root && form.main_os.is_none() {
            readiness
                .blockers
                .push("Root Access needs the MainOS partition as well.".to_owned());
        }
        readiness
    }

    /// The ROM images of a card.
    pub fn image_form(&self, card: ImageCard) -> &ImageForm {
        match card {
            ImageCard::Unlock => &self.unlock.images,
            ImageCard::Root => &self.root_images,
        }
    }

    fn image_form_mut(&mut self, card: ImageCard) -> &mut ImageForm {
        match card {
            ImageCard::Unlock => &mut self.unlock.images,
            ImageCard::Root => &mut self.root_images,
        }
    }

    /// What a backup still needs.
    pub fn backup_readiness(&self, kind: BackupKind) -> Readiness {
        let mut readiness = Readiness::default();
        let missing = match kind {
            BackupKind::Archive => self.backup_files.archive.is_none(),
            BackupKind::Files => self.backup_files.parts.chosen().is_empty(),
            BackupKind::Provisioning => self.backup_files.provisioning.is_none(),
        };
        if missing {
            readiness
                .blockers
                .push("Select the target-file for backup.".to_owned());
        }
        if self.mode().is_none() {
            readiness.blockers.push(CONNECT_FIRST.to_owned());
        }
        readiness
    }

    /// What a custom flash still needs: the ROM (`rom` true) or partition
    /// images.
    pub fn custom_flash_readiness(&self, rom: bool) -> Readiness {
        let mut readiness = Readiness::default();
        let missing = if rom {
            self.custom_flash.rom.is_none()
        } else {
            self.custom_flash.parts.chosen().is_empty()
        };
        if missing {
            readiness
                .blockers
                .push("Select the source-file to flash to the phone.".to_owned());
        }
        if self.mode().is_none() {
            readiness.blockers.push(CONNECT_FIRST.to_owned());
        }
        readiness.blockers.extend(self.no_way_to(Mode::Flash));
        readiness
    }

    fn ask(&mut self, title: &str, button: &str, lines: Vec<String>, request: Request) {
        if self.can_start() {
            self.confirmation = Some(Confirmation {
                title: title.to_owned(),
                lines,
                button: button.to_owned(),
                request,
            });
        }
    }

    /// Takes in a command of one of the pages of this module.
    pub(crate) fn page_command(&mut self, command: PageCommand) -> Option<Request> {
        match command {
            PageCommand::ReadPhone => {
                (self.can_start() && self.mode().is_some() && self.no_way_to(Mode::Flash).is_none())
                    .then_some(Request::ReadUnlockFacts)
            }
            PageCommand::ChooseProfile(path) => {
                self.unlock.profile = Some(path.clone());
                self.unlock.profile_check = None;
                self.check_request(path)
            }
            PageCommand::ChooseDonor(path) => {
                self.unlock.donor = Some(path.clone());
                self.unlock.donor_check = None;
                self.check_request(path)
            }
            PageCommand::ChooseProgrammer(path) => {
                self.unlock.programmer = Some(path);
                None
            }
            PageCommand::ChooseLoaders(path) => {
                self.unlock.loaders = Some(path);
                None
            }
            PageCommand::ChooseSbl3(path) => {
                self.unlock.sbl3 = path;
                None
            }
            PageCommand::ChooseMounted(path) => {
                self.unlock.mounted = path;
                None
            }
            PageCommand::StartUnlock => {
                self.ask_unlock();
                None
            }
            PageCommand::StartRestore => {
                self.ask_restore();
                None
            }
            PageCommand::EnableRoot | PageCommand::DisableRoot => {
                let enable = command == PageCommand::EnableRoot;
                // Without a phone there is nothing to ask about.
                self.mode()?;
                let mut lines =
                    vec!["The phone goes to Mass Storage mode and stays there.".to_owned()];
                if enable {
                    lines.push(
                        "SecureBootHack-V1-EFIESP on EFIESP, unless the phone has the boot \
                         manager of Bootloader Spec B or the unlock of version 1.1."
                            .to_owned(),
                    );
                    lines.push("RootAccess-MainOS and SecureBootHack-MainOS on MainOS.".to_owned());
                } else {
                    lines.push("The files that Root Access patched are put back.".to_owned());
                }
                lines.push(volumes_line(&self.unlock.mounted, self.can_elevate));
                let request = Request::RootAccess {
                    enable,
                    mounted: self.unlock.mounted.clone(),
                };
                if enable {
                    self.ask("Enable Root Access?", "Unlock phone", lines, request);
                } else {
                    self.ask(
                        "Disable Root Access?",
                        "Disable Root Access",
                        lines,
                        request,
                    );
                }
                None
            }
            PageCommand::ChooseImage(card, file, path) => {
                let form = self.image_form_mut(card);
                match file {
                    ImageFile::Efiesp => form.efiesp = path,
                    ImageFile::MainOs => form.main_os = path,
                    ImageFile::Donor => form.donor = path,
                }
                None
            }
            PageCommand::StartImages(card) => {
                self.ask_images(card);
                None
            }
            PageCommand::ChooseBackupArchive(path) => {
                self.backup_files.archive = Some(path);
                None
            }
            PageCommand::ChooseBackupPart(part, path) => {
                self.backup_files.parts.set(part, path);
                None
            }
            PageCommand::ChooseProvisioningArchive(path) => {
                self.backup_files.provisioning = Some(path);
                None
            }
            PageCommand::StartBackup(kind) => {
                self.ask_backup(kind);
                None
            }
            PageCommand::ChooseRom(path) => {
                self.custom_flash.rom = Some(path);
                None
            }
            PageCommand::ChooseFlashPart(part, path) => {
                self.custom_flash.parts.set(part, path);
                None
            }
            PageCommand::StartRom => {
                let path = self.custom_flash.rom.clone()?;
                if self.custom_flash_readiness(true).ready() {
                    self.ask(
                        "Flash the Custom ROM?",
                        "Flash custom ROM",
                        vec![
                            "The phone goes to Flash mode.".to_owned(),
                            format!(
                                "The partitions of {} are written to the phone.",
                                shown(&path)
                            ),
                            "All apps, data and settings are removed from the phone.".to_owned(),
                            "This takes a lot of time, especially on phones with Bootloader \
                             Spec B. Keep the phone connected and charged."
                                .to_owned(),
                        ],
                        Request::FlashCustomRom(path),
                    );
                }
                None
            }
            PageCommand::StartPartitions => {
                if self.custom_flash_readiness(false).ready() {
                    let parts = &self.custom_flash.parts;
                    let mut lines = vec!["The phone goes to Flash mode.".to_owned()];
                    for (part, path) in parts.chosen() {
                        lines.push(format!(
                            "{} is overwritten with {}.",
                            part.name(),
                            shown(path)
                        ));
                    }
                    lines
                        .push("All apps, data and settings are removed from the phone.".to_owned());
                    let plan = PartitionPlan {
                        efiesp: parts.efiesp.clone(),
                        main_os: parts.main_os.clone(),
                        data: parts.data.clone(),
                    };
                    self.ask(
                        "Flash the partitions?",
                        "Flash partitions",
                        lines,
                        Request::FlashPartitions(plan),
                    );
                }
                None
            }
            PageCommand::ListRepository => Some(Request::ListRepository),
            PageCommand::ChangeRepository(change) => {
                // The original files a Test Mode package under the firmware
                // of the phone that is connected.
                let change = match change {
                    RepoChange::AddSecWim {
                        path,
                        firmware: None,
                    } => RepoChange::AddSecWim {
                        path,
                        firmware: self.info.as_ref().and_then(|page| page.firmware.clone()),
                    },
                    other => other,
                };
                self.can_start()
                    .then_some(Request::ChangeRepository(change))
            }
            PageCommand::Lumiadb(command) => self.lumiadb_command(command),
            PageCommand::ChooseTestModePackage(path) => {
                self.test_mode_package = path;
                None
            }
            PageCommand::DownloadStockFfu => {
                self.lumiadb_command(LumiadbCommand::DownloadForUnlock)
            }
            PageCommand::FindDonor => {
                let spec_b = self.unlock.facts.as_ref()?.spec_b;
                self.lumiadb_command(LumiadbCommand::FindDonor(spec_b))
            }
        }
    }

    fn check_request(&self, path: PathBuf) -> Option<Request> {
        let facts = self.unlock.facts.as_ref()?;
        Some(Request::CheckUnlockFfu {
            path,
            platform_id: facts.platform_id.clone(),
            spec_b: facts.spec_b,
        })
    }

    fn ask_unlock(&mut self) {
        if let Some(question) = self.unlock_question()
            && self.can_start()
        {
            self.confirmation = Some(question);
        }
    }

    fn ask_restore(&mut self) {
        if let Some(question) = self.restore_question()
            && self.can_start()
        {
            self.confirmation = Some(question);
        }
    }

    /// What the Unlock button asks, with the request that the answer "go
    /// on" sends; `None` while the unlock is not ready.
    pub fn unlock_question(&self) -> Option<Confirmation> {
        if !self.unlock_readiness(false).ready() {
            return None;
        }
        let (Some(facts), Some(profile)) = (self.unlock.facts.clone(), self.profile_ffu().cloned())
        else {
            return None;
        };
        let donor = self
            .needs_donor()
            .then(|| self.donor_ffu().cloned())
            .flatten();
        let source = donor.as_ref().unwrap_or(&profile);
        let mut lines = Vec::new();
        if facts.spec_b {
            lines.push(
                "Secure Boot is turned off through a new NV partition (UEFI_BS_NV); the old one is \
                 kept as BACKUP_BS_NV."
                    .to_owned(),
            );
            lines.push(format!(
                "EFIESP is unlocked, from the one of {}.",
                shown(source)
            ));
            lines
                .push("MainOS is patched in Mass Storage mode (SecureBootHack-MainOS).".to_owned());
            lines.push("The partition table gets IS_UNLOCKED.".to_owned());
            if facts.unlock_stopped {
                lines.push(
                    "An earlier unlock of this phone stopped half way: this run finishes it."
                        .to_owned(),
                );
            } else if facts.already_unlocked {
                lines.push("The phone was unlocked before: the unlock is done again.".to_owned());
            }
            lines.push("You may be asked to restart the phone by hand.".to_owned());
            if self.lumiadb.share {
                lines.push(crate::content::SHARE_FLASH_RESULTS_NOTICE.to_owned());
            }
        } else {
            lines.push(format!(
                "The boot loaders of {} are patched and flashed (SecureBoot Unlock V1).",
                shown(&profile)
            ));
            if let Some(sbl3) = &self.unlock.sbl3 {
                lines.push(format!(
                    "The engineering SBL3 of {} is flashed.",
                    shown(sbl3)
                ));
            }
            lines.push(format!(
                "EFIESP is unlocked, from the one of {}.",
                shown(source)
            ));
            if facts.already_unlocked {
                lines.push("The phone was unlocked before: the unlock is done again.".to_owned());
            }
        }
        lines.push(volumes_line(&self.unlock.mounted, self.can_elevate));
        lines.push(
            "The phone restarts several times; keep it connected until this ends.".to_owned(),
        );
        lines.push(NO_EASY_RETURN.to_owned());
        let chosen_complete = |check: &Option<FfuCheck>| check.as_ref().is_some_and(|c| c.complete);
        if !facts.recovery_ffu
            && !chosen_complete(&self.unlock.profile_check)
            && !chosen_complete(&self.unlock.donor_check)
        {
            lines.push(format!(
                "Warning: {} {}",
                wpi_unlock::recovery_warning().problem,
                crate::content::RECOVERY_FFU_REMEDY
            ));
        }
        let plan = UnlockPlan {
            spec_b: facts.spec_b,
            profile_ffu: profile,
            donor_ffu: donor,
            programmer: self.programmer().cloned(),
            loaders: self.loaders().cloned(),
            sbl3: self.unlock.sbl3.clone(),
            re_unlock: facts.already_unlocked,
            mounted: self.unlock.mounted.clone(),
        };
        Some(Confirmation {
            title: "Unlock the bootloader?".to_owned(),
            lines,
            button: "Unlock".to_owned(),
            request: Request::UnlockBootloader(plan),
        })
    }

    /// What the Continue button of the restore asks, with its request;
    /// `None` while the restore is not ready.
    pub fn restore_question(&self) -> Option<Confirmation> {
        if !self.unlock_readiness(true).ready() {
            return None;
        }
        let (Some(facts), Some(profile)) = (self.unlock.facts.clone(), self.profile_ffu().cloned())
        else {
            return None;
        };
        let mut lines = vec![
            "The patched files of EFIESP and MainOS are put back in Mass Storage mode.".to_owned(),
        ];
        if facts.spec_b {
            lines.push(format!(
                "The partition table loses IS_UNLOCKED; the original NV variables and the start of \
                 EFIESP go back, from {}.",
                shown(&profile)
            ));
            lines.push("You will be asked to restart the phone by hand once.".to_owned());
        } else {
            lines.push(format!(
                "The original boot loaders of {} are flashed back.",
                shown(&profile)
            ));
        }
        lines.push(volumes_line(&self.unlock.mounted, self.can_elevate));
        lines.push(
            "The phone restarts several times; keep it connected until this ends.".to_owned(),
        );
        let plan = RelockPlan {
            spec_b: facts.spec_b,
            profile_ffu: profile,
            loaders: self.loaders().cloned(),
            mounted: self.unlock.mounted.clone(),
        };
        Some(Confirmation {
            title: "Restore the bootloader?".to_owned(),
            lines,
            button: "Continue".to_owned(),
            request: Request::RestoreBootloader(plan),
        })
    }

    fn ask_images(&mut self, card: ImageCard) {
        if !self.image_readiness(card).ready() {
            return;
        }
        let form = self.image_form(card).clone();
        let Some(efiesp) = form.efiesp else {
            return;
        };
        let mut lines = vec![match card {
            ImageCard::Unlock => format!(
                "EFIESP ({}) gets the bootloader patch and nointegritychecks in its BCD.",
                shown(&efiesp)
            ),
            ImageCard::Root => {
                format!("EFIESP ({}) gets SecureBootHack-V1-EFIESP.", shown(&efiesp))
            }
        }];
        if let Some(donor) = &form.donor {
            lines.push(format!(
                "Its mobilestartup.efi is replaced by the one of {} first.",
                shown(donor)
            ));
        }
        if let Some(main_os) = &form.main_os {
            lines.push(match card {
                ImageCard::Unlock => {
                    format!("MainOS ({}) gets SecureBootHack-MainOS.", shown(main_os))
                }
                ImageCard::Root => format!(
                    "MainOS ({}) gets SecureBootHack-MainOS and RootAccess-MainOS.",
                    shown(main_os)
                ),
            });
        }
        lines
            .push("The files are changed in place. Keep a copy if you want to go back.".to_owned());
        let plan = ImagePlan {
            root_access: card == ImageCard::Root,
            efiesp,
            main_os: form.main_os,
            donor_ffu: form.donor,
        };
        self.ask(
            "Change the ROM images?",
            "Unlock images",
            lines,
            Request::RootAccessOnImages(plan),
        );
    }

    fn ask_backup(&mut self, kind: BackupKind) {
        if !self.backup_readiness(kind).ready() {
            return;
        }
        let files = &self.backup_files;
        let (job, what) = match kind {
            BackupKind::Archive => {
                let Some(path) = files.archive.clone() else {
                    return;
                };
                let line = format!(
                    "The partitions of the operating system and the partition list are read into {}.",
                    shown(&path)
                );
                (Job::Archive(path), vec![line])
            }
            BackupKind::Files => {
                let lines = files
                    .parts
                    .chosen()
                    .into_iter()
                    .map(|(part, path)| format!("{} is read into {}.", part.name(), shown(path)))
                    .collect();
                (
                    Job::Files(FileTargets {
                        efiesp: files.parts.efiesp.clone(),
                        main_os: files.parts.main_os.clone(),
                        data: files.parts.data.clone(),
                    }),
                    lines,
                )
            }
            BackupKind::Provisioning => {
                let Some(path) = files.provisioning.clone() else {
                    return;
                };
                let line = format!(
                    "The provisioning partitions are read into {}.",
                    shown(&path)
                );
                (Job::ProvisioningArchive(path), vec![line])
            }
        };
        let mut lines = vec![
            "The phone goes to Mass Storage mode and stays there. The battery does not charge \
             meanwhile."
                .to_owned(),
        ];
        lines.extend(what);
        lines.push(raw_disk_note(self.can_elevate));
        lines.push("Nothing on the phone is changed. The backup can be cancelled.".to_owned());
        self.ask(
            "Back up the phone?",
            "Backup phone",
            lines,
            Request::Backup(job),
        );
    }

    /// Takes in what a check of an FFU image for an unlock found.
    pub(crate) fn take_ffu_check(&mut self, check: FfuCheck) {
        if let Err(error) = &check.fits
            && check.path.exists()
        {
            self.note(
                Severity::Warning,
                format!("{}: {error}", check.path.display()),
            );
        }
        if self.unlock.profile.as_ref() == Some(&check.path) {
            self.unlock.profile_check = Some(check.clone());
        }
        if self.unlock.donor.as_ref() == Some(&check.path) {
            self.unlock.donor_check = Some(check);
        }
    }
}

/// How a file is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    /// An existing file.
    Open,
    /// A file to write, with the name it is offered under.
    Save(&'static str),
    /// A folder.
    Folder,
}

/// A file dialog: what it asks for and which files it lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    /// Open, save or folder.
    pub kind: DialogKind,
    /// The title of the dialog.
    pub title: &'static str,
    /// The name and the extensions of the files that it lists; all files
    /// can be chosen as well.
    pub filter: Option<(&'static str, &'static [&'static str])>,
}

/// A file or folder that a page asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChoice {
    /// The FFU image for the phone.
    Profile,
    /// The donor FFU.
    Donor,
    /// The emergency programmer.
    Programmer,
    /// The folder with the emergency flash loaders.
    Loaders,
    /// The image with an engineering SBL3.
    Sbl3,
    /// The folder where the volumes of the phone are mounted.
    Mounted,
    /// A file of ROM images: the image file, or (`true`) the folder where
    /// it is mounted.
    Image(ImageCard, ImageFile, bool),
    /// The archive of a backup.
    BackupArchive,
    /// The file for the backup of a partition.
    BackupPart(Part),
    /// The archive of a backup of the provisioning partitions.
    ProvisioningArchive,
    /// The custom ROM archive.
    Rom,
    /// The image to flash to a partition.
    FlashPart(Part),
    /// An FFU image to add to the repository.
    RepositoryFfu,
    /// A Test Mode package to add to the repository.
    RepositorySecWim,
    /// A folder to import emergency files from.
    RepositoryEmergency,
    /// The folder for the firmware downloads.
    DownloadFolder,
    /// The Test Mode package for label mode.
    TestModePackage,
}

const FFU: Option<(&str, &[&str])> = Some(("FFU image", &["ffu"]));
const ZIP: Option<(&str, &[&str])> = Some(("ZIP archive", &["zip"]));
const IMAGE: Option<(&str, &[&str])> = Some(("Partition image", &["img", "bin"]));
const SECWIM: Option<(&str, &[&str])> = Some(("Secure WIM images", &["secwim"]));

impl FileChoice {
    /// The dialog that asks for the file.
    pub fn dialog(self) -> Dialog {
        use DialogKind::{Folder, Open, Save};
        let (kind, title, filter) = match self {
            FileChoice::Profile => (Open, "Select your FFU-image", FFU),
            FileChoice::Donor => (Open, "Select an FFU-image with supported OS-version", FFU),
            FileChoice::Programmer => (
                Open,
                "Select the EDE-file for your phone",
                Some(("Emergency programmer", &["ede", "hex", "mbn", "bin"][..])),
            ),
            FileChoice::Loaders => (
                Folder,
                "Select the folder with Lumia Emergency Flash Loaders",
                None,
            ),
            FileChoice::Sbl3 => (
                Open,
                "Select an FFU-image or raw image with an Engineering SBL3 partition",
                None,
            ),
            FileChoice::Mounted => (
                Folder,
                "Select the folder where the volumes of the phone are mounted",
                None,
            ),
            FileChoice::Image(_, ImageFile::Donor, _) => {
                (Open, "Select an FFU-image with supported OS-version", FFU)
            }
            FileChoice::Image(_, ImageFile::Efiesp, true) => (
                Folder,
                "Select the drive where the EFIESP partition is mounted",
                None,
            ),
            FileChoice::Image(_, ImageFile::MainOs, true) => (
                Folder,
                "Select the drive where the MainOS partition is mounted",
                None,
            ),
            FileChoice::Image(_, ImageFile::Efiesp, false) => {
                (Open, "Select the image of the EFIESP partition", IMAGE)
            }
            FileChoice::Image(_, ImageFile::MainOs, false) => {
                (Open, "Select the image of the MainOS partition", IMAGE)
            }
            FileChoice::BackupArchive => {
                (Save("Backup.zip"), "Select the target-file for backup", ZIP)
            }
            FileChoice::BackupPart(part) => (
                Save(match part {
                    Part::Efiesp => "EFIESP.bin",
                    Part::MainOs => "MainOS.bin",
                    Part::Data => "Data.bin",
                }),
                match part {
                    Part::Efiesp => "Select the target-file for backup of the EFIESP partition",
                    Part::MainOs => "Select the target-file for backup of the MainOS partition",
                    Part::Data => "Select the target-file for backup of the Data partition",
                },
                None,
            ),
            FileChoice::ProvisioningArchive => (
                Save("Provisioning.zip"),
                "Select the target-file for backup",
                ZIP,
            ),
            FileChoice::Rom => (Open, "Select the source-file to flash to the phone", ZIP),
            FileChoice::FlashPart(part) => (
                Open,
                match part {
                    Part::Efiesp => "Select the source-file to flash to the EFIESP partition",
                    Part::MainOs => "Select the source-file to flash to the MainOS partition",
                    Part::Data => "Select the source-file to flash to the Data partition",
                },
                None,
            ),
            FileChoice::RepositoryFfu => (Open, "Add existing FFU-file", FFU),
            FileChoice::RepositorySecWim => (Open, "Add existing Secure WIM-file", SECWIM),
            FileChoice::RepositoryEmergency => (Folder, "Import emergency files from folder", None),
            FileChoice::DownloadFolder => (
                Folder,
                "Select the destination location for the downloaded files",
                None,
            ),
            FileChoice::TestModePackage => (
                Open,
                "Select the Test Mode package (Secure WIM) for this phone",
                SECWIM,
            ),
        };
        Dialog {
            kind,
            title,
            filter,
        }
    }

    /// The command that the chosen file gives.
    pub fn command(self, path: PathBuf) -> PageCommand {
        match self {
            FileChoice::Profile => PageCommand::ChooseProfile(path),
            FileChoice::Donor => PageCommand::ChooseDonor(path),
            FileChoice::Programmer => PageCommand::ChooseProgrammer(path),
            FileChoice::Loaders => PageCommand::ChooseLoaders(path),
            FileChoice::Sbl3 => PageCommand::ChooseSbl3(Some(path)),
            FileChoice::Mounted => PageCommand::ChooseMounted(Some(path)),
            FileChoice::Image(card, file, _) => PageCommand::ChooseImage(card, file, Some(path)),
            FileChoice::BackupArchive => PageCommand::ChooseBackupArchive(path),
            FileChoice::BackupPart(part) => PageCommand::ChooseBackupPart(part, Some(path)),
            FileChoice::ProvisioningArchive => PageCommand::ChooseProvisioningArchive(path),
            FileChoice::Rom => PageCommand::ChooseRom(path),
            FileChoice::FlashPart(part) => PageCommand::ChooseFlashPart(part, Some(path)),
            FileChoice::RepositoryFfu => PageCommand::ChangeRepository(RepoChange::AddFfu(path)),
            FileChoice::RepositorySecWim => PageCommand::ChangeRepository(RepoChange::AddSecWim {
                path,
                firmware: None,
            }),
            FileChoice::RepositoryEmergency => {
                PageCommand::ChangeRepository(RepoChange::ImportEmergency(path))
            }
            FileChoice::DownloadFolder => PageCommand::Lumiadb(LumiadbCommand::ChooseFolder(path)),
            FileChoice::TestModePackage => PageCommand::ChooseTestModePackage(Some(path)),
        }
    }
}
