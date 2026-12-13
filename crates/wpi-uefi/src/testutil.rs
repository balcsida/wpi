//! Builds small synthetic UEFI images for the tests.
//!
//! The checksums here are written from the UEFI Platform Initialization
//! specification, not with the code under test.

/// Size of a firmware volume header with one block map entry and its terminator.
pub(crate) const VOLUME_HEADER_SIZE: usize = 0x48;

/// Size of a file header.
pub(crate) const FILE_HEADER_SIZE: usize = 0x18;

/// Size of the header of a GUID-defined section.
pub(crate) const GUID_SECTION_HEADER_SIZE: usize = 0x18;

/// Size of the Qualcomm image header in front of the outer volume.
pub(crate) const QUALCOMM_HEADER_SIZE: usize = 0x28;

/// Volume attributes with the erase polarity bit, as in the images of Lumia phones.
pub(crate) const ATTRIBUTES_ERASE_ONE: u32 = 0x0004_FEFF;

/// Volume attributes without the erase polarity bit.
pub(crate) const ATTRIBUTES_ERASE_ZERO: u32 = 0x0004_F6FF;

/// The value that makes the bytes of `data` add up to zero.
pub(crate) fn sum8(data: &[u8]) -> u8 {
    let sum = data.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    sum.wrapping_neg()
}

/// The value that makes the little-endian words of `data` add up to zero.
pub(crate) fn sum16(data: &[u8]) -> u16 {
    assert_eq!(data.len() % 2, 0);
    let sum = data.chunks(2).fold(0u16, |sum, pair| {
        sum.wrapping_add(u16::from_le_bytes([pair[0], pair[1]]))
    });
    sum.wrapping_neg()
}

/// True when the volume header at `offset` has a correct checksum.
pub(crate) fn volume_checksum_is_valid(image: &[u8], offset: usize) -> bool {
    let size = usize::from(u16::from_le_bytes([
        image[offset + 0x30],
        image[offset + 0x31],
    ]));
    sum16(&image[offset..offset + size]) == 0
}

/// True when the file at `offset` has correct checksums.
pub(crate) fn file_checksum_is_valid(image: &[u8], offset: usize) -> bool {
    let mut header = image[offset..offset + FILE_HEADER_SIZE].to_vec();
    let size = usize::from(header[0x14])
        | usize::from(header[0x15]) << 8
        | usize::from(header[0x16]) << 16;
    let stored_file_checksum = header[0x11];
    // The header adds up to zero with the state and the file checksum taken as zero.
    header[0x11] = 0;
    header[0x17] = 0;
    if sum8(&header) != 0 {
        return false;
    }
    if header[0x13] & 0x40 != 0 {
        let body = &image[offset + FILE_HEADER_SIZE..offset + size];
        sum8(body) == stored_file_checksum
    } else {
        stored_file_checksum == 0xAA
    }
}

fn pad_to(buf: &mut Vec<u8>, base: usize, alignment: usize, padding: u8) {
    while !(buf.len() - base).is_multiple_of(alignment) {
        buf.push(padding);
    }
}

/// A firmware volume header of [`VOLUME_HEADER_SIZE`] bytes.
pub(crate) fn volume_header(volume_size: u32, attributes: u32) -> Vec<u8> {
    let mut header = vec![0u8; VOLUME_HEADER_SIZE];
    // EFI_FIRMWARE_FILE_SYSTEM2_GUID
    header[0x10..0x20].copy_from_slice(&[
        0x78, 0xE5, 0x8C, 0x8C, 0x3D, 0x8A, 0x1C, 0x4F, 0x99, 0x35, 0x89, 0x61, 0x85, 0xC3, 0x2D,
        0xD3,
    ]);
    header[0x20..0x28].copy_from_slice(&u64::from(volume_size).to_le_bytes());
    header[0x28..0x2C].copy_from_slice(b"_FVH");
    header[0x2C..0x30].copy_from_slice(&attributes.to_le_bytes());
    header[0x30..0x32].copy_from_slice(&(VOLUME_HEADER_SIZE as u16).to_le_bytes());
    header[0x37] = 2; // Revision
    header[0x38..0x3C].copy_from_slice(&1u32.to_le_bytes()); // Number of blocks
    header[0x3C..0x40].copy_from_slice(&volume_size.to_le_bytes()); // Block size
    let checksum = sum16(&header);
    header[0x32..0x34].copy_from_slice(&checksum.to_le_bytes());
    header
}

/// A file: its header followed by `body`.
pub(crate) fn file(guid: [u8; 16], file_type: u8, body_checksum: bool, body: &[u8]) -> Vec<u8> {
    let size = FILE_HEADER_SIZE + body.len();
    let mut file = vec![0u8; FILE_HEADER_SIZE];
    file[..0x10].copy_from_slice(&guid);
    file[0x12] = file_type;
    file[0x13] = if body_checksum { 0x40 } else { 0x00 };
    file[0x14..0x17].copy_from_slice(&(size as u32).to_le_bytes()[..3]);
    file[0x10] = sum8(&file);
    file[0x11] = if body_checksum { sum8(body) } else { 0xAA };
    file[0x17] = 0xF8; // State
    file.extend_from_slice(body);
    file
}

/// A section with the common header of 4 bytes.
pub(crate) fn section(section_type: u8, body: &[u8]) -> Vec<u8> {
    let size = 4 + body.len();
    let mut section = (size as u32).to_le_bytes()[..3].to_vec();
    section.push(section_type);
    section.extend_from_slice(body);
    section
}

/// A user interface section with `name`.
pub(crate) fn name_section(name: &str) -> Vec<u8> {
    let mut body: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    body.extend_from_slice(&[0, 0]);
    section(0x15, &body)
}

/// One EFI file of the inner volume.
#[derive(Clone)]
pub(crate) struct TestFile {
    pub(crate) guid: [u8; 16],
    pub(crate) name: Option<&'static str>,
    pub(crate) binary: Vec<u8>,
    /// 0x10 for a PE32 section, 0x19 for a raw section.
    pub(crate) section_type: u8,
    pub(crate) file_type: u8,
    pub(crate) body_checksum: bool,
}

impl TestFile {
    pub(crate) fn new(guid: u8, name: Option<&'static str>, binary: Vec<u8>) -> Self {
        TestFile {
            guid: [guid; 16],
            name,
            binary,
            section_type: 0x10,
            file_type: 0x07,
            body_checksum: false,
        }
    }

    /// The file as it is stored: the binary section first, then the name.
    pub(crate) fn build(&self, padding: u8) -> Vec<u8> {
        let mut body = section(self.section_type, &self.binary);
        if let Some(name) = self.name {
            pad_to(&mut body, 0, 4, padding);
            body.extend_from_slice(&name_section(name));
        }
        file(self.guid, self.file_type, self.body_checksum, &body)
    }
}

/// Where the builder put a file of the inner volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FilePlace {
    pub(crate) file_offset: u32,
    pub(crate) file_size: u32,
}

/// The decompressed data: a firmware volume image section with the inner volume.
pub(crate) struct Inner {
    pub(crate) image: Vec<u8>,
    pub(crate) places: Vec<FilePlace>,
}

/// Builds the decompressed data with `files` and `free_space` bytes of padding
/// after the last file.
pub(crate) fn inner_image(files: &[TestFile], free_space: usize, padding: u8) -> Inner {
    let files_base = 4 + VOLUME_HEADER_SIZE;
    let mut image = vec![0u8; files_base];
    let mut places = Vec::new();
    for file in files {
        pad_to(&mut image, files_base, 8, padding);
        let built = file.build(padding);
        places.push(FilePlace {
            file_offset: image.len() as u32,
            file_size: built.len() as u32,
        });
        image.extend_from_slice(&built);
    }
    pad_to(&mut image, files_base, 8, padding);
    image.resize(image.len() + free_space, padding);

    let volume_size = (image.len() - 4) as u32;
    let attributes = if padding == 0xFF {
        ATTRIBUTES_ERASE_ONE
    } else {
        ATTRIBUTES_ERASE_ZERO
    };
    image[4..files_base].copy_from_slice(&volume_header(volume_size, attributes));
    let section_size = image.len() as u32;
    image[..3].copy_from_slice(&section_size.to_le_bytes()[..3]);
    image[3] = 0x17;
    Inner { image, places }
}

/// What surrounds the compressed volume in the outer image.
#[derive(Clone)]
pub(crate) struct OuterOptions {
    /// Padding byte of the outer volume, which sets its erase polarity bit.
    pub(crate) padding: u8,
    /// A file in front of the file with the compressed volume.
    pub(crate) leading_file: bool,
    /// A raw section in front of the compressed section.
    pub(crate) leading_section: bool,
    /// A raw section after the compressed section.
    pub(crate) trailing_section: bool,
    /// A file after the file with the compressed volume.
    pub(crate) trailing_file: bool,
    /// Bytes inside the compressed section after the LZMA stream.
    pub(crate) slack: usize,
    /// Padding bytes at the end of the volume.
    pub(crate) free_space: usize,
    /// Bytes after the volume, where signature and certificates are.
    pub(crate) signature: usize,
    /// Type of the file with the compressed volume.
    pub(crate) file_type: u8,
    /// Whether that file has a checksum over its body.
    pub(crate) body_checksum: bool,
}

impl Default for OuterOptions {
    fn default() -> Self {
        OuterOptions {
            padding: 0xFF,
            leading_file: false,
            leading_section: false,
            trailing_section: false,
            trailing_file: false,
            slack: 0,
            free_space: 0x100,
            signature: 0x60,
            file_type: 0x0B,
            body_checksum: false,
        }
    }
}

/// The outer image and where its parts are.
pub(crate) struct Outer {
    pub(crate) image: Vec<u8>,
    pub(crate) volume_offset: u32,
    pub(crate) volume_size: u32,
    pub(crate) file_offset: u32,
    pub(crate) file_size: u32,
    pub(crate) section_offset: u32,
    pub(crate) compressed_offset: u32,
    pub(crate) compressed_size: u32,
}

/// Builds a UEFI partition image around the LZMA stream `compressed`.
pub(crate) fn outer_image(compressed: &[u8], options: &OuterOptions) -> Outer {
    let padding = options.padding;
    let volume_offset = QUALCOMM_HEADER_SIZE;
    let files_base = volume_offset + VOLUME_HEADER_SIZE;
    let mut image = vec![0u8; files_base];

    if options.leading_file {
        let body = section(0x19, b"leading file");
        image.extend_from_slice(&file([0xA1; 16], 0x02, true, &body));
        pad_to(&mut image, files_base, 8, padding);
    }

    // The file with the compressed volume.
    let mut body = Vec::new();
    if options.leading_section {
        body.extend_from_slice(&section(0x19, b"leading"));
        pad_to(&mut body, 0, 4, padding);
    }
    let section_offset_in_body = body.len();
    let compressed_size = compressed.len() + options.slack;
    let section_size = GUID_SECTION_HEADER_SIZE + compressed_size;
    body.extend_from_slice(&(section_size as u32).to_le_bytes()[..3]);
    body.push(0x02);
    // The GUID of LZMA-compressed sections.
    body.extend_from_slice(&[
        0x98, 0x58, 0x4E, 0xEE, 0x14, 0x39, 0x59, 0x42, 0x9D, 0x6E, 0xDC, 0x7B, 0xD7, 0x94, 0x03,
        0xCF,
    ]);
    body.extend_from_slice(&(GUID_SECTION_HEADER_SIZE as u16).to_le_bytes()); // Data offset
    body.extend_from_slice(&1u16.to_le_bytes()); // Attributes
    body.extend_from_slice(compressed);
    body.resize(body.len() + options.slack, 0x5A);
    if options.trailing_section {
        pad_to(&mut body, 0, 4, padding);
        body.extend_from_slice(&section(0x19, b"trailing section"));
    }

    let file_offset = image.len();
    let built = file([0xB2; 16], options.file_type, options.body_checksum, &body);
    let file_size = built.len();
    image.extend_from_slice(&built);
    pad_to(&mut image, files_base, 8, padding);

    if options.trailing_file {
        let body = section(0x19, b"trailing file with some content");
        image.extend_from_slice(&file([0xC3; 16], 0x02, false, &body));
        pad_to(&mut image, files_base, 8, padding);
    }
    image.resize(image.len() + options.free_space, padding);

    let volume_size = image.len() - volume_offset;
    let attributes = if padding == 0xFF {
        ATTRIBUTES_ERASE_ONE
    } else {
        ATTRIBUTES_ERASE_ZERO
    };
    image[volume_offset..files_base]
        .copy_from_slice(&volume_header(volume_size as u32, attributes));

    // The Qualcomm header.
    let load_address = 0x0FE0_0000u32;
    let signature_size = (options.signature / 3) as u32;
    let certificates_size = options.signature as u32 - signature_size;
    let header: [u32; 10] = [
        0x15,                                               // Image id
        3,                                                  // Version
        0,                                                  // Offset of the image
        load_address,                                       // Address of the image
        volume_size as u32 + options.signature as u32,      // Size of the image
        volume_size as u32,                                 // Size of the code
        load_address + volume_size as u32,                  // Address of the signature
        signature_size,                                     // Size of the signature
        load_address + volume_size as u32 + signature_size, // Address of the certificates
        certificates_size,                                  // Size of the certificates
    ];
    for (i, value) in header.iter().enumerate() {
        image[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }

    // Signature and certificates.
    image.extend((0..options.signature).map(|i| 0x30 + (i % 10) as u8));

    Outer {
        image,
        volume_offset: volume_offset as u32,
        volume_size: volume_size as u32,
        file_offset: file_offset as u32,
        file_size: file_size as u32,
        section_offset: (file_offset + FILE_HEADER_SIZE + section_offset_in_body) as u32,
        compressed_offset: (file_offset
            + FILE_HEADER_SIZE
            + section_offset_in_body
            + GUID_SECTION_HEADER_SIZE) as u32,
        compressed_size: compressed_size as u32,
    }
}

/// Filler bytes that cannot be part of one of the patterns of the patches.
pub(crate) fn filler(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            0x20 + ((state >> 24) % 0x50) as u8
        })
        .collect()
}

/// Offset of the PE header in the files that [`pe_file`] makes.
pub(crate) const PE_HEADER_OFFSET: usize = 0x80;

/// Offset of the checksum in the files that [`pe_file`] makes.
pub(crate) const PE_CHECKSUM_OFFSET: usize = PE_HEADER_OFFSET + 0x58;

/// Something that looks enough like a PE file: the offset of the PE header at
/// 0x3C, and a checksum in the optional header.
pub(crate) fn pe_file(len: usize, seed: u32) -> Vec<u8> {
    assert!(len >= PE_CHECKSUM_OFFSET + 4);
    let mut file = filler(len, seed);
    file[..2].copy_from_slice(b"MZ");
    file[0x3C..0x40].copy_from_slice(&(PE_HEADER_OFFSET as u32).to_le_bytes());
    file[PE_HEADER_OFFSET..PE_HEADER_OFFSET + 4].copy_from_slice(b"PE\0\0");
    file[PE_CHECKSUM_OFFSET..PE_CHECKSUM_OFFSET + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    file
}

/// Offset of the code that the SecurityDxe patch replaces in [`security_dxe`].
pub(crate) const SECURITY_DXE_PATCH_OFFSET: usize = 0x124;

/// A SecurityDxe with the function that the patch looks for.
pub(crate) fn security_dxe() -> Vec<u8> {
    let mut file = pe_file(0x200, 1);
    // PUSH {R4-R8,LR}; MOVS R?, R?; SUB SP, SP, #0x28; MOV R?, R?;
    // MOVWNE R?, #?; MOV R?, #0x20
    file[SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 24].copy_from_slice(&[
        0xF0, 0x41, 0x2D, 0xE9, 0x00, 0x40, 0xB0, 0xE1, 0x28, 0xD0, 0x4D, 0xE2, 0x01, 0x50, 0xA0,
        0xE1, 0x00, 0x00, 0x0F, 0x13, 0x20, 0x60, 0xA0, 0xE3,
    ]);
    file
}

/// Offset of the first branch that the SecurityServicesDxe patch changes in
/// [`security_services_dxe`].
pub(crate) const SERVICES_PATCH_OFFSET_1: usize = 0x150;

/// Offset of the second branch that the SecurityServicesDxe patch changes in
/// [`security_services_dxe`].
pub(crate) const SERVICES_PATCH_OFFSET_2: usize = 0x1A0;

/// A SecurityServicesDxe with the two branches that the patch looks for.
pub(crate) fn security_services_dxe() -> Vec<u8> {
    let mut file = pe_file(0x240, 2);
    // LDRB R?, [R?, #0x10]; TST R?, #0x80; BEQ ?
    file[SERVICES_PATCH_OFFSET_1..SERVICES_PATCH_OFFSET_1 + 12].copy_from_slice(&[
        0x10, 0x30, 0xD4, 0xE5, 0x80, 0x00, 0x10, 0xE3, 0x07, 0x00, 0x00, 0x0A,
    ]);
    // LDRB R?, [R?, #0x11]; TST R?, #0x40; BEQ ?
    file[SERVICES_PATCH_OFFSET_2..SERVICES_PATCH_OFFSET_2 + 12].copy_from_slice(&[
        0x11, 0x20, 0xD5, 0xE5, 0x40, 0x0F, 0x10, 0xE3, 0x12, 0x34, 0x56, 0x0A,
    ]);
    file
}
