//! Reading the partition images of a custom ROM archive.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::ArchiveEntry;
use zip::ZipArchive;

/// Name of the partition list inside an archive.
pub const PARTITIONS_XML: &str = "Partitions.xml";

/// Opens `path` as a ZIP archive, or returns `None` when it is not one.
pub fn open(path: &Path) -> std::io::Result<Option<ZipArchive<File>>> {
    Ok(ZipArchive::new(File::open(path)?).ok())
}

/// The text of `Partitions.xml` in the root of the archive, if it has one.
pub fn partitions_xml<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    if archive.index_for_name(PARTITIONS_XML).is_none() {
        return Ok(None);
    }
    let mut xml = String::new();
    archive.by_name(PARTITIONS_XML)?.read_to_string(&mut xml)?;
    Ok(Some(xml))
}

/// Lists the files of the archive with the size their partition image has
/// once it is decompressed.
///
/// A file is matched to a partition by its name without the folder, so the
/// folders inside the archive do not matter.
pub fn entries<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Vec<ArchiveEntry>, Box<dyn std::error::Error>> {
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let file = archive.by_index(index)?;
        if file.is_dir() {
            continue;
        }
        let name = file
            .name()?
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_owned();
        let stored_size = file.size();

        // A compressed partition image states its real size in its header.
        let size = PartitionImageReader::new(file)?
            .decompressed_len()
            .unwrap_or(stored_size);
        entries.push(ArchiveEntry { name, size });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use wpi_ffu::partition_image::CompressedPartitionWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn sample() -> ZipArchive<Cursor<Vec<u8>>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();

        zip.start_file(PARTITIONS_XML, options).unwrap();
        zip.write_all(b"<Partitions />").unwrap();

        zip.add_directory("images/", options).unwrap();
        zip.start_file("images/MainOS.bin", options).unwrap();
        zip.write_all(&[0u8; 0x600]).unwrap();

        let mut compressed = CompressedPartitionWriter::new(Vec::new(), 0x4000).unwrap();
        compressed.write_all(&[0u8; 0x4000]).unwrap();
        zip.start_file("Data.bin", options).unwrap();
        zip.write_all(&compressed.finish().unwrap()).unwrap();

        ZipArchive::new(Cursor::new(zip.finish().unwrap().into_inner())).unwrap()
    }

    #[test]
    fn lists_images_with_their_decompressed_size() {
        let mut archive = sample();
        let entries = entries(&mut archive).unwrap();
        let listed: Vec<(&str, u64)> = entries.iter().map(|e| (e.name.as_str(), e.size)).collect();
        assert_eq!(
            listed,
            [
                ("Partitions.xml", 14),
                ("MainOS.bin", 0x600),
                ("Data.bin", 0x4000)
            ]
        );
    }

    #[test]
    fn finds_the_partition_list() {
        let mut archive = sample();
        assert_eq!(
            partitions_xml(&mut archive).unwrap().as_deref(),
            Some("<Partitions />")
        );
    }
}
