//! Registering emergency files from a folder.
//!
//! Two layouts are understood:
//!
//! - the one the Lumia care tools use: a folder per product type, with an
//!   `emergency_flash_config.xml` that names the files;
//! - a folder that simply holds one programmer (`.ede`) and its payload
//!   (`.edp`), which is what an unpacked LumiaDB package looks like.
//!
//! Older loader sets (a `.hex` loader with an `.mbn` image) are not kept in
//! the repository. They are counted, so that the user can be told to select
//! such a folder as the loaders path when unlocking.
//!
//! The paths that end up in the repository are text, and they are put
//! together the way the C# app does it, so that both apps recognise the
//! entries of the other: the folder that was asked for, as it was written,
//! followed by what was found below it.

use std::fmt;
use std::path::Path;

use crate::config::{Change, Config, file_exists};
use crate::paths::Style;
use crate::text::{cmp_ordinal_ignore_case, eq_ordinal_ignore_case};
use crate::xml::{self, Node, Reader};
use crate::{Error, Result, repository};

/// The name of the file that lists the emergency files of a folder.
pub const CONFIG_FILE_NAME: &str = "emergency_flash_config.xml";

/// Why the emergency files of one folder were not registered.
#[derive(Debug, thiserror::Error)]
pub enum SetError {
    /// The configuration file names no programmer.
    #[error("no programmer is listed in \"{0}\"")]
    UnknownConfig(String),
    /// A folder without a configuration file holds more than one programmer
    /// or payload.
    #[error(
        "the folder \"{0}\" holds more than one programmer or payload and has no emergency_flash_config.xml to tell them apart"
    )]
    Ambiguous(String),
    /// The programmer that the configuration file names is not there.
    #[error("the programmer \"{0}\" is missing")]
    ProgrammerNotFound(String),
    /// The payload that the configuration file names is not there.
    #[error("the payload \"{0}\" is missing")]
    PayloadNotFound(String),
    /// Neither the name of the folder nor the name of the payload says which
    /// product type the files are for.
    #[error("the product type could not be derived from \"{0}\"")]
    UnknownProductType(String),
    /// The programmer has no certificates. The repository is searched by
    /// root key hash, so such a file is of no use in it.
    #[error("the file \"{0}\" is not a signed programmer")]
    InvalidProgrammer(String),
    /// The configuration file or the programmer could not be read.
    #[error(transparent)]
    Unreadable(#[from] Error),
}

/// The emergency files of one folder that were not registered.
#[derive(Debug)]
pub struct Failure {
    /// The configuration file, or the folder when it has none.
    pub source: String,
    /// What is wrong.
    pub error: SetError,
}

/// What an import of emergency files did.
#[derive(Debug, Default)]
pub struct EmergencyImport {
    /// The product types whose files were handed to the repository, in the
    /// order they were found. A type is listed also when the repository had
    /// its programmer already and nothing changed; see [`Self::changes`].
    pub added_types: Vec<String>,
    /// How many sets were in the repository already, with the same paths.
    pub already_present: usize,
    /// The sets that could not be registered.
    pub failures: Vec<Failure>,
    /// The folders with an older loader set (hex and mbn).
    pub legacy_folders: Vec<String>,
    /// What was done to the repository, in order.
    pub changes: Vec<Change>,
    messages: Vec<String>,
}

impl EmergencyImport {
    /// How many sets were found, of any kind.
    pub fn total(&self) -> usize {
        self.added_types.len()
            + self.already_present
            + self.failures.len()
            + self.legacy_folders.len()
    }

    /// Whether the settings changed, so that the file has to be written.
    pub fn changed(&self) -> bool {
        self.changes.iter().any(Change::changed)
    }

    /// The lines that the C# app writes to its log and to the console
    /// during the import.
    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    fn fail(&mut self, source: &str, error: SetError) {
        self.messages
            .push(format!("Emergency files not imported from: {source}"));
        self.failures.push(Failure {
            source: source.to_owned(),
            error,
        });
    }
}

impl fmt::Display for EmergencyImport {
    /// The text that the C# app shows for the result.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&describe(
            self.added_types.len(),
            self.already_present,
            self.failures.len(),
            self.legacy_folders.len(),
        ))
    }
}

/// The text that the C# app shows for the result of an import with these
/// counts.
pub fn describe(added: usize, already_present: usize, failed: usize, legacy: usize) -> String {
    if added + already_present + failed + legacy == 0 {
        return "No emergency files were found in that folder.".to_owned();
    }
    let plural = |count: usize| if count == 1 { "" } else { "s" };
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!(
            "Added emergency files for {added} product type{}.",
            plural(added)
        ));
    }
    if already_present > 0 {
        parts.push(format!("{already_present} already in the repository."));
    }
    if legacy > 0 {
        parts.push(format!(
            "{legacy} older loader set{} (hex and mbn) skipped: select that folder as the loaders path when unlocking.",
            plural(legacy)
        ));
    }
    if failed > 0 {
        parts.push(format!("{failed} could not be imported, see the log."));
    }
    parts.join(" ")
}

/// The product type that a name of a folder or a file starts with:
/// `RM-1085` and `RM1085_fh.edp` both give `RM-1085`, which is how the phone
/// reports its type.
///
/// The name has to start with `RM`, in any case, then an optional `-`, then
/// three or four digits that no other digit follows.
///
/// The C# also takes the digits of other scripts, so that it gives
/// `RM-١٢٣` for a folder named so. A phone reports its type in ASCII, so
/// such a type would never be found; here only ASCII digits make a type. A
/// digit of another script after the ASCII digits ends the name without a
/// type, as in the C#.
pub fn product_type(name: &str) -> Option<String> {
    let mut rest = name.chars();
    if !matches!(rest.next(), Some('R' | 'r')) || !matches!(rest.next(), Some('M' | 'm')) {
        return None;
    }
    let rest = rest.as_str();
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let followed_by_digit = rest[digits..].chars().next().is_some_and(char::is_numeric);
    (matches!(digits, 3 | 4) && !followed_by_digit).then(|| format!("RM-{}", &rest[..digits]))
}

/// Registers the emergency files that are found in `root` and in the
/// folders below it.
///
/// `root` is taken as it is written: the paths that are stored start with
/// it. Hidden folders are not searched. On Windows these are the folders
/// with the attribute Hidden or System, elsewhere those whose name starts
/// with a dot. Names of files are compared without regard to case on every
/// system.
///
/// Fails when `root` is not a folder. Everything else that goes wrong only
/// concerns one set of files and is reported in the result.
pub fn import_folder(config: &mut Config, root: &str) -> Result<EmergencyImport> {
    if root.is_empty() || !Path::new(root).is_dir() {
        return Err(Error::FolderNotFound(root.to_owned()));
    }
    let mut scan = Scan::default();
    scan.walk(root);
    let by_name = |a: &String, b: &String| cmp_ordinal_ignore_case(a, b);
    scan.configs.sort_by(by_name);
    scan.programmer_folders.sort_by(by_name);
    scan.loader_folders.sort_by(by_name);

    let mut import = EmergencyImport::default();
    for config_path in &scan.configs {
        if let Err(error) = import_configured_set(config, config_path, &mut import) {
            import.fail(config_path, error);
        }
    }
    for folder in &scan.programmer_folders {
        let files = FolderFiles::read(folder);
        if files.has_config() {
            continue;
        }
        if let Err(error) = import_loose_set(config, folder, &files, &mut import) {
            import.fail(folder, error);
        }
    }
    for folder in scan.loader_folders {
        let files = FolderFiles::read(&folder);
        let is_loose_legacy_set = !files.has_config()
            && files.with_extension(".ede").is_empty()
            && !files.with_extension(".mbn").is_empty();
        if is_loose_legacy_set {
            import.legacy_folders.push(folder);
        }
    }
    Ok(import)
}

/// The system's way to put a name after a folder, as `Path.Join` of .NET
/// does it.
fn join(folder: &str, name: &str) -> String {
    let style = Style::HOST;
    if folder.is_empty() || folder.ends_with(|last| style.is_separator(last)) {
        format!("{folder}{name}")
    } else {
        format!("{folder}{}{name}", style.separator())
    }
}

/// Whether a name ends with an extension like `.ede`, in any case.
fn has_extension(name: &str, extension: &str) -> bool {
    let length = extension.chars().count();
    let characters: Vec<char> = name.chars().collect();
    characters.len() >= length && {
        let tail: String = characters[characters.len() - length..].iter().collect();
        eq_ordinal_ignore_case(&tail, extension)
    }
}

#[cfg(windows)]
fn is_hidden(entry: &std::fs::DirEntry, _name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    entry
        .metadata()
        .is_ok_and(|metadata| metadata.file_attributes() & (HIDDEN | SYSTEM) != 0)
}

#[cfg(not(windows))]
fn is_hidden(_entry: &std::fs::DirEntry, name: &str) -> bool {
    name.starts_with('.')
}

/// What kind of thing a directory entry is. A link to a file counts as the
/// file. A link to a folder is not followed, so that links cannot make the
/// search run in circles.
enum Kind {
    File,
    Folder,
    Other,
}

fn kind_of(entry: &std::fs::DirEntry) -> Kind {
    match entry.file_type() {
        Ok(kind) if kind.is_dir() => Kind::Folder,
        Ok(kind) if kind.is_file() => Kind::File,
        Ok(kind) if kind.is_symlink() && entry.path().is_file() => Kind::File,
        _ => Kind::Other,
    }
}

/// What the search below the root found.
#[derive(Default)]
struct Scan {
    /// The configuration files.
    configs: Vec<String>,
    /// The folders that hold a file with the extension `.ede`.
    programmer_folders: Vec<String>,
    /// The folders that hold a file with the extension `.hex`.
    loader_folders: Vec<String>,
}

impl Scan {
    /// Searches a folder and the folders in it. Hidden files and folders are
    /// left out, and a folder that cannot be read is passed over.
    fn walk(&mut self, folder: &str) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut folders = Vec::new();
        let (mut programmer, mut loader) = (None, None);
        for entry in entries.flatten() {
            // A name that is not Unicode cannot be stored in the settings.
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if is_hidden(&entry, &name) {
                continue;
            }
            match kind_of(&entry) {
                Kind::Folder => folders.push(name),
                Kind::File => {
                    if eq_ordinal_ignore_case(&name, CONFIG_FILE_NAME) {
                        self.configs.push(join(folder, &name));
                    }
                    if has_extension(&name, ".ede") {
                        programmer.get_or_insert_with(|| join(folder, &name));
                    }
                    if has_extension(&name, ".hex") {
                        loader.get_or_insert_with(|| join(folder, &name));
                    }
                }
                Kind::Other => {}
            }
        }
        // The folder is named as .NET names the folder of a file in it,
        // which is not always the text that the search came here with.
        let folder_of =
            |file: Option<String>| file.and_then(|file| Style::HOST.directory_name(&file));
        Self::add_folder(&mut self.programmer_folders, folder_of(programmer));
        Self::add_folder(&mut self.loader_folders, folder_of(loader));
        for name in folders {
            self.walk(&join(folder, &name));
        }
    }

    fn add_folder(folders: &mut Vec<String>, folder: Option<String>) {
        if let Some(folder) = folder
            && !folders
                .iter()
                .any(|known| eq_ordinal_ignore_case(known, &folder))
        {
            folders.push(folder);
        }
    }
}

/// The names of the files in one folder, hidden or not.
struct FolderFiles<'a> {
    folder: &'a str,
    names: Vec<String>,
}

impl<'a> FolderFiles<'a> {
    fn read(folder: &'a str) -> Self {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| matches!(kind_of(entry), Kind::File))
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by(|a, b| cmp_ordinal_ignore_case(a, b));
        Self { folder, names }
    }

    fn has_config(&self) -> bool {
        self.names
            .iter()
            .any(|name| eq_ordinal_ignore_case(name, CONFIG_FILE_NAME))
    }

    /// The paths of the files with an extension.
    fn with_extension(&self, extension: &str) -> Vec<String> {
        self.names
            .iter()
            .filter(|name| has_extension(name, extension))
            .map(|name| join(self.folder, name))
            .collect()
    }
}

/// The names that a configuration file gives.
#[derive(Debug, Default, PartialEq, Eq)]
struct SetConfig {
    /// `image_path` of the `first_boot_image` that is marked as the
    /// programmer, or else of the first `first_boot_image`.
    programmer: Option<String>,
    /// `image_path` of the first `firehose_image`.
    payload: Option<String>,
    /// Whether there is a `hex_flasher`: the mark of an older loader set.
    has_hex_flasher: bool,
}

/// Reads an `emergency_flash_config.xml`. The elements are looked for at any
/// depth below the root element, in no namespace.
///
/// The C# reads the file with its document type declaration, if it has one.
/// Here the entities that its internal subset declares with plain text are
/// known as well; one that is external or holds markup is refused when it is
/// used.
fn read_set_config(bytes: &[u8]) -> Result<SetConfig> {
    let (text, family) = xml::decode_strict(bytes)?;
    let mut reader = Reader::new(&text, false)?;
    xml::check_declared_encoding(&reader, family)?;
    reader.root()?;

    let mut marked_programmer = None;
    let mut seen_marked = false;
    let mut first_boot_image = None;
    let mut seen_boot_image = false;
    let mut payload = None;
    let mut seen_payload = false;
    let mut has_hex_flasher = false;
    loop {
        match reader.next()? {
            Node::Eof => break,
            Node::Start(element) => {
                let image_path = || element.attribute("image_path").map(str::to_owned);
                if element.is("first_boot_image") {
                    if !seen_boot_image {
                        seen_boot_image = true;
                        first_boot_image = image_path();
                    }
                    if !seen_marked && element.attribute("programmer") == Some("true") {
                        seen_marked = true;
                        marked_programmer = image_path();
                    }
                } else if element.is("firehose_image") {
                    if !seen_payload {
                        seen_payload = true;
                        payload = image_path();
                    }
                } else if element.is("hex_flasher") {
                    has_hex_flasher = true;
                }
            }
            _ => {}
        }
    }
    Ok(SetConfig {
        programmer: marked_programmer.or(first_boot_image),
        payload,
        has_hex_flasher,
    })
}

fn import_configured_set(
    config: &mut Config,
    config_path: &str,
    import: &mut EmergencyImport,
) -> std::result::Result<(), SetError> {
    let style = Style::HOST;
    let folder = style.directory_name(config_path).unwrap_or_default();
    let bytes = std::fs::read(config_path).map_err(|source| Error::io(config_path, source))?;
    let set = read_set_config(&bytes)?;
    let Some(programmer) = set.programmer else {
        if set.has_hex_flasher {
            import.legacy_folders.push(folder);
            return Ok(());
        }
        return Err(SetError::UnknownConfig(config_path.to_owned()));
    };
    let programmer_path = style.combine(&folder, &programmer);
    let payload_path = set.payload.map(|payload| style.combine(&folder, &payload));
    register(
        config,
        &folder,
        &programmer_path,
        payload_path.as_deref(),
        import,
    )
}

fn import_loose_set(
    config: &mut Config,
    folder: &str,
    files: &FolderFiles<'_>,
    import: &mut EmergencyImport,
) -> std::result::Result<(), SetError> {
    let programmers = files.with_extension(".ede");
    let payloads = files.with_extension(".edp");
    let ([programmer], [] | [_]) = (programmers.as_slice(), payloads.as_slice()) else {
        return Err(SetError::Ambiguous(folder.to_owned()));
    };
    register(
        config,
        folder,
        programmer,
        payloads.first().map(String::as_str),
        import,
    )
}

fn register(
    config: &mut Config,
    folder: &str,
    programmer_path: &str,
    payload_path: Option<&str>,
    import: &mut EmergencyImport,
) -> std::result::Result<(), SetError> {
    if !file_exists(Some(programmer_path)) {
        return Err(SetError::ProgrammerNotFound(programmer_path.to_owned()));
    }
    if let Some(payload_path) = payload_path
        && !file_exists(Some(payload_path))
    {
        return Err(SetError::PayloadNotFound(payload_path.to_owned()));
    }
    let style = Style::HOST;
    let phone_type = product_type(style.file_name(folder))
        .or_else(|| payload_path.and_then(|path| product_type(style.file_name(path))))
        .ok_or_else(|| SetError::UnknownProductType(folder.to_owned()))?;

    if config.has_emergency(&phone_type, programmer_path, payload_path) {
        import.already_present += 1;
        return Ok(());
    }
    let Some(hash) = repository::programmer_root_key_hash(programmer_path)? else {
        return Err(SetError::InvalidProgrammer(programmer_path.to_owned()));
    };
    let change = config.add_emergency(Some(&phone_type), programmer_path, payload_path, || {
        Ok(Some(hash))
    })?;
    import.messages.extend(change.messages());
    import.changes.push(change);
    import.added_types.push(phone_type);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_types() {
        let cases = [
            ("RM-1085", Some("RM-1085")),
            ("RM1085_fh.edp", Some("RM-1085")),
            ("rm-1085", Some("RM-1085")),
            ("Rm1085", Some("RM-1085")),
            ("RM-820", Some("RM-820")),
            ("RM-82", None),
            ("RM-12345", None),
            ("RM-1234x", Some("RM-1234")),
            ("RM--1085", None),
            ("RM 1085", None),
            (" RM-1085", None),
            ("XRM-1085", None),
            ("RM-1085-RM-1104", Some("RM-1085")),
            ("RM-0001", Some("RM-0001")),
            ("RM1", None),
            ("RM", None),
            ("R", None),
            ("", None),
            ("RM-\u{0661}\u{0662}\u{0663}", None),
            ("RM-1234\u{0665}", None),
            ("RM-123\u{FF14}", None),
            ("RMé123", None),
        ];
        for (name, expected) in cases {
            assert_eq!(product_type(name).as_deref(), expected, "{name:?}");
        }
    }

    #[test]
    fn result_texts() {
        assert_eq!(
            describe(0, 0, 0, 0),
            "No emergency files were found in that folder."
        );
        assert_eq!(
            describe(1, 0, 0, 0),
            "Added emergency files for 1 product type."
        );
        assert_eq!(
            describe(2, 1, 3, 1),
            "Added emergency files for 2 product types. 1 already in the repository. 1 older loader set (hex and mbn) skipped: select that folder as the loaders path when unlocking. 3 could not be imported, see the log."
        );
        assert_eq!(
            describe(0, 0, 0, 2),
            "2 older loader sets (hex and mbn) skipped: select that folder as the loaders path when unlocking."
        );
    }

    #[test]
    fn extensions_and_joining() {
        assert!(has_extension("MPRG8974_fh.ede", ".ede"));
        assert!(has_extension("X.EDE", ".ede"));
        assert!(has_extension(".ede", ".ede"));
        assert!(!has_extension("ede", ".ede"));
        assert!(!has_extension("x.edex", ".ede"));
        assert!(!has_extension("x.ede.bak", ".ede"));
        assert!(!has_extension("é", ".ede"));

        let separator = Style::HOST.separator();
        assert_eq!(join("a", "b"), format!("a{separator}b"));
        assert_eq!(join("a/", "b"), "a/b");
        assert_eq!(join("", "b"), "b");
    }

    #[test]
    fn set_configs() {
        let read = |text: &str| read_set_config(text.as_bytes());
        let set = read(concat!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n",
            "<emergency_flash_config>\n",
            "  <first_boot_image image_path=\"other.ede\"/>\n",
            "  <group><first_boot_image programmer=\"true\" image_path=\"MPRG8974_fh.ede\"/></group>\n",
            "  <firehose_image image_path=\"RM1045_fh.edp\"/>\n",
            "  <firehose_image image_path=\"second.edp\"/>\n",
            "</emergency_flash_config>\n"
        ))
        .unwrap();
        assert_eq!(
            set,
            SetConfig {
                programmer: Some("MPRG8974_fh.ede".to_owned()),
                payload: Some("RM1045_fh.edp".to_owned()),
                has_hex_flasher: false,
            }
        );

        // Without a marked programmer the first boot image is taken.
        let set = read("<c><first_boot_image image_path='a.ede'/><first_boot_image programmer='TRUE' image_path='b.ede'/></c>").unwrap();
        assert_eq!(set.programmer.as_deref(), Some("a.ede"));
        // A marked programmer without a path does not count.
        let set = read(
            "<c><first_boot_image image_path='a.ede'/><first_boot_image programmer='true'/></c>",
        )
        .unwrap();
        assert_eq!(set.programmer.as_deref(), Some("a.ede"));
        // Only the first payload element is looked at.
        let set = read("<c><firehose_image/><firehose_image image_path='b.edp'/></c>").unwrap();
        assert_eq!(set.payload, None);

        let set = read("<c><hex_flasher image_path='a.hex'/><mbn_image image_path='a.mbn'/></c>")
            .unwrap();
        assert_eq!(
            set,
            SetConfig {
                programmer: None,
                payload: None,
                has_hex_flasher: true
            }
        );

        // The root element itself and elements in a namespace are not looked at.
        let set = read("<first_boot_image image_path='root.ede'><x:first_boot_image xmlns:x='urn:x' image_path='a.ede'/></first_boot_image>").unwrap();
        assert_eq!(set, SetConfig::default());

        assert!(read("").is_err());
        assert!(read("<c><first_boot_image image_path='a.ede'/>").is_err());
        assert!(read("<c/><c/>").is_err());
        // The entities of a document type declaration are known when their
        // text is plain text. The first declaration of a name counts.
        let entity = |declarations: &str, path: &str| {
            read(&format!(
                "<!DOCTYPE c [{declarations}]><c><first_boot_image image_path='{path}'/></c>"
            ))
            .map(|set| set.programmer)
        };
        assert_eq!(
            entity("<!ENTITY n 'a.ede'>", "x.ede").unwrap().as_deref(),
            Some("x.ede")
        );
        assert_eq!(
            entity("<!ENTITY n 'a.ede'>", "&n;").unwrap().as_deref(),
            Some("a.ede")
        );
        assert_eq!(
            entity(
                "<!-- <!ENTITY n 'no'> --><!ENTITY n \"sub\ta.ede\"><!ENTITY n 'b.ede'>",
                "x\\&n;"
            )
            .unwrap()
            .as_deref(),
            Some("x\\sub a.ede")
        );
        assert!(entity("<!ENTITY n SYSTEM 'file:///etc/passwd'>", "&n;").is_err());
        assert!(entity("<!ENTITY n '&#x61;.ede'>", "&n;").is_err());
        assert!(entity("<!ENTITY n '<x/>'>", "&n;").is_err());
        assert!(entity("<!ENTITY % n 'a.ede'>", "&n;").is_err());
        assert!(entity("", "&n;").is_err());
        // An entity of a million characters, used twenty times, is too much.
        let big = "a".repeat(1_000_000);
        assert!(entity(&format!("<!ENTITY n '{big}'>"), &"&n;".repeat(10)).is_ok());
        assert!(entity(&format!("<!ENTITY n '{big}'>"), &"&n;".repeat(20)).is_err());
    }
}
