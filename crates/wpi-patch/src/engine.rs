//! Matching, applying and restoring patch definitions.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use crate::target::{FileDigest, PatchTarget, eq_ignore_case, fits, split_relative_path};
use crate::{Error, PatchDefinition, Result, TargetFile, TargetVersion, xml};

/// The patch definitions, and the operations that apply them to a target.
///
/// This is the `PatchEngine` class of the C#. There the engine keeps the
/// target (`TargetPath` or `TargetImage`) as state. Here every operation
/// takes the target as a [`PatchTarget`].
///
/// # How a target version is found
///
/// [`patch`](Self::patch), [`restore`](Self::restore) and
/// [`find_version`](Self::find_version) go through the target versions of
/// the definition in order and take the first one of which every file is
/// known. The files of a version are checked in order, and the first unknown
/// file ends the check of that version: later files of it are not read. A
/// file is known when its SHA-1 is the original hash, the patched hash, or
/// the patched hash of one of the obsolete entries. Every file is read once.
///
/// When no version is found that way, a file is also known when an earlier
/// run stopped between its patches: with the original bytes put back it has
/// the original hash. It is read once more for that. The C# does not know
/// such a file.
///
/// A file that a checked version names and that is not in the target is an
/// error, not a version that does not match: the C# throws there.
///
/// Two quirks of the C# are kept. A target version without files matches
/// every target. And a file is hashed once for the whole operation: when a
/// version lists a file twice, the second entry is judged by the hash from
/// before the first entry was written.
#[derive(Debug, Clone, Default)]
pub struct PatchEngine {
    definitions: Vec<PatchDefinition>,
}

/// What [`PatchEngine::patch`] or [`PatchEngine::restore`] did to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    /// The file was in the wanted state already. Nothing was written.
    Unchanged,
    /// The patches of the target file were written: the patched bytes by
    /// `patch`, the original bytes by `restore`.
    Written,
    /// The file carried an obsolete patch. Its original bytes were written
    /// first, followed by the patched bytes of the current patch in `patch`.
    ObsoleteReverted,
}

/// One file of the matched target version, and what was done to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOutcome {
    /// Path of the file, in the spelling under which it was read.
    pub path: String,
    /// What was done.
    pub action: FileAction,
}

/// The result of [`PatchEngine::patch`] or [`PatchEngine::restore`] on a
/// target that matches a version of the definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchReport {
    /// Index of the matched version in [`PatchDefinition::target_versions`].
    pub version_index: usize,
    /// Description of the matched version.
    pub description: String,
    /// The files of the version, in the order in which they were handled.
    pub files: Vec<FileOutcome>,
}

impl PatchReport {
    /// Returns whether anything was written.
    ///
    /// `false` after `patch` means that the target was patched already, and
    /// after `restore` that it was not patched.
    pub fn changed(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.action != FileAction::Unchanged)
    }
}

/// A file of the matched version, as it was read while matching.
struct MatchedFile<'a> {
    /// The spelling of the path under which the file was read.
    path: &'a str,
    digest: FileDigest,
}

struct Match<'a> {
    index: usize,
    version: &'a TargetVersion,
    /// One entry for each target file of the version, in order.
    files: Vec<MatchedFile<'a>>,
}

/// The writes to one file.
struct Plan<'a> {
    file: MatchedFile<'a>,
    /// Whether the C# calls `StartPatching` and `FinishPatching` for the file.
    open: bool,
    writes: Vec<(u32, &'a [u8])>,
    action: FileAction,
}

impl<'a> Plan<'a> {
    fn new(file: MatchedFile<'a>) -> Self {
        Plan {
            file,
            open: false,
            writes: Vec::new(),
            action: FileAction::Unchanged,
        }
    }
}

impl PatchEngine {
    /// Creates an engine with these definitions.
    pub fn new(definitions: Vec<PatchDefinition>) -> Self {
        PatchEngine { definitions }
    }

    /// Reads the definitions from the text of `PatchDefinitions.xml`.
    ///
    /// The document is read as the `XmlSerializer` of the C# reads it, with
    /// these differences: an attribute of the model that is missing is an
    /// error, a hex field with a character that is not a hex digit is an
    /// error, and characters outside ASCII are kept.
    pub fn from_xml(xml: &str) -> Result<Self> {
        Ok(PatchEngine::new(xml::parse(xml)?))
    }

    /// Returns all definitions.
    pub fn definitions(&self) -> &[PatchDefinition] {
        &self.definitions
    }

    /// Returns the definition with this name, as `patch` and `restore` look
    /// it up: without regard to case, and it has to be the only one.
    ///
    /// The C# compares with the rules of the current culture. Here the
    /// comparison is the same on every system.
    pub fn definition(&self, name: &str) -> Result<&PatchDefinition> {
        let mut found = self
            .definitions
            .iter()
            .filter(|definition| eq_ignore_case(&definition.name, name));
        match (found.next(), found.next()) {
            (Some(definition), None) => Ok(definition),
            (None, _) => Err(Error::UnknownDefinition(name.to_owned())),
            (Some(_), Some(_)) => Err(Error::AmbiguousDefinition(name.to_owned())),
        }
    }

    /// Finds the target version of `definition` that the files of `target`
    /// belong to. Returns `None` when no version matches. Nothing is written.
    pub fn find_version(
        &self,
        target: &mut dyn PatchTarget,
        definition: &str,
    ) -> Result<Option<&TargetVersion>> {
        Ok(self
            .find_match(target, definition)?
            .map(|matched| matched.version))
    }

    /// Applies `definition` to `target`.
    ///
    /// Returns `None` when no target version matches, where the C# returns
    /// `false`. Nothing is written then.
    ///
    /// The files of the matched version are handled in order. A file with
    /// the patched hash is left alone. In any other file the patched bytes of
    /// all patches are written, in the order of the definition. A file that
    /// carries an obsolete patch first gets the original bytes of that
    /// obsolete patch.
    ///
    /// The result is not verified: the file is not hashed again.
    ///
    /// # Errors
    ///
    /// When a file cannot be opened or written, the error is returned and
    /// the operation stops. Like the C#, it leaves everything that was
    /// written before in place: earlier files of the version stay patched
    /// and the failing file may be patched in part. Run `patch` or `restore`
    /// again after the cause is solved: both finish such a file. One that
    /// stopped while an obsolete patch was replaced matches no version.
    ///
    /// A patch that lies outside its file is found before the first write.
    pub fn patch(
        &self,
        target: &mut dyn PatchTarget,
        definition: &str,
    ) -> Result<Option<PatchReport>> {
        let Some(matched) = self.find_match(target, definition)? else {
            return Ok(None);
        };

        let mut plans = Vec::with_capacity(matched.files.len());
        for (target_file, file) in matched.version.target_files.iter().zip(matched.files) {
            let hash = file.digest.sha1;
            let mut plan = Plan::new(file);
            if hash != target_file.hash_patched.as_slice() {
                plan.open = true;
                plan.action = FileAction::Written;

                if hash != target_file.hash_original.as_slice() {
                    // File is already patched, but with an older version of this patch.
                    // First unpatch back to original.
                    let obsolete = target_file
                        .obsolete
                        .iter()
                        .find(|obsolete| hash == obsolete.hash_patched.as_slice());
                    if let Some(obsolete) = obsolete {
                        plan.action = FileAction::ObsoleteReverted;
                        for patch in &obsolete.patches {
                            plan.writes.push((patch.address, &patch.original_bytes));
                        }
                    }
                }

                for patch in &target_file.patches {
                    plan.writes.push((patch.address, &patch.patched_bytes));
                }
            }
            plans.push(plan);
        }

        execute(target, matched.index, matched.version, plans).map(Some)
    }

    /// Removes the patch `definition` from `target`.
    ///
    /// Returns `None` when no target version matches. Nothing is written
    /// then.
    ///
    /// The files of the matched version are handled in order. A file with
    /// the original hash is left alone. In a file with the patched hash the
    /// original bytes of all patches are written, in the order of the
    /// definition, also in a file that is patched in part. In a file that
    /// carries an obsolete patch the original bytes of that obsolete patch
    /// are written.
    ///
    /// # Errors
    ///
    /// As for [`patch`](Self::patch), files can be left restored in part.
    ///
    /// The C# `Restore` catches every exception, writes it to the log and
    /// returns nothing, also for a definition that does not exist. A caller
    /// that wants that behaviour ignores the result.
    pub fn restore(
        &self,
        target: &mut dyn PatchTarget,
        definition: &str,
    ) -> Result<Option<PatchReport>> {
        let Some(matched) = self.find_match(target, definition)? else {
            return Ok(None);
        };

        let mut plans = Vec::with_capacity(matched.files.len());
        for (target_file, file) in matched.version.target_files.iter().zip(matched.files) {
            let hash = file.digest.sha1;
            let mut plan = Plan::new(file);
            if hash != target_file.hash_original.as_slice() {
                plan.open = true;

                let obsolete = target_file
                    .obsolete
                    .iter()
                    .find(|obsolete| hash == obsolete.hash_patched.as_slice());
                let patches = match obsolete {
                    Some(obsolete) if hash != target_file.hash_patched.as_slice() => {
                        plan.action = FileAction::ObsoleteReverted;
                        &obsolete.patches
                    }
                    _ => {
                        plan.action = FileAction::Written;
                        &target_file.patches
                    }
                };
                for patch in patches {
                    plan.writes.push((patch.address, &patch.original_bytes));
                }
            }
            plans.push(plan);
        }

        execute(target, matched.index, matched.version, plans).map(Some)
    }

    /// The search for a target version that `Patch` and `Restore` of the C#
    /// both start with.
    fn find_match<'a>(
        &'a self,
        target: &mut dyn PatchTarget,
        definition: &str,
    ) -> Result<Option<Match<'a>>> {
        let definition = self.definition(definition)?;

        // The C# keeps a FilePatcher for every file that it opened, found by
        // its path without regard to case. A file is hashed once, also when
        // several versions name it.
        let mut loaded: Vec<(&'a str, FileDigest)> = Vec::new();
        let mut contents: BTreeMap<&'a str, Vec<u8>> = BTreeMap::new();

        let versions = || definition.target_versions.iter().enumerate();
        // Files that an earlier run left patched in part come last, so that
        // a version that the C# finds is still the one that is taken.
        let passes = versions()
            .map(|version| (version, false))
            .chain(versions().map(|version| (version, true)));
        for ((index, version), accept_unfinished) in passes {
            let mut files = Vec::with_capacity(version.target_files.len());
            let mut is_match = true;

            for target_file in &version.target_files {
                let known = loaded
                    .iter()
                    .find(|(path, _)| eq_ignore_case(path, &target_file.path));
                let (path, digest) = match known {
                    Some(&known) => known,
                    None => {
                        split_relative_path(&target_file.path)?;
                        let entry = (target_file.path.as_str(), target.digest(&target_file.path)?);
                        loaded.push(entry);
                        entry
                    }
                };

                let hash = digest.sha1;
                if hash != target_file.hash_original.as_slice()
                    && hash != target_file.hash_patched.as_slice()
                {
                    // A file that is patched with an obsolete version of this patch matches after all.
                    let is_obsolete = target_file
                        .obsolete
                        .iter()
                        .any(|obsolete| hash == obsolete.hash_patched.as_slice());
                    let is_known = is_obsolete
                        || accept_unfinished && {
                            let content = match contents.entry(path) {
                                Entry::Occupied(entry) => entry.into_mut(),
                                Entry::Vacant(entry) => entry.insert(target.read(path)?),
                            };
                            is_unfinished(content, target_file)
                        };
                    if !is_known {
                        is_match = false;
                        break;
                    }
                }
                files.push(MatchedFile { path, digest });
            }

            if is_match {
                return Ok(Some(Match {
                    index,
                    version,
                    files,
                }));
            }
        }

        Ok(None)
    }
}

/// Returns whether an earlier run stopped between the patches of a file: it
/// is the original file once the original bytes are put back.
fn is_unfinished(content: &[u8], file: &TargetFile) -> bool {
    let mut content = content.to_vec();
    for patch in &file.patches {
        let place = content
            .get_mut(patch.address as usize..)
            .and_then(|rest| rest.get_mut(..patch.original_bytes.len()));
        match place {
            Some(place) => place.copy_from_slice(&patch.original_bytes),
            None => return false,
        }
    }
    FileDigest::of(&content).sha1 == file.hash_original.as_slice()
}

/// Writes the planned changes, file by file.
fn execute(
    target: &mut dyn PatchTarget,
    version_index: usize,
    version: &TargetVersion,
    plans: Vec<Plan<'_>>,
) -> Result<PatchReport> {
    // A FileStream of the C# grows the file when a patch lies past its end.
    // That is refused here, before anything is written.
    for plan in &plans {
        for &(address, bytes) in &plan.writes {
            if !fits(u64::from(address), bytes.len(), plan.file.digest.len) {
                return Err(Error::OutOfBounds {
                    path: plan.file.path.to_owned(),
                    offset: u64::from(address),
                    len: bytes.len(),
                    size: plan.file.digest.len,
                });
            }
        }
    }

    let mut files = Vec::with_capacity(plans.len());
    for plan in plans {
        let path = plan.file.path;
        if plan.open {
            target.start_patching(path)?;
            let written = plan
                .writes
                .iter()
                .try_for_each(|&(address, bytes)| target.write_at(path, u64::from(address), bytes));
            // The C# does not reach FinishPatching after a failed write and
            // so leaves its change of the access rights in place. Here the
            // target can always clean up. The error of the write is the one
            // that is reported.
            let finished = target.finish_patching(path);
            written?;
            finished?;
        }
        files.push(FileOutcome {
            path: path.to_owned(),
            action: plan.action,
        });
    }

    Ok(PatchReport {
        version_index,
        description: version.description.clone(),
        files,
    })
}
