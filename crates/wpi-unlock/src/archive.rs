//! The archive of a custom ROM: a ZIP file with partition images, raw or in
//! the compressed format of the original (`CompressedPartition`), and
//! optionally a `Partitions.xml` with a new layout.
//!
//! Nothing in the archive is trusted. The number of entries and the length
//! of `Partitions.xml` are limited, names are checked before they are used,
//! the length an image claims is checked against what it really unpacks to,
//! and no image is unpacked beyond the length that was checked against the
//! partition it goes to. Nothing is written to disk.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::ArchiveEntry;
use zip::ZipArchive;

use crate::error::{Error, Result};

/// The name of the partition list in the archive (`Archive.GetEntry`, which
/// takes the name as it is).
pub const PARTITIONS_XML: &str = "Partitions.xml";

/// The most entries an archive may have. A phone has fewer than 100
/// partitions.
pub const MAX_ENTRIES: usize = 4096;

/// The longest `Partitions.xml` that is read.
pub const MAX_PARTITIONS_XML: u64 = 1 << 20;

/// The longest name of an entry that is looked at.
const MAX_NAME: usize = 255;

/// A partition image in the root of the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomEntry {
    /// The name of the entry, such as `MainOS.bin.gz`.
    pub name: String,
    /// The partition it is for: the name up to the first dot.
    pub partition: String,
    /// The length the archive gives for the entry, unpacked from the ZIP
    /// (`ZipArchiveEntry.Length`).
    pub stored_size: u64,
    /// The length of the partition image: the length stated in the header
    /// of a compressed image, else the stored length.
    pub size: u64,
    index: usize,
}

/// A custom ROM archive, opened and checked.
pub struct RomArchive<R> {
    zip: ZipArchive<R>,
    entries: Vec<RomEntry>,
    partitions_xml: Option<String>,
}

fn bad(message: impl Into<String>) -> Error {
    Error::BadArchive(message.into())
}

fn zip_error(error: zip::result::ZipError) -> Error {
    bad(error.to_string())
}

impl RomArchive<BufReader<File>> {
    /// Opens the archive at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::new(BufReader::new(file))
    }
}

impl<R: Read + Seek> RomArchive<R> {
    /// Reads the directory of the archive and checks it.
    ///
    /// Entries in folders are left out, as the original leaves them out
    /// (`!Entry.FullName.Contains("/")`); so are those with a backslash in
    /// their name. Fails when the archive has too many entries, when the
    /// name of an entry in its root cannot be used, when two of them are
    /// for the same partition, when an entry is encrypted, and when
    /// `Partitions.xml` is too long or not text.
    pub fn new(reader: R) -> Result<Self> {
        let mut zip = ZipArchive::new(reader).map_err(zip_error)?;
        if zip.len() > MAX_ENTRIES {
            return Err(bad(format!(
                "it has {} entries; at most {MAX_ENTRIES} are taken",
                zip.len()
            )));
        }
        let mut entries: Vec<RomEntry> = Vec::new();
        let mut partitions_xml = None;
        for index in 0..zip.len() {
            let file = zip.by_index_raw(index).map_err(zip_error)?;
            let name = file.name().map_err(zip_error)?.into_owned();
            if file.is_dir() || name.contains('/') || name.contains('\\') {
                continue;
            }
            check_name(&name)?;
            if file.encrypted() {
                return Err(bad(format!("entry {name:?} is encrypted")));
            }
            let stored_size = file.size();
            drop(file);
            if name == PARTITIONS_XML {
                partitions_xml = Some(read_xml(&mut zip, index)?);
            }
            let partition = name.split('.').next().unwrap_or_default().to_owned();
            if partition.is_empty() {
                // ".bin" names no partition; the original would match it to
                // none either.
                continue;
            }
            if let Some(other) = entries
                .iter()
                .find(|entry| entry.partition.eq_ignore_ascii_case(&partition))
            {
                return Err(bad(format!(
                    "entries {:?} and {name:?} are both for partition {partition}",
                    other.name
                )));
            }
            let file = zip.by_index(index).map_err(zip_error)?;
            let size = PartitionImageReader::new(file)
                .map_err(|error| bad(format!("entry {name:?}: {error}")))?
                .decompressed_len()
                .unwrap_or(stored_size);
            entries.push(RomEntry {
                name,
                partition,
                stored_size,
                size,
                index,
            });
        }
        Ok(RomArchive {
            zip,
            entries,
            partitions_xml,
        })
    }

    /// The partition images in the root of the archive, in the order of the
    /// archive. `Partitions.xml` is one as well, for a partition named
    /// `Partitions`, as in the original.
    pub fn entries(&self) -> &[RomEntry] {
        &self.entries
    }

    /// The text of `Partitions.xml`, if the archive has one in its root.
    pub fn partitions_xml(&self) -> Option<&str> {
        self.partitions_xml.as_deref()
    }

    /// The images as `GPT.MergePartitions` looks at them.
    pub fn merge_entries(&self) -> Vec<ArchiveEntry> {
        self.entries
            .iter()
            .map(|entry| ArchiveEntry {
                name: entry.name.clone(),
                size: entry.size,
            })
            .collect()
    }

    /// The image of `entry`, unpacked. Fails when it does not unpack to
    /// exactly [`RomEntry::size`] bytes; at most one byte more is read.
    pub fn read(&mut self, entry: &RomEntry) -> Result<Vec<u8>> {
        self.read_prefix(entry, entry.size)
    }

    /// The first `length` bytes of the image of `entry`, which has to be at
    /// least that long.
    pub fn read_prefix(&mut self, entry: &RomEntry, length: u64) -> Result<Vec<u8>> {
        let whole = length == entry.size;
        let file = self.zip.by_index(entry.index).map_err(zip_error)?;
        let reader = PartitionImageReader::new(file)
            .map_err(|error| bad(format!("entry {:?}: {error}", entry.name)))?;
        let limit = if whole {
            length.saturating_add(1)
        } else {
            length
        };
        let capacity = usize::try_from(length)
            .map_err(|_| bad(format!("entry {:?} is too large", entry.name)))?;
        let mut data = Vec::new();
        data.try_reserve_exact(capacity)
            .map_err(|_| bad(format!("entry {:?} is too large to hold", entry.name)))?;
        reader
            .take(limit)
            .read_to_end(&mut data)
            .map_err(|error| bad(format!("entry {:?}: {error}", entry.name)))?;
        if data.len() as u64 != length {
            return Err(bad(format!(
                "entry {:?} unpacks to {} bytes, not the 0x{length:X} it states",
                entry.name,
                if whole && data.len() as u64 > length {
                    "more".to_owned()
                } else {
                    format!("0x{:X}", data.len())
                }
            )));
        }
        Ok(data)
    }
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(bad(format!("an entry has a name of {} bytes", name.len())));
    }
    if name.chars().any(|c| c.is_control() || c == ':') {
        return Err(bad(format!(
            "entry {name:?} has a name that cannot be used"
        )));
    }
    Ok(())
}

fn read_xml<R: Read + Seek>(zip: &mut ZipArchive<R>, index: usize) -> Result<String> {
    let file = zip.by_index(index).map_err(zip_error)?;
    if file.size() > MAX_PARTITIONS_XML {
        return Err(bad(format!(
            "{PARTITIONS_XML} is 0x{:X} bytes long; at most 0x{MAX_PARTITIONS_XML:X} are read",
            file.size()
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PARTITIONS_XML + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| bad(format!("{PARTITIONS_XML}: {error}")))?;
    if bytes.len() as u64 > MAX_PARTITIONS_XML {
        return Err(bad(format!("{PARTITIONS_XML} is longer than it states")));
    }
    // `StreamReader` drops a byte order mark.
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    String::from_utf8(text.to_vec()).map_err(|_| bad(format!("{PARTITIONS_XML} is not UTF-8")))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use wpi_ffu::partition_image::CompressedPartitionWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn archive(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn compressed(data: &[u8]) -> Vec<u8> {
        let mut writer = CompressedPartitionWriter::new(Vec::new(), data.len() as u64).unwrap();
        writer.write_all(data).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn images_in_the_root_are_listed_with_their_unpacked_length() {
        let image = vec![7u8; 0x800];
        let bytes = archive(&[
            ("Partitions.xml", b"<Partitions />".to_vec()),
            ("EFIESP.bin", vec![1u8; 0x400]),
            ("MainOS.bin.gz", compressed(&image)),
            ("extra/Data.bin", vec![2u8; 0x200]),
        ]);
        let mut rom = RomArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(rom.partitions_xml(), Some("<Partitions />"));
        let names: Vec<(String, String, u64)> = rom
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.partition.clone(), entry.size))
            .collect();
        assert_eq!(
            names,
            [
                ("Partitions.xml".into(), "Partitions".into(), 14),
                ("EFIESP.bin".into(), "EFIESP".into(), 0x400),
                ("MainOS.bin.gz".into(), "MainOS".into(), 0x800),
            ]
        );
        let main_os = rom.entries()[2].clone();
        assert!(main_os.stored_size < 0x800);
        assert_eq!(rom.read(&main_os).unwrap(), image);
        assert_eq!(rom.read_prefix(&main_os, 0x10).unwrap(), vec![7u8; 0x10]);
    }

    #[test]
    fn an_image_that_lies_about_its_length_is_refused() {
        // The header says 0x1000 bytes; there are 0x800.
        let mut header_lie = compressed(&[3u8; 0x800]);
        // The length field follows the signature, the version and the
        // header length.
        let field = 1 + "CompressedPartition".len() + 1 + 8;
        header_lie[field..field + 8].copy_from_slice(&0x1000u64.to_le_bytes());
        let bytes = archive(&[("MainOS.bin", header_lie)]);
        let mut rom = RomArchive::new(Cursor::new(bytes)).unwrap();
        let entry = rom.entries()[0].clone();
        assert_eq!(entry.size, 0x1000);
        assert!(matches!(rom.read(&entry), Err(Error::BadArchive(_))));
    }

    #[test]
    fn two_images_for_one_partition_are_refused() {
        let bytes = archive(&[
            ("MainOS.bin", vec![0u8; 0x200]),
            ("mainos.img", vec![0u8; 0x200]),
        ]);
        assert!(matches!(
            RomArchive::new(Cursor::new(bytes)),
            Err(Error::BadArchive(_))
        ));
    }

    #[test]
    fn names_that_cannot_be_used_are_refused() {
        let bytes = archive(&[("Main\u{1}OS.bin", vec![0u8; 0x200])]);
        assert!(matches!(
            RomArchive::new(Cursor::new(bytes)),
            Err(Error::BadArchive(_))
        ));
        let bytes = archive(&[("C:MainOS.bin", vec![0u8; 0x200])]);
        assert!(matches!(
            RomArchive::new(Cursor::new(bytes)),
            Err(Error::BadArchive(_))
        ));
    }

    #[test]
    fn what_is_not_an_archive_is_refused() {
        assert!(matches!(
            RomArchive::new(Cursor::new(b"not a zip file".to_vec())),
            Err(Error::BadArchive(_))
        ));
    }

    #[test]
    fn a_long_partition_list_is_refused() {
        let bytes = archive(&[(
            "Partitions.xml",
            vec![b' '; MAX_PARTITIONS_XML as usize + 1],
        )]);
        assert!(matches!(
            RomArchive::new(Cursor::new(bytes)),
            Err(Error::BadArchive(_))
        ));
    }
}
