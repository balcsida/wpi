//! Tests of [`Uefi`] on synthetic images from [`crate::testutil`].

use crate::testutil::*;
use crate::{Error, Guid, Image, Uefi, lzma};

fn sample_files() -> Vec<TestFile> {
    let mut boot_manager = TestFile::new(0x33, Some("BootMgrApp"), filler(0x6B, 3));
    boot_manager.body_checksum = true;
    boot_manager.file_type = 0x09;
    let mut raw = TestFile::new(0x44, None, filler(0x30, 4));
    raw.section_type = 0x19;
    raw.file_type = 0x02;
    vec![
        TestFile::new(0x11, Some("SecurityDxe"), security_dxe()),
        TestFile::new(0x22, Some("SecurityServicesDxe"), security_services_dxe()),
        boot_manager,
        raw,
    ]
}

struct Sample {
    inner: Inner,
    compressed: Vec<u8>,
    outer: Outer,
}

fn sample_with(files: &[TestFile], inner_free_space: usize, options: &OuterOptions) -> Sample {
    let inner = inner_image(files, inner_free_space, options.padding);
    let compressed = lzma::compress(&inner.image).unwrap();
    let outer = outer_image(&compressed, options);
    Sample {
        inner,
        compressed,
        outer,
    }
}

fn sample() -> Sample {
    sample_with(&sample_files(), 0x40, &OuterOptions::default())
}

fn all_options() -> Vec<OuterOptions> {
    let mut list = Vec::new();
    for bits in 0u32..32 {
        list.push(OuterOptions {
            leading_file: bits & 1 != 0,
            leading_section: bits & 2 != 0,
            trailing_section: bits & 4 != 0,
            trailing_file: bits & 8 != 0,
            body_checksum: bits & 16 != 0,
            padding: if bits % 3 == 0 { 0x00 } else { 0xFF },
            ..OuterOptions::default()
        });
    }
    list
}

fn read_u24(image: &[u8], offset: usize) -> u32 {
    u32::from(image[offset])
        | u32::from(image[offset + 1]) << 8
        | u32::from(image[offset + 2]) << 16
}

fn read_u32(image: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(image[offset..offset + 4].try_into().unwrap())
}

fn set_file_size(image: &mut [u8], file_offset: usize, size: u32) {
    image[file_offset + 0x14..file_offset + 0x17].copy_from_slice(&size.to_le_bytes()[..3]);
    fix_file_header_checksum(image, file_offset);
}

fn fix_file_header_checksum(image: &mut [u8], file_offset: usize) {
    let mut header = image[file_offset..file_offset + 0x17].to_vec();
    header[0x10] = 0;
    header[0x11] = 0;
    image[file_offset + 0x10] = sum8(&header);
}

// ---------------------------------------------------------------- parsing

#[test]
fn parses_the_layout() {
    let sample = sample();
    let uefi = Uefi::parse(&sample.outer.image).unwrap();

    let layout = uefi.layout();
    assert_eq!(layout.padding_byte, 0xFF);
    assert_eq!(layout.volume_header_offset, 0x28);
    assert_eq!(layout.volume_header_offset, sample.outer.volume_offset);
    assert_eq!(layout.volume_size, sample.outer.volume_size);
    assert_eq!(layout.volume_header_size, 0x48);
    assert_eq!(layout.file_header_offset, 0x70);
    assert_eq!(layout.file_header_offset, sample.outer.file_offset);
    assert_eq!(layout.section_header_offset, 0x88);
    assert_eq!(layout.section_header_offset, sample.outer.section_offset);
    assert_eq!(layout.compressed_offset, 0xA0);
    assert_eq!(layout.compressed_offset, sample.outer.compressed_offset);
    assert_eq!(layout.compressed_size, sample.compressed.len() as u32);
    assert_eq!(layout.decompressed_volume_section_header_offset, 0);
    assert_eq!(layout.decompressed_volume_header_offset, 4);

    assert_eq!(uefi.binary(), sample.outer.image);
    assert_eq!(uefi.decompressed_image(), sample.inner.image);
}

#[test]
fn lists_the_files() {
    let sample = sample();
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    let source = sample_files();

    let files = uefi.files();
    assert_eq!(files.len(), 4);
    for ((file, expected), place) in files.iter().zip(&source).zip(&sample.inner.places) {
        assert_eq!(file.guid, Guid::from_bytes(expected.guid));
        assert_eq!(file.name.as_deref(), expected.name);
        assert_eq!(file.file_type, expected.file_type);
        assert_eq!(file.size as usize, expected.binary.len());
        assert_eq!(file.file_offset, place.file_offset);
        assert_eq!(file.section_offset, place.file_offset + 0x18);
        assert_eq!(file.binary_offset, place.file_offset + 0x1C);
    }

    // The first file starts right after the header of the inner volume.
    assert_eq!(files[0].file_offset, 0x4C);
    assert_eq!(files[0].name.as_deref(), Some("SecurityDxe"));
    assert_eq!(files[3].name, None);
    assert_eq!(
        files[0].guid.to_string(),
        "11111111-1111-1111-1111-111111111111"
    );
}

#[test]
fn gets_files_by_name_and_guid() {
    let sample = sample();
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    let source = sample_files();

    assert_eq!(uefi.file("SecurityDxe").unwrap().unwrap(), source[0].binary);
    assert_eq!(uefi.file("securitydxe").unwrap().unwrap(), source[0].binary);
    assert_eq!(uefi.file("BOOTMGRAPP").unwrap().unwrap(), source[2].binary);
    assert_eq!(uefi.file("Security").unwrap(), None);
    assert_eq!(uefi.file("").unwrap(), None);

    // The text form of a GUID works as a name, also for a file without a name.
    assert_eq!(
        uefi.file("44444444-4444-4444-4444-444444444444")
            .unwrap()
            .unwrap(),
        source[3].binary
    );
    assert_eq!(
        uefi.file("22222222-2222-2222-2222-222222222222")
            .unwrap()
            .unwrap(),
        source[1].binary
    );
    assert_eq!(
        uefi.file("{44444444-4444-4444-4444-444444444444}").unwrap(),
        None
    );

    assert_eq!(
        uefi.file_by_guid(Guid::from_bytes([0x33; 16]))
            .unwrap()
            .unwrap(),
        source[2].binary
    );
    assert_eq!(
        uefi.file_by_guid(Guid::from_bytes([0x55; 16])).unwrap(),
        None
    );

    assert_eq!(uefi.find_file("securityservicesdxe").unwrap().size, 0x240);
    assert!(uefi.find_file("nothing").is_none());
}

#[test]
fn guid_text_is_in_dotnet_order() {
    let mut files = sample_files();
    files[3].guid = [
        0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9,
        0x3B,
    ];
    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert_eq!(
        uefi.files()[3].guid.to_string(),
        "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
    );
    assert_eq!(
        uefi.file("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
            .unwrap()
            .unwrap(),
        files[3].binary
    );
}

#[test]
fn names_lose_trailing_nuls_and_spaces_only() {
    let mut files = sample_files();
    files[2].name = Some(" Boot Mgr \0 \0");
    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert_eq!(uefi.files()[2].name.as_deref(), Some(" Boot Mgr"));
    assert!(uefi.file(" boot mgr").unwrap().is_some());
}

#[test]
fn parses_every_arrangement_of_the_outer_volume() {
    let files = sample_files();
    for options in all_options() {
        let sample = sample_with(&files, 0x40, &options);
        let uefi = Uefi::parse(&sample.outer.image).unwrap();
        let layout = uefi.layout();
        assert_eq!(layout.padding_byte, options.padding);
        assert_eq!(layout.file_header_offset, sample.outer.file_offset);
        assert_eq!(layout.section_header_offset, sample.outer.section_offset);
        assert_eq!(layout.compressed_offset, sample.outer.compressed_offset);
        assert_eq!(layout.compressed_size, sample.outer.compressed_size);
        assert_eq!(uefi.decompressed_image(), sample.inner.image);
        assert_eq!(uefi.files().len(), 4);
    }
}

#[test]
fn volume_is_found_by_its_signature() {
    // Bytes in front of the image move everything, the Qualcomm header included.
    let sample = sample();
    let mut image = vec![0x77u8; 0x35];
    image.extend_from_slice(&sample.outer.image);
    let uefi = Uefi::parse(&image).unwrap();
    assert_eq!(uefi.layout().volume_header_offset, 0x28 + 0x35);
    assert_eq!(uefi.decompressed_image(), sample.inner.image);
}

#[test]
fn a_file_that_ends_at_the_end_of_the_volume_is_not_listed() {
    // Kept from the C# code, which stops at "file end >= volume end".
    let mut files = sample_files();
    files[3].binary = filler(0x34, 4);
    let last = files[3].build(0xFF);
    assert_eq!(last.len() % 8, 0, "the last file must need no padding");

    let sample = sample_with(&files, 0, &OuterOptions::default());
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert_eq!(uefi.files().len(), 3);
    assert_eq!(
        (sample.inner.places[3].file_offset + sample.inner.places[3].file_size) as usize,
        sample.inner.image.len()
    );

    // One byte of free space is enough to have it listed.
    let mut inner = sample.inner.image.clone();
    inner.push(0xFF);
    let volume_size = inner.len() as u32 - 4;
    inner[4 + 0x20..4 + 0x24].copy_from_slice(&volume_size.to_le_bytes());
    inner[4 + 0x32..4 + 0x34].fill(0);
    let checksum = sum16(&inner[4..4 + VOLUME_HEADER_SIZE]);
    inner[4 + 0x32..4 + 0x34].copy_from_slice(&checksum.to_le_bytes());
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    let uefi = Uefi::parse(&outer.image).unwrap();
    assert_eq!(uefi.files().len(), 4);

    let sample = sample_with(&files, 8, &OuterOptions::default());
    let uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert_eq!(uefi.files().len(), 4);
}

#[test]
fn free_space_ends_the_list_of_files() {
    let files = sample_files();
    for free_space in [0x18usize, 0x20, 0x400] {
        let sample = sample_with(&files, free_space, &OuterOptions::default());
        let uefi = Uefi::parse(&sample.outer.image).unwrap();
        assert_eq!(uefi.files().len(), 4, "free space {free_space:#x}");
    }
}

#[test]
fn padding_byte_follows_the_outer_volume() {
    // The inner volume is searched for free space with the padding byte of the
    // outer volume, whatever its own header says.
    let files = sample_files();

    // 0x00 outside and 0xFF inside: the free space looks like a file of
    // 0xFFFFFF bytes, which reaches past the end of the volume and so ends
    // the list all the same.
    let inner = inner_image(&files, 0x40, 0xFF);
    let options = OuterOptions {
        padding: 0x00,
        ..OuterOptions::default()
    };
    let outer = outer_image(&lzma::compress(&inner.image).unwrap(), &options);
    let uefi = Uefi::parse(&outer.image).unwrap();
    assert_eq!(uefi.layout().padding_byte, 0x00);
    assert_eq!(uefi.files().len(), 4);

    // 0xFF outside and 0x00 inside: the free space looks like a file of no
    // bytes whose checksum is wrong.
    let inner = inner_image(&files, 0x40, 0x00);
    let free_space = (inner.image.len() - 0x40) as u32;
    let options = OuterOptions::default();
    let outer = outer_image(&lzma::compress(&inner.image).unwrap(), &options);
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::FileChecksum {
            image: Image::Decompressed,
            offset
        }) if offset == free_space
    ));
}

// ----------------------------------------------------------- parse errors

#[test]
fn missing_signature_is_an_error() {
    assert!(matches!(
        Uefi::parse(&[]),
        Err(Error::VolumeSignatureNotFound)
    ));
    assert!(matches!(
        Uefi::parse(&[0u8; 0x400]),
        Err(Error::VolumeSignatureNotFound)
    ));
    // A signature too close to the start puts the header before the image.
    let mut image = vec![0u8; 0x400];
    image[0x10..0x14].copy_from_slice(b"_FVH");
    assert!(matches!(Uefi::parse(&image), Err(Error::Bytes(_))));
}

#[test]
fn wrong_volume_checksums_are_errors() {
    let sample = sample();

    let mut image = sample.outer.image.clone();
    image[0x28 + 0x37] ^= 1;
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::VolumeChecksum {
            image: Image::Binary,
            offset: 0x28
        })
    ));

    let mut inner = sample.inner.image.clone();
    inner[4 + 0x37] ^= 1;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::VolumeChecksum {
            image: Image::Decompressed,
            offset: 4
        })
    ));

    let mut inner = sample.inner.image.clone();
    inner[4 + 0x28] = b'X';
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::InnerVolumeSignature)
    ));
}

#[test]
fn wrong_file_checksums_are_errors() {
    let sample = sample();

    // Header of the outer file.
    let mut image = sample.outer.image.clone();
    image[0x70 + 3] ^= 0x10;
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::FileChecksum {
            image: Image::Binary,
            offset: 0x70
        })
    ));

    // A fixed file checksum that is neither 0xAA nor 0x55.
    let mut image = sample.outer.image.clone();
    image[0x70 + 0x11] = 0x5A;
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::FileChecksum {
            image: Image::Binary,
            ..
        })
    ));
    image[0x70 + 0x11] = 0x55;
    assert!(Uefi::parse(&image).is_ok());

    // Header of an inner file.
    let place = sample.inner.places[1];
    let mut inner = sample.inner.image.clone();
    inner[place.file_offset as usize + 5] ^= 0x10;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::FileChecksum {
            image: Image::Decompressed,
            offset
        }) if offset == place.file_offset
    ));

    // Body of an inner file that has a checksum over its body.
    let place = sample.inner.places[2];
    let mut inner = sample.inner.image.clone();
    inner[place.file_offset as usize + 0x30] ^= 0x10;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::FileChecksum {
            image: Image::Decompressed,
            offset
        }) if offset == place.file_offset
    ));

    // The body of a file without such a checksum is not looked at.
    let place = sample.inner.places[0];
    let mut inner = sample.inner.image.clone();
    inner[place.file_offset as usize + 0x30] ^= 0x10;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(Uefi::parse(&outer.image).is_ok());
}

#[test]
fn outer_checksum_over_the_file_body_is_verified() {
    let options = OuterOptions {
        body_checksum: true,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    assert!(Uefi::parse(&sample.outer.image).is_ok());

    // The slack of an LZMA stream does not matter to the decoder, but it is
    // part of the file body.
    let options = OuterOptions {
        slack: 4,
        ..options
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    assert!(Uefi::parse(&sample.outer.image).is_ok());
    let mut image = sample.outer.image.clone();
    let slack = (sample.outer.compressed_offset + sample.outer.compressed_size - 1) as usize;
    image[slack] ^= 1;
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::FileChecksum {
            image: Image::Binary,
            ..
        })
    ));
}

#[test]
fn missing_volume_image_file_is_an_error() {
    // Without free space the walk over the files reaches the end of the volume.
    let options = OuterOptions {
        file_type: 0x02,
        free_space: 0,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    assert!(matches!(
        Uefi::parse(&sample.outer.image),
        Err(Error::VolumeImageFileNotFound)
    ));

    // With free space it reaches the padding first, which is no valid file.
    let options = OuterOptions {
        file_type: 0x02,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    assert!(matches!(
        Uefi::parse(&sample.outer.image),
        Err(Error::FileChecksum {
            image: Image::Binary,
            ..
        })
    ));
}

#[test]
fn missing_compressed_section_is_an_error() {
    let sample = sample();
    let mut image = sample.outer.image.clone();
    // Turn the GUID-defined section into a raw section.
    image[sample.outer.section_offset as usize + 3] = 0x19;
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::CompressedSectionNotFound)
    ));
}

#[test]
fn missing_inner_volume_section_is_an_error() {
    let sample = sample();
    let mut inner = sample.inner.image.clone();
    inner[3] = 0x19;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::InnerVolumeNotFound)
    ));
}

#[test]
fn entries_without_size_are_errors_not_endless_loops() {
    // An outer file of size zero in front of the volume image file.
    let options = OuterOptions {
        leading_file: true,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    let mut image = sample.outer.image.clone();
    image[0x70 + 0x13] = 0; // No checksum over a body of negative size
    image[0x70 + 0x11] = 0xAA;
    set_file_size(&mut image, 0x70, 0);
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::EndlessLoop {
            image: Image::Binary,
            offset: 0x70
        })
    ));

    // An outer section of size zero in front of the compressed section.
    let options = OuterOptions {
        leading_section: true,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    let mut image = sample.outer.image.clone();
    image[0x88..0x8B].fill(0);
    assert!(matches!(
        Uefi::parse(&image),
        Err(Error::EndlessLoop {
            image: Image::Binary,
            offset: 0x88
        })
    ));

    // A root section of size zero in the decompressed data.
    let sample = self::sample();
    let mut inner = sample.inner.image.clone();
    inner[..3].fill(0);
    inner[3] = 0x19;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::EndlessLoop {
            image: Image::Decompressed,
            offset: 0
        })
    ));

    // An inner file of size zero.
    let place = sample.inner.places[1];
    let mut inner = sample.inner.image.clone();
    set_file_size(&mut inner, place.file_offset as usize, 0);
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::EndlessLoop {
            image: Image::Decompressed,
            offset
        }) if offset == place.file_offset
    ));

    // A section of size zero in an inner file.
    let mut inner = sample.inner.image.clone();
    let section = place.file_offset as usize + 0x18;
    inner[section..section + 3].fill(0);
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());
    assert!(matches!(
        Uefi::parse(&outer.image),
        Err(Error::EndlessLoop {
            image: Image::Decompressed,
            offset
        }) if offset == place.file_offset + 0x18
    ));
}

#[test]
fn truncated_images_never_panic() {
    let options = OuterOptions {
        leading_file: true,
        leading_section: true,
        trailing_section: true,
        trailing_file: true,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    let image = &sample.outer.image;
    let end_of_volume = (sample.outer.volume_offset + sample.outer.volume_size) as usize;
    for len in 0..image.len() {
        let result = Uefi::parse(&image[..len]);
        // Everything up to the end of the compressed section is needed.
        let needed = (sample.outer.compressed_offset + sample.outer.compressed_size) as usize;
        assert_eq!(result.is_ok(), len >= needed, "length {len:#x}");
        if let Ok(mut uefi) = result {
            // Rebuilding needs the whole volume.
            let rebuilt = uefi.rebuild_with_compressed(&sample.compressed);
            assert_eq!(rebuilt.is_ok(), len >= end_of_volume, "length {len:#x}");
        }
    }
}

#[test]
fn damaged_images_never_panic() {
    let options = OuterOptions {
        leading_file: true,
        leading_section: true,
        trailing_section: true,
        trailing_file: true,
        body_checksum: false,
        ..OuterOptions::default()
    };
    let sample = sample_with(&sample_files(), 0x40, &options);
    let replacement = filler(0x150, 9);

    let exercise = |image: &[u8]| {
        let Ok(mut uefi) = Uefi::parse(image) else {
            return;
        };
        let names: Vec<String> = uefi
            .files()
            .iter()
            .map(|file| file.name.clone().unwrap_or_else(|| file.guid.to_string()))
            .collect();
        for name in &names {
            let _ = uefi.file(name);
        }
        let _ = uefi.clone().patch_files();
        for name in &names {
            let mut copy = uefi.clone();
            let _ = copy.replace_file(name, &replacement);
            let _ = copy.replace_file(name, &replacement[..0x21]);
            let _ = copy.rebuild_with_compressed(&sample.compressed);
        }
        let _ = uefi.rebuild_with_compressed(&sample.compressed);
        let _ = uefi.rebuild_with_compressed(&replacement);
    };

    // Damage to the outer image. The uncompressed size in the LZMA header is
    // left alone: a wrong size there makes the decoder produce up to 2 GiB.
    let size_field = sample.outer.compressed_offset as usize + 5;
    let end_of_stream = (sample.outer.compressed_offset + sample.outer.compressed_size) as usize;
    for position in 0..sample.outer.image.len() {
        if (size_field..size_field + 8).contains(&position) {
            continue;
        }
        // Inside the compressed data one change per byte is enough.
        let values: &[u8] = if position > size_field && position < end_of_stream {
            &[0x01]
        } else {
            &[0x01, 0x80, 0xFF]
        };
        for &flip in values {
            let mut image = sample.outer.image.clone();
            image[position] ^= flip;
            exercise(&image);
        }
    }

    // Damage to the decompressed data, which is what the checks of the outer
    // image let through.
    for position in 0..sample.inner.image.len() {
        for flip in [0x01u8, 0x80, 0xFF] {
            let mut inner = sample.inner.image.clone();
            inner[position] ^= flip;
            let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
            // Put the damaged data in place of the real one through the
            // stream of a stored volume: compress it and parse again.
            let compressed = lzma::compress(&inner).unwrap();
            let Ok(image) = uefi.rebuild_with_compressed(&compressed) else {
                continue;
            };
            exercise(&image);
        }
    }
}

// --------------------------------------------------------- replacing files

#[test]
fn replaces_a_file_of_the_same_size_in_place() {
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    let before = uefi.decompressed_image().to_vec();
    let files_before = uefi.files().to_vec();

    let new_binary = filler(0x200, 77);
    uefi.replace_file("securitydxe", &new_binary).unwrap();

    let after = uefi.decompressed_image();
    assert_eq!(after.len(), before.len());
    let start = files_before[0].binary_offset as usize;
    assert_eq!(&after[start..start + 0x200], new_binary);
    assert_eq!(uefi.file("SecurityDxe").unwrap().unwrap(), new_binary);
    assert_eq!(uefi.files(), files_before);

    // Nothing else changed: this file has a fixed checksum, and the volume
    // header does not cover the files.
    let mut expected = before.clone();
    expected[start..start + 0x200].copy_from_slice(&new_binary);
    assert_eq!(after, expected);
    assert!(file_checksum_is_valid(
        after,
        files_before[0].file_offset as usize
    ));
    assert!(volume_checksum_is_valid(after, 4));

    // The outer image is not touched before a rebuild.
    assert_eq!(uefi.binary(), sample.outer.image);
}

#[test]
fn replacing_in_place_updates_the_checksum_over_the_body() {
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    let file = uefi.find_file("BootMgrApp").unwrap().clone();
    let before = uefi.decompressed_image().to_vec();
    assert!(file_checksum_is_valid(&before, file.file_offset as usize));

    let new_binary = filler(0x6B, 78);
    uefi.replace_file("BootMgrApp", &new_binary).unwrap();
    let after = uefi.decompressed_image();
    assert_ne!(
        after[file.file_offset as usize + 0x11],
        before[file.file_offset as usize + 0x11]
    );
    assert!(file_checksum_is_valid(after, file.file_offset as usize));
    assert_eq!(uefi.file("BootMgrApp").unwrap().unwrap(), new_binary);

    // Another size with the same padded size also stays in place. The size in
    // the section header and in the list of files stays what it was.
    let shorter = filler(0x69, 79);
    uefi.replace_file("BootMgrApp", &shorter).unwrap();
    let after = uefi.decompressed_image();
    assert_eq!(after.len(), before.len());
    let start = file.binary_offset as usize;
    assert_eq!(&after[start..start + 0x69], shorter);
    // Three bytes of section padding in place of the last two bytes and the
    // one byte of padding that was there.
    assert_eq!(&after[start + 0x69..start + 0x6C], [0xFF, 0xFF, 0xFF]);
    assert_eq!(read_u24(after, file.section_offset as usize), 4 + 0x6B);
    assert_eq!(uefi.find_file("BootMgrApp").unwrap().size, 0x6B);
    assert!(file_checksum_is_valid(after, file.file_offset as usize));
}

#[test]
fn a_fixed_file_checksum_of_55_becomes_aa() {
    let sample = sample();
    let place = sample.inner.places[0];
    let mut inner = sample.inner.image.clone();
    inner[place.file_offset as usize + 0x11] = 0x55;
    let outer = outer_image(&lzma::compress(&inner).unwrap(), &OuterOptions::default());

    let mut uefi = Uefi::parse(&outer.image).unwrap();
    let binary = uefi.file("SecurityDxe").unwrap().unwrap();
    uefi.replace_file("SecurityDxe", &binary).unwrap();
    assert_eq!(
        uefi.decompressed_image()[place.file_offset as usize + 0x11],
        0xAA
    );
}

#[test]
fn replaces_a_file_with_one_of_another_size() {
    // The first file is a multiple of 8 bytes long, and so is the change. That
    // is the case in which the C# code builds a sound volume.
    let mut files = sample_files();
    let old = files[0].build(0xFF);
    assert_eq!(old.len() % 8, 0);

    for new_len in [0x200usize - 0x48, 0x200 + 8, 0x200 + 0x400] {
        let sample = sample_with(&files, 0x40, &OuterOptions::default());
        let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
        let files_before = uefi.files().to_vec();

        let new_binary = filler(new_len, 80);
        uefi.replace_file("SecurityDxe", &new_binary).unwrap();

        // The same as a volume that is built with the new file from the
        // start, but for the block map in the volume header: the C# code
        // changes the size of the volume and leaves the block map as it was.
        files[0].binary = new_binary.clone();
        let mut expected = inner_image(&files, 0x40, 0xFF).image;
        files[0].binary = security_dxe();
        let block_map = 4 + 0x38..4 + 0x40;
        assert_ne!(
            expected[block_map.clone()],
            sample.inner.image[block_map.clone()]
        );
        expected[block_map.clone()].copy_from_slice(&sample.inner.image[block_map]);
        expected[4 + 0x32..4 + 0x34].fill(0);
        let checksum = sum16(&expected[4..4 + VOLUME_HEADER_SIZE]);
        expected[4 + 0x32..4 + 0x34].copy_from_slice(&checksum.to_le_bytes());
        assert!(
            uefi.decompressed_image() == expected,
            "new length {new_len:#x}"
        );
        assert!(volume_checksum_is_valid(uefi.decompressed_image(), 4));

        // The files that follow have moved.
        let delta = (new_len as u32).wrapping_sub(0x200);
        let files_after = uefi.files();
        assert_eq!(files_after[0].file_offset, files_before[0].file_offset);
        for (after, before) in files_after.iter().zip(&files_before).skip(1) {
            assert_eq!(after.file_offset, before.file_offset.wrapping_add(delta));
            assert_eq!(
                after.section_offset,
                before.section_offset.wrapping_add(delta)
            );
            assert_eq!(
                after.binary_offset,
                before.binary_offset.wrapping_add(delta)
            );
            assert_eq!(after.size, before.size);
        }
        for (i, file) in files_after.iter().enumerate().skip(1) {
            assert_eq!(
                uefi.file_by_guid(file.guid).unwrap().unwrap(),
                files[i].binary
            );
        }

        // Kept from the C# code: the size in the list is the old one.
        assert_eq!(files_after[0].size, 0x200);
        let got = uefi.file("SecurityDxe").unwrap().unwrap();
        assert_eq!(got.len(), 0x200);
        let common = new_len.min(0x200);
        assert_eq!(got[..common], new_binary[..common]);

        // The result parses, and then the size is the new one.
        let outer = outer_image(
            &lzma::compress(uefi.decompressed_image()).unwrap(),
            &OuterOptions::default(),
        );
        let reparsed = Uefi::parse(&outer.image).unwrap();
        assert_eq!(reparsed.file("SecurityDxe").unwrap().unwrap(), new_binary);
        assert_eq!(reparsed.files().len(), 4);
    }
}

#[test]
fn resizing_a_file_keeps_the_mistakes_of_the_csharp_code() {
    // BootMgrApp is 0x18 + 4 + 0x6B + 1 + 4 + 22 = 0xA2 bytes long, which
    // leaves 6 bytes of padding after it.
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    let before = uefi.decompressed_image().to_vec();
    let file = uefi.find_file("BootMgrApp").unwrap().clone();
    let next = uefi.files()[3].clone();
    let old_file_size = read_u24(&before, file.file_offset as usize + 0x14);
    assert_eq!(old_file_size, 0xA2);
    assert_eq!(next.file_offset, file.file_offset + 0xA8);
    let volume_size = read_u32(&before, 4 + 0x20);

    // 8 bytes more: the padded size of the section grows by 8.
    let new_binary = filler(0x73, 81);
    uefi.replace_file("BootMgrApp", &new_binary).unwrap();
    let after = uefi.decompressed_image();

    // The image grows by the change of the padded file size.
    assert_eq!(after.len(), before.len() + 8);
    let start = file.binary_offset as usize;
    assert_eq!(&after[start..start + 0x73], new_binary);
    assert_eq!(after[start + 0x73], 0xFF);
    // The name section follows as before.
    assert_eq!(
        &after[start + 0x74..start + 0x74 + 26],
        &before[start + 0x6C..start + 0x6C + 26]
    );

    // All four sizes change by 8 plus twice the old padding of the file,
    // where 8 is right for the file, the volume and the section around it.
    let delta = 8 + 2 * 6;
    assert_eq!(
        read_u24(after, file.section_offset as usize),
        4 + 0x6B + delta
    );
    assert_eq!(
        read_u24(after, file.file_offset as usize + 0x14),
        0xA2 + delta
    );
    assert_eq!(read_u32(after, 4 + 0x20), volume_size + delta);
    assert_eq!(read_u24(after, 0), before.len() as u32 + delta);

    // The padding after the file was written past its place and overwritten
    // by the rest of the volume. The real padding is zero.
    let file_end = file.file_offset as usize + 0xAA;
    assert_eq!(&after[file_end..file_end + 6], [0x00; 6]);
    // The rest of the volume follows, 8 bytes further than before.
    assert_eq!(&after[file_end + 6..], &before[file_end + 6 - 8..]);
    assert_eq!(
        &after[file_end + 6..file_end + 6 + 0x4C],
        sample_files()[3].build(0xFF)
    );

    // The file that follows has moved by 8 bytes. Its offsets in the list
    // have moved by the wrong amount.
    let moved = &uefi.files()[3];
    assert_eq!(moved.file_offset, next.file_offset + delta);
    assert_eq!(moved.section_offset, next.section_offset + delta);
    assert_eq!(moved.binary_offset, next.binary_offset + delta);
    assert_eq!(uefi.files()[2].size, 0x6B);
    assert_ne!(
        uefi.file_by_guid(moved.guid).unwrap().unwrap(),
        sample_files()[3].binary
    );

    // The checksums are those of the wrong sizes.
    assert!(volume_checksum_is_valid(after, 4));
    assert!(file_checksum_is_valid(after, file.file_offset as usize));
}

#[test]
fn replacing_an_unknown_file_is_an_error() {
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert!(matches!(
        uefi.replace_file("NoSuchDxe", &[1, 2, 3]),
        Err(Error::FileNotFound(name)) if name == "NoSuchDxe"
    ));
    assert_eq!(uefi.decompressed_image(), sample.inner.image);
}

// ------------------------------------------------------------- rebuilding

/// What `rebuild_with_compressed` makes of `image` when the stream keeps its
/// size: the Qualcomm header without signature, and nothing after the volume.
fn stripped(sample: &Sample) -> Vec<u8> {
    let mut expected = sample.outer.image.clone();
    let code_size = read_u32(&expected, 0x14);
    expected[0x10..0x14].copy_from_slice(&code_size.to_le_bytes());
    expected[0x18..0x28].fill(0);
    let end_of_volume = (sample.outer.volume_offset + sample.outer.volume_size) as usize;
    expected[end_of_volume..].fill(0);
    expected
}

#[test]
fn rebuilding_with_the_same_stream_only_strips_the_signature() {
    let files = sample_files();
    for options in all_options() {
        let sample = sample_with(&files, 0x40, &options);
        let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
        let rebuilt = uefi.rebuild_with_compressed(&sample.compressed).unwrap();

        assert!(rebuilt == stripped(&sample));
        assert_eq!(uefi.binary(), rebuilt);
        assert_eq!(
            uefi.layout().compressed_size,
            sample.compressed.len() as u32
        );

        // The size of the image went from "code, signature and certificates"
        // to "code".
        assert_eq!(read_u32(&rebuilt, 0x10), sample.outer.volume_size);
        assert_eq!(&rebuilt[0x18..0x28], [0u8; 16]);
        assert_eq!(rebuilt.len(), sample.outer.image.len());
    }
}

#[test]
fn rebuilding_strips_the_signature_at_fixed_offsets() {
    // Kept from the C# code: the Qualcomm header is taken to be at offset 0,
    // also when the volume was found somewhere else.
    let sample = sample();
    let mut image = vec![0x77u8; 0x40];
    image.extend_from_slice(&sample.outer.image);
    let mut uefi = Uefi::parse(&image).unwrap();
    let rebuilt = uefi.rebuild_with_compressed(&sample.compressed).unwrap();
    assert_eq!(&rebuilt[..0x10], [0x77u8; 0x10]);
    assert_eq!(&rebuilt[0x10..0x14], [0x77u8; 4]);
    assert_eq!(&rebuilt[0x14..0x18], [0x77u8; 4]);
    assert_eq!(&rebuilt[0x18..0x28], [0u8; 16]);
    assert_eq!(&rebuilt[0x28..0x40], [0x77u8; 0x18]);
}

/// Checks an image that was rebuilt around `compressed`.
fn check_rebuilt(sample: &Sample, options: &OuterOptions, rebuilt: &[u8], compressed: &[u8]) {
    let outer = &sample.outer;
    let volume = outer.volume_offset as usize;
    let volume_end = volume + outer.volume_size as usize;
    let file = outer.file_offset as usize;
    let section = outer.section_offset as usize;
    let stream = outer.compressed_offset as usize;
    let original = &outer.image;
    let padding = options.padding;

    assert_eq!(rebuilt.len(), original.len());
    assert!(volume_checksum_is_valid(rebuilt, volume));
    assert!(file_checksum_is_valid(rebuilt, file));

    // Up to the compressed stream only the sizes and checksums differ.
    let mut head = original[..stream].to_vec();
    let code_size = read_u32(&head, 0x14);
    head[0x10..0x14].copy_from_slice(&code_size.to_le_bytes());
    head[0x18..0x28].fill(0);
    head[volume + 0x32..volume + 0x34].copy_from_slice(&rebuilt[volume + 0x32..volume + 0x34]);
    head[file + 0x10..file + 0x12].copy_from_slice(&rebuilt[file + 0x10..file + 0x12]);
    head[file + 0x14..file + 0x17].copy_from_slice(&rebuilt[file + 0x14..file + 0x17]);
    head[section..section + 3].copy_from_slice(&rebuilt[section..section + 3]);
    assert!(rebuilt[..stream] == head);

    // The section holds the stream.
    assert_eq!(read_u24(rebuilt, section), 0x18 + compressed.len() as u32);
    assert_eq!(&rebuilt[stream..stream + compressed.len()], compressed);

    // The file ends after the stream, or after the section that follows it.
    let old_stream_end = stream + outer.compressed_size as usize;
    let new_stream_end = stream + compressed.len();
    let old_file_end = file + outer.file_size as usize;
    let new_file_size = read_u24(rebuilt, file + 0x14) as usize;
    let new_file_end = file + new_file_size;
    if options.trailing_section {
        let old_section_start = old_stream_end.next_multiple_of(4);
        let new_section_start = new_stream_end.next_multiple_of(4);
        assert!(
            rebuilt[new_stream_end..new_section_start]
                .iter()
                .all(|&byte| byte == padding)
        );
        assert_eq!(
            new_file_end - new_section_start,
            old_file_end - old_section_start
        );
        assert_eq!(
            &rebuilt[new_section_start..new_file_end],
            &original[old_section_start..old_file_end]
        );
    } else {
        assert_eq!(new_file_end, new_stream_end);
    }

    // The rest of the volume follows the padded file. The volume keeps its
    // size, so free space at its end is cut off or added.
    let old_tail = old_file_end.next_multiple_of(8);
    let new_tail = new_file_end.next_multiple_of(8);
    assert!(
        rebuilt[new_file_end..new_tail]
            .iter()
            .all(|&byte| byte == padding)
    );
    if new_tail > old_tail {
        let kept = volume_end - new_tail;
        assert_eq!(
            &rebuilt[new_tail..volume_end],
            &original[old_tail..old_tail + kept]
        );
        assert!(
            original[old_tail + kept..volume_end]
                .iter()
                .all(|&byte| byte == padding)
        );
    } else {
        let moved = volume_end - old_tail;
        assert_eq!(
            &rebuilt[new_tail..new_tail + moved],
            &original[old_tail..volume_end]
        );
        assert!(
            rebuilt[new_tail + moved..volume_end]
                .iter()
                .all(|&byte| byte == padding)
        );
    }

    // Signature and certificates are gone.
    assert!(rebuilt[volume_end..].iter().all(|&byte| byte == 0));
}

#[test]
fn rebuilds_around_a_stream_of_another_size() {
    let files = sample_files();
    for mut options in all_options() {
        // The stream in the image has slack after it, so that the plain stream
        // is shorter. With slack of its own it is longer.
        options.slack = 21;
        let sample = sample_with(&files, 0x40, &options);

        for change in [
            -21i32, -20, -19, -18, -17, -13, -8, -1, 1, 2, 3, 4, 7, 8, 9, 30,
        ] {
            let mut compressed = sample.compressed.clone();
            compressed.resize(
                (sample.compressed.len() as i32 + 21 + change) as usize,
                0xEE,
            );

            let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
            let rebuilt = uefi.rebuild_with_compressed(&compressed).unwrap();
            check_rebuilt(&sample, &options, &rebuilt, &compressed);
            assert_eq!(uefi.layout().compressed_size, compressed.len() as u32);

            // The new image parses to the same content.
            let reparsed = Uefi::parse(&rebuilt).unwrap();
            assert_eq!(reparsed.decompressed_image(), sample.inner.image);
            assert_eq!(reparsed.files(), uefi.files());
            assert_eq!(reparsed.layout(), uefi.layout());

            // A second rebuild starts from the new image.
            let again = uefi.rebuild_with_compressed(&compressed).unwrap();
            assert!(again == rebuilt);
        }
    }
}

#[test]
fn rebuilding_fails_when_the_stream_does_not_fit() {
    // The volume keeps its size, so the file with its padding has to end
    // inside it. Bytes after the volume do not make room.
    for signature in [0usize, 0x60] {
        for trailing_file in [false, true] {
            let options = OuterOptions {
                free_space: 0x10,
                signature,
                trailing_file,
                ..OuterOptions::default()
            };
            let sample = sample_with(&sample_files(), 0x40, &options);
            let outer = &sample.outer;
            let volume_end = (outer.volume_offset + outer.volume_size) as usize;
            let old_file_end = (outer.file_offset + outer.file_size) as usize;
            let rest = volume_end - 0x10 - old_file_end.next_multiple_of(8);

            let mut results = Vec::new();
            for growth in 0usize..0x30 {
                let mut compressed = sample.compressed.clone();
                compressed.resize(compressed.len() + growth, 0);
                let new_file_end = (old_file_end + growth).next_multiple_of(8);

                let mut uefi = Uefi::parse(&outer.image).unwrap();
                let result = uefi.rebuild_with_compressed(&compressed);
                // Only the free space at the end of the volume can go.
                let fits = new_file_end + rest <= volume_end;
                if fits {
                    let rebuilt = result.unwrap();
                    check_rebuilt(&sample, &options, &rebuilt, &compressed);
                } else if new_file_end <= volume_end {
                    // Kept from the C# code: when the file itself still fits,
                    // what follows it is cut off at the end of the volume,
                    // without a check that only free space is lost.
                    let rebuilt = result.unwrap();
                    assert!(trailing_file);
                    assert_eq!(rebuilt.len(), outer.image.len());
                    let kept = volume_end - new_file_end;
                    let old_tail = old_file_end.next_multiple_of(8);
                    assert_eq!(
                        &rebuilt[new_file_end..volume_end],
                        &outer.image[old_tail..old_tail + kept]
                    );
                    assert!(kept < rest);
                } else {
                    assert!(result.is_err(), "growth {growth:#x}");
                    assert_eq!(uefi.binary(), outer.image);
                    assert_eq!(uefi.layout().compressed_size, outer.compressed_size);
                }
                results.push(fits);
            }
            assert!(results.contains(&true) && results.contains(&false));
        }
    }
}

#[test]
fn rebuild_compresses_the_volume_again() {
    let files = sample_files();
    for options in all_options().into_iter().step_by(5) {
        let sample = sample_with(&files, 0x40, &options);
        let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
        let new_binary = filler(0x30, 90);
        uefi.replace_file("44444444-4444-4444-4444-444444444444", &new_binary)
            .unwrap();
        let rebuilt = uefi.rebuild().unwrap();
        assert_eq!(uefi.binary(), rebuilt);

        let stream_start = sample.outer.compressed_offset as usize;
        let stream = &rebuilt[stream_start..stream_start + uefi.layout().compressed_size as usize];
        assert_eq!(stream[0], lzma::PROPERTIES);
        assert_eq!(read_u32(stream, 1), lzma::DICTIONARY_SIZE);
        assert_eq!(
            read_u32(stream, 5) as usize,
            uefi.decompressed_image().len()
        );
        assert_eq!(read_u32(stream, 9), 0);
        check_rebuilt(&sample, &options, &rebuilt, stream);

        let reparsed = Uefi::parse(&rebuilt).unwrap();
        assert_eq!(reparsed.decompressed_image(), uefi.decompressed_image());
        assert_eq!(
            reparsed
                .file_by_guid(Guid::from_bytes([0x44; 16]))
                .unwrap()
                .unwrap(),
            new_binary
        );
        assert_eq!(
            reparsed.file("SecurityDxe").unwrap().unwrap(),
            security_dxe()
        );
    }
}

// --------------------------------------------------------------- patching

#[test]
fn patch_changes_exactly_the_known_bytes() {
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    let files = uefi.files().to_vec();
    uefi.patch_files().unwrap();

    let mut expected_dxe = security_dxe();
    expected_dxe[PE_CHECKSUM_OFFSET..PE_CHECKSUM_OFFSET + 4].fill(0);
    expected_dxe[SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 8]
        .copy_from_slice(&[0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]);
    assert_eq!(uefi.file("SecurityDxe").unwrap().unwrap(), expected_dxe);

    let mut expected_services = security_services_dxe();
    expected_services[PE_CHECKSUM_OFFSET..PE_CHECKSUM_OFFSET + 4].fill(0);
    assert_eq!(expected_services[SERVICES_PATCH_OFFSET_1 + 11], 0x0A);
    expected_services[SERVICES_PATCH_OFFSET_1 + 11] = 0xEA;
    assert_eq!(expected_services[SERVICES_PATCH_OFFSET_2 + 11], 0x0A);
    expected_services[SERVICES_PATCH_OFFSET_2 + 11] = 0xEA;
    assert_eq!(
        uefi.file("SecurityServicesDxe").unwrap().unwrap(),
        expected_services
    );

    // 4 + 8 bytes in SecurityDxe and 4 + 1 + 1 in SecurityServicesDxe differ
    // at most. Both files have a fixed checksum, so nothing else changes.
    let mut expected = sample.inner.image.clone();
    let start = files[0].binary_offset as usize;
    expected[start..start + expected_dxe.len()].copy_from_slice(&expected_dxe);
    let start = files[1].binary_offset as usize;
    expected[start..start + expected_services.len()].copy_from_slice(&expected_services);
    assert!(uefi.decompressed_image() == expected);
    assert_eq!(uefi.files(), files);
    assert_eq!(uefi.binary(), sample.outer.image);
}

#[test]
fn patch_returns_the_rebuilt_image() {
    let sample = sample();
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    let patched = uefi.patch().unwrap();
    assert_eq!(uefi.binary(), patched);
    assert_eq!(patched.len(), sample.outer.image.len());

    let mut reference = Uefi::parse(&sample.outer.image).unwrap();
    reference.patch_files().unwrap();

    let reparsed = Uefi::parse(&patched).unwrap();
    assert_eq!(
        reparsed.decompressed_image(),
        reference.decompressed_image()
    );
    assert_eq!(reparsed.files(), reference.files());
    let dxe = reparsed.file("SecurityDxe").unwrap().unwrap();
    assert_eq!(
        &dxe[SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 8],
        [0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]
    );
    assert_eq!(read_u32(&patched, 0x10), sample.outer.volume_size);
    assert_eq!(&patched[0x18..0x28], [0u8; 16]);
}

#[test]
fn patch_finds_the_first_match_with_any_wildcard_bytes() {
    let mut files = sample_files();

    // A second copy of the function, earlier in the file and with other
    // bytes at the wildcard positions.
    let mut dxe = security_dxe();
    let earlier = 0xE0;
    dxe.copy_within(
        SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 24,
        earlier,
    );
    for position in [4, 5, 12, 13, 18, 21] {
        dxe[earlier + position] = 0xC3;
    }
    // One byte short of a match, earlier still.
    dxe.copy_within(
        SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 23,
        0xC4,
    );
    dxe[0xC4 + 23] = 0xE2;
    files[0].binary = dxe.clone();

    // In SecurityServicesDxe the second pattern lies before the first.
    let mut services = security_services_dxe();
    let (first, second) = (SERVICES_PATCH_OFFSET_1, SERVICES_PATCH_OFFSET_2);
    let block: Vec<u8> = services[first..first + 12].to_vec();
    services.copy_within(second..second + 12, first);
    services[second..second + 12].copy_from_slice(&block);
    files[1].binary = services.clone();

    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    uefi.patch_files().unwrap();

    let mut expected = dxe;
    expected[PE_CHECKSUM_OFFSET..PE_CHECKSUM_OFFSET + 4].fill(0);
    expected[earlier..earlier + 8]
        .copy_from_slice(&[0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]);
    assert_eq!(uefi.file("SecurityDxe").unwrap().unwrap(), expected);

    let mut expected = services;
    expected[PE_CHECKSUM_OFFSET..PE_CHECKSUM_OFFSET + 4].fill(0);
    expected[first + 11] = 0xEA;
    expected[second + 11] = 0xEA;
    assert_eq!(uefi.file("SecurityServicesDxe").unwrap().unwrap(), expected);
}

#[test]
fn patch_fails_without_the_files_or_the_code() {
    // No SecurityDxe.
    let mut files = sample_files();
    files[0].name = Some("OtherDxe");
    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert!(matches!(
        uefi.patch(),
        Err(Error::FileNotFound(name)) if name == "SecurityDxe"
    ));
    assert_eq!(uefi.decompressed_image(), sample.inner.image);

    // SecurityDxe without the function.
    let mut files = sample_files();
    files[0].binary[SECURITY_DXE_PATCH_OFFSET + 3] = 0xE8;
    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert!(matches!(
        uefi.patch(),
        Err(Error::PatternNotFound {
            file: "SecurityDxe",
            patch: 1
        })
    ));
    assert_eq!(uefi.decompressed_image(), sample.inner.image);

    // SecurityDxe too short for a PE header.
    let mut files = sample_files();
    files[0].binary = filler(0x3E, 5);
    let sample = sample_with(&files, 0x40, &OuterOptions::default());
    let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
    assert!(matches!(uefi.patch(), Err(Error::Bytes(_))));

    // No SecurityServicesDxe, or one without either branch. SecurityDxe is
    // patched by then, as in the C# code.
    for (damage, expected_patch) in [
        (None, 0u8),
        (Some(SERVICES_PATCH_OFFSET_1), 1),
        (Some(SERVICES_PATCH_OFFSET_2), 2),
    ] {
        let mut files = sample_files();
        match damage {
            None => files[1].name = None,
            Some(offset) => files[1].binary[offset + 7] = 0xE2,
        }
        let sample = sample_with(&files, 0x40, &OuterOptions::default());
        let mut uefi = Uefi::parse(&sample.outer.image).unwrap();
        let result = uefi.patch();
        match damage {
            None => assert!(matches!(
                result,
                Err(Error::FileNotFound(name)) if name == "SecurityServicesDxe"
            )),
            Some(_) => assert!(matches!(
                result,
                Err(Error::PatternNotFound {
                    file: "SecurityServicesDxe",
                    patch
                }) if patch == expected_patch
            )),
        }
        let dxe = uefi.file("SecurityDxe").unwrap().unwrap();
        assert_eq!(
            &dxe[SECURITY_DXE_PATCH_OFFSET..SECURITY_DXE_PATCH_OFFSET + 8],
            [0x00, 0x00, 0xA0, 0xE3, 0x1E, 0xFF, 0x2F, 0xE1]
        );
        assert_eq!(
            uefi.file_by_guid(Guid::from_bytes([0x22; 16]))
                .unwrap()
                .unwrap(),
            files[1].binary
        );
        assert_eq!(uefi.binary(), sample.outer.image);
    }
}
