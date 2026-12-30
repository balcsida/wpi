//! The FFU images that the Windows Device Recovery Tool (WDRT) downloaded.
//!
//! It keeps them in `Products\<product type>` below its packages folder,
//! which the user can change in its settings. The names and places are those
//! of WDRT 3.17.

use std::path::{Path, PathBuf};

use crate::config::FfuEntry;
use crate::xml::{self, Node, Reader};
use crate::{Locations, Result, identify_ffu};

/// What is in a folder; nothing when it cannot be read.
fn entries(folder: PathBuf) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

/// The FFU images that the Windows Device Recovery Tool downloaded: those in
/// the folder that the user chose in it, then those in its own folder, where
/// earlier downloads stay. An image that cannot be read, such as an
/// unfinished download, is left out.
pub fn wdrt_ffus(places: &Locations) -> Vec<FfuEntry> {
    product_folders(places)
        .into_iter()
        .flat_map(|folder| {
            let mut paths: Vec<PathBuf> = entries(folder)
                .flat_map(entries)
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ffu"))
                })
                .collect();
            // The names hold the firmware version: the newest of a product
            // is first.
            paths.sort_by(|a, b| b.cmp(a));
            paths
        })
        .filter_map(|path| {
            let path = path.to_str()?;
            let identity = identify_ffu(path).ok()?;
            Some(FfuEntry {
                platform_id: Some(identity.platform_id),
                firmware_version: identity.firmware_version,
                os_version: Some(identity.os_version),
                path: Some(path.to_owned()),
            })
        })
        .collect()
}

/// The folders that hold a folder per product type.
fn product_folders(places: &Locations) -> Vec<PathBuf> {
    let chosen = places.wdrt_settings_folder.as_deref().and_then(|folder| {
        let text = std::fs::read(newest_settings(folder)?).ok()?;
        chosen_folder(&xml::decode_strict(&text).ok()?.0).ok()?
    });
    let mut folders: Vec<PathBuf> = chosen
        .map(|folder| folder.join("Products"))
        .into_iter()
        .chain(places.wdrt_ffu_folder.clone())
        .collect();
    folders.dedup();
    folders
}

/// The settings file that was written last. .NET keeps one per version of a
/// program, in `<program>_Url_<hash>\<version>`, and a new version starts
/// with the settings of the one before.
fn newest_settings(folder: &Path) -> Option<PathBuf> {
    entries(folder.to_owned())
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("WindowsDeviceRecoveryTool")
            })
        })
        .flat_map(entries)
        .filter_map(|version| {
            let file = version.join("user.config");
            let written = file.metadata().ok()?.modified().ok()?;
            Some((written, file))
        })
        .max()
        .map(|(_, file)| file)
}

/// The packages folder in the text of a settings file, when the user chose
/// one and did not turn it off again.
fn chosen_folder(text: &str) -> Result<Option<PathBuf>> {
    let mut reader = Reader::new(text, true)?;
    let (mut enabled, mut folder) = (false, String::new());
    let mut setting = None;
    loop {
        match reader.next()? {
            Node::Eof => break,
            Node::Start(element) if element.is("setting") => {
                setting = element.attribute("name").map(str::to_owned);
            }
            Node::Start(element) if element.is("value") => match setting.as_deref() {
                Some("CustomPackagesPathEnabled") => {
                    enabled = reader.read_text(&element)?.eq_ignore_ascii_case("true");
                }
                Some("PackagesPath") => folder = reader.read_text(&element)?,
                _ => {}
            },
            _ => {}
        }
    }
    Ok((enabled && !folder.trim().is_empty()).then(|| folder.into()))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::Os;

    /// A settings file as WDRT 3.17 writes it, with fewer settings.
    fn settings(enabled: &str, folder: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<configuration>
    <userSettings>
        <Microsoft.WindowsDeviceRecoveryTool.Properties.Settings>
            <setting name="Login" serializeAs="String">
                <value />
            </setting>
            <setting name="RememberedUsergroups" serializeAs="Xml">
                <value>
                    <ArrayOfString xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
                        <string>a</string>
                    </ArrayOfString>
                </value>
            </setting>
            <setting name="CustomPackagesPathEnabled" serializeAs="String">
                <value>{enabled}</value>
            </setting>
            <setting name="PackagesPath" serializeAs="String">
                {folder}
            </setting>
        </Microsoft.WindowsDeviceRecoveryTool.Properties.Settings>
    </userSettings>
</configuration>"#
        )
    }

    #[test]
    fn the_folder_counts_when_it_is_turned_on() {
        let read = |enabled, folder| chosen_folder(&settings(enabled, folder)).unwrap();
        let value = r"<value>D:\Phones &amp; more</value>";
        assert_eq!(
            read("True", value),
            Some(PathBuf::from(r"D:\Phones & more"))
        );
        assert_eq!(read("False", value), None);
        assert_eq!(read("True", "<value />"), None);
        assert_eq!(chosen_folder("<configuration />").unwrap(), None);
        assert!(chosen_folder("<configuration>").is_err());
    }

    #[test]
    fn the_newest_settings_are_read_and_the_own_folder_stays() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let places = Locations::find_for(Os::Windows, |name| {
            Some(root.join(name).to_str().unwrap().to_owned())
        })
        .unwrap();
        let own = root
            .join("ALLUSERSPROFILE")
            .join("Microsoft")
            .join("Packages")
            .join("Products");
        // Without settings.
        assert_eq!(product_folders(&places), std::slice::from_ref(&own));

        let write = |program: &str, version: &str, age: u64, text: &str| {
            let folder = root.join("LOCALAPPDATA").join("Microsoft").join(program);
            let folder = folder.join(version);
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("user.config");
            std::fs::write(&file, text).unwrap();
            let written = SystemTime::now() - Duration::from_secs(age);
            let file = std::fs::File::options().write(true).open(file).unwrap();
            file.set_modified(written).unwrap();
        };
        let chosen = |name: &str| {
            let folder = root.join(name);
            settings("True", &format!("<value>{}</value>", folder.display()))
        };
        let wdrt = "WindowsDeviceRecoveryTool_Url_hash";
        write(wdrt, "3.17.0.0", 200, &chosen("new"));
        write(wdrt, "3.9.0.0", 300, &chosen("old"));
        write("Another_Url_x", "1.0.0.0", 100, &chosen("another"));
        assert_eq!(
            product_folders(&places),
            [root.join("new").join("Products"), own.clone()]
        );

        // Settings that cannot be read do not hide the own folder.
        write(wdrt, "3.18.0.0", 50, "<configuration>");
        assert_eq!(product_folders(&places), [own]);
    }
}
