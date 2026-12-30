//! The operations of [`Lumia`], each started from another mode than the one
//! it needs, on a simulated phone.

use std::io::Cursor;
use std::time::Duration;

use wpi_ffu::Ffu;

use super::*;
use crate::sim::{Presence, Reaction, SimBus, Stage, StagedPhone};
use crate::sim_lumia::{LumiaJournal, LumiaProfile, SimLumia, commands};

fn lumia(profile: LumiaProfile, mode: Mode) -> (Lumia<SimBus>, SimBus, LumiaJournal) {
    let bus = SimBus::new();
    let phone = SimLumia::new(profile, mode);
    let journal = phone.journal();
    bus.plug("port-1", phone);
    (Lumia::new(bus.clone()), bus, journal)
}

const CHUNK: usize = 0x4000;

fn put_u16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn pad_to_chunk(mut data: Vec<u8>) -> Vec<u8> {
    data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
    data
}

/// A small but complete FFU image, as the tests of the flash application
/// build it: three chunks of headers, two chunks with a partition table and
/// `data_chunks` chunks of a partition.
fn synthetic_ffu(data_chunks: usize) -> Vec<u8> {
    let mut first_block = vec![0u8; 0x200];
    let mut table = vec![0u8; 0x4200];
    table[..8].copy_from_slice(b"EFI PART");
    put_u32(&mut table, 0x0C, 0x5C);
    put_u32(&mut table, 0x50, 0x80);
    put_u32(&mut table, 0x54, 0x80);
    table[0x210..0x220].fill(1);
    table[0x220..0x228].copy_from_slice(&0x40u64.to_le_bytes());
    table[0x228..0x230].copy_from_slice(&(0x40 + 0x20 * data_chunks as u64).to_le_bytes());
    for (index, unit) in "DATA".encode_utf16().enumerate() {
        put_u16(&mut table, 0x238 + 2 * index, unit);
    }
    first_block.extend(table);
    let first_block = pad_to_chunk(first_block);

    let blocks = [(0u32, 2u32), (2, data_chunks as u32)];
    let mut descriptors = Vec::new();
    for (disk_chunk, count) in blocks {
        descriptors.extend(1u32.to_le_bytes());
        descriptors.extend(count.to_le_bytes());
        descriptors.extend(0u32.to_le_bytes());
        descriptors.extend(disk_chunk.to_le_bytes());
    }
    let mut store = vec![0u8; 248];
    put_u16(&mut store, 4, 1);
    store[0x0C..0x0C + 19].copy_from_slice(b"Nokia.MSM8226.P6036");
    put_u32(&mut store, 204, CHUNK as u32);
    put_u32(&mut store, 208, blocks.len() as u32);
    put_u32(&mut store, 212, descriptors.len() as u32);
    store.extend(descriptors);
    let store = pad_to_chunk(store);

    let manifest = b"[FullFlash]\r\nDescription = Test image\r\n";
    let mut image = vec![0u8; 24];
    put_u32(&mut image, 0, 24);
    image[4..16].copy_from_slice(b"ImageFlash  ");
    put_u32(&mut image, 0x10, manifest.len() as u32);
    put_u32(&mut image, 0x14, (CHUNK / 1024) as u32);
    image.extend_from_slice(manifest);
    let image = pad_to_chunk(image);

    let hash_table_size = (2 + 2 + data_chunks) * 32;
    let mut security = vec![0u8; 32];
    put_u32(&mut security, 0, 32);
    security[4..16].copy_from_slice(b"SignedImage ");
    put_u32(&mut security, 0x10, (CHUNK / 1024) as u32);
    put_u32(&mut security, 0x14, 0x800C);
    put_u32(&mut security, 0x1C, hash_table_size as u32);
    security.resize(32 + hash_table_size, 0);

    let mut file = pad_to_chunk(security);
    file.extend(image);
    file.extend(store);
    file.extend(first_block);
    for chunk in 0..data_chunks {
        file.extend((0..CHUNK).map(|index| (index % 251) as u8 ^ (chunk as u8 + 1)));
    }
    file
}

#[test]
fn phone_info_from_the_operating_system() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::Normal);
    let info = lumia.phone_info(&mut SwitchOptions::default()).unwrap();
    assert_eq!(info.firmware.as_deref(), Some("01078.00053.16236.35020"));
    assert!(info.is_bootloader_secure);
    assert_eq!(info.write_buffer_size, 0x2_0000);
    assert_eq!(
        commands(&journal),
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Flash",
            "F:NOKV",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH"
        ]
    );
    assert_eq!(lumia.mode(), Some(Mode::Flash));
    assert_eq!(bus.now(), Duration::from_secs(8));
}

#[test]
fn the_partition_table_from_flash_mode() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::Flash);
    let gpt = lumia.read_gpt(&mut SwitchOptions::default()).unwrap();
    assert_eq!(gpt.partition("UEFI_BS_NV").unwrap().first_sector(), 0x1000);
    assert_eq!(gpt.partition("MainOS").unwrap().first_sector(), 0x8000);
    assert_eq!(
        commands(&journal),
        [
            "F:NOKV", "F:NOKD", "F:NOKR", "BM:NOKV", "BM:NOKD", "BM:NOKT"
        ]
    );
    assert_eq!(lumia.mode(), Some(Mode::BootManager));
    assert_eq!(bus.now(), Duration::from_secs(8));
}

#[test]
fn a_flash_of_an_unlocked_phone_comes_with_a_hint() {
    for unlocked in [true, false] {
        let profile = LumiaProfile {
            unlocked,
            ..LumiaProfile::default()
        };
        let (mut lumia, _, _) = lumia(profile, Mode::Flash);
        let ffu = Ffu::new(Cursor::new(synthetic_ffu(3))).unwrap();
        let report = lumia
            .flash_ffu(ffu, None, &mut SwitchOptions::default())
            .unwrap();
        // The signature is still checked, so that tells nothing.
        assert!(!report.signature_check_skipped);
        assert_eq!(report.hint().is_some(), unlocked);
    }
}

#[test]
fn an_ffu_image_from_the_operating_system() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::Normal);
    let image = synthetic_ffu(3);
    let ffu = Ffu::new(Cursor::new(image)).unwrap();
    let mut counted = Vec::new();
    let mut count = |done: u64, of: u64| counted.push((done, of));
    let report = lumia
        .flash_ffu(ffu, Some(&mut count), &mut SwitchOptions::default())
        .unwrap();
    assert!(!report.signature_check_skipped);
    assert!(matches!(report.then, Some(ModeChange::Reconnect(_))));
    let sent = commands(&journal);
    assert_eq!(
        sent[..7],
        [
            "N:ReadProductCode",
            "N:SetDeviceMode Flash",
            "F:NOKV",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH"
        ]
    );
    // The headers in one message, then the payload in parts as large as
    // the write buffer, then the restart.
    assert!(
        sent[7..sent.len() - 1]
            .iter()
            .all(|command| command == "F:NOKXFS")
    );
    assert!(sent.len() > 8);
    assert_eq!(sent.last().unwrap(), "F:NOKR");
    assert_eq!(
        counted.last().map(|(_, of)| *of),
        Some(counted.last().unwrap().0)
    );
    assert_eq!(lumia.mode(), None);
    assert_eq!(bus.now(), Duration::from_secs(8));
}

#[test]
fn an_ffu_image_in_ufp_mode() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::Ufp);
    // The payload is one chunk more than the write buffer holds.
    let ffu = Ffu::new(Cursor::new(synthetic_ffu(143))).unwrap();
    let mut counted = Vec::new();
    let mut count = |done: u64, of: u64| counted.push((done, of));
    let report = lumia
        .flash_ffu(ffu, Some(&mut count), &mut SwitchOptions::default())
        .unwrap();
    assert!(report.info.is_none());
    assert!(!report.signature_check_skipped);
    assert!(matches!(report.then, Some(ModeChange::Reconnect(_))));
    // The headers, the payload and the restart.
    assert_eq!(
        commands(&journal),
        [
            "UFP:NOKV",
            "UFP:NOKXFS",
            "UFP:NOKXFS",
            "UFP:NOKXFS",
            "UFP:NOKR"
        ]
    );
    assert_eq!(counted, [(144, 145), (145, 145)]);
    assert_eq!(lumia.mode(), None);
    assert_eq!(bus.now(), Duration::ZERO);
}

#[test]
fn ufp_skips_the_signature_check_when_the_boot_loader_is_not_secure() {
    for secure_boot_loader in [true, false] {
        let profile = LumiaProfile {
            secure_boot_loader,
            ..LumiaProfile::default()
        };
        let (mut lumia, _, journal) = lumia(profile, Mode::Ufp);
        let ffu = Ffu::new(Cursor::new(synthetic_ffu(3))).unwrap();
        let report = lumia
            .flash_ffu(ffu, None, &mut SwitchOptions::default())
            .unwrap();
        assert_eq!(report.signature_check_skipped, !secure_boot_loader);
        // The options of the message with the headers.
        let options = journal.lock().unwrap()[1].1[0x1C];
        assert_eq!(options, if secure_boot_loader { 0 } else { 8 });
    }
}

#[test]
fn a_flash_that_fails_in_ufp_mode_gives_up_the_connection() {
    let bus = SimBus::new();
    // It offers version 1 of the flash protocol and refuses the headers.
    let respond = |data: &[u8]| match data {
        b"NOKV" => Reaction::answer(*b"NOKV\0\x02\x03\x01\x03\x01\x01\x10\0\x03\x01\0\x01"),
        _ => Reaction::answer(*b"NOKXFS\x11\x06"),
    };
    let phone = StagedPhone::new(vec![Stage::new(Presence::new(0x045E, 0x0658), respond)]);
    bus.plug("port-1", phone);
    let mut lumia = Lumia::new(bus);
    let ffu = Ffu::new(Cursor::new(synthetic_ffu(3))).unwrap();
    let result = lumia.flash_ffu(ffu, None, &mut SwitchOptions::default());
    assert!(
        matches!(
            result,
            Err(Error::Ufp(ms_ufp::Error::Rejected { code: 0x1106 }))
        ),
        "{result:?}"
    );
    assert_eq!(lumia.mode(), None);
}

#[test]
fn an_ffu_image_over_simple_io() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::SimpleIo);
    let image = synthetic_ffu(3);
    let size = image.len() as u64;
    let ffu = Ffu::new(Cursor::new(image)).unwrap();
    let mut counted = Vec::new();
    let mut count = |done: u64, of: u64| counted.push((done, of));
    let report = lumia
        .flash_ffu(ffu, Some(&mut count), &mut SwitchOptions::default())
        .unwrap();
    assert!(report.info.is_none());
    assert!(!report.signature_check_skipped);
    assert!(matches!(report.then, Some(ModeChange::Reconnect(_))));
    let sent = commands(&journal);
    assert_eq!(sent[..2], ["SIO:01", "SIO:02"]);
    // One packet, in transfers.
    assert_eq!(sent.len(), 2 + 17);
    assert_eq!(counted, [(size, size)]);
    assert_eq!(lumia.mode(), None);
    // The phone starts Windows on its own.
    assert_eq!(lumia.session_mut().bus_mut().devices().unwrap(), Vec::new());
    let mut bus = bus;
    bus.pause(Duration::from_secs(30));
    assert_eq!(lumia.connect().unwrap(), Mode::Normal);
}

/// Flashes an image of two packets over Simple IO and calls `trouble` with
/// the bus after the first one. Returns how much was written after each
/// packet, and what the user was told.
fn flash_with_trouble(
    trouble: impl Fn(&SimBus),
) -> (Result<FlashReport, Error>, Vec<u64>, Vec<String>) {
    let (mut lumia, bus, _) = lumia(LumiaProfile::default(), Mode::SimpleIo);
    let ffu = Ffu::new(Cursor::new(synthetic_ffu(20))).unwrap();
    let mut counted = Vec::new();
    let mut count = |done: u64, _| {
        if counted.is_empty() {
            trouble(&bus);
        }
        counted.push(done);
    };
    let mut said = Vec::new();
    let mut say = |message: &str| said.push(message.to_owned());
    let mut options = SwitchOptions {
        progress: Some(&mut say),
        ..SwitchOptions::default()
    };
    let result = lumia.flash_ffu(ffu, Some(&mut count), &mut options);
    assert_eq!(lumia.mode(), None);
    (result, counted, said)
}

const BROKE: &str =
    "The connection to the phone broke. Waiting 30 seconds for the phone to come back...";

#[test]
fn a_flash_over_simple_io_goes_on_when_the_phone_is_back() {
    let (result, counted, said) = flash_with_trouble(|bus| {
        let phone = SimLumia::new(LumiaProfile::default(), Mode::SimpleIo);
        bus.plug("port-1", phone);
        // Another phone does not get in the way.
        let phone = SimLumia::new(LumiaProfile::default(), Mode::SimpleIo);
        bus.plug("port-2", phone);
    });
    result.unwrap();
    // It was restarted, so it wants everything again.
    assert_eq!(counted, [0x4_0000, 0x4_0000, 0x6_4000]);
    assert_eq!(said, [BROKE, "The phone is back, the flash goes on..."]);
}

#[test]
fn a_flash_over_simple_io_ends_when_the_phone_is_not_back() {
    let (result, _, said) = flash_with_trouble(|bus| bus.unplug("port-1"));
    assert_eq!(said, [BROKE]);
    assert!(
        matches!(result, Err(Error::NoPhone { waited }) if waited == Duration::from_secs(30)),
        "{result:?}"
    );

    let (result, ..) = flash_with_trouble(|bus| {
        let phone = SimLumia::new(LumiaProfile::default(), Mode::Normal);
        bus.plug("port-1", phone);
    });
    assert!(
        matches!(
            result,
            Err(Error::WrongMode {
                wanted: Mode::SimpleIo,
                found: Mode::Normal
            })
        ),
        "{result:?}"
    );
}

#[test]
fn a_programmer_from_the_boot_manager() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::BootManager);
    let programmer = vec![0xC3; 0x50];
    let test = lumia
        .test_programmer(&programmer, &mut SwitchOptions::default())
        .unwrap();
    assert!(test.answer.contains("ACK"), "{}", test.answer);
    assert_eq!(
        test.info.unwrap().firmware.as_deref(),
        Some("01078.00053.16236.35020")
    );
    let sent = commands(&journal);
    assert_eq!(
        sent[..9],
        [
            // Finding the phone, and the version before the switch.
            "BM:NOKV",
            "BM:NOKV",
            "BM:NOKS",
            "F:NOKD",
            "F:NOKV",
            "F:NOKXFR FVER",
            "F:NOKXFR RRKH",
            "F:NOKXCBE",
            // The hello response of Sahara.
            "EDL:0200000030000000.. (48 bytes)",
        ]
    );
    assert_eq!(sent[9], "EDL:C3C3C3C3C3C3C3C3.. (80 bytes)");
    assert_eq!(sent[10], "EDL:0500000008000000");
    // The hello of Firehose in test mode, and the restart.
    assert!(sent[11].ends_with("(524 bytes)"), "{}", sent[11]);
    assert!(sent[12].ends_with("bytes)"));
    assert_eq!(lumia.mode(), None);
    assert!(bus.now() >= Duration::from_secs(8));
}

#[test]
fn switching_off_gives_up_the_connection() {
    let (mut lumia, bus, journal) = lumia(LumiaProfile::default(), Mode::BootManager);
    lumia.switch_off(&mut SwitchOptions::default()).unwrap();
    assert_eq!(commands(&journal), ["BM:NOKV", "BM:NOKZ"]);
    assert_eq!(lumia.mode(), None);
    assert!(lumia.take_phone().is_none());
    let mut bus = bus;
    assert!(bus.devices().unwrap().is_empty());
}
