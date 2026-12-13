//! Recognising emergency programmers ("loaders"), from `QualcommLoader.cs`.

use std::fs;
use std::path::Path;

use wpi_bytes::pattern;

use crate::QualcommPartition;
use crate::dotnet_text::{convert_string_to_hex, read_all_lines};

/// The largest file, in bytes, that is looked at as a possible loader.
pub const MAX_LOADER_FILE_SIZE: usize = 0x80000;

/// The most data bytes an Intel HEX file may hold.
const MAX_HEX_DATA_SIZE: usize = 0x40000;

/// Text, stored as UTF-16, that the loaders of protocol version 1 hold.
///
/// It tells a loader apart from SBL1 and other images that are signed with
/// the same key. Version 2 loaders hold `QHSUSB__BULK` and are not accepted,
/// because they only take signed payloads.
const LOADER_MARKER: &str = "QHSUSB_ARMPRG";

/// Decodes the content of an Intel HEX file. Port of `ParseAsHexFile`.
///
/// Returns `None` when the content is not Intel HEX: a line that is not empty
/// does not start with `:`, has an odd number of characters after it, or its
/// length does not fit the byte count in its first byte. `None` is also
/// returned when the file holds more than 0x40000 data bytes.
///
/// These quirks of the C# code are kept:
///
/// - The data of the records of type 0 is joined in the order of the file.
///   Addresses are ignored, and so are records of all other types, the end
///   marker included.
/// - Checksums are not verified.
/// - A character that is not a hex digit is not an error. It gives a byte
///   with an unintended value.
/// - Content without any line that is not empty gives an empty result, not `None`.
/// - The text is decoded as .NET does it: UTF-8, or UTF-16 or UTF-32 when the
///   content starts with a byte order mark.
pub fn parse_intel_hex(file: &[u8]) -> Option<Vec<u8>> {
    let mut data = Vec::new();

    for line in read_all_lines(file) {
        let Some((&start, digits)) = line.split_first() else {
            continue;
        };
        if start != u16::from(b':') {
            return None;
        }

        let record = convert_string_to_hex(digits)?;
        let count = usize::from(*record.first()?);
        if count + 5 != record.len() {
            return None;
        }

        // Byte 3 is the record type. Zero is data.
        if *record.get(3)? == 0 {
            if data.len() + count > MAX_HEX_DATA_SIZE {
                return None;
            }
            data.extend_from_slice(record.get(4..4 + count)?);
        }
    }

    Some(data)
}

/// Checks whether the content of a file is a loader that a phone with the
/// given root key hash accepts, and returns the parsed loader if it is.
///
/// This is what `GetPossibleLoadersForRootKeyHash` does with each file:
///
/// 1. Content of more than [`MAX_LOADER_FILE_SIZE`] bytes is refused.
/// 2. The content is decoded as Intel HEX. If that fails, it is taken as it is.
/// 3. The result is parsed with [`QualcommPartition::parse`]. If parsing
///    fails, there is no loader.
/// 4. If `root_key_hash` is `None`, empty or all zero, the phone accepts any
///    key (an engineering phone) and the hash is not compared. Otherwise the
///    root key hash of the image has to be equal to it, in length as well.
/// 5. The image has to hold the text `QHSUSB_ARMPRG` in UTF-16.
pub fn parse_loader(file: &[u8], root_key_hash: Option<&[u8]>) -> Option<QualcommPartition> {
    if file.len() > MAX_LOADER_FILE_SIZE {
        return None;
    }

    let loader = match parse_intel_hex(file) {
        Some(binary) => QualcommPartition::from_vec(binary, 0),
        None => QualcommPartition::parse(file),
    }
    .ok()?;

    let is_blank = root_key_hash.is_none_or(|hash| hash.iter().all(|&byte| byte == 0));
    if !is_blank && loader.root_key_hash.as_ref().map(<[u8; 32]>::as_slice) != root_key_hash {
        return None;
    }

    pattern::find_utf16le(&loader.binary, LOADER_MARKER)?;
    Some(loader)
}

/// Returns the loaders in a directory that a phone with the given root key
/// hash accepts. Port of `GetPossibleLoadersForRootKeyHash`.
///
/// Every file directly in `directory` is passed to [`parse_loader`]. Files
/// that cannot be read are skipped. The result is in the order in which the
/// file system lists the files. When the directory cannot be listed, or
/// listing it fails halfway, the loaders found so far are returned.
pub fn possible_loaders_for_root_key_hash(
    directory: impl AsRef<Path>,
    root_key_hash: Option<&[u8]>,
) -> Vec<QualcommPartition> {
    let mut loaders = Vec::new();

    let Ok(entries) = fs::read_dir(directory) else {
        return loaders;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            break;
        };
        let path = entry.path();

        // The size is checked before the file is read, as in the C# code.
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        let fits = usize::try_from(metadata.len()).is_ok_and(|size| size <= MAX_LOADER_FILE_SIZE);
        if !metadata.is_file() || !fits {
            continue;
        }

        let Ok(file) = fs::read(&path) else {
            continue;
        };
        if let Some(loader) = parse_loader(&file, root_key_hash) {
            loaders.push(loader);
        }
    }

    loaders
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sha2::{Digest, Sha256};
    use wpi_bytes::text::utf16le_bytes;

    use super::*;
    use crate::QualcommPartitionHeaderType;

    /// One line of an Intel HEX file, with its checksum and without a line end.
    fn record(record_type: u8, address: u16, data: &[u8]) -> String {
        let mut bytes = vec![u8::try_from(data.len()).unwrap()];
        bytes.extend_from_slice(&address.to_be_bytes());
        bytes.push(record_type);
        bytes.extend_from_slice(data);
        let sum = bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
        bytes.push(sum.wrapping_neg());
        format!(":{}", wpi_bytes::hex::encode_upper(&bytes, ""))
    }

    /// The data as an Intel HEX file with records of 16 bytes.
    fn intel_hex(data: &[u8]) -> String {
        let mut text = record(4, 0, &[0x2A, 0x00]) + "\r\n";
        for (i, chunk) in data.chunks(16).enumerate() {
            text += &record(0, u16::try_from(i * 16).unwrap(), chunk);
            text += "\r\n";
        }
        text + ":00000001FF\r\n"
    }

    /// A loader with a chain of two certificates, and the hash of its root
    /// certificate. `marker` is placed between the code and the certificates.
    fn loader_image(marker: &[u8]) -> (Vec<u8>, [u8; 32]) {
        // Each certificate is long enough that the start of the next one is
        // not taken as a certificate inside it.
        let first = [
            0x30, 0x82, 0x00, 0x08, 0x30, 0x82, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
        ];
        let root = [
            0x30, 0x82, 0x00, 0x09, 0x30, 0x82, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10,
        ];

        let mut image = vec![0u8; 0x28];
        image[0x0C..0x10].copy_from_slice(&0x2A00_0000u32.to_le_bytes());
        image.extend_from_slice(&[0x11; 0x18]);
        image.extend_from_slice(marker);
        image.extend_from_slice(&[0x22; 0x08]);
        image.extend_from_slice(&first);
        image.extend_from_slice(&root);
        image.extend_from_slice(&[0x33; 0x08]);
        (image, Sha256::digest(root).into())
    }

    fn marker() -> Vec<u8> {
        utf16le_bytes("QHSUSB_ARMPRG")
    }

    #[test]
    fn decodes_the_data_records() {
        // The example from the Wikipedia article on Intel HEX.
        let file = b":10010000214601360121470136007EFE09D2190140\n\
            :100110002146017E17C20001FF5F16002148011928\n\
            :10012000194E79234623965778239EDA3F01B2CAA7\n\
            :100130003F0156702B5E712B722B732146013421C7\n\
            :00000001FF\n";
        let data = parse_intel_hex(file).unwrap();
        assert_eq!(data.len(), 64);
        assert_eq!(
            wpi_bytes::hex::encode_upper(&data, ""),
            "214601360121470136007EFE09D21901\
             2146017E17C20001FF5F160021480119\
             194E79234623965778239EDA3F01B2CA\
             3F0156702B5E712B722B732146013421"
        );
    }

    #[test]
    fn joins_the_data_in_file_order_and_ignores_everything_else() {
        let text = [
            record(4, 0, &[0x08, 0x00]),       // extended linear address
            record(0, 0x0100, &[0xAA, 0xBB]),  // data at a higher address first
            record(5, 0, &[0, 0, 0x01, 0x00]), // start address
            record(0, 0x0000, &[0xCC]),
            record(1, 0, &[]),          // end of file
            record(0, 0x0200, &[0xDD]), // data after the end marker
            record(3, 0, &[0xEE]),
            record(0, 0, &[]),
        ]
        .join("\n");
        assert_eq!(
            parse_intel_hex(text.as_bytes()).unwrap(),
            [0xAA, 0xBB, 0xCC, 0xDD]
        );
    }

    #[test]
    fn accepts_all_line_ends_empty_lines_and_lower_case() {
        let file = b"\r\n:0200000001027b\r:01000000037c\n\n\r\n:0100000004FB";
        assert_eq!(parse_intel_hex(file).unwrap(), [1, 2, 3, 4]);
    }

    #[test]
    fn decodes_text_with_a_byte_order_mark() {
        let text = ":0200000001027B\r\n:00000001FF\r\n";

        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(text.as_bytes());
        assert_eq!(parse_intel_hex(&utf8).unwrap(), [1, 2]);

        let mut utf16le = vec![0xFF, 0xFE];
        utf16le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse_intel_hex(&utf16le).unwrap(), [1, 2]);

        let mut utf16be = vec![0xFE, 0xFF];
        utf16be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(parse_intel_hex(&utf16be).unwrap(), [1, 2]);

        // UTF-16 without the mark is read as UTF-8 and is not Intel HEX.
        assert_eq!(parse_intel_hex(&utf16be[2..]), None);
    }

    #[test]
    fn content_that_is_not_intel_hex_gives_none() {
        let rejected: [&[u8]; 12] = [
            b"hello",
            b" :00000001FF",            // does not start with a colon
            b":00000001FF\nhello\n",    // a later line that does not
            b":0000001FF",              // odd number of digits
            b":00000001FF ",            // a space counts as a digit, so odd as well
            b":",                       // no byte count
            b":00",                     // shorter than a record
            b":0100000000",             // count of 1, but no data
            b":0100000000AABB",         // count of 1, but two bytes of data
            b":0200000001FD",           // count of 2, but one byte of data
            b"\x7FELF\x01\x01\x01\x00", // a binary file
            b"\xFF\xFE:\x00",           // UTF-16, a colon and nothing else
        ];
        for file in rejected {
            assert_eq!(parse_intel_hex(file), None, "{file:?}");
        }
    }

    #[test]
    fn content_without_records_gives_no_data_but_is_not_refused() {
        for file in [
            &b""[..],
            b"\n",
            b"\r\n\r\n",
            b":00000001FF",
            b"\xEF\xBB\xBF",
        ] {
            assert_eq!(parse_intel_hex(file), Some(Vec::new()), "{file:?}");
        }
    }

    #[test]
    fn checksums_and_hex_digits_are_not_verified() {
        // The checksum should be 0xAA.
        assert_eq!(parse_intel_hex(b":010000005500").unwrap(), [0x55]);
        // 'G' counts as 16: 16 * 16 + 16 is 0x110, of which 0x10 is kept.
        assert_eq!(parse_intel_hex(b":01000000GG00").unwrap(), [0x10]);
        // An invalid byte becomes U+FFFD, which counts as 0xFFA6.
        assert_eq!(parse_intel_hex(b":010000001\xFF00").unwrap(), [0xB6]);
        // The record type is only compared with zero, so "0G" is not data.
        assert_eq!(parse_intel_hex(b":010000G05500").unwrap(), [0x55]);
        assert_eq!(parse_intel_hex(b":0100000G5500").unwrap(), []);
    }

    #[test]
    fn more_than_0x40000_bytes_of_data_is_refused() {
        let full: String = (0..0x4000)
            .map(|_| record(0, 0, &[0x5A; 16]) + "\n")
            .collect();
        assert_eq!(
            parse_intel_hex(full.as_bytes()).unwrap(),
            vec![0x5A; 0x40000]
        );

        // A record without data still fits, one more byte does not.
        let with_empty_record = full.clone() + &record(0, 0, &[]);
        assert_eq!(
            parse_intel_hex(with_empty_record.as_bytes()).unwrap().len(),
            0x40000
        );
        let one_more = full + &record(0, 0, &[0x5A]);
        assert_eq!(parse_intel_hex(one_more.as_bytes()), None);
    }

    #[test]
    fn loader_is_accepted_when_the_root_key_hash_is_equal() {
        let (image, hash) = loader_image(&marker());

        let loader = parse_loader(&image, Some(&hash)).unwrap();
        assert_eq!(loader.binary, image);
        assert_eq!(loader.root_key_hash, Some(hash));
        assert_eq!(loader.header_type, QualcommPartitionHeaderType::Short);
        assert_eq!(loader.image_address, 0x2A00_0000);

        let mut other = hash;
        other[31] ^= 0x01;
        assert_eq!(parse_loader(&image, Some(&other)), None);
        // The lengths have to be equal as well.
        assert_eq!(parse_loader(&image, Some(&hash[..20])), None);
        let mut longer = hash.to_vec();
        longer.push(0);
        assert_eq!(parse_loader(&image, Some(&longer)), None);
    }

    #[test]
    fn blank_root_key_hash_accepts_every_loader() {
        let (image, hash) = loader_image(&marker());
        let blank: [Option<&[u8]>; 5] = [
            None,
            Some(&[]),
            Some(&[0; 1]),
            Some(&[0; 20]),
            Some(&[0; 32]),
        ];
        for root_key_hash in blank {
            let loader = parse_loader(&image, root_key_hash).unwrap();
            assert_eq!(loader.root_key_hash, Some(hash));
        }

        // Also a loader without certificates.
        let mut unsigned = vec![0u8; 0x40];
        unsigned.extend_from_slice(&marker());
        assert_eq!(parse_loader(&unsigned, None).unwrap().root_key_hash, None);
        assert_eq!(
            parse_loader(&unsigned, Some(&[0; 32])).unwrap().binary,
            unsigned
        );
        assert_eq!(parse_loader(&unsigned, Some(&hash)), None);
    }

    #[test]
    fn image_without_the_loader_text_is_not_a_loader() {
        let other_texts: [Vec<u8>; 5] = [
            Vec::new(),
            b"QHSUSB_ARMPRG".to_vec(),
            utf16le_bytes("QHSUSB__BULK"),
            utf16le_bytes("QHSUSB_ARMPR"),
            utf16le_bytes("qhsusb_armprg"),
        ];
        for text in other_texts {
            let (image, hash) = loader_image(&text);
            assert_eq!(parse_loader(&image, Some(&hash)), None);
            assert_eq!(parse_loader(&image, None), None);
        }
    }

    #[test]
    fn loader_stored_as_intel_hex_is_decoded() {
        let (image, hash) = loader_image(&marker());
        let file = intel_hex(&image);

        let loader = parse_loader(file.as_bytes(), Some(&hash)).unwrap();
        assert_eq!(loader.binary, image);
        assert_eq!(loader.root_key_hash, Some(hash));
        assert_eq!(loader, parse_loader(&image, Some(&hash)).unwrap());

        // A file that is almost Intel HEX is taken as it is, and the text of
        // such a file is not a loader.
        let broken = file.replacen(":00000001FF", ":00000001F", 1);
        assert_eq!(parse_intel_hex(broken.as_bytes()), None);
        assert_eq!(parse_loader(broken.as_bytes(), None), None);
    }

    #[test]
    fn content_that_cannot_be_parsed_is_not_a_loader() {
        assert_eq!(parse_loader(b"", None), None);
        assert_eq!(parse_loader(b"\n\n", None), None);
        assert_eq!(parse_loader(&marker(), None), None);
        assert_eq!(parse_loader(b"\x7FELF\x03", None), None);
        assert_eq!(parse_loader(intel_hex(&marker()).as_bytes(), None), None);
    }

    #[test]
    fn content_over_the_size_limit_is_refused() {
        let (mut image, hash) = loader_image(&marker());

        image.resize(MAX_LOADER_FILE_SIZE, 0);
        assert!(parse_loader(&image, Some(&hash)).is_some());
        assert!(parse_loader(&image, None).is_some());

        image.push(0);
        assert_eq!(parse_loader(&image, Some(&hash)), None);
        assert_eq!(parse_loader(&image, None), None);
    }

    /// A directory for one test, removed again when the test ends.
    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("wpi-qcom-image-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn directory_is_scanned_for_loaders() {
        let directory = TestDirectory::new("scan");
        let (image, hash) = loader_image(&marker());
        let (other_text, _) = loader_image(&utf16le_bytes("QHSUSB__BULK"));
        let mut unsigned = vec![0u8; 0x40];
        unsigned.extend_from_slice(&marker());
        let mut too_large = image.clone();
        too_large.resize(MAX_LOADER_FILE_SIZE + 1, 0);
        // The same loader with other code, stored as Intel HEX.
        let mut second = image.clone();
        second[0x30] = 0x77;

        fs::write(directory.0.join("loader.mbn"), &image).unwrap();
        fs::write(directory.0.join("loader.hex"), intel_hex(&second)).unwrap();
        fs::write(directory.0.join("other-text.mbn"), &other_text).unwrap();
        fs::write(directory.0.join("unsigned.mbn"), &unsigned).unwrap();
        fs::write(directory.0.join("too-large.mbn"), &too_large).unwrap();
        fs::write(directory.0.join("notes.txt"), "not a loader").unwrap();
        fs::write(directory.0.join("empty.bin"), "").unwrap();
        // Files in subdirectories are not looked at.
        fs::create_dir(directory.0.join("more")).unwrap();
        fs::write(directory.0.join("more").join("loader.mbn"), &image).unwrap();

        let binaries = |root_key_hash: Option<&[u8]>| {
            let mut binaries: Vec<Vec<u8>> =
                possible_loaders_for_root_key_hash(&directory.0, root_key_hash)
                    .into_iter()
                    .map(|loader| loader.binary)
                    .collect();
            binaries.sort();
            binaries
        };

        let mut signed = vec![image.clone(), second.clone()];
        signed.sort();
        assert_eq!(binaries(Some(&hash)), signed);

        let mut all = vec![image, second, unsigned];
        all.sort();
        assert_eq!(binaries(None), all);
        assert_eq!(binaries(Some(&[0; 32])), all);

        assert_eq!(binaries(Some(&[0x01; 32])), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn directory_that_does_not_exist_holds_no_loaders() {
        let directory = TestDirectory::new("missing");
        let missing = directory.0.join("nothing-here");
        assert_eq!(possible_loaders_for_root_key_hash(missing, None), []);
    }
}
