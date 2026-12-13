//! Reading the version resource of a PE file.
//!
//! Ported from `PE.cs`. It is used to find the OS version of an image from
//! `mobilestartup.efi`.

use std::fmt;

use wpi_bytes::{le, slice, text};

use crate::{Error, Result};

/// Resource type of a version resource.
const RT_VERSION: u32 = 16;
/// Offset of `VS_FIXEDFILEINFO` inside a version resource.
const FIXED_FILE_INFO: usize = 0x28;

/// A four-part version number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Major version.
    pub major: u16,
    /// Minor version.
    pub minor: u16,
    /// Build number.
    pub build: u16,
    /// Revision.
    pub revision: u16,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}.{}.{}",
            self.major, self.minor, self.build, self.revision
        )
    }
}

fn offset(base: usize, add: usize) -> Result<usize> {
    base.checked_add(add).ok_or(Error::Pe("offset overflow"))
}

/// Returns the data of the resource at `path` in the resource section of a
/// PE file. `path` holds the numeric IDs of type, name and language.
pub fn resource<'a>(pe_file: &'a [u8], path: &[u32]) -> Result<&'a [u8]> {
    let pe_pointer = le::read_u32(pe_file, 0x3C)? as usize;
    let optional_header_size = usize::from(le::read_u16(pe_file, offset(pe_pointer, 0x14)?)?);
    let section_table = offset(pe_pointer, 0x18 + optional_header_size)?;
    let section_count = usize::from(le::read_u16(pe_file, offset(pe_pointer, 0x06)?)?);

    let mut resource_section = None;
    for index in 0..section_count {
        let entry = offset(section_table, index * 0x28)?;
        let name = text::read_ascii(pe_file, entry, 8)?;
        if name.split('\0').next() == Some(".rsrc") {
            resource_section = Some(entry);
            break;
        }
    }
    let section = resource_section.ok_or(Error::Pe("the resource section was not found"))?;

    let virtual_pointer = le::read_u32(pe_file, offset(section, 0x0C)?)?;
    let raw_pointer = le::read_u32(pe_file, offset(section, 0x14)?)?;

    let mut directory = raw_pointer as usize;
    for (level, &wanted) in path.iter().enumerate() {
        let named_count = usize::from(le::read_u16(pe_file, offset(directory, 0x0C)?)?);
        let id_count = usize::from(le::read_u16(pe_file, offset(directory, 0x0E)?)?);

        let mut next = None;
        for index in named_count..named_count + id_count {
            let entry = offset(directory, 0x10 + index * 8)?;
            if le::read_u32(pe_file, entry)? == wanted {
                next = Some(le::read_u32(pe_file, offset(entry, 4)?)?);
                break;
            }
        }
        // The C# code carries on with the same directory when nothing matches
        // and then reads something that is not the resource.
        let next = next.ok_or(Error::Pe("the resource was not found"))?;

        // The high bit marks a subdirectory. Only the last level is a leaf.
        let is_leaf = next & 0x8000_0000 == 0;
        if is_leaf != (level == path.len() - 1) {
            return Err(Error::Pe("bad resource path"));
        }
        directory = offset(raw_pointer as usize, (next & 0x7FFF_FFFF) as usize)?;
    }

    let data_rva = le::read_u32(pe_file, directory)?;
    let size = le::read_u32(pe_file, offset(directory, 4)?)? as usize;
    let data_pointer = (data_rva as usize)
        .checked_sub(virtual_pointer as usize)
        .and_then(|relative| relative.checked_add(raw_pointer as usize))
        .ok_or(Error::Pe("the resource lies outside its section"))?;
    Ok(slice(pe_file, data_pointer, size)?)
}

fn version_resource(pe_file: &[u8]) -> Result<&[u8]> {
    // Version resource 1 in US English.
    resource(pe_file, &[RT_VERSION, 1, 1033])
}

fn version_at(resource: &[u8], field: usize) -> Result<Version> {
    // Two 32-bit numbers, each stored little-endian: major.minor and build.revision.
    Ok(Version {
        major: le::read_u16(resource, field + 2)?,
        minor: le::read_u16(resource, field)?,
        build: le::read_u16(resource, field + 6)?,
        revision: le::read_u16(resource, field + 4)?,
    })
}

/// The file version from the version resource.
pub fn file_version(pe_file: &[u8]) -> Result<Version> {
    version_at(version_resource(pe_file)?, FIXED_FILE_INFO + 0x08)
}

/// The product version from the version resource.
pub fn product_version(pe_file: &[u8]) -> Result<Version> {
    version_at(version_resource(pe_file)?, FIXED_FILE_INFO + 0x10)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a minimal PE file with one `.rsrc` section that holds a version
    /// resource at type 16, name 1, language `language`.
    pub(crate) fn build_pe(file: [u16; 4], product: [u16; 4], language: u32) -> Vec<u8> {
        const PE: usize = 0x80;
        const SECTIONS: usize = PE + 0x18 + 0xE0;
        const RAW: usize = 0x400;
        const RVA: u32 = 0x3000;

        let mut pe = vec![0u8; RAW + 0x200];
        pe[..2].copy_from_slice(b"MZ");
        le::write_u32(&mut pe, 0x3C, PE as u32).unwrap();
        pe[PE..PE + 4].copy_from_slice(b"PE\0\0");
        le::write_u16(&mut pe, PE + 0x06, 2).unwrap();
        le::write_u16(&mut pe, PE + 0x14, 0xE0).unwrap();

        pe[SECTIONS..SECTIONS + 5].copy_from_slice(b".text");
        let rsrc = SECTIONS + 0x28;
        pe[rsrc..rsrc + 5].copy_from_slice(b".rsrc");
        le::write_u32(&mut pe, rsrc + 0x0C, RVA).unwrap();
        le::write_u32(&mut pe, rsrc + 0x10, 0x200).unwrap();
        le::write_u32(&mut pe, rsrc + 0x14, RAW as u32).unwrap();

        // Three directory levels with one ID entry each, then the data entry.
        let levels = [
            (0x00, 16u32, 0x8000_0020u32),
            (0x20, 1, 0x8000_0040),
            (0x40, language, 0x60),
        ];
        for (at, id, next) in levels {
            le::write_u16(&mut pe, RAW + at + 0x0E, 1).unwrap();
            le::write_u32(&mut pe, RAW + at + 0x10, id).unwrap();
            le::write_u32(&mut pe, RAW + at + 0x14, next).unwrap();
        }
        le::write_u32(&mut pe, RAW + 0x60, RVA + 0x80).unwrap();
        le::write_u32(&mut pe, RAW + 0x64, 0x5C).unwrap();

        // VS_VERSIONINFO: the fixed file info starts at 0x28.
        let info = RAW + 0x80 + FIXED_FILE_INFO;
        le::write_u32(&mut pe, info, 0xFEEF_04BD).unwrap();
        for (field, version) in [(0x08, file), (0x10, product)] {
            le::write_u16(&mut pe, info + field + 2, version[0]).unwrap();
            le::write_u16(&mut pe, info + field, version[1]).unwrap();
            le::write_u16(&mut pe, info + field + 6, version[2]).unwrap();
            le::write_u16(&mut pe, info + field + 4, version[3]).unwrap();
        }
        pe
    }

    #[test]
    fn reads_file_and_product_version() {
        let pe = build_pe([6, 3, 9600, 16384], [10, 0, 10586, 318], 1033);
        assert_eq!(file_version(&pe).unwrap().to_string(), "6.3.9600.16384");
        assert_eq!(product_version(&pe).unwrap().to_string(), "10.0.10586.318");
        assert_eq!(resource(&pe, &[16, 1, 1033]).unwrap().len(), 0x5C);
    }

    #[test]
    fn reports_missing_resources() {
        let pe = build_pe([1, 2, 3, 4], [1, 2, 3, 4], 1031);
        assert!(matches!(
            product_version(&pe),
            Err(Error::Pe("the resource was not found"))
        ));
        // A path that stops at a directory, and one that goes past a leaf.
        assert!(matches!(
            resource(&pe, &[16, 1]),
            Err(Error::Pe("bad resource path"))
        ));

        let mut no_rsrc = pe.clone();
        let name = 0x80 + 0x18 + 0xE0 + 0x28;
        no_rsrc[name..name + 5].copy_from_slice(b".data");
        assert!(matches!(
            product_version(&no_rsrc),
            Err(Error::Pe("the resource section was not found"))
        ));
    }

    #[test]
    fn truncated_files_are_errors() {
        let pe = build_pe([1, 2, 3, 4], [5, 6, 7, 8], 1033);
        for len in [0, 0x3C, 0x90, 0x200, 0x410, 0x470, 0x4A0] {
            assert!(product_version(&pe[..len]).is_err(), "length {len:#x}");
        }
        let mut wild = pe.clone();
        le::write_u32(&mut wild, 0x3C, u32::MAX).unwrap();
        assert!(product_version(&wild).is_err());
    }
}
