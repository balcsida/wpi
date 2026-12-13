use wpi_bytes::{Guid, align, pattern, slice, slice_mut};

use crate::cs::{self, MAX_ARRAY_LENGTH, at};
use crate::{Error, Image, Result, lzma};

/// Size of the header of a file in a firmware volume.
const FILE_HEADER_SIZE: u32 = 0x18;

/// Number of bytes of a file header that its checksum covers: all but the
/// last one, the state of the file.
const HEADER_CHECKSUM_SIZE: u32 = FILE_HEADER_SIZE - 1;

/// File type of a file that holds a firmware volume (`EFI_FV_FILETYPE_FIRMWARE_VOLUME_IMAGE`).
const FILE_TYPE_VOLUME_IMAGE: u8 = 0x0B;

/// File attribute that says the file has a checksum over its body (`FFS_ATTRIB_CHECKSUM`).
const FILE_ATTRIBUTE_CHECKSUM: u8 = 0x40;

/// Section type `EFI_SECTION_GUID_DEFINED`, which wraps the compressed volume.
const SECTION_GUID_DEFINED: u8 = 0x02;

/// Section type `EFI_SECTION_PE32`.
const SECTION_PE32: u8 = 0x10;

/// Section type `EFI_SECTION_USER_INTERFACE`, which holds the name of a file.
const SECTION_USER_INTERFACE: u8 = 0x15;

/// Section type `EFI_SECTION_FIRMWARE_VOLUME_IMAGE`.
const SECTION_VOLUME_IMAGE: u8 = 0x17;

/// Section type `EFI_SECTION_RAW`.
const SECTION_RAW: u8 = 0x19;

/// Bit of the volume attributes that says erased flash reads as ones (`EFI_FVB_ERASE_POLARITY`).
const ERASE_POLARITY: u32 = 0x0000_0800;

/// Name of the first file that [`Uefi::patch`] changes.
const SECURITY_DXE: &str = "SecurityDxe";

/// Name of the second file that [`Uefi::patch`] changes.
const SECURITY_SERVICES_DXE: &str = "SecurityServicesDxe";

/// Start of the function in SecurityDxe that is made to return zero. ARM code.
const SECURITY_DXE_PATTERN: [u8; 24] = [
    0xF0, 0x41, 0x2D, 0xE9, 0xFF, 0xFF, 0xB0, 0xE1, 0x28, 0xD0, 0x4D, 0xE2, 0xFF, 0xFF, 0xA0, 0xE1,
    0x00, 0x00, 0xFF, 0x13, 0x20, 0xFF, 0xA0, 0xE3,
];

/// Wildcards of [`SECURITY_DXE_PATTERN`]: zero must match, anything else matches any byte.
const SECURITY_DXE_MASK: [u8; 24] = [
    0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00,
    0x00, 0x00, 0xFF, 0x00, 0x00, 0xFF, 0x00, 0x00,
];

/// `MOV R0, #0` and `BX LR`, written over the start of [`SECURITY_DXE_PATTERN`].
const SECURITY_DXE_PATCH: [u8; 8] = [0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1];

/// First test-and-branch in SecurityServicesDxe whose `BEQ` becomes a `B`.
const SECURITY_SERVICES_DXE_PATTERN_1: [u8; 12] = [
    0x10, 0xFF, 0xFF, 0xE5, 0x80, 0xFF, 0x10, 0xE3, 0xFF, 0xFF, 0xFF, 0x0A,
];

/// Second test-and-branch in SecurityServicesDxe whose `BEQ` becomes a `B`.
const SECURITY_SERVICES_DXE_PATTERN_2: [u8; 12] = [
    0x11, 0xFF, 0xFF, 0xE5, 0x40, 0xFF, 0x10, 0xE3, 0xFF, 0xFF, 0xFF, 0x0A,
];

/// Wildcards of both SecurityServicesDxe patterns.
const SECURITY_SERVICES_DXE_MASK: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0x00, 0x00, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0x00,
];

/// Offset in a SecurityServicesDxe pattern of the condition byte of the branch.
const BRANCH_CONDITION_OFFSET: usize = 0x0B;

/// Condition byte of an unconditional ARM branch.
const BRANCH_ALWAYS: u8 = 0xEA;

/// One file of the inner volume, `EFI` in the C# code.
///
/// All offsets are positions in the decompressed volume,
/// [`Uefi::decompressed_image`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EfiFile {
    /// GUID of the file, the first 16 bytes of its header.
    pub guid: Guid,
    /// Text of the user interface section of the file, without trailing NUL
    /// characters and spaces. `None` when the file has no such section.
    pub name: Option<String>,
    /// File type from the file header.
    pub file_type: u8,
    /// Size in bytes of the body of the PE32 or raw section, zero when the
    /// file has none. Not updated by [`Uefi::replace_file`].
    pub size: u32,
    /// Offset of the file header.
    pub file_offset: u32,
    /// Offset of the header of the PE32 or raw section, zero when the file has none.
    pub section_offset: u32,
    /// Offset of the body of the PE32 or raw section, zero when the file has none.
    pub binary_offset: u32,
}

/// Where the parts of the image are, the private fields of the C# `UEFI` class.
///
/// Offsets are positions in [`Uefi::binary`], except for the two that are
/// named after the decompressed volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Byte that fills unused space: 0xFF when the outer volume has the erase
    /// polarity bit set, 0x00 otherwise.
    pub padding_byte: u8,
    /// Offset of the header of the outer volume, 0x28 before the text `_FVH`.
    pub volume_header_offset: u32,
    /// Size of the outer volume, the low half of the size in its header.
    pub volume_size: u32,
    /// Size of the header of the outer volume.
    pub volume_header_size: u16,
    /// Offset of the header of the file that holds the compressed volume.
    pub file_header_offset: u32,
    /// Offset of the header of the section that holds the compressed volume.
    pub section_header_offset: u32,
    /// Offset of the LZMA stream.
    pub compressed_offset: u32,
    /// Size of the LZMA stream. Changed by [`Uefi::rebuild`].
    pub compressed_size: u32,
    /// Offset in the decompressed volume of the header of the section that holds the inner volume.
    pub decompressed_volume_section_header_offset: u32,
    /// Offset in the decompressed volume of the header of the inner volume.
    pub decompressed_volume_header_offset: u32,
}

/// The UEFI partition image of a Lumia phone: a Qualcomm image header, a
/// firmware volume, and in it an LZMA-compressed inner volume with the EFI
/// files.
#[derive(Debug, Clone)]
pub struct Uefi {
    binary: Vec<u8>,
    decompressed: Vec<u8>,
    files: Vec<EfiFile>,
    layout: Layout,
}

impl Uefi {
    /// Parses the image of a UEFI partition.
    ///
    /// This follows the constructor of the C# `UEFI` class step by step,
    /// including what it does not check and where its arithmetic is off:
    ///
    /// - The outer volume is expected 0x28 bytes before the first `_FVH` in
    ///   the image.
    /// - Sections of the decompressed data are aligned relative to the offset
    ///   of the outer file body, not to the start of the decompressed data.
    /// - A file that ends exactly at the end of the inner volume is not listed.
    /// - A file without sections is parsed as if a section followed its header.
    pub fn parse(binary: &[u8]) -> Result<Self> {
        if binary.len() > MAX_ARRAY_LENGTH {
            return Err(Error::TooLarge);
        }

        let signature =
            pattern::find_ascii(binary, "_FVH").ok_or(Error::VolumeSignatureNotFound)?;
        let signature = u32::try_from(signature).map_err(|_| Error::TooLarge)?;
        let volume_header_offset = signature.wrapping_sub(0x28);

        if !verify_volume_checksum(binary, volume_header_offset)? {
            return Err(Error::VolumeChecksum {
                image: Image::Binary,
                offset: volume_header_offset,
            });
        }

        // The size is a 64-bit field. The C# code reads its low half.
        let volume_size = cs::read_u32(binary, volume_header_offset.wrapping_add(0x20))?;
        let volume_header_size = cs::read_u16(binary, volume_header_offset.wrapping_add(0x30))?;
        let attributes = cs::read_u32(binary, volume_header_offset.wrapping_add(0x2C))?;
        let padding_byte = if attributes & ERASE_POLARITY > 0 {
            0xFF
        } else {
            0x00
        };

        // In the volume, look for a file that holds a firmware volume.
        let files_base = volume_header_offset.wrapping_add(u32::from(volume_header_size));
        let volume_end = volume_header_offset.wrapping_add(volume_size);
        let mut file_header_offset = files_base;
        let file_size = loop {
            if !verify_file_checksum(binary, file_header_offset)? {
                return Err(Error::FileChecksum {
                    image: Image::Binary,
                    offset: file_header_offset,
                });
            }
            let file_type = cs::read_u8(binary, file_header_offset.wrapping_add(0x12))?;
            let file_size = cs::read_u24(binary, file_header_offset.wrapping_add(0x14))?;
            if file_type == FILE_TYPE_VOLUME_IMAGE {
                break file_size;
            }

            // Files are aligned to 8 bytes in the body of the volume.
            let next = align(files_base, file_header_offset.wrapping_add(file_size), 8);
            if next >= volume_end {
                return Err(Error::VolumeImageFileNotFound);
            }
            if next == file_header_offset {
                return Err(Error::EndlessLoop {
                    image: Image::Binary,
                    offset: file_header_offset,
                });
            }
            file_header_offset = next;
        };

        // In the file, look for a GUID-defined section.
        let sections_base = file_header_offset.wrapping_add(FILE_HEADER_SIZE);
        let file_end = file_header_offset.wrapping_add(file_size);
        let mut section_header_offset = sections_base;
        let (section_size, section_header_size) = loop {
            let section_type = cs::read_u8(binary, section_header_offset.wrapping_add(0x03))?;
            let section_size = cs::read_u24(binary, section_header_offset)?;
            if section_type == SECTION_GUID_DEFINED {
                let header_size = cs::read_u16(binary, section_header_offset.wrapping_add(0x14))?;
                break (section_size, header_size);
            }

            // Sections are aligned to 4 bytes in the body of the file.
            let next = align(
                sections_base,
                section_header_offset.wrapping_add(section_size),
                4,
            );
            if next >= file_end {
                return Err(Error::CompressedSectionNotFound);
            }
            if next == section_header_offset {
                return Err(Error::EndlessLoop {
                    image: Image::Binary,
                    offset: section_header_offset,
                });
            }
            section_header_offset = next;
        };

        let compressed_offset = section_header_offset.wrapping_add(u32::from(section_header_size));
        let compressed_size = section_size.wrapping_sub(u32::from(section_header_size));
        let decompressed =
            lzma::decompress(slice(binary, at(compressed_offset), at(compressed_size))?)?;

        // The decompressed data has sections at its root. One holds the inner volume.
        let mut inner_section_offset = 0u32;
        loop {
            let section_type = cs::read_u8(&decompressed, inner_section_offset.wrapping_add(0x03))?;
            let section_size = cs::read_u24(&decompressed, inner_section_offset)?;
            // The C# code reads a header size here that it never uses, and
            // fails when the data ends before it.
            cs::read_u16(&decompressed, inner_section_offset.wrapping_add(0x14))?;
            if section_type == SECTION_VOLUME_IMAGE {
                break;
            }

            // The base of this alignment is an offset in the outer image. It
            // has no meaning for the decompressed data, but the C# code uses it.
            let next = align(
                sections_base,
                inner_section_offset.wrapping_add(section_size),
                4,
            );
            if i64::from(next) >= cs::len_i64(&decompressed) {
                return Err(Error::InnerVolumeNotFound);
            }
            if next == inner_section_offset {
                return Err(Error::EndlessLoop {
                    image: Image::Decompressed,
                    offset: inner_section_offset,
                });
            }
            inner_section_offset = next;
        }

        let inner_volume_offset = inner_section_offset.wrapping_add(4);
        let magic = slice(&decompressed, at(inner_volume_offset.wrapping_add(0x28)), 4)?;
        if magic != b"_FVH" {
            return Err(Error::InnerVolumeSignature);
        }
        if !verify_volume_checksum(&decompressed, inner_volume_offset)? {
            return Err(Error::VolumeChecksum {
                image: Image::Decompressed,
                offset: inner_volume_offset,
            });
        }

        // Read as a signed value by the C# code, and then added to an unsigned
        // offset, which makes the sum a 64-bit signed value.
        let inner_volume_size =
            cs::read_i32(&decompressed, inner_volume_offset.wrapping_add(0x20))?;
        let inner_header_size =
            cs::read_u16(&decompressed, inner_volume_offset.wrapping_add(0x30))?;
        let inner_volume_end = i64::from(inner_volume_offset) + i64::from(inner_volume_size);

        // The files in the inner volume are the EFI files.
        let inner_files_base = inner_volume_offset.wrapping_add(u32::from(inner_header_size));
        let mut file_offset = inner_files_base;
        let mut files = Vec::new();
        loop {
            if i64::from(file_offset.wrapping_add(FILE_HEADER_SIZE)) >= inner_volume_end {
                break;
            }

            // A header of padding bytes only is the start of the free space.
            let mut content_found = false;
            for i in 0..FILE_HEADER_SIZE {
                let position = i64::from(file_offset) + i64::from(i);
                if cs::get(&decompressed, position)? != padding_byte {
                    content_found = true;
                    break;
                }
            }
            if !content_found {
                break;
            }

            let file_size = cs::read_u24(&decompressed, file_offset.wrapping_add(0x14))?;
            if i64::from(file_offset.wrapping_add(file_size)) >= inner_volume_end {
                break;
            }

            if !verify_file_checksum(&decompressed, file_offset)? {
                return Err(Error::FileChecksum {
                    image: Image::Decompressed,
                    offset: file_offset,
                });
            }

            let mut file = EfiFile {
                guid: Guid::EMPTY,
                name: None,
                file_type: cs::read_u8(&decompressed, file_offset.wrapping_add(0x12))?,
                size: 0,
                file_offset,
                section_offset: 0,
                binary_offset: 0,
            };
            file.guid = Guid::read(&decompressed, at(file_offset))?;

            // Sections of the file. Not all section headers of the UEFI
            // specification are 4 bytes long, but those in the files of Windows
            // Phone are.
            let file_sections_base = file_offset.wrapping_add(FILE_HEADER_SIZE);
            let file_end = file_offset.wrapping_add(file_size);
            let mut section_offset = file_sections_base;
            loop {
                let section_type = cs::read_u8(&decompressed, section_offset.wrapping_add(0x03))?;
                let section_size = cs::read_u24(&decompressed, section_offset)?;

                if section_type == SECTION_USER_INTERFACE {
                    file.name = Some(read_name(
                        &decompressed,
                        section_offset.wrapping_add(0x04),
                        section_size.wrapping_sub(0x04),
                    )?);
                } else if section_type == SECTION_PE32 || section_type == SECTION_RAW {
                    file.section_offset = section_offset;
                    file.binary_offset = section_offset.wrapping_add(0x04);
                    file.size = section_size.wrapping_sub(0x04);
                }

                let next = align(
                    file_sections_base,
                    section_offset.wrapping_add(section_size),
                    4,
                );
                if next >= file_end {
                    break;
                }
                if next == section_offset {
                    return Err(Error::EndlessLoop {
                        image: Image::Decompressed,
                        offset: section_offset,
                    });
                }
                section_offset = next;
            }

            let next = align(inner_files_base, file_offset.wrapping_add(file_size), 8);
            files.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
            files.push(file);
            if i64::from(next) >= inner_volume_end {
                break;
            }
            if next == file_offset {
                return Err(Error::EndlessLoop {
                    image: Image::Decompressed,
                    offset: file_offset,
                });
            }
            file_offset = next;
        }

        Ok(Uefi {
            binary: cs::copy(binary)?,
            decompressed,
            files,
            layout: Layout {
                padding_byte,
                volume_header_offset,
                volume_size,
                volume_header_size,
                file_header_offset,
                section_header_offset,
                compressed_offset,
                compressed_size,
                decompressed_volume_section_header_offset: inner_section_offset,
                decompressed_volume_header_offset: inner_volume_offset,
            },
        })
    }

    /// The image: the one that was parsed, or after [`rebuild`](Self::rebuild)
    /// the one that was built last. `UEFI.Binary` in the C# code.
    pub fn binary(&self) -> &[u8] {
        &self.binary
    }

    /// The decompressed data of the compressed section: a section header, and
    /// in that section the inner volume with the EFI files.
    pub fn decompressed_image(&self) -> &[u8] {
        &self.decompressed
    }

    /// The files of the inner volume in the order in which they are stored.
    /// `UEFI.EFIs` in the C# code.
    pub fn files(&self) -> &[EfiFile] {
        &self.files
    }

    /// Where the parts of the image are.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Finds the first file whose name or whose GUID, written like
    /// `d5b5a1c8-1e9b-4b2e-8c1a-0f3e5a7c9d11`, equals `name`. Case is ignored.
    ///
    /// The C# code compares with `StringComparison.CurrentCultureIgnoreCase`.
    /// This compares the lowercase forms, which is the same for the ASCII
    /// names in these images unless the culture of the C# process has other
    /// casing rules for them, as Turkish has for the letter i.
    ///
    /// A comparison by culture also skips characters that have no weight in
    /// sorting, such as control characters. A damaged name like
    /// `SecurityDxe\u{80}` is `SecurityDxe` to the C# code, and not to this.
    pub fn find_file(&self, name: &str) -> Option<&EfiFile> {
        self.files.iter().find(|file| file.is_called(name))
    }

    fn read_file(&self, file: &EfiFile) -> Result<Vec<u8>> {
        cs::copy(slice(
            &self.decompressed,
            at(file.binary_offset),
            at(file.size),
        )?)
    }

    /// Returns the body of the PE32 or raw section of the file that
    /// [`find_file`](Self::find_file) finds for `name`, or `None` when there
    /// is no such file. `UEFI.GetFile(string)` in the C# code.
    ///
    /// The result is empty for a file without such a section. It is an error
    /// when the size in the section header points outside the volume.
    pub fn file(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.find_file(name)
            .map(|file| self.read_file(file))
            .transpose()
    }

    /// Like [`file`](Self::file), for the first file with this GUID.
    /// `UEFI.GetFile(Guid)` in the C# code.
    pub fn file_by_guid(&self, guid: Guid) -> Result<Option<Vec<u8>>> {
        self.files
            .iter()
            .find(|file| file.guid == guid)
            .map(|file| self.read_file(file))
            .transpose()
    }

    /// Replaces the body of the PE32 or raw section of the file that
    /// [`find_file`](Self::find_file) finds for `name`, and fixes the checksums
    /// of the file and of the inner volume. `UEFI.ReplaceFile` in the C# code.
    ///
    /// When the new body, rounded up to 4 bytes, is as long as the old one, it
    /// is written in place. That is what [`patch`](Self::patch) relies on.
    ///
    /// Otherwise the decompressed volume is rebuilt with the rest moved, as
    /// the C# code does it. That code has mistakes, which are kept, so the
    /// sizes in the result are right only when the old file size is a multiple
    /// of 8 and the size of the body changes by a multiple of 8:
    ///
    /// - The padding after the file is written 0x1C bytes or more past its
    ///   place, where the rest of the volume then overwrites it, or where the
    ///   buffer has ended. The real padding stays zero.
    /// - The sizes of the section, the file, the volume and the section around
    ///   the volume all change by the same amount, the change of the padded
    ///   file size, plus twice the old padding of the file. The offsets of the
    ///   files that follow change by that amount as well.
    /// - The block map in the header of the volume keeps the old size.
    /// - [`EfiFile::size`] keeps the old size, in both cases.
    ///
    /// After an error the volume can be left partly changed, as in the C# code.
    pub fn replace_file(&mut self, name: &str, binary: &[u8]) -> Result<()> {
        let file = self
            .find_file(name)
            .ok_or_else(|| Error::FileNotFound(name.to_owned()))?
            .clone();
        if binary.len() > MAX_ARRAY_LENGTH {
            return Err(Error::TooLarge);
        }
        let padding_byte = self.layout.padding_byte;
        let volume_header_offset = self.layout.decompressed_volume_header_offset;
        let volume_section_offset = self.layout.decompressed_volume_section_header_offset;

        let old_binary_size = file.size;
        let new_binary_size = cs::len_u32(binary);

        let old_section_padding = align(0, old_binary_size, 4).wrapping_sub(old_binary_size);
        let new_section_padding = align(0, new_binary_size, 4).wrapping_sub(new_binary_size);

        let old_file_size = cs::read_u24(&self.decompressed, file.file_offset.wrapping_add(0x14))?;
        let new_file_size = old_file_size
            .wrapping_sub(old_binary_size)
            .wrapping_sub(old_section_padding)
            .wrapping_add(new_binary_size)
            .wrapping_add(new_section_padding);

        let old_file_padding = align(0, old_file_size, 8).wrapping_sub(old_file_size);
        let new_file_padding = align(0, new_file_size, 8).wrapping_sub(new_file_size);

        if old_binary_size.wrapping_add(old_section_padding)
            != new_binary_size.wrapping_add(new_section_padding)
        {
            // An `int` minus `uint` values: the C# code computes this as `long`.
            let new_length = cs::len_i64(&self.decompressed)
                - i64::from(old_file_size)
                - i64::from(old_file_padding)
                + i64::from(new_file_size)
                + i64::from(new_file_padding);
            if new_length < 0 {
                return Err(Error::NegativeRange(new_length));
            }
            let new_length = usize::try_from(new_length)
                .ok()
                .filter(|&length| length <= MAX_ARRAY_LENGTH)
                .ok_or(Error::TooLarge)?;
            let mut new_image = cs::zeroed(new_length)?;

            // Copy the head of the volume and of the file.
            cs::block_copy(
                &self.decompressed,
                0,
                &mut new_image,
                0,
                file.binary_offset as i32,
            )?;

            // Copy the new binary.
            cs::block_copy(
                binary,
                0,
                &mut new_image,
                file.binary_offset as i32,
                cs::len_i32(binary),
            )?;

            // Insert the padding of the section.
            for i in 0..new_section_padding {
                let position =
                    i64::from(file.binary_offset.wrapping_add(new_binary_size)) + i64::from(i);
                cs::set(&mut new_image, position, padding_byte)?;
            }

            // Copy the tail of the file.
            cs::block_copy(
                &self.decompressed,
                file.binary_offset
                    .wrapping_add(old_binary_size)
                    .wrapping_add(old_section_padding) as i32,
                &mut new_image,
                file.binary_offset
                    .wrapping_add(new_binary_size)
                    .wrapping_add(new_section_padding) as i32,
                file.file_offset
                    .wrapping_add(old_file_size)
                    .wrapping_sub(file.binary_offset)
                    .wrapping_sub(old_binary_size)
                    .wrapping_sub(old_section_padding) as i32,
            )?;

            // Insert the padding of the file. The C# code counts from the
            // offset of the binary where it means the offset of the file.
            for i in 0..new_file_padding {
                let position =
                    i64::from(file.binary_offset.wrapping_add(new_file_size)) + i64::from(i);
                cs::set(&mut new_image, position, padding_byte)?;
            }

            // Copy the tail of the volume.
            let tail_size = cs::len_i64(&self.decompressed)
                - i64::from(file.file_offset)
                - i64::from(old_file_size)
                - i64::from(old_file_padding);
            cs::block_copy(
                &self.decompressed,
                file.file_offset
                    .wrapping_add(old_file_size)
                    .wrapping_add(old_file_padding) as i32,
                &mut new_image,
                file.file_offset
                    .wrapping_add(new_file_size)
                    .wrapping_add(new_file_padding) as i32,
                tail_size as i32,
            )?;

            // The C# code subtracts the old padding where it means to add it.
            let new_offset = (new_file_size.wrapping_add(new_file_padding) as i32)
                .wrapping_sub(old_file_size.wrapping_sub(old_file_padding) as i32);
            // Adding the `int` to a `uint` and cutting the `long` result to
            // 32 bits is a wrapping addition of its bit pattern.
            let delta = new_offset as u32;

            // Fix the size of the section.
            let size = cs::read_u24(&new_image, file.section_offset)?.wrapping_add(delta);
            cs::write_u24(&mut new_image, file.section_offset, size)?;

            // Fix the size of the file.
            let position = file.file_offset.wrapping_add(0x14);
            let size = cs::read_u24(&new_image, position)?.wrapping_add(delta);
            cs::write_u24(&mut new_image, position, size)?;

            // Fix the size of the volume, the low half of a 64-bit field.
            let position = volume_header_offset.wrapping_add(0x20);
            let size = cs::read_u32(&new_image, position)?.wrapping_add(delta);
            cs::write_u32(&mut new_image, position, size)?;

            // Fix the size of the section that holds the volume.
            let size = cs::read_u24(&new_image, volume_section_offset)?.wrapping_add(delta);
            cs::write_u24(&mut new_image, volume_section_offset, size)?;

            self.decompressed = new_image;

            // Move the files that follow.
            for other in &mut self.files {
                if other.file_offset > file.file_offset {
                    other.file_offset = other.file_offset.wrapping_add(delta);
                    other.section_offset = other.section_offset.wrapping_add(delta);
                    other.binary_offset = other.binary_offset.wrapping_add(delta);
                }
            }
        } else {
            cs::block_copy(
                binary,
                0,
                &mut self.decompressed,
                file.binary_offset as i32,
                cs::len_i32(binary),
            )?;
            for i in 0..new_section_padding {
                let position = i64::from(file.binary_offset) + cs::len_i64(binary) + i64::from(i);
                cs::set(&mut self.decompressed, position, padding_byte)?;
            }
        }

        calculate_file_checksum(&mut self.decompressed, file.file_offset)?;
        calculate_volume_checksum(&mut self.decompressed, volume_header_offset)?;
        Ok(())
    }

    /// Compresses the decompressed volume and builds the image around it.
    /// `UEFI.Rebuild` in the C# code. See
    /// [`rebuild_with_compressed`](Self::rebuild_with_compressed) for what the
    /// image looks like.
    ///
    /// The compressed bytes come from another encoder than that of the C# code
    /// and can differ in length, and with them everything that follows them in
    /// the volume. The rest is the same.
    pub fn rebuild(&mut self) -> Result<Vec<u8>> {
        let compressed = lzma::compress(&self.decompressed)?;
        self.rebuild_with_compressed(&compressed)
    }

    /// Builds the image around an LZMA stream that the caller has compressed
    /// from [`decompressed_image`](Self::decompressed_image). This is
    /// `UEFI.Rebuild` after its call of `LZMA.Compress`, so with the stream of
    /// the C# encoder the result is that of the C# code, byte for byte.
    ///
    /// The new image is as long as the old one and becomes [`binary`](Self::binary):
    ///
    /// - The Qualcomm header at the start no longer refers to a signature and
    ///   certificates: the image size at 0x10 becomes the code size from 0x14,
    ///   and the four fields from 0x18 to 0x27 become zero. These offsets are
    ///   absolute, whatever the place of the volume is.
    /// - The compressed section, its file and the volume header get the new
    ///   sizes and checksums. A file with a fixed checksum gets 0xAA.
    /// - What follows the file in the volume is moved, and the volume keeps
    ///   its size: its end is cut off, or filled with the padding byte. Nothing
    ///   checks that only free space is cut off. A stream that is longer than
    ///   the old one by more than the free space silently costs the end of
    ///   the last file. It is an error only when the file with the stream
    ///   itself no longer fits.
    /// - Everything after the volume, the signature and the certificates, is zero.
    ///
    /// Padding is derived from sizes, not from offsets, as in the C# code.
    /// After an error [`Layout::compressed_size`] can already hold the new
    /// size while the image is still the old one, as in the C# code.
    pub fn rebuild_with_compressed(&mut self, compressed: &[u8]) -> Result<Vec<u8>> {
        if compressed.len() > MAX_ARRAY_LENGTH {
            return Err(Error::TooLarge);
        }
        let Layout {
            padding_byte,
            volume_header_offset,
            volume_size,
            file_header_offset,
            section_header_offset,
            compressed_offset,
            compressed_size,
            ..
        } = self.layout;
        let new_compressed_size = cs::len_u32(compressed);

        // The new image has the Qualcomm header, but not the signature and the
        // certificates, because they would not match anyway.
        let mut new_binary = cs::zeroed(self.binary.len())?;
        cs::block_copy(
            &self.binary,
            0,
            &mut new_binary,
            0,
            compressed_offset as i32,
        )?;

        // Size of the whole image: without signature and certificates now.
        let code_size = cs::read_u32(&new_binary, 0x14)?;
        cs::write_u32(&mut new_binary, 0x10, code_size)?;
        cs::write_u32(&mut new_binary, 0x18, 0)?; // Address of the signature
        cs::write_u32(&mut new_binary, 0x1C, 0)?; // Length of the signature
        cs::write_u32(&mut new_binary, 0x20, 0)?; // Address of the certificates
        cs::write_u32(&mut new_binary, 0x24, 0)?; // Length of the certificates

        // Copy the new compressed volume.
        cs::block_copy(
            compressed,
            0,
            &mut new_binary,
            compressed_offset as i32,
            cs::len_i32(compressed),
        )?;

        // Determine the padding.
        let old_section_padding = align(0, compressed_size, 4).wrapping_sub(compressed_size);
        let new_section_padding =
            align(0, new_compressed_size, 4).wrapping_sub(new_compressed_size);
        let old_file_size = cs::read_u24(&self.binary, file_header_offset.wrapping_add(0x14))?;

        // The file size includes the file header, but not the padding after
        // the file, and not the padding after its last section.
        let old_section_end = compressed_offset
            .wrapping_add(compressed_size)
            .wrapping_add(old_section_padding);
        let new_file_size = if old_section_end >= file_header_offset.wrapping_add(old_file_size) {
            // The compressed volume is the last section of the file.
            compressed_offset
                .wrapping_sub(file_header_offset)
                .wrapping_add(new_compressed_size)
        } else {
            old_file_size
                .wrapping_sub(compressed_size)
                .wrapping_sub(old_section_padding)
                .wrapping_add(new_compressed_size)
                .wrapping_add(new_section_padding)
        };

        // Add the padding of the section.
        for i in 0..new_section_padding {
            let position = i64::from(compressed_offset) + cs::len_i64(compressed) + i64::from(i);
            cs::set(&mut new_binary, position, padding_byte)?;
        }

        // Copy the sections that follow the compressed volume, if there are
        // any. `(Int32)FileHeaderOffset + OldFileSize - ...` is `int` plus
        // `uint` values, which the C# code computes as `long`.
        let trailing = i64::from(file_header_offset as i32) + i64::from(old_file_size)
            - i64::from(compressed_offset)
            - i64::from(compressed_size)
            - i64::from(old_section_padding);
        if trailing > 0 {
            let destination = i64::from(compressed_offset)
                + cs::len_i64(compressed)
                + i64::from(new_section_padding);
            cs::block_copy(
                &self.binary,
                old_section_end as i32,
                &mut new_binary,
                destination as i32,
                file_header_offset
                    .wrapping_add(old_file_size)
                    .wrapping_sub(compressed_offset)
                    .wrapping_sub(compressed_size)
                    .wrapping_sub(old_section_padding) as i32,
            )?;
        }

        // Add the padding of the file.
        let old_file_padding = align(0, old_file_size, 8).wrapping_sub(old_file_size);
        let new_file_padding = align(0, new_file_size, 8).wrapping_sub(new_file_size);
        for i in 0..new_file_padding {
            let position = i64::from(file_header_offset.wrapping_add(new_file_size)) + i64::from(i);
            cs::set(&mut new_binary, position, padding_byte)?;
        }

        // Move the rest of the volume.
        let volume_end = volume_header_offset.wrapping_add(volume_size);
        let old_file_end = file_header_offset
            .wrapping_add(old_file_size)
            .wrapping_add(old_file_padding);
        let new_file_end = file_header_offset
            .wrapping_add(new_file_size)
            .wrapping_add(new_file_padding);
        if cs::len_i64(compressed) > i64::from(compressed_size) {
            // The file grew: the end of the volume is cut off.
            cs::block_copy(
                &self.binary,
                old_file_end as i32,
                &mut new_binary,
                new_file_end as i32,
                volume_end.wrapping_sub(new_file_end) as i32,
            )?;
        } else {
            // The file shrank or kept its size: the end of the volume is filled.
            cs::block_copy(
                &self.binary,
                old_file_end as i32,
                &mut new_binary,
                new_file_end as i32,
                volume_end.wrapping_sub(old_file_end) as i32,
            )?;
            let fill_start = i64::from(
                volume_end
                    .wrapping_sub(old_file_size)
                    .wrapping_sub(old_file_padding)
                    .wrapping_add(new_file_size)
                    .wrapping_add(new_file_padding) as i32,
            );
            let fill_end = i64::from(volume_end);
            if fill_start < fill_end {
                // The C# loop indexes with an `int` that counts up to the end.
                if fill_start < 0 {
                    return Err(Error::NegativeRange(fill_start));
                }
                let start = usize::try_from(fill_start).map_err(|_| Error::TooLarge)?;
                let length = usize::try_from(fill_end - fill_start).map_err(|_| Error::TooLarge)?;
                slice_mut(&mut new_binary, start, length)?.fill(padding_byte);
            }
        }
        self.layout.compressed_size = new_compressed_size;

        // Fix the section.
        let section_header_size =
            cs::read_u16(&self.binary, section_header_offset.wrapping_add(0x14))?;
        cs::write_u24(
            &mut new_binary,
            section_header_offset,
            new_compressed_size.wrapping_add(u32::from(section_header_size)),
        )?;

        // Fix the file.
        cs::write_u24(
            &mut new_binary,
            file_header_offset.wrapping_add(0x14),
            new_file_size,
        )?;
        calculate_file_checksum(&mut new_binary, file_header_offset)?;

        // Fix the volume. Its size stays as it is.
        calculate_volume_checksum(&mut new_binary, volume_header_offset)?;

        let result = cs::copy(&new_binary)?;
        self.binary = new_binary;
        Ok(result)
    }

    /// Applies the patches of [`patch`](Self::patch) to the files of the
    /// decompressed volume, without building a new image. This is `UEFI.Patch`
    /// up to its call of `Rebuild`.
    ///
    /// - SecurityDxe: the function that starts with the masked pattern
    ///   `F0 41 2D E9 ?? ?? B0 E1 28 D0 4D E2 ?? ?? A0 E1 00 00 ?? 13 20 ?? A0 E3`
    ///   gets `00 00 A0 E3 1E FF 2F E1` (`MOV R0, #0`, `BX LR`) as its first 8 bytes.
    /// - SecurityServicesDxe: at the first match of each of the masked patterns
    ///   `10 ?? ?? E5 80 ?? 10 E3 ?? ?? ?? 0A` and
    ///   `11 ?? ?? E5 40 ?? 10 E3 ?? ?? ?? 0A`, the last byte becomes `EA`,
    ///   which turns the `BEQ` into a `B`.
    ///
    /// In both files the checksum in the PE header is set to zero first.
    ///
    /// When SecurityServicesDxe cannot be patched, SecurityDxe stays patched,
    /// as in the C# code.
    pub fn patch_files(&mut self) -> Result<()> {
        let mut security_dxe = self
            .file(SECURITY_DXE)?
            .ok_or_else(|| Error::FileNotFound(SECURITY_DXE.to_owned()))?;
        clear_efi_checksum(&mut security_dxe)?;

        let offset = pattern::find_pattern(
            &security_dxe,
            &SECURITY_DXE_PATTERN,
            Some(&SECURITY_DXE_MASK),
        )
        .ok_or(Error::PatternNotFound {
            file: SECURITY_DXE,
            patch: 1,
        })?;
        slice_mut(&mut security_dxe, offset, SECURITY_DXE_PATCH.len())?
            .copy_from_slice(&SECURITY_DXE_PATCH);

        self.replace_file(SECURITY_DXE, &security_dxe)?;

        let mut security_services_dxe = self
            .file(SECURITY_SERVICES_DXE)?
            .ok_or_else(|| Error::FileNotFound(SECURITY_SERVICES_DXE.to_owned()))?;
        clear_efi_checksum(&mut security_services_dxe)?;

        // The second pattern is searched after the first patch is applied.
        let patterns = [
            SECURITY_SERVICES_DXE_PATTERN_1,
            SECURITY_SERVICES_DXE_PATTERN_2,
        ];
        for (patch, pattern) in (1u8..).zip(patterns) {
            let offset = pattern::find_pattern(
                &security_services_dxe,
                &pattern,
                Some(&SECURITY_SERVICES_DXE_MASK),
            )
            .ok_or(Error::PatternNotFound {
                file: SECURITY_SERVICES_DXE,
                patch,
            })?;
            let condition = offset
                .checked_add(BRANCH_CONDITION_OFFSET)
                .ok_or(Error::TooLarge)?;
            slice_mut(&mut security_services_dxe, condition, 1)?.fill(BRANCH_ALWAYS);
        }

        self.replace_file(SECURITY_SERVICES_DXE, &security_services_dxe)
    }

    /// Patches SecurityDxe and SecurityServicesDxe so that the phone no longer
    /// rejects images that are not signed, and returns the rebuilt image.
    /// `UEFI.Patch` in the C# code: [`patch_files`](Self::patch_files)
    /// followed by [`rebuild`](Self::rebuild).
    pub fn patch(&mut self) -> Result<Vec<u8>> {
        self.patch_files()?;
        self.rebuild()
    }
}

impl EfiFile {
    /// The test of `UEFI.GetFile(string)` and `UEFI.ReplaceFile`: `name` is
    /// the name of the file or the text form of its GUID.
    fn is_called(&self, name: &str) -> bool {
        self.name
            .as_deref()
            .is_some_and(|own_name| names_equal(name, own_name))
            || names_equal(name, &self.guid.to_string())
    }
}

/// Stand-in for a comparison with `StringComparison.CurrentCultureIgnoreCase`.
fn names_equal(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// The text of a user interface section: `ByteOperations.ReadUnicodeString`
/// followed by `TrimEnd('\0', ' ')`.
///
/// Like `Encoding.Unicode.GetString` this turns every unpaired surrogate and
/// an odd last byte into U+FFFD. It does the work of
/// `wpi_bytes::text::read_utf16le` without that function's temporary buffers,
/// and it returns an error when there is no memory for the text: a damaged
/// image can hold many overlapping files, each with megabytes of name.
fn read_name(image: &[u8], offset: u32, size: u32) -> Result<String> {
    let bytes = slice(image, at(offset), at(size))?;
    let (pairs, odd_byte) = bytes.as_chunks::<2>();
    let chars = || {
        char::decode_utf16(pairs.iter().map(|pair| u16::from_le_bytes(*pair)))
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .chain(odd_byte.first().map(|_| char::REPLACEMENT_CHARACTER))
    };

    // Count what is left when the trailing NUL characters and spaces are gone.
    let mut kept_chars = 0usize;
    let mut kept_bytes = 0usize;
    let mut seen_chars = 0usize;
    let mut seen_bytes = 0usize;
    for character in chars() {
        seen_chars = seen_chars.saturating_add(1);
        seen_bytes = seen_bytes.saturating_add(character.len_utf8());
        if character != '\0' && character != ' ' {
            kept_chars = seen_chars;
            kept_bytes = seen_bytes;
        }
    }

    let mut name = String::new();
    name.try_reserve_exact(kept_bytes)
        .map_err(|_| Error::OutOfMemory)?;
    for character in chars().take(kept_chars) {
        name.push(character);
    }
    Ok(name)
}

/// `UEFI.VerifyVolumeChecksum`: the 16-bit words of the volume header, with
/// the checksum field taken as zero, must add up to the negated checksum.
fn verify_volume_checksum(image: &[u8], offset: u32) -> Result<bool> {
    let header_size = cs::read_u16(image, offset.wrapping_add(0x30))?;
    let mut header = slice(image, at(offset), usize::from(header_size))?.to_vec();
    cs::write_u16(&mut header, 0x32, 0)?;
    let current = cs::read_u16(image, offset.wrapping_add(0x32))?;
    let calculated = cs::checksum16(&header, 0, u32::from(header_size))?;
    Ok(current == calculated)
}

/// `UEFI.CalculateVolumeChecksum`: writes the checksum of the volume header.
fn calculate_volume_checksum(image: &mut [u8], offset: u32) -> Result<()> {
    let header_size = cs::read_u16(image, offset.wrapping_add(0x30))?;
    cs::write_u16(image, offset.wrapping_add(0x32), 0)?;
    let checksum = cs::checksum16(image, offset, u32::from(header_size))?;
    cs::write_u16(image, offset.wrapping_add(0x32), checksum)
}

/// `UEFI.VerifyFileChecksum`: checks the checksum of a file header, and the
/// checksum of the file body when the file has one. A file without one must
/// have one of the fixed values 0xAA and 0x55 in its place.
///
/// The header checksum covers the header without its last byte, the state,
/// and takes both checksum bytes as zero.
fn verify_file_checksum(image: &[u8], offset: u32) -> Result<bool> {
    let file_size = cs::read_u24(image, offset.wrapping_add(0x14))?;

    let mut header = [0u8; HEADER_CHECKSUM_SIZE as usize];
    cs::block_copy(
        image,
        offset as i32,
        &mut header,
        0,
        HEADER_CHECKSUM_SIZE as i32,
    )?;
    cs::write_u16(&mut header, 0x10, 0)?;
    let current_header_checksum = cs::read_u8(image, offset.wrapping_add(0x10))?;
    let calculated_header_checksum = cs::checksum8(&header, 0, HEADER_CHECKSUM_SIZE)?;
    if current_header_checksum != calculated_header_checksum {
        return Ok(false);
    }

    let attributes = cs::read_u8(image, offset.wrapping_add(0x13))?;
    let current_file_checksum = cs::read_u8(image, offset.wrapping_add(0x11))?;
    if attributes & FILE_ATTRIBUTE_CHECKSUM > 0 {
        let calculated = cs::checksum8(
            image,
            offset.wrapping_add(FILE_HEADER_SIZE),
            file_size.wrapping_sub(FILE_HEADER_SIZE),
        )?;
        Ok(current_file_checksum == calculated)
    } else {
        Ok(current_file_checksum == 0xAA || current_file_checksum == 0x55)
    }
}

/// `UEFI.CalculateFileChecksum`: writes the checksum of a file header, and
/// the checksum of the file body or the fixed value 0xAA in its place.
fn calculate_file_checksum(image: &mut [u8], offset: u32) -> Result<()> {
    let file_size = cs::read_u24(image, offset.wrapping_add(0x14))?;

    cs::write_u16(image, offset.wrapping_add(0x10), 0)?;
    let header_checksum = cs::checksum8(image, offset, HEADER_CHECKSUM_SIZE)?;
    cs::write_u8(image, offset.wrapping_add(0x10), header_checksum)?;

    let attributes = cs::read_u8(image, offset.wrapping_add(0x13))?;
    if attributes & FILE_ATTRIBUTE_CHECKSUM > 0 {
        let file_checksum = cs::checksum8(
            image,
            offset.wrapping_add(FILE_HEADER_SIZE),
            file_size.wrapping_sub(FILE_HEADER_SIZE),
        )?;
        cs::write_u8(image, offset.wrapping_add(0x11), file_checksum)
    } else {
        cs::write_u8(image, offset.wrapping_add(0x11), 0xAA)
    }
}

/// `UEFI.ClearEfiChecksum`: sets the checksum in the optional header of a PE
/// file to zero.
fn clear_efi_checksum(efi_file: &mut [u8]) -> Result<()> {
    let pe_header_offset = cs::read_u32(efi_file, 0x3C)?;
    cs::write_u32(efi_file, pe_header_offset.wrapping_add(0x58), 0)
}

#[cfg(test)]
mod tests {
    use wpi_bytes::text;

    use super::*;

    fn utf16(units: &[u16]) -> Vec<u8> {
        units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
    }

    #[test]
    fn names_are_read_like_dotnet_reads_them() {
        let mut samples: Vec<Vec<u8>> = vec![
            Vec::new(),
            utf16(&[0]),
            utf16(&[0x20, 0, 0x20]),
            utf16(&[0x53, 0x65, 0x63, 0]),
            utf16(&[0x20, 0x41, 0x20, 0x42, 0, 0x20, 0, 0]),
            utf16(&[0x41, 0, 0x42]),
            // A surrogate pair, and surrogates without their other half.
            utf16(&[0xD83D, 0xDE00, 0x41]),
            utf16(&[0xD83D, 0x41, 0xDE00, 0]),
            utf16(&[0x41, 0xD83D]),
            utf16(&[0xDE00, 0xDE00, 0x20]),
            utf16(&[0x00E9, 0x4E2D, 0xFFFD, 0xFFFF, 0x20, 0]),
        ];
        // The same with an odd byte at the end.
        let with_odd_byte: Vec<Vec<u8>> = samples
            .iter()
            .flat_map(|sample| {
                [0x00u8, 0x20, 0x41, 0xD8].map(|odd| {
                    let mut sample = sample.clone();
                    sample.push(odd);
                    sample
                })
            })
            .collect();
        samples.extend(with_odd_byte);

        for sample in &samples {
            let mut image = vec![0xEEu8; 3];
            image.extend_from_slice(sample);
            image.push(0xEE);
            let size = sample.len() as u32;

            let reference = text::read_utf16le(&image, 3, sample.len()).unwrap();
            let reference = reference.trim_end_matches(['\0', ' ']);
            let name = read_name(&image, 3, size).unwrap();
            assert_eq!(name, reference, "{sample:02x?}");

            // One byte more than there is.
            assert!(read_name(&image, 3, size + 2).is_err());
            assert!(read_name(&image, 5, 0u32.wrapping_sub(4)).is_err());
        }

        assert_eq!(read_name(&utf16(&[0x41, 0x20, 0]), 0, 6).unwrap(), "A");
        assert_eq!(read_name(&[0x41], 0, 1).unwrap(), "\u{FFFD}");
        assert_eq!(read_name(&[0x41, 0x00, 0x20], 0, 3).unwrap(), "A\u{FFFD}");
    }

    #[test]
    fn names_compare_without_case() {
        assert!(names_equal("SecurityDxe", "SecurityDxe"));
        assert!(names_equal("securitydxe", "SECURITYDXE"));
        assert!(!names_equal("SecurityDxe", "SecurityDxe "));
        assert!(!names_equal("SecurityDxe", "SecurityServicesDxe"));
        assert!(names_equal("", ""));
    }

    #[test]
    fn efi_checksum_is_cleared_where_the_header_points() {
        let mut file = vec![0x11u8; 0x100];
        file[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        clear_efi_checksum(&mut file).unwrap();
        assert_eq!(file[0xD8..0xDC], [0u8; 4]);
        assert_eq!(file.iter().filter(|&&byte| byte == 0).count(), 4 + 3);

        // The offset wraps like the `UInt32` of the C# code.
        let mut file = vec![0x11u8; 0x100];
        file[0x3C..0x40].copy_from_slice(&0xFFFF_FFB0u32.to_le_bytes());
        clear_efi_checksum(&mut file).unwrap();
        assert_eq!(file[0x08..0x0C], [0u8; 4]);

        let mut file = vec![0x11u8; 0x100];
        file[0x3C..0x40].copy_from_slice(&0xA5u32.to_le_bytes());
        assert!(clear_efi_checksum(&mut file).is_err());
        assert!(clear_efi_checksum(&mut [0u8; 0x3F]).is_err());
    }
}
