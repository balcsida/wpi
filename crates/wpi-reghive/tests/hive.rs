//! The hive reader and editor through its public interface, without
//! reference data: round trips, streams, and hives that are cut off or
//! damaged.

mod common;

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use common::{fix_checksum, header_checksum, pattern, walk};
use wpi_reghive::{Error, Hive, Key, ValueType, bcd, multi_string_data, string_data};

const TIME: u64 = 0x01D0_30AF_3578_5AA1;
const HEADER: usize = 0x1000;

/// A hive like a small boot configuration store, as a program finds it in a
/// file.
fn sample(minor: u32, with_large_value: bool) -> Hive {
    let mut hive = Hive::create(minor).unwrap();
    hive.set_time(Some(TIME));
    let root = hive.root();
    let description = hive.create_key(root, "Description").unwrap();
    hive.set_value(
        description,
        "KeyName",
        ValueType::SZ,
        &string_data("BCD00000000"),
    )
    .unwrap();
    hive.set_value(description, "System", ValueType::DWORD, &1u32.to_le_bytes())
        .unwrap();
    for (object, kind) in [
        (bcd::MOBILE_STARTUP, 0x1020_000Au32),
        (bcd::WINDOWS_LOADER, 0x1020_0003),
    ] {
        let key = hive
            .create_key(root, &format!("Objects\\{{{object}}}"))
            .unwrap();
        let description = hive.create_key(key, "Description").unwrap();
        hive.set_value(description, "Type", ValueType::DWORD, &kind.to_le_bytes())
            .unwrap();
        hive.create_key(key, "Elements").unwrap();
        for (element, value) in [
            (0x1100_0001, bcd::ElementValue::Device(pattern(88, 3))),
            (
                0x1200_0002,
                bcd::ElementValue::String(r"\Windows\System32\boot\winload.efi".to_owned()),
            ),
            (
                0x1400_0006,
                bcd::ElementValue::ObjectList(vec![bcd::MOBILE_STARTUP]),
            ),
            (0x1500_0011, bcd::ElementValue::Integer(4)),
            (0x1600_0010, bcd::ElementValue::Boolean(true)),
        ] {
            bcd::set_element(&mut hive, object, element, &value).unwrap();
        }
    }
    let other = hive.create_key(root, r"Other\Ünïcode\日本").unwrap();
    hive.set_value(
        other,
        "",
        ValueType::MULTI_SZ,
        &multi_string_data(&["one", "two"]),
    )
    .unwrap();
    hive.set_value(other, "wide ñame", ValueType::QWORD, &7u64.to_le_bytes())
        .unwrap();
    hive.set_value(other, "empty", ValueType::NONE, &[])
        .unwrap();
    if with_large_value {
        hive.set_value(other, "large", ValueType::BINARY, &pattern(20_000, 5))
            .unwrap();
        hive.set_value(other, "medium", ValueType::BINARY, &pattern(5000, 6))
            .unwrap();
    }
    hive.verify().unwrap();
    Hive::from_bytes(hive.into_bytes()).unwrap()
}

/// A file that remembers where it was written.
#[derive(Default)]
struct Recorder {
    file: Cursor<Vec<u8>>,
    writes: Vec<(u64, usize)>,
}

impl Read for Recorder {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buffer)
    }
}

impl Write for Recorder {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let position = self.file.position();
        let written = self.file.write(buffer)?;
        self.writes.push((position, written));
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Seek for Recorder {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(position)
    }
}

#[test]
fn a_hive_that_is_not_edited_is_given_back_byte_for_byte() {
    for minor in 3..=6 {
        let mut bytes = sample(minor, true).into_bytes();
        // Some files carry bytes behind the last hive bin. They are kept.
        bytes.extend_from_slice(b"what follows the hive");
        let hive = Hive::from_bytes(bytes.clone()).unwrap();
        hive.verify().unwrap();
        for (_, key) in walk(&hive).unwrap() {
            hive.key_info(key).unwrap();
            hive.values(key).unwrap();
        }
        assert!(!hive.is_modified());
        assert_eq!(hive.as_bytes(), bytes);
        let mut written = Cursor::new(Vec::new());
        hive.write_to(&mut written).unwrap();
        assert_eq!(written.get_ref(), &bytes);
        assert_eq!(hive.into_bytes(), bytes);
    }
}

#[test]
fn a_stream_is_read_as_far_as_the_hive_goes() {
    let bytes = sample(5, false).into_bytes();
    let mut longer = bytes.clone();
    longer.extend_from_slice(&[0xEE; 5000]);
    let mut stream = Cursor::new(longer);
    // Wherever the stream stands, the hive is read from its start.
    stream.set_position(123);
    let hive = Hive::read_from(&mut stream).unwrap();
    assert_eq!(hive.as_bytes(), bytes);

    // A stream that ends too early is an error, not a short hive.
    let mut short = Cursor::new(bytes[..bytes.len() - 1].to_vec());
    assert!(matches!(
        Hive::read_from(&mut short),
        Err(Error::Truncated { len, needed }) if len + 1 == needed && needed == bytes.len() as u64
    ));
    assert!(matches!(
        Hive::read_from(&mut Cursor::new(Vec::new())),
        Err(Error::Truncated {
            len: 0,
            needed: 4096
        })
    ));
}

#[test]
fn only_the_blocks_that_changed_are_written_and_the_header_last() {
    let bytes = sample(5, true).into_bytes();
    let mut file = Recorder::default();
    file.file.get_mut().extend_from_slice(&bytes);
    let mut hive = Hive::read_from(&mut file).unwrap();
    hive.set_time(Some(TIME + 1));

    assert!(bcd::disable_integrity_checks(&mut hive).unwrap());
    assert!(hive.is_modified());
    assert_eq!(
        hive.sequence(),
        Hive::from_bytes(bytes.clone()).unwrap().sequence() + 1
    );
    hive.write_changes_to(&mut file).unwrap();
    assert!(!hive.is_modified());
    assert_eq!(file.file.get_ref(), hive.as_bytes());

    // Whole blocks of 4 KiB, each once, the header as the last.
    let writes = std::mem::take(&mut file.writes);
    assert!(
        writes
            .iter()
            .all(|&(at, len)| at % 4096 == 0 && len == 4096),
        "{writes:?}"
    );
    assert_eq!(writes.last(), Some(&(0, 4096)));
    let mut places: Vec<u64> = writes.iter().map(|&(at, _)| at).collect();
    assert!(places[..places.len() - 1].is_sorted());
    places.sort_unstable();
    places.dedup();
    assert_eq!(places.len(), writes.len());
    // Two keys with one value each do not touch most of a hive of 50 KiB.
    assert!(writes.len() <= 4, "{writes:?}");
    assert!(bytes.len() / 4096 > 10);

    // Nothing to write when nothing changed.
    assert!(!bcd::disable_integrity_checks(&mut hive).unwrap());
    hive.write_changes_to(&mut file).unwrap();
    assert_eq!(file.writes, []);

    // The next change is a state of its own.
    let sequence = hive.sequence();
    assert!(bcd::restore_integrity_checks(&mut hive).unwrap());
    assert_eq!(hive.sequence(), sequence + 1);
    hive.write_changes_to(&mut file).unwrap();
    assert_eq!(file.file.get_ref(), hive.as_bytes());
    let reread = Hive::read_from(&mut file).unwrap();
    reread.verify().unwrap();
    assert_eq!(
        bcd::elements(&reread, bcd::WINDOWS_LOADER).unwrap().len(),
        5
    );
}

#[test]
fn a_hive_that_grows_is_written_without_gaps() {
    let bytes = sample(5, false).into_bytes();
    let mut file = Recorder::default();
    file.file.get_mut().extend_from_slice(&bytes);
    let mut hive = Hive::read_from(&mut file).unwrap();
    let root = hive.root();
    hive.set_value(root, "grow", ValueType::BINARY, &pattern(100_000, 1))
        .unwrap();
    assert!(hive.as_bytes().len() > bytes.len() + 100_000);
    hive.write_changes_to(&mut file).unwrap();
    assert_eq!(file.file.get_ref(), hive.as_bytes());
    // Every block behind the old end is written, in rising order.
    let behind: Vec<u64> = file
        .writes
        .iter()
        .map(|&(at, _)| at)
        .filter(|&at| at >= bytes.len() as u64)
        .collect();
    let expected: Vec<u64> = (bytes.len() as u64..hive.as_bytes().len() as u64)
        .step_by(4096)
        .collect();
    assert_eq!(behind, expected);
    let reread = Hive::read_from(&mut file).unwrap();
    assert_eq!(
        reread.value(root, "grow").unwrap().unwrap().data,
        pattern(100_000, 1)
    );
    assert_eq!(reread.verify().unwrap().unreferenced_cells, 0);
}

#[test]
fn edits_record_their_time() {
    let mut hive = sample(5, false);
    let root = hive.root();
    let objects = hive.open_key(root, "Objects").unwrap().unwrap();
    assert_eq!(hive.key_info(objects).unwrap().last_written, TIME);

    // The clock of the system, when no time is set: later than 2020.
    let key = hive.create_key(objects, "New").unwrap();
    let year_2020 = 132_223_104_000_000_000;
    assert!(hive.timestamp() > year_2020);
    assert!(hive.key_info(key).unwrap().last_written > year_2020);
    assert!(hive.key_info(objects).unwrap().last_written > year_2020);
    assert_eq!(hive.key_info(root).unwrap().last_written, TIME);

    hive.set_time(Some(42));
    hive.set_value(key, "v", ValueType::BINARY, &[1]).unwrap();
    assert_eq!(hive.timestamp(), 42);
    assert_eq!(hive.key_info(key).unwrap().last_written, 42);
    assert!(hive.key_info(objects).unwrap().last_written > year_2020);
    hive.delete_key(key).unwrap();
    assert_eq!(hive.key_info(objects).unwrap().last_written, 42);

    // The header always carries the checksum of its content.
    let bytes = hive.as_bytes();
    assert_eq!(
        u32::from_le_bytes(bytes[0x1FC..0x200].try_into().unwrap()),
        header_checksum(bytes)
    );
}

#[test]
fn a_key_is_described_as_the_hive_records_it() {
    let hive = sample(5, false);
    let root = hive.root();
    assert_eq!(root.offset(), 0x20);
    let key = hive.open_key(root, r"other\ÜNÏCODE").unwrap().unwrap();
    let info = hive.key_info(key).unwrap();
    assert_eq!(info.name, "Ünïcode");
    assert_eq!(info.flags, 0x20);
    assert_eq!((info.subkey_count, info.value_count), (1, 0));
    assert_eq!(info.parent, hive.open_key(root, "Other").unwrap());
    assert_eq!(info.class_name, None);

    let deep = hive.open_key(key, "日本").unwrap().unwrap();
    assert_eq!(hive.key_name(deep).unwrap(), "日本");
    assert_eq!(hive.key_info(deep).unwrap().flags, 0);
    let values = hive.values(deep).unwrap();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].name, "");
    assert_eq!(values[0].as_multi_string().unwrap(), ["one", "two"]);
    assert_eq!(
        hive.value(deep, "WIDE ÑAME").unwrap().unwrap().as_u64(),
        Some(7)
    );
    assert_eq!(hive.value(deep, "Empty").unwrap().unwrap().data, []);
    assert_eq!(hive.value(deep, "missing").unwrap(), None);
    assert_eq!(
        hive.security_descriptor(deep).unwrap(),
        hive.security_descriptor(root).unwrap()
    );
    assert!(format!("{hive:?}").contains("version: (1, 5)"));

    // An offset that is no key is refused wherever a key is asked for.
    let (_, stranger) = walk(&hive).unwrap()[1];
    assert!(hive.key_info(stranger).is_ok());
    let mut edited = hive.clone();
    edited.delete_key(stranger).unwrap();
    assert!(edited.key_info(stranger).is_err());
    assert!(edited.subkeys(stranger).is_err());
    assert!(edited.values(stranger).is_err());
    assert!(edited.open_key(stranger, "").is_err());
    assert!(edited.value(stranger, "").is_err());
    assert!(edited.security_descriptor(stranger).is_err());
    assert!(edited.delete_value(stranger, "").is_err());
}

/// Changes a field of the header and sets the checksum to match.
fn with_header(bytes: &[u8], at: usize, value: u32) -> Vec<u8> {
    let mut changed = bytes.to_vec();
    changed[at..at + 4].copy_from_slice(&value.to_le_bytes());
    fix_checksum(&mut changed);
    changed
}

#[test]
fn headers_that_windows_refuses_are_refused() {
    let bytes = sample(5, false).into_bytes();
    let length = (bytes.len() - HEADER) as u32;
    let open = |bytes: Vec<u8>| Hive::from_bytes(bytes).map(|_| ());

    let mut wrong = bytes.clone();
    wrong[0] = b'R';
    assert!(matches!(open(wrong), Err(Error::BadSignature { found }) if &found == b"Regf"));

    let mut wrong = bytes.clone();
    wrong[0x30] ^= 1;
    assert!(
        matches!(open(wrong), Err(Error::BadChecksum { stored, computed }) if stored ^ computed == 1)
    );

    // The first sequence number is ahead of the second while Windows writes.
    assert!(matches!(
        open(with_header(&bytes, 4, 99)),
        Err(Error::Dirty { primary: 99, secondary }) if secondary != 99
    ));
    assert!(matches!(
        open(with_header(&bytes, 0x1C, 1)),
        Err(Error::NotPrimary(1))
    ));
    for (major, minor) in [(1u32, 2u32), (1, 7), (2, 5), (0, 5)] {
        let changed = with_header(&with_header(&bytes, 0x14, major), 0x18, minor);
        assert!(matches!(
            open(changed),
            Err(Error::UnsupportedVersion { major: found_major, minor: found_minor })
                if (found_major, found_minor) == (major, minor)
        ));
    }
    for minor in 3..=6 {
        open(with_header(&bytes, 0x18, minor)).unwrap();
    }
    for wrong in [0, 1, length + 1, length - 0x800, 0x8000_1000, u32::MAX] {
        assert!(
            matches!(
                open(with_header(&bytes, 0x28, wrong)),
                Err(Error::BadHeader(_))
            ),
            "{wrong:#x}"
        );
    }
    // More hive bins than the file has.
    assert!(matches!(
        open(with_header(&bytes, 0x28, length + 0x1000)),
        Err(Error::Truncated { .. })
    ));
    // Fewer than the file has: the hive ends in the middle of the cells
    // that the keys need, or the walk of the bins meets a bin that reaches
    // over the end.
    assert!(open(with_header(&bytes, 0x28, 0x1000)).is_err() || bytes.len() == HEADER + 0x1000);
    // A root that is no key.
    for root in [0, 0x24, 0x1000_0000, u32::MAX, length] {
        assert!(
            matches!(
                open(with_header(&bytes, 0x24, root)),
                Err(Error::Corrupt { .. })
            ),
            "{root:#x}"
        );
    }
}

#[test]
fn a_file_that_is_cut_off_is_an_error() {
    let bytes = sample(5, true).into_bytes();
    for len in (0..bytes.len())
        .step_by(61)
        .chain([HEADER - 1, HEADER, bytes.len() - 1])
    {
        match Hive::from_bytes(bytes[..len].to_vec()) {
            Err(Error::Truncated { len: found, needed }) => {
                assert_eq!(found, len as u64);
                assert_eq!(
                    needed,
                    if len < HEADER { HEADER } else { bytes.len() } as u64
                );
            }
            other => panic!("{len} bytes: {other:?}"),
        }
    }
}

#[test]
fn damaged_hive_bins_and_cells_are_errors() {
    let bytes = sample(5, false).into_bytes();
    let damaged = |at: usize, value: &[u8]| {
        let mut changed = bytes.clone();
        changed[at..at + value.len()].copy_from_slice(value);
        Hive::from_bytes(changed).map(|_| ())
    };
    // The signature, the offset and the size of the first hive bin.
    assert!(matches!(
        damaged(HEADER, b"hbim"),
        Err(Error::Corrupt { offset: 0, .. })
    ));
    assert!(matches!(
        damaged(HEADER + 4, &[8, 0, 0, 0]),
        Err(Error::Corrupt { offset: 0, .. })
    ));
    for size in [0u32, 0x800, 0x1001, 0x10_0000, u32::MAX] {
        assert!(
            matches!(
                damaged(HEADER + 8, &size.to_le_bytes()),
                Err(Error::Corrupt { offset: 0, .. })
            ),
            "{size:#x}"
        );
    }
    // The size of the first cell, which is the root key.
    for size in [0i32, 4, -4, 7, -0x53, 0x7FFF_FFF8, i32::MIN, -0x2000] {
        assert!(
            matches!(
                damaged(HEADER + 0x20, &size.to_le_bytes()),
                Err(Error::Corrupt { offset: 0x20, .. })
            ),
            "{size:#x}"
        );
    }
    // A root key that is free, or is no key.
    let size = i32::from_le_bytes(bytes[HEADER + 0x20..HEADER + 0x24].try_into().unwrap());
    assert!(size < 0);
    assert!(matches!(
        damaged(HEADER + 0x20, &(-size).to_le_bytes()),
        Err(Error::Corrupt { .. })
    ));
    assert!(matches!(
        damaged(HEADER + 0x24, b"xk"),
        Err(Error::Corrupt { offset: 0x20, .. })
    ));
    // A name of the root key that is longer than its cell.
    assert!(matches!(
        damaged(HEADER + 0x24 + 0x48, &[0xFF, 0xFF]),
        Err(Error::Corrupt { .. })
    ));
}

/// Reads everything that can be read from a hive that may be damaged.
/// Nothing here may panic or run away. Returns some of its keys.
fn read_all(hive: &Hive) -> Vec<Key> {
    let mut keys = vec![hive.root()];
    let mut next = 0;
    while let Some(&key) = keys.get(next) {
        next += 1;
        let _ = hive.key_info(key);
        let _ = hive.key_name(key);
        let _ = hive.values(key);
        let _ = hive.value(key, "Element");
        let _ = hive.security_descriptor(key);
        let _ = hive.open_key(key, r"Elements\16000048");
        if keys.len() < 500
            && let Ok(children) = hive.subkeys(key)
        {
            keys.extend(children);
        }
    }
    if let Ok(objects) = bcd::objects(hive) {
        for object in objects {
            let _ = bcd::has_object(hive, object);
            let _ = bcd::object_type(hive, object);
            for element in bcd::elements(hive, object).unwrap_or_default() {
                let _ = bcd::element(hive, object, element);
            }
        }
    }
    keys
}

/// Tries every kind of edit on a hive that may be damaged. An edit that
/// fails has to leave the bytes alone, and edits that succeed on a hive that
/// was in order have to leave it in order.
fn edit_all(mut hive: Hive, keys: &[Key]) {
    let in_order = hive.verify().is_ok();
    let edit = |hive: &mut Hive, change: &dyn Fn(&mut Hive) -> wpi_reghive::Result<()>| {
        let before = hive.as_bytes().to_vec();
        if change(hive).is_err() {
            assert!(hive.as_bytes() == before, "a failed edit changed the hive");
        }
    };
    edit(&mut hive, &|hive| {
        bcd::disable_integrity_checks(hive).map(|_| ())
    });
    edit(&mut hive, &|hive| {
        bcd::restore_integrity_checks(hive).map(|_| ())
    });
    edit(&mut hive, &|hive| {
        let text = bcd::ElementValue::String("x".repeat(40));
        bcd::set_element(hive, bcd::WINDOWS_LOADER, 0x1200_0002, &text)
    });
    edit(&mut hive, &|hive| {
        bcd::remove_element(hive, bcd::MOBILE_STARTUP, 0x1100_0001).map(|_| ())
    });
    for &key in keys.iter().step_by(7).take(4) {
        edit(&mut hive, &|hive| {
            hive.set_value(key, "New", ValueType::BINARY, &[1; 30])
        });
        edit(&mut hive, &|hive| {
            hive.set_value(key, "Element", ValueType::BINARY, &[2; 17_000])
        });
        edit(&mut hive, &|hive| {
            hive.set_value(key, "", ValueType::SZ, &[3; 2])
        });
        edit(&mut hive, &|hive| {
            hive.delete_value(key, "Element").map(|_| ())
        });
        edit(&mut hive, &|hive| hive.create_key(key, r"a\b").map(|_| ()));
    }
    for &key in keys.iter().skip(1).step_by(5).take(3) {
        edit(&mut hive, &|hive| hive.delete_key(key));
    }
    if in_order {
        hive.verify()
            .expect("edits of a hive in order leave it in order");
    }
    // Whatever became of it, the bytes are read again without a panic.
    let _ = Hive::from_bytes(hive.into_bytes()).map(|hive| hive.verify().is_ok());
}

/// The places in the file of a hive where its structure lies: the header
/// fields, the headers of the hive bins, and the cells in use: every byte of
/// a small one, which is a key, a value or a list, and the first bytes of a
/// large one, which is mostly data.
fn places_of_structure(bytes: &[u8], small: usize) -> Vec<usize> {
    let mut places: Vec<usize> = (0..0x30).chain(0x1FC..0x200).collect();
    let mut bin = HEADER;
    while bin < bytes.len() {
        let bin_size = u32::from_le_bytes(bytes[bin + 8..bin + 12].try_into().unwrap()) as usize;
        places.extend(bin..bin + 12);
        let mut cell = bin + 0x20;
        while cell < bin + bin_size {
            let size = i32::from_le_bytes(bytes[cell..cell + 4].try_into().unwrap());
            let len = size.unsigned_abs() as usize;
            if size < 0 {
                places.extend(cell..cell + if len <= small { len } else { 16 });
            } else {
                places.extend(cell..cell + 4);
            }
            cell += len;
        }
        bin += bin_size;
    }
    places
}

#[test]
fn no_changed_byte_makes_the_reader_or_the_editor_panic() {
    // Format 1.5 with every byte of its keys, values and lists; format 1.3,
    // which differs in its lists and in the way it stores large values, with
    // every byte of those.
    for (minor, small) in [(5, 256), (3, 64)] {
        let bytes = sample(minor, true).into_bytes();
        let places = places_of_structure(&bytes, small);
        assert!(places.len() > 1000, "{}", places.len());
        let mut opened = 0;
        for (round, at) in places.into_iter().enumerate() {
            let mut changed = bytes.clone();
            changed[at] ^= [0x01u8, 0x80, 0xFF, 0x08][round % 4];
            if at < 0x1FC {
                fix_checksum(&mut changed);
            }
            if let Ok(hive) = Hive::from_bytes(changed) {
                opened += 1;
                let _ = hive.verify();
                let keys = read_all(&hive);
                // The edits take longer, so they get every third change.
                if round % 3 == 0 {
                    edit_all(hive, &keys);
                }
            }
        }
        // Most changes leave a hive that opens, so the code above saw them.
        assert!(opened > 800, "{opened}");
    }
}

#[test]
fn random_bytes_are_not_a_hive() {
    let mut random = common::Random(0x5EED);
    for round in 0..200 {
        let mut bytes: Vec<u8> = (0..HEADER + 0x2000).map(|_| random.next() as u8).collect();
        if round % 2 == 1 {
            // With a header that passes, so that the hive bins are looked at.
            let header = sample(5, false).into_bytes();
            bytes[..HEADER].copy_from_slice(&header[..HEADER]);
            bytes[0x28..0x2C].copy_from_slice(&0x2000u32.to_le_bytes());
            fix_checksum(&mut bytes);
        }
        assert!(Hive::from_bytes(bytes).is_err());
    }
}
