//! Qualcomm boot image headers and the root key hash, from `QualcommPartition.cs`.

use sha2::{Digest, Sha256};
use wpi_bytes::{le, pattern};

use crate::{Error, Result};

/// The most bytes a .NET array holds (`Array.MaxLength`).
///
/// The C# code cannot load anything larger, and it casts every offset to a
/// signed 32-bit integer before it uses it. Refusing larger inputs keeps the
/// 32-bit offset arithmetic of the original meaningful for every input.
pub(crate) const MAX_DOTNET_ARRAY_LEN: usize = 0x7FFF_FFC7;

const ELF_MAGIC: [u8; 4] = [0x7F, 0x45, 0x4C, 0x46];
const ELF_MAGIC_MASK: [u8; 4] = [0x00; 4];

/// The start of an 80-byte SBL header: codeword, magic, four bytes that are
/// not checked, and eight bytes of 0xFF.
const LONG_HEADER_PATTERN: [u8; 20] = [
    0xD1, 0xDC, 0x4B, 0x84, 0x34, 0x10, 0xD7, 0x73, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF,
];
const LONG_HEADER_MASK: [u8; 20] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// The kind of header that precedes the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QualcommPartitionHeaderType {
    /// The 80-byte header that starts with the SBL codeword and magic.
    Long,
    /// The 40-byte MBN header. ELF images are reported as `Short` as well,
    /// because their hash table segment starts with this header.
    Short,
}

/// A Qualcomm boot image (MBN or ELF) with the values from its header.
///
/// All offsets and addresses are computed with the wrapping 32-bit arithmetic
/// of the C# code. Nothing checks that they lie inside [`Self::binary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualcommPartition {
    /// The complete data that was parsed.
    pub binary: Vec<u8>,
    /// Offset in `binary` of the header field that holds the image offset.
    /// The other header fields follow it.
    pub header_offset: u32,
    /// The kind of header that was found.
    pub header_type: QualcommPartitionHeaderType,
    /// Offset in `binary` of the image that the header describes.
    pub image_offset: u32,
    /// Memory address at which the image is loaded.
    pub image_address: u32,
    /// Size of the image: code, signature and certificates.
    pub image_size: u32,
    /// Size of the code.
    pub code_size: u32,
    /// Memory address of the signature.
    pub signature_address: u32,
    /// Size of the signature.
    pub signature_size: u32,
    /// Offset in `binary` of the signature.
    pub signature_offset: u32,
    /// Memory address of the certificate chain.
    pub certificates_address: u32,
    /// Size of the certificate chain.
    pub certificates_size: u32,
    /// Offset in `binary` of the certificate chain.
    pub certificates_offset: u32,
    /// SHA-256 of the root certificate, or `None` when no certificate was found.
    ///
    /// The root certificate is the last one of the first chain of
    /// certificates that is found anywhere in `binary`. A certificate is
    /// recognised by the bytes `30 82 hh ll 30 82` at its start, where `hh ll`
    /// is its size without these first four bytes and is below 0x8000. A chain
    /// ends where the next certificate does not follow directly.
    pub root_key_hash: Option<[u8; 32]>,
}

impl QualcommPartition {
    /// Parses an image whose header is at the start of `binary`.
    pub fn parse(binary: &[u8]) -> Result<Self> {
        Self::parse_at(binary, 0)
    }

    /// Parses an image whose header is at `offset` in `binary`.
    ///
    /// These quirks of the C# constructor are kept:
    ///
    /// - An ELF image is only recognised when `offset` is zero.
    /// - A non-zero image offset in the header is taken as an offset in
    ///   `binary`. `offset` is not added to it.
    /// - The certificates are searched in all of `binary`, not at
    ///   [`Self::certificates_offset`]. See [`Self::root_key_hash`].
    pub fn parse_at(binary: &[u8], offset: u32) -> Result<Self> {
        let mut partition = Self::parse_fields(binary, offset)?;
        partition.binary = binary.to_vec();
        Ok(partition)
    }

    /// Like [`Self::parse_at`], but takes ownership of the data and does not copy it.
    pub fn from_vec(binary: Vec<u8>, offset: u32) -> Result<Self> {
        let mut partition = Self::parse_fields(&binary, offset)?;
        partition.binary = binary;
        Ok(partition)
    }

    /// Reads everything except `binary`, which is left empty.
    fn parse_fields(binary: &[u8], offset: u32) -> Result<Self> {
        if binary.len() > MAX_DOTNET_ARRAY_LEN {
            return Err(Error::TooLarge {
                what: "the size of the image",
                value: u64::try_from(binary.len()).unwrap_or(u64::MAX),
                limit: MAX_DOTNET_ARRAY_LEN as u64,
            });
        }

        let header_type;
        let mut image_offset;
        let header_offset;

        // The C# code compares the position of the match with zero, so this
        // branch is only taken when `offset` is zero.
        let elf_magic = pattern::find_pattern_in(
            binary,
            index(offset),
            Some(ELF_MAGIC.len()),
            &ELF_MAGIC,
            Some(&ELF_MAGIC_MASK),
        );
        if elf_magic == Some(0) {
            // The first program header refers to the ELF header, the second
            // one to the signed hash table.
            header_type = QualcommPartitionHeaderType::Short;
            match le::read_u8(binary, index(offset.wrapping_add(0x04)))? {
                1 => {
                    // 32-bit ELF image
                    let program_header_offset =
                        offset.wrapping_add(read_u32(binary, offset.wrapping_add(0x1C))?);
                    let program_header_entry_size =
                        le::read_u16(binary, index(offset.wrapping_add(0x2A)))?;
                    let hash_table_program_header_offset =
                        program_header_offset.wrapping_add(u32::from(program_header_entry_size));
                    image_offset = offset.wrapping_add(read_u32(
                        binary,
                        hash_table_program_header_offset.wrapping_add(0x04),
                    )?);
                    header_offset = image_offset.wrapping_add(8);
                }
                2 => {
                    // 64-bit ELF image. The C# code reads the offset of the
                    // program headers as 32 bits, and it reads all 64 bits of
                    // the segment offset but keeps the low 32.
                    let program_header_offset =
                        offset.wrapping_add(read_u32(binary, offset.wrapping_add(0x20))?);
                    let program_header_entry_size =
                        le::read_u16(binary, index(offset.wrapping_add(0x36)))?;
                    let hash_table_program_header_offset =
                        program_header_offset.wrapping_add(u32::from(program_header_entry_size));
                    let segment_offset = le::read_u64(
                        binary,
                        index(hash_table_program_header_offset.wrapping_add(0x08)),
                    )?;
                    image_offset = offset.wrapping_add((segment_offset & 0xFFFF_FFFF) as u32);
                    header_offset = image_offset.wrapping_add(8);
                }
                class => return Err(Error::UnknownElfClass(class)),
            }
        } else if pattern::find_pattern_in(
            binary,
            index(offset),
            Some(LONG_HEADER_PATTERN.len()),
            &LONG_HEADER_PATTERN,
            Some(&LONG_HEADER_MASK),
        )
        .is_none()
        {
            header_type = QualcommPartitionHeaderType::Short;
            image_offset = offset;
            header_offset = image_offset.wrapping_add(8);
        } else {
            header_type = QualcommPartitionHeaderType::Long;
            image_offset = offset;
            header_offset = image_offset.wrapping_add(20);
        }

        let image_source = read_u32(binary, header_offset)?;
        if image_source != 0 {
            image_offset = image_source;
        } else if header_type == QualcommPartitionHeaderType::Short {
            image_offset = image_offset.wrapping_add(0x28);
        } else {
            image_offset = image_offset.wrapping_add(0x50);
        }

        let image_address = read_u32(binary, header_offset.wrapping_add(0x04))?;
        let image_size = read_u32(binary, header_offset.wrapping_add(0x08))?;
        let code_size = read_u32(binary, header_offset.wrapping_add(0x0C))?;
        let signature_address = read_u32(binary, header_offset.wrapping_add(0x10))?;
        let signature_size = read_u32(binary, header_offset.wrapping_add(0x14))?;
        let signature_offset = signature_address
            .wrapping_sub(image_address)
            .wrapping_add(image_offset);
        let certificates_address = read_u32(binary, header_offset.wrapping_add(0x18))?;
        let certificates_size = read_u32(binary, header_offset.wrapping_add(0x1C))?;
        let certificates_offset = certificates_address
            .wrapping_sub(image_address)
            .wrapping_add(image_offset);

        // The last certificate of the chain is the root certificate.
        let root_key_hash = certificate_chain(binary)
            .last()
            .map(|root_certificate| Sha256::digest(root_certificate).into());

        Ok(Self {
            binary: Vec::new(),
            header_offset,
            header_type,
            image_offset,
            image_address,
            image_size,
            code_size,
            signature_address,
            signature_size,
            signature_offset,
            certificates_address,
            certificates_size,
            certificates_offset,
            root_key_hash,
        })
    }
}

/// Converts an offset from the 32-bit arithmetic of the C# code to an index.
pub(crate) fn index(offset: u32) -> usize {
    // A `u32` always fits where this code can run. If it did not, the largest
    // index makes the bounds check of the read fail.
    usize::try_from(offset).unwrap_or(usize::MAX)
}

fn read_u32(binary: &[u8], offset: u32) -> Result<u32> {
    Ok(le::read_u32(binary, index(offset))?)
}

/// Finds the certificate chain the way the C# constructor does.
///
/// A certificate is recognised by the start of its DER encoding: a sequence
/// with a two-byte length below 0x8000 (`30 82 hh ll`) that directly holds
/// another sequence with a two-byte length (`30 82`). The search runs over the
/// complete data and collects the first certificate and every certificate
/// that starts exactly where the one before it ends.
///
/// These quirks are kept:
///
/// - The search goes on inside a certificate that was found. If the bytes
///   `30 82 hh ll 30 82` occur again before the end of that certificate, the
///   search stops, and a certificate that follows is not seen.
/// - The last six bytes of the data are never looked at as the start of a
///   certificate.
/// - A certificate that is cut off by the end of the data is returned as far
///   as it goes.
fn certificate_chain(binary: &[u8]) -> Vec<&[u8]> {
    let mut chain = Vec::new();
    // Where the next certificate has to start. Zero while none was found.
    let mut next_start = 0usize;

    // The C# loop is `for (i = 0; i < Length - 6; i++)`.
    let positions = binary.len().saturating_sub(6);
    for (position, window) in binary.windows(6).enumerate().take(positions) {
        let [0x30, 0x82, size_high, size_low, 0x30, 0x82] = *window else {
            continue;
        };
        if size_high >= 0x80 {
            // The C# code reads the size as a signed 16-bit value and skips
            // negative ones.
            continue;
        }
        // The size in the header does not count the four header bytes.
        let size = ((usize::from(size_high) << 8) | usize::from(size_low)) + 4;

        if next_start != 0 && next_start != position {
            break;
        }
        next_start = position.saturating_add(size);

        let rest = binary.get(position..).unwrap_or_default();
        chain.push(rest.get(..size).unwrap_or(rest));
    }

    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    use QualcommPartitionHeaderType::{Long, Short};

    /// Image offset, image address, image size, code size, signature address,
    /// signature size, certificates address, certificates size.
    const FIELDS: [u32; 8] = [
        0,
        0x2A00_0000,
        0x1000,
        0x0800,
        0x2A00_0800,
        0x0100,
        0x2A00_0900,
        0x0700,
    ];

    const CERTIFICATE_A: [u8; 10] = [0x30, 0x82, 0x00, 0x06, 0x30, 0x82, 0xAA, 0xAA, 0xAA, 0xAA];
    const CERTIFICATE_B: [u8; 7] = [0x30, 0x82, 0x00, 0x03, 0x30, 0x82, 0xBB];
    const CERTIFICATE_C: [u8; 9] = [0x30, 0x82, 0x00, 0x05, 0x30, 0x82, 0xCC, 0xCC, 0xCC];

    /// SHA-256 of `CERTIFICATE_C`, computed with .NET.
    const HASH_C: [u8; 32] = [
        0xFF, 0x1E, 0x83, 0x5C, 0xBC, 0x3B, 0x43, 0xC7, 0xB9, 0x10, 0xD6, 0x59, 0x16, 0x71, 0xCA,
        0x0C, 0x09, 0x18, 0x87, 0x82, 0xF4, 0xC1, 0xFB, 0xB8, 0xBF, 0xD5, 0x18, 0x17, 0x9A, 0xC6,
        0xB7, 0x22,
    ];

    fn put(buffer: &mut [u8], offset: usize, data: &[u8]) {
        buffer[offset..offset + data.len()].copy_from_slice(data);
    }

    fn put_fields(buffer: &mut [u8], offset: usize, fields: &[u32; 8]) {
        for (i, field) in fields.iter().enumerate() {
            put(buffer, offset + 4 * i, &field.to_le_bytes());
        }
    }

    fn sha256(data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }

    /// A short header without certificates, followed by `content`.
    fn image_with(content: &[&[u8]]) -> Vec<u8> {
        let mut binary = vec![0u8; 0x28];
        put_fields(&mut binary, 8, &FIELDS);
        for part in content {
            binary.extend_from_slice(part);
        }
        binary
    }

    #[test]
    fn short_header() {
        let mut binary = vec![0u8; 0x40];
        put_fields(&mut binary, 8, &FIELDS);

        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(
            partition,
            QualcommPartition {
                binary: binary.clone(),
                header_offset: 8,
                header_type: Short,
                image_offset: 0x28,
                image_address: 0x2A00_0000,
                image_size: 0x1000,
                code_size: 0x0800,
                signature_address: 0x2A00_0800,
                signature_size: 0x0100,
                signature_offset: 0x0828,
                certificates_address: 0x2A00_0900,
                certificates_size: 0x0700,
                certificates_offset: 0x0928,
                root_key_hash: None,
            }
        );
        assert_eq!(QualcommPartition::from_vec(binary, 0).unwrap(), partition);
    }

    #[test]
    fn long_header() {
        let mut binary = vec![0u8; 0x60];
        put(&mut binary, 0, &LONG_HEADER_PATTERN);
        put(&mut binary, 8, &[0x0D, 0x00, 0x00, 0x00]);
        put_fields(&mut binary, 20, &FIELDS);

        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.header_type, Long);
        assert_eq!(partition.header_offset, 20);
        assert_eq!(partition.image_offset, 0x50);
        assert_eq!(partition.image_address, 0x2A00_0000);
        assert_eq!(partition.image_size, 0x1000);
        assert_eq!(partition.code_size, 0x0800);
        assert_eq!(partition.signature_offset, 0x0850);
        assert_eq!(partition.certificates_size, 0x0700);
        assert_eq!(partition.certificates_offset, 0x0950);
    }

    #[test]
    fn long_header_is_recognised_by_its_fixed_bytes_only() {
        let mut binary = vec![0u8; 0x60];
        put(&mut binary, 0, &LONG_HEADER_PATTERN);
        put_fields(&mut binary, 20, &FIELDS);

        // Bytes 8 to 11 can have any value.
        for value in [0x00, 0x5A, 0xFF] {
            put(&mut binary, 8, &[value; 4]);
            assert_eq!(QualcommPartition::parse(&binary).unwrap().header_type, Long);
        }

        // Every other byte has to match. If one does not, the header is read
        // as a short header.
        for position in (0..8).chain(12..20) {
            let mut changed = binary.clone();
            changed[position] ^= 0x01;
            let partition = QualcommPartition::parse(&changed).unwrap();
            assert_eq!(partition.header_type, Short, "position {position}");
            assert_eq!(partition.header_offset, 8);
        }
    }

    #[test]
    fn image_offset_from_the_header_is_not_relative_to_the_start() {
        let mut fields = FIELDS;
        let mut binary = vec![0u8; 0x80];

        put_fields(&mut binary, 0x18, &fields);
        let partition = QualcommPartition::parse_at(&binary, 0x10).unwrap();
        assert_eq!(partition.header_offset, 0x18);
        assert_eq!(partition.image_offset, 0x38);
        assert_eq!(partition.signature_offset, 0x0838);

        fields[0] = 0x60;
        put_fields(&mut binary, 0x18, &fields);
        let partition = QualcommPartition::parse_at(&binary, 0x10).unwrap();
        assert_eq!(partition.image_offset, 0x60);
        assert_eq!(partition.signature_offset, 0x0860);
        assert_eq!(partition.certificates_offset, 0x0960);

        // The same for a long header.
        put(&mut binary, 0x10, &LONG_HEADER_PATTERN);
        put_fields(&mut binary, 0x24, &fields);
        let partition = QualcommPartition::parse_at(&binary, 0x10).unwrap();
        assert_eq!(partition.header_type, Long);
        assert_eq!(partition.header_offset, 0x24);
        assert_eq!(partition.image_offset, 0x60);

        fields[0] = 0;
        put_fields(&mut binary, 0x24, &fields);
        let partition = QualcommPartition::parse_at(&binary, 0x10).unwrap();
        assert_eq!(partition.image_offset, 0x60);
    }

    #[test]
    fn elf_32_bit() {
        let mut binary = vec![0u8; 0x140];
        put(&mut binary, 0, &ELF_MAGIC);
        binary[4] = 1;
        put(&mut binary, 0x1C, &0x34u32.to_le_bytes()); // offset of the program headers
        put(&mut binary, 0x2A, &0x20u16.to_le_bytes()); // size of a program header
        put(&mut binary, 0x34 + 0x20 + 0x04, &0x100u32.to_le_bytes()); // offset of segment 2
        put_fields(&mut binary, 0x108, &FIELDS);

        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.header_type, Short);
        assert_eq!(partition.header_offset, 0x108);
        assert_eq!(partition.image_offset, 0x128);
        assert_eq!(partition.image_address, 0x2A00_0000);
        assert_eq!(partition.signature_offset, 0x0928);
        assert_eq!(partition.certificates_offset, 0x0A28);
    }

    #[test]
    fn elf_64_bit() {
        let mut binary = vec![0u8; 0x140];
        put(&mut binary, 0, &ELF_MAGIC);
        binary[4] = 2;
        // Only the low half of these two 64-bit values is used.
        put(&mut binary, 0x20, &0xFFFF_FFFF_0000_0040u64.to_le_bytes());
        put(&mut binary, 0x36, &0x38u16.to_le_bytes());
        put(
            &mut binary,
            0x40 + 0x38 + 0x08,
            &0x0000_0001_0000_0100u64.to_le_bytes(),
        );
        put_fields(&mut binary, 0x108, &FIELDS);

        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.header_type, Short);
        assert_eq!(partition.header_offset, 0x108);
        assert_eq!(partition.image_offset, 0x128);
        assert_eq!(partition.image_size, 0x1000);
    }

    #[test]
    fn elf_of_unknown_class_is_an_error() {
        let mut binary = vec![0u8; 0x140];
        put(&mut binary, 0, &ELF_MAGIC);
        for class in [0, 3, 0xFF] {
            binary[4] = class;
            assert!(matches!(
                QualcommPartition::parse(&binary),
                Err(Error::UnknownElfClass(found)) if found == class
            ));
        }
        // Nothing after the magic.
        assert!(matches!(
            QualcommPartition::parse(&ELF_MAGIC),
            Err(Error::Bytes(_))
        ));
    }

    #[test]
    fn elf_is_only_recognised_at_offset_zero() {
        let mut binary = vec![0u8; 0x80];
        put(&mut binary, 0x10, &ELF_MAGIC);
        binary[0x14] = 3;
        put_fields(&mut binary, 0x18, &FIELDS);

        let partition = QualcommPartition::parse_at(&binary, 0x10).unwrap();
        assert_eq!(partition.header_type, Short);
        assert_eq!(partition.header_offset, 0x18);
        assert_eq!(partition.image_offset, 0x38);
    }

    #[test]
    fn offsets_wrap_as_in_the_32_bit_arithmetic_of_the_original() {
        // The signature lies before the image address.
        let mut fields = FIELDS;
        fields[4] = 0x29FF_FFF0;
        let mut binary = vec![0u8; 0x40];
        put_fields(&mut binary, 8, &fields);
        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.signature_offset, 0x18);

        fields[4] = 0x29FF_FF00;
        put_fields(&mut binary, 8, &fields);
        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.signature_offset, 0xFFFF_FF28);

        // An offset just below 4 GiB puts the header at the start of the data.
        let mut binary = vec![0u8; 0x40];
        put_fields(&mut binary, 0, &FIELDS);
        let partition = QualcommPartition::parse_at(&binary, 0xFFFF_FFF8).unwrap();
        assert_eq!(partition.header_type, Short);
        assert_eq!(partition.header_offset, 0);
        assert_eq!(partition.image_offset, 0x20);
        assert_eq!(partition.image_address, 0x2A00_0000);

        // The same through the segment offset of an ELF image. The header is
        // then read from the ELF header itself.
        let mut binary = vec![0u8; 0x80];
        put(&mut binary, 0, &ELF_MAGIC);
        binary[4] = 1;
        put(&mut binary, 0x1C, &0x34u32.to_le_bytes());
        put(&mut binary, 0x2A, &0x20u16.to_le_bytes());
        put(&mut binary, 0x58, &0xFFFF_FFF8u32.to_le_bytes());
        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.header_offset, 0);
        assert_eq!(partition.image_offset, 0x464C_457F);
        assert_eq!(partition.image_address, 1);
    }

    #[test]
    fn data_that_ends_inside_the_header_is_an_error() {
        let mut binary = vec![0u8; 0x80];
        put_fields(&mut binary, 8, &FIELDS);
        for length in 0..0x28 {
            assert!(
                matches!(
                    QualcommPartition::parse(&binary[..length]),
                    Err(Error::Bytes(_))
                ),
                "length {length}"
            );
        }
        assert!(QualcommPartition::parse(&binary[..0x28]).is_ok());

        put(&mut binary, 0, &LONG_HEADER_PATTERN);
        put_fields(&mut binary, 20, &FIELDS);
        for length in 20..0x34 {
            assert!(
                matches!(
                    QualcommPartition::parse(&binary[..length]),
                    Err(Error::Bytes(_))
                ),
                "length {length}"
            );
        }
        assert!(QualcommPartition::parse(&binary[..0x34]).is_ok());

        // An offset behind the data.
        assert!(matches!(
            QualcommPartition::parse_at(&binary, 0x80),
            Err(Error::Bytes(_))
        ));
        assert!(matches!(
            QualcommPartition::parse_at(&binary, 0x8000_0000),
            Err(Error::Bytes(_))
        ));
    }

    #[test]
    fn root_key_hash_is_the_hash_of_the_last_certificate_of_the_chain() {
        let binary = image_with(&[
            &[0x11; 5],
            &CERTIFICATE_A,
            &CERTIFICATE_B,
            &CERTIFICATE_C,
            &[0x22; 8],
        ]);
        assert_eq!(
            certificate_chain(&binary),
            [&CERTIFICATE_A[..], &CERTIFICATE_B[..], &CERTIFICATE_C[..]]
        );

        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.root_key_hash, Some(HASH_C));
        assert_eq!(sha256(&CERTIFICATE_C), HASH_C);

        // One certificate is a chain as well.
        let binary = image_with(&[&CERTIFICATE_B, &[0x22; 8]]);
        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(partition.root_key_hash, Some(sha256(&CERTIFICATE_B)));
    }

    #[test]
    fn certificates_are_searched_in_all_of_the_data() {
        // The chain lies before the header, and the header does not refer to it.
        let mut binary = vec![0u8; 0x80];
        put(&mut binary, 3, &CERTIFICATE_A);
        put(&mut binary, 13, &CERTIFICATE_C);
        put_fields(&mut binary, 0x48, &FIELDS);

        let partition = QualcommPartition::parse_at(&binary, 0x40).unwrap();
        assert_eq!(partition.header_offset, 0x48);
        assert_eq!(partition.root_key_hash, Some(HASH_C));
    }

    #[test]
    fn without_certificates_there_is_no_root_key_hash() {
        let binary = image_with(&[&[
            0x30, 0x82, 0x00, 0x05, 0x30, 0x81, 0xCC, 0xCC, 0xCC, 0, 0, 0,
        ]]);
        assert!(certificate_chain(&binary).is_empty());
        assert_eq!(
            QualcommPartition::parse(&binary).unwrap().root_key_hash,
            None
        );

        // A size of 0x8000 or more is not taken as a certificate.
        let binary = image_with(&[&[0x30, 0x82, 0x80, 0x00, 0x30, 0x82], &[0u8; 16]]);
        assert!(certificate_chain(&binary).is_empty());
        let binary = image_with(&[&[0x30, 0x82, 0x7F, 0xFF, 0x30, 0x82], &[0u8; 16]]);
        assert_eq!(certificate_chain(&binary).len(), 1);
    }

    #[test]
    fn a_gap_ends_the_chain() {
        let binary = image_with(&[&CERTIFICATE_A, &[0x00], &CERTIFICATE_C, &[0x22; 8]]);
        assert_eq!(certificate_chain(&binary), [&CERTIFICATE_A[..]]);
        assert_eq!(
            QualcommPartition::parse(&binary).unwrap().root_key_hash,
            Some(sha256(&CERTIFICATE_A))
        );

        // An overlap as well.
        let mut binary = image_with(&[&CERTIFICATE_A, &[0x22; 16]]);
        put(&mut binary, 0x28 + 9, &CERTIFICATE_C);
        assert_eq!(certificate_chain(&binary).len(), 1);
    }

    #[test]
    fn certificate_header_inside_a_certificate_ends_the_search() {
        // The first certificate holds bytes that look like the start of a
        // certificate. The search stops there and misses the second one.
        let mut first = vec![0x30, 0x82, 0x00, 0x10, 0x30, 0x82];
        first.extend_from_slice(&[0x30, 0x82, 0x00, 0x01, 0x30, 0x82]);
        first.extend_from_slice(&[0xAA; 8]);
        assert_eq!(first.len(), 0x14);

        let binary = image_with(&[&first, &CERTIFICATE_C, &[0x22; 8]]);
        assert_eq!(certificate_chain(&binary), [&first[..]]);
        assert_eq!(
            QualcommPartition::parse(&binary).unwrap().root_key_hash,
            Some(sha256(&first))
        );

        // With a size of 0x8000 or more the inner bytes are skipped, and the
        // chain goes on.
        first[8] = 0x80;
        let binary = image_with(&[&first, &CERTIFICATE_C, &[0x22; 8]]);
        assert_eq!(certificate_chain(&binary), [&first[..], &CERTIFICATE_C[..]]);
    }

    #[test]
    fn certificate_that_is_cut_off_is_hashed_as_far_as_it_goes() {
        let cut_off = [0x30, 0x82, 0x01, 0x00, 0x30, 0x82, 0xAA];
        let binary = image_with(&[&cut_off]);
        assert_eq!(certificate_chain(&binary), [&cut_off[..]]);

        // SHA-256 of these seven bytes, computed with .NET.
        let partition = QualcommPartition::parse(&binary).unwrap();
        assert_eq!(
            wpi_bytes::hex::encode_upper(&partition.root_key_hash.unwrap(), ""),
            "701C0D368F02DAC98A40DDE4944017F437D18B3E4F67EF8DBEB0ECE927955333"
        );
    }

    #[test]
    fn the_last_six_bytes_are_not_searched() {
        let header = [0x30, 0x82, 0x00, 0x02, 0x30, 0x82];
        let binary = image_with(&[&header]);
        assert!(certificate_chain(&binary).is_empty());
        assert_eq!(
            QualcommPartition::parse(&binary).unwrap().root_key_hash,
            None
        );

        let binary = image_with(&[&header, &[0x00]]);
        assert_eq!(certificate_chain(&binary), [&header[..]]);

        for length in 0..=6 {
            assert!(certificate_chain(&header[..length]).is_empty());
        }
    }
}
