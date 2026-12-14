//! The checks before a flow writes anything to the phone.
//!
//! The unlock changes the boot configuration of the phone in its first
//! step and needs the disk of the phone in mass storage mode much later.
//! Whatever can be known before that first step is checked here, so that a
//! missing file or missing rights stop the flow while the phone is still as
//! it was, and not with the phone half unlocked in mass storage mode.
//!
//! The front ends call [`preflight`] before they ask the user to go on; the
//! flows check again right before their first write, with what only they
//! know (the partition table of the phone). The original has no such
//! checks.

use std::fmt;
use std::path::{Path, PathBuf};

use wpi_ffu::Ffu;
use wpi_storage::DiskOpener;

use crate::error::{Error, Result};
use crate::store::ProfileStore;

/// One thing that was found: what is wrong, and what the user can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// What is wrong, as a sentence.
    pub problem: String,
    /// What to do about it, as a sentence.
    pub remedy: String,
}

impl Finding {
    pub(crate) fn new(problem: impl Into<String>, remedy: impl Into<String>) -> Self {
        Finding {
            problem: problem.into(),
            remedy: remedy.into(),
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.problem, self.remedy)
    }
}

/// What [`preflight`] found: every problem, not only the first, and what
/// the user should know before going on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preflight {
    /// What stops the flow. While there are any it must not start.
    pub problems: Vec<Finding>,
    /// What the user should know, which does not stop it.
    pub warnings: Vec<Finding>,
}

impl Preflight {
    /// Whether nothing stops the flow.
    pub fn is_clear(&self) -> bool {
        self.problems.is_empty()
    }

    /// The problems as [`Error::Preflight`], or the warnings when there are
    /// none.
    pub fn into_result(self) -> Result<Vec<Finding>> {
        if self.problems.is_empty() {
            Ok(self.warnings)
        } else {
            Err(Error::Preflight(self.problems))
        }
    }
}

/// What a flow is going to use, for [`preflight`].
#[derive(Debug, Clone, Default)]
pub struct PreflightPlan<'a> {
    /// The platform ID of the phone, such as `Nokia.MSM8x26.P6018.P1`.
    pub platform_id: Option<&'a str>,
    /// The firmware version of the phone.
    pub phone_firmware: Option<&'a str>,
    /// The flow needs the disk of the phone in mass storage mode.
    pub mass_storage: bool,
    /// The switch to mass storage mode writes with the older method of the
    /// custom flash, which borrows the headers of an FFU image of the phone
    /// from the repository (a phone with Bootloader Spec B).
    pub reference_ffu: bool,
    /// The profile FFU that the flow will open.
    pub profile_ffu: Option<&'a Path>,
    /// The donor FFU that the flow will open.
    pub donor_ffu: Option<&'a Path>,
    /// The FFU images the user gave for this flow. They are added to the
    /// repository before it starts, and one of them can bring the phone
    /// back.
    pub given_ffus: Vec<&'a Path>,
    /// Warn when no complete FFU image of the phone is at hand: the flow
    /// changes the phone such that it may only start again after the stock
    /// image is flashed.
    pub recovery_warning: bool,
}

/// Checks what can be checked before a flow starts, without the phone.
///
/// The checks, each only where the plan asks for it:
/// - this program may open raw disks ([`DiskOpener::check_raw_access`]),
///   when the flow needs the disk of the phone;
/// - the repository has an FFU image of the phone for the switch to mass
///   storage mode, or a given one fits it (it is added before the flow);
/// - the profile and donor FFU files are there and can be read;
/// - a warning when no complete FFU image of the phone is among the given
///   files and the repository.
pub fn preflight<O: DiskOpener>(
    store: &mut dyn ProfileStore,
    opener: &O,
    plan: &PreflightPlan<'_>,
) -> Preflight {
    let mut found = Preflight::default();
    if plan.mass_storage {
        found.problems.extend(raw_access_problem(opener));
    }
    for (path, what) in [
        (plan.profile_ffu, "profile FFU"),
        (plan.donor_ffu, "donor FFU"),
    ] {
        if let Some(path) = path
            && let Err(error) = Ffu::open(path)
        {
            found.problems.push(Finding::new(
                format!("The {what} \"{}\" cannot be read: {error}.", path.display()),
                "Choose an FFU file that is there and complete, and start again.",
            ));
        }
    }
    if plan.mass_storage && plan.reference_ffu {
        let platform = plan.platform_id.unwrap_or_default();
        let given_fits = plan
            .given_ffus
            .iter()
            .any(|path| ffu_fits(path, platform).is_some());
        if !given_fits {
            found
                .problems
                .extend(reference_ffu_problem(store, platform, plan.phone_firmware));
        }
    }
    if plan.recovery_warning {
        let platform = plan.platform_id.unwrap_or_default();
        let mut at_hand: Vec<PathBuf> = plan.given_ffus.iter().map(|p| p.to_path_buf()).collect();
        at_hand.extend(store.ffus_for(platform));
        let complete = at_hand
            .iter()
            .any(|path| is_complete_ffu_of(path, platform));
        if !complete {
            found.warnings.push(recovery_warning());
        }
    }
    found
}

/// The warning of [`preflight`] when no complete FFU image of the phone is
/// at hand.
pub fn recovery_warning() -> Finding {
    Finding::new(
        "No complete FFU image of this phone is at hand: neither the files you gave nor the repository has one.",
        "If a step after the first one fails, the phone may only start Windows again after its stock FFU image is flashed in flash mode, so get that image first (`wpi download-ffu`, or the Download page) and add it to the repository.",
    )
}

/// Whether this program may open the disk of the phone later.
pub(crate) fn raw_access_problem<O: DiskOpener>(opener: &O) -> Option<Finding> {
    opener.check_raw_access().err().map(|error| {
        Finding::new(
            format!("The phone has to be reached as a disk in mass storage mode, and {error}."),
            "Do that, then start again.",
        )
    })
}

/// Whether the switch to mass storage mode finds an FFU image of the phone
/// to borrow headers from, with the lookup of the switch itself.
pub(crate) fn reference_ffu_problem(
    store: &mut dyn ProfileStore,
    platform_id: &str,
    phone_firmware: Option<&str>,
) -> Option<Finding> {
    let Some(path) = store.reference_ffu(platform_id, phone_firmware) else {
        return Some(Finding::new(
            format!(
                "The repository has no FFU file for this phone (platform ID \"{platform_id}\"); the switch to mass storage mode needs one."
            ),
            "Add the FFU file of the phone to the repository (Download page, or `wpi add-ffu`; `wpi download-ffu` downloads it) and start again.",
        ));
    };
    Ffu::open(&path).err().map(|error| {
        Finding::new(
            format!(
                "The FFU file \"{}\" of the repository, which the switch to mass storage mode would use, cannot be read: {error}.",
                path.display()
            ),
            "Remove it from the repository or put the file back, and start again.",
        )
    })
}

/// Whether an FFU file is a complete image (not a partial download) for a
/// phone with this platform ID: one that can be flashed to bring the phone
/// back.
pub fn is_complete_ffu_of(path: &Path, platform_id: &str) -> bool {
    ffu_fits(path, platform_id) == Some(true)
}

/// Whether an FFU file can be read and is for a phone with this platform
/// ID: `Some(complete)` when it is, `None` when it is not or cannot be read.
fn ffu_fits(path: &Path, platform_id: &str) -> Option<bool> {
    let ffu = Ffu::open(path).ok()?;
    let start = ffu.platform_id();
    let fits = !start.is_empty()
        && platform_id
            .get(..start.len())
            .is_some_and(|phone| phone.eq_ignore_ascii_case(start));
    fits.then(|| !ffu.is_partial())
}

#[cfg(test)]
mod tests {
    use std::io;

    use wpi_storage::{Access, Candidate, StreamDisk};

    use super::*;
    use crate::store::{KnownFfu, MemoryStore};

    /// An opener that only answers the check of the rights.
    struct Rights(bool);

    impl DiskOpener for Rights {
        type Disk = StreamDisk<io::Cursor<Vec<u8>>>;

        fn candidates(&self) -> io::Result<Vec<Candidate>> {
            Ok(Vec::new())
        }

        fn open(&self, _candidate: &Candidate, _access: Access) -> io::Result<Self::Disk> {
            Err(io::ErrorKind::NotFound.into())
        }

        fn check_raw_access(&self) -> wpi_storage::Result<()> {
            if self.0 {
                Ok(())
            } else {
                Err(wpi_storage::Error::NoRawDiskAccess {
                    reason: "access to disk0 was denied".into(),
                    hint: "run it as administrator",
                })
            }
        }
    }

    #[test]
    fn every_problem_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.ffu");
        let junk = dir.path().join("junk.ffu");
        std::fs::write(&junk, b"not an image").unwrap();
        let mut store = MemoryStore::default();
        let plan = PreflightPlan {
            platform_id: Some("Nokia.MSM8x26.P6018.P1"),
            mass_storage: true,
            reference_ffu: true,
            profile_ffu: Some(&missing),
            donor_ffu: Some(&junk),
            recovery_warning: true,
            ..PreflightPlan::default()
        };
        let found = preflight(&mut store, &Rights(false), &plan);
        let problems: Vec<String> = found.problems.iter().map(ToString::to_string).collect();
        assert_eq!(problems.len(), 4, "{problems:#?}");
        assert!(
            problems[0].contains(
                "cannot open raw disks (access to disk0 was denied); run it as administrator"
            ),
            "{}",
            problems[0]
        );
        assert!(problems[1].contains("The profile FFU"), "{}", problems[1]);
        assert!(problems[2].contains("The donor FFU"), "{}", problems[2]);
        assert!(
            problems[3].contains("no FFU file for this phone"),
            "{}",
            problems[3]
        );
        assert_eq!(found.warnings.len(), 1);
        assert!(!found.is_clear());
        let error = found.into_result().unwrap_err();
        assert!(matches!(&error, Error::Preflight(problems) if problems.len() == 4));
        assert!(
            error.to_string().starts_with(
                "nothing was changed on the phone, because: The phone has to be reached"
            ),
            "{error}"
        );
    }

    #[test]
    fn what_is_not_needed_is_not_checked() {
        let mut store = MemoryStore::default();
        let found = preflight(&mut store, &Rights(false), &PreflightPlan::default());
        assert_eq!(found, Preflight::default());
        assert_eq!(found.into_result().unwrap(), []);
    }

    #[test]
    fn a_reference_ffu_of_the_repository_must_be_readable() {
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.ffu");
        std::fs::write(&junk, b"not an image").unwrap();
        let mut store = MemoryStore {
            ffus: vec![KnownFfu {
                platform_id: "Nokia.MSM8x26".into(),
                firmware: None,
                os_version: None,
                path: junk,
            }],
            ..MemoryStore::default()
        };
        let problem = reference_ffu_problem(&mut store, "Nokia.MSM8x26.P6018.P1", None).unwrap();
        assert!(problem.problem.contains("cannot be read"), "{problem}");
        assert!(reference_ffu_problem(&mut store, "Nokia.MSM8974", None).is_some());
    }
}
