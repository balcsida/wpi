//! The patch definition model, as `PatchDefinitions.xml` holds it.

/// A named patch: for every supported version of the target, the files to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchDefinition {
    /// Name of the patch, like `SecureBootHack-V2-EFIESP`.
    pub name: String,
    /// The supported versions, in the order in which they are tried.
    pub target_versions: Vec<TargetVersion>,
}

impl PatchDefinition {
    /// Returns whether a target version has exactly this description.
    ///
    /// The descriptions are operating system versions like `10.0.10586.107`.
    /// The C# callers use this to decide whether an FFU can be patched:
    /// `TargetVersions.Any(v => v.Description == OSVersion)`.
    pub fn supports_version(&self, description: &str) -> bool {
        self.target_versions
            .iter()
            .any(|version| version.description == description)
    }
}

/// One version of the target that a patch supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetVersion {
    /// Description of the version, usually the operating system version.
    pub description: String,
    /// The files of this version, in the order in which they are checked and patched.
    pub target_files: Vec<TargetFile>,
}

/// A file of one target version, and the bytes to change in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFile {
    /// Path inside the target, in Windows notation and without a leading backslash.
    ///
    /// Loading from XML removes leading backslashes, as the C# setter does.
    pub path: String,
    /// SHA-1 of the file before patching.
    pub hash_original: Vec<u8>,
    /// SHA-1 of the file after patching.
    pub hash_patched: Vec<u8>,
    /// The changes, in the order in which they are written.
    pub patches: Vec<Patch>,
    /// Older patches for the same original file.
    ///
    /// A file that still carries one of them is recognised by the
    /// `hash_patched` of the entry and brought back to the original with the
    /// `original_bytes` of its patches. Only these two fields of an entry are
    /// used.
    pub obsolete: Vec<TargetFile>,
}

/// One overwrite at a fixed offset of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// Offset in the file.
    pub address: u32,
    /// The bytes of the original file at the offset.
    pub original_bytes: Vec<u8>,
    /// The bytes of the patched file at the offset.
    pub patched_bytes: Vec<u8>,
}
