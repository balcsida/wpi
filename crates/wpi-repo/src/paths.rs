//! Paths as text, put together the way `System.IO.Path` does it.
//!
//! The settings file stores paths as text, and the C# compares them as text.
//! A path that this crate stores must therefore be the same text that the
//! C# would have made of the same input, which the path type of Rust does
//! not promise: it has other rules for joining and it never changes a
//! separator. These functions follow .NET for the two families of systems.

/// Which rules a path follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// `\` and `/` separate, `C:` names a drive, paths are joined with `\`.
    Windows,
    /// Only `/` separates.
    Unix,
}

impl Style {
    /// The rules of the system this was built for.
    pub(crate) const HOST: Self = if cfg!(windows) {
        Self::Windows
    } else {
        Self::Unix
    };

    /// The separator that is put between two joined parts.
    pub(crate) fn separator(self) -> char {
        match self {
            Self::Windows => '\\',
            Self::Unix => '/',
        }
    }

    pub(crate) fn is_separator(self, character: char) -> bool {
        match self {
            Self::Windows => matches!(character, '\\' | '/'),
            Self::Unix => character == '/',
        }
    }

    /// Length of the part that names the root: `C:\`, `C:`, `\`, a share
    /// `\\server\share` or `/`.
    fn root_length(self, path: &str) -> usize {
        let bytes = path.as_bytes();
        let separator = |index: usize| {
            bytes
                .get(index)
                .is_some_and(|&byte| self.is_separator(char::from(byte)))
        };
        match self {
            Self::Unix => usize::from(separator(0)),
            Self::Windows => {
                if separator(0) && separator(1) {
                    // \\server\share: the root runs up to the second separator
                    // after the two at the start.
                    let mut index = 2;
                    let mut parts = 2;
                    while index < bytes.len() {
                        if separator(index) {
                            parts -= 1;
                            if parts == 0 {
                                break;
                            }
                        }
                        index += 1;
                    }
                    index
                } else if separator(0) {
                    1
                } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                    if separator(2) { 3 } else { 2 }
                } else {
                    0
                }
            }
        }
    }

    /// `Path.IsPathRooted`.
    fn is_rooted(self, path: &str) -> bool {
        let bytes = path.as_bytes();
        match self {
            Self::Unix => path.starts_with('/'),
            Self::Windows => {
                bytes
                    .first()
                    .is_some_and(|&byte| self.is_separator(char::from(byte)))
                    || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            }
        }
    }

    /// `Path.Combine(folder, name)`: `name` alone when it is rooted, else the
    /// two with one separator between them. Nothing is normalised.
    pub(crate) fn combine(self, folder: &str, name: &str) -> String {
        if name.is_empty() {
            return folder.to_owned();
        }
        if folder.is_empty() || self.is_rooted(name) {
            return name.to_owned();
        }
        let mut combined = String::with_capacity(folder.len() + 1 + name.len());
        combined.push_str(folder);
        let ends_with_separator = folder
            .chars()
            .next_back()
            .is_some_and(|last| self.is_separator(last));
        if !ends_with_separator {
            combined.push(self.separator());
        }
        combined.push_str(name);
        combined
    }

    /// `Path.GetDirectoryName`: the path without its last part, with every
    /// run of separators turned into one separator of the system. `None` for
    /// a root and for an empty path.
    pub(crate) fn directory_name(self, path: &str) -> Option<String> {
        let root = self.root_length(path);
        if path.len() <= root {
            return None;
        }
        let characters: Vec<(usize, char)> = path.char_indices().collect();
        let mut end = characters.len();
        // Back to the last separator, then over the separators before it.
        while end > 0 && characters[end - 1].0 >= root && !self.is_separator(characters[end - 1].1)
        {
            end -= 1;
        }
        while end > 0 && characters[end - 1].0 >= root && self.is_separator(characters[end - 1].1) {
            end -= 1;
        }
        let end = characters.get(end).map_or(path.len(), |&(index, _)| index);
        Some(self.normalize_separators(&path[..end.max(root)]))
    }

    /// `Path.GetFileName`: what follows the last separator. On Windows a
    /// drive letter with its colon counts as one.
    pub(crate) fn file_name(self, path: &str) -> &str {
        let start = path
            .char_indices()
            .rev()
            .find(|&(index, character)| {
                self.is_separator(character)
                    || (self == Self::Windows && character == ':' && index == 1)
            })
            .map(|(index, character)| index + character.len_utf8())
            .unwrap_or(0);
        &path[start..]
    }

    /// Every run of separators becomes one separator of the system. Two at
    /// the very start of a Windows path stay, because they start the name of
    /// a share.
    fn normalize_separators(self, path: &str) -> String {
        let mut normalized = String::with_capacity(path.len());
        let mut previous_was_separator = false;
        for (index, character) in path.char_indices() {
            if self.is_separator(character) {
                let second_of_share = self == Self::Windows && index == 1;
                if !previous_was_separator || second_of_share {
                    normalized.push(self.separator());
                }
                previous_was_separator = true;
            } else {
                normalized.push(character);
                previous_was_separator = false;
            }
        }
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::Style::{Unix, Windows};

    #[test]
    fn combine_like_dotnet() {
        assert_eq!(Windows.combine(r"C:\a", "b.ede"), r"C:\a\b.ede");
        assert_eq!(Windows.combine(r"C:\a\", "b.ede"), r"C:\a\b.ede");
        assert_eq!(Windows.combine("C:/a/", "b.ede"), "C:/a/b.ede");
        assert_eq!(Windows.combine("C:", "b.ede"), r"C:\b.ede");
        assert_eq!(Windows.combine(r"C:\a", r"sub\b.ede"), r"C:\a\sub\b.ede");
        assert_eq!(Windows.combine(r"C:\a", r"..\b.ede"), r"C:\a\..\b.ede");
        assert_eq!(Windows.combine(r"C:\a", "./b.ede"), r"C:\a\./b.ede");
        assert_eq!(Windows.combine(r"C:\a", r"D:\b.ede"), r"D:\b.ede");
        assert_eq!(Windows.combine(r"C:\a", r"\b.ede"), r"\b.ede");
        assert_eq!(Windows.combine(r"C:\a", ""), r"C:\a");
        assert_eq!(Windows.combine("", "b"), "b");
        assert_eq!(Unix.combine("/a", "b"), "/a/b");
        assert_eq!(Unix.combine("/a/", "b"), "/a/b");
        assert_eq!(Unix.combine("/a", "/b"), "/b");
        assert_eq!(Unix.combine("/a", r"C:\b"), r"/a/C:\b");
    }

    #[test]
    fn directory_name_like_dotnet() {
        let directory = |path| Windows.directory_name(path);
        assert_eq!(directory(r"C:\a\b\x.ede").as_deref(), Some(r"C:\a\b"));
        assert_eq!(directory("C:/a/b\\x.ede").as_deref(), Some(r"C:\a\b"));
        assert_eq!(directory(r"C:\a\\b\x.ede").as_deref(), Some(r"C:\a\b"));
        assert_eq!(directory(r"C:\a\b\\x.ede").as_deref(), Some(r"C:\a\b"));
        assert_eq!(
            directory(r"C:\a\..\b\.\x.ede").as_deref(),
            Some(r"C:\a\..\b\.")
        );
        assert_eq!(directory(r"C:\x.ede").as_deref(), Some(r"C:\"));
        assert_eq!(directory(r"C:\"), None);
        assert_eq!(directory("C:"), None);
        assert_eq!(directory("C:x.ede").as_deref(), Some("C:"));
        assert_eq!(directory(""), None);
        assert_eq!(directory("x.ede").as_deref(), Some(""));
        assert_eq!(directory(r"a\x.ede").as_deref(), Some("a"));
        assert_eq!(
            directory(r"\\server\share\a\x.ede").as_deref(),
            Some(r"\\server\share\a")
        );
        assert_eq!(
            directory(r"\\server\share\x.ede").as_deref(),
            Some(r"\\server\share")
        );
        assert_eq!(directory(r"\\server\share"), None);
        assert_eq!(
            directory(r"\\server\share\").as_deref(),
            Some(r"\\server\share")
        );
        assert_eq!(
            directory(r"\\\server\share\a\x").as_deref(),
            Some(r"\\server\share\a")
        );
        assert_eq!(
            directory("//server/share/a/x").as_deref(),
            Some(r"\\server\share\a")
        );
        assert_eq!(directory(r"C:\a\b\").as_deref(), Some(r"C:\a\b"));
        assert_eq!(directory(r"\x").as_deref(), Some(r"\"));
        assert_eq!(directory(r"\"), None);
        assert_eq!(directory("C:/"), None);
        assert_eq!(directory(r"C:\a\é\x.ede").as_deref(), Some(r"C:\a\é"));

        assert_eq!(Unix.directory_name("/a/b/x").as_deref(), Some("/a/b"));
        assert_eq!(Unix.directory_name("/a//b//x").as_deref(), Some("/a/b"));
        assert_eq!(Unix.directory_name("/x").as_deref(), Some("/"));
        assert_eq!(Unix.directory_name("/"), None);
        assert_eq!(Unix.directory_name(r"/a\b/x").as_deref(), Some(r"/a\b"));
    }

    #[test]
    fn file_name_like_dotnet() {
        assert_eq!(Windows.file_name(r"C:\a\RM-1085"), "RM-1085");
        assert_eq!(Windows.file_name("C:/a/RM-1085"), "RM-1085");
        assert_eq!(Windows.file_name(r"C:\a\"), "");
        assert_eq!(Windows.file_name("C:RM-1085"), "RM-1085");
        assert_eq!(Windows.file_name("RM-1085"), "RM-1085");
        assert_eq!(Windows.file_name(""), "");
        assert_eq!(Unix.file_name("/a/RM-1085"), "RM-1085");
        assert_eq!(Unix.file_name(r"/a\RM-1085"), r"a\RM-1085");
        assert_eq!(Windows.file_name("a:b:c"), "b:c");
    }
}
