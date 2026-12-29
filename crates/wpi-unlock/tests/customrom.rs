//! Flashing a custom ROM archive and separate partition images against
//! phones simulated in memory: what is written where, the partition table
//! that goes along, and archives and phones that cannot be trusted.

mod common;

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{CHUNK, FakeLumia, Restart, Settings};
use wpi_core::sim::{SimBus, SimLink};
use wpi_core::{Phone, Session};
use wpi_ffu::partition_image::CompressedPartitionWriter;
use wpi_gpt::Gpt;
use wpi_test_oracle::sha256;
use wpi_unlock::{
    Activity, Error, Event, Flasher, Host, KnownFfu, MemoryStore, PartitionImages, RomArchive, Wait,
};
use zip::write::SimpleFileOptions;

/// A phone with the partitions that the custom ROM writes.
const ROM_PARTITIONS: &[(&str, u64, u64)] = &[
    ("DPP", 0x1000, 0x4FFF),
    ("PLAT", 0x5000, 0x50FF),
    ("UEFI_BS_NV", 0x5100, 0x51FF),
    ("UEFI", 0x6000, 0x6FFF),
    ("EFIESP", 0x8000, 0x80FF),
    ("MainOS", 0x10000, 0x100FF),
    ("Data", 0x10100, 0x03A3DFDE),
];

struct Rig {
    bus: SimBus,
    phone: FakeLumia,
    session: Session<SimBus>,
    first: Option<Phone<SimLink>>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(settings: Settings) -> Self {
        let bus = SimBus::new();
        let phone = FakeLumia::new(Settings {
            gpt_answer: common::gpt_answer(&common::disk_start(ROM_PARTITIONS)),
            ..settings
        });
        bus.plug("1", phone.clone());
        let mut session = Session::new(bus.clone());
        let found = session.connect(Duration::from_secs(1)).unwrap();
        Rig {
            bus,
            phone,
            session,
            first: Some(found.phone),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn take(&mut self) -> Phone<SimLink> {
        self.first.take().unwrap()
    }

    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    fn store_with_ffu(&self) -> MemoryStore {
        let ffu = self.file(
            "reference.ffu",
            &common::synthetic_ffu(&common::uefi_partition(), 4000),
        );
        MemoryStore {
            ffus: vec![KnownFfu {
                platform_id: "Nokia.TEST".into(),
                firmware: None,
                os_version: None,
                path: ffu,
            }],
            ..MemoryStore::default()
        }
    }

    /// Everything the phone got in `NOKXFS` messages.
    fn sent_data(&self) -> Vec<Vec<u8>> {
        self.phone
            .sent("NOKXFS")
            .into_iter()
            .map(|entry| entry.data)
            .collect()
    }

    /// Asserts that every chunk of `image` went to the phone.
    fn assert_written(&self, image: &[u8]) {
        let sent = self.sent_data();
        for chunk in image.chunks(CHUNK) {
            assert!(
                sent.iter()
                    .any(|data| data.windows(chunk.len()).any(|window| window == chunk)),
                "a chunk ({}) of an image ({}) was not written",
                sha256(chunk),
                sha256(image)
            );
        }
    }

    /// The last partition table that was written. The older method writes
    /// the one of the phone back first.
    fn written_gpt(&self) -> Option<Gpt> {
        let mut found = None;
        for data in self.sent_data() {
            if let Some(at) = data
                .windows(8)
                .position(|window| window == b"EFI PART")
                .filter(|at| *at >= 0x200 && data.len() >= at - 0x200 + 0x4400)
            {
                let start = at - 0x200;
                found = Some(Gpt::parse(data[start..start + 0x4400].to_vec()).unwrap());
            }
        }
        found
    }
}

#[derive(Default)]
struct Recorder {
    statuses: Vec<(Activity, Option<String>)>,
    log: Vec<String>,
}

impl Host for Recorder {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Status {
                activity, message, ..
            } => self.statuses.push((activity, message.map(str::to_owned))),
            Event::Log(line) => self.log.push(line.to_owned()),
            _ => {}
        }
    }

    fn update_time(&mut self) -> String {
        "2026-12-13 12:00:00Z".to_owned()
    }
}

fn image(chunks: usize, seed: u8) -> Vec<u8> {
    (0..chunks * CHUNK)
        .map(|index| (index % 251) as u8 ^ seed)
        .collect()
}

fn compressed(data: &[u8]) -> Vec<u8> {
    let mut writer = CompressedPartitionWriter::new(Vec::new(), data.len() as u64).unwrap();
    writer.write_all(data).unwrap();
    writer.finish().unwrap()
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn texts(host: &Recorder, prefix: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for (_, message) in &host.statuses {
        if let Some(message) = message
            && message.starts_with(prefix)
            && seen.last() != Some(message)
        {
            seen.push(message.clone());
        }
    }
    seen
}

/// An EFIESP image of an unlocked phone: two halves, the first says how
/// long it is, the second is a FAT volume.
fn unlocked_efiesp(sectors: usize) -> Vec<u8> {
    let mut image = vec![0x11u8; sectors * 0x200];
    image[0x20..0x24].copy_from_slice(&((sectors / 2) as u32).to_le_bytes());
    let half = image.len() / 2;
    image[half + 3..half + 11].copy_from_slice(b"MSDOS5.0");
    image
}

// ---------------------------------------------------------------------------
// The archive
// ---------------------------------------------------------------------------

#[test]
fn a_custom_rom_is_written_with_the_newer_method() {
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    let plat = image(1, 1);
    let uefi = image(2, 2);
    let archive = rig.file(
        "rom.zip",
        &zip(&[
            ("UEFI.bin.gz", &compressed(&uefi)),
            ("PLAT.bin", &plat),
            ("unknown.bin", &image(1, 3)),
            ("folder/MainOS.bin", &image(1, 4)),
        ]),
    );
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let start = rig.bus.now();
    {
        let mut flasher = Flasher::new(&mut host, &mut store);
        let phone = rig.take();
        let left = flasher
            .flash_custom_rom(&mut rig.session, phone, &archive)
            .unwrap();
        assert!(left.is_none(), "the phone left for its restart");
    }
    assert!(rig.bus.now() - start < Duration::from_secs(1));
    rig.assert_written(&plat);
    rig.assert_written(&uefi);
    // `UEFI` takes the length of its image, which changes the table, which
    // is written along. The image in the folder is left out.
    let gpt = rig.written_gpt().expect("the partition table was written");
    let uefi_partition = gpt.partition("UEFI").unwrap();
    assert_eq!(
        (uefi_partition.first_sector(), uefi_partition.last_sector()),
        (0x6000, 0x61FF)
    );
    let main_os = gpt.partition("MainOS").unwrap();
    assert_eq!(
        (main_os.first_sector(), main_os.last_sector()),
        (0x10000, 0x100FF)
    );
    // The newer method: one write for all of it, then the restart.
    let commands = rig.phone.commands();
    assert_eq!(commands.last().map(String::as_str), Some("NOKR"));
    assert!(!commands.iter().any(|name| name == "NOKXFFS"));
    // The parts in the order of their sectors, with the texts of the
    // original.
    // The newer method shows no text for the parts, as in the original.
    assert!(texts(&host, "Flashing partition").is_empty());
    assert!(
        host.log
            .iter()
            .any(|line| line == "Custom ROM flashed successfully")
    );
}

#[test]
fn an_unlocked_efiesp_in_the_archive_keeps_the_flashing_status() {
    let mut rig = Rig::new(Settings::default());
    let efiesp = unlocked_efiesp(0x100);
    let archive = rig.file("rom.zip", &zip(&[("EFIESP.bin", &efiesp)]));
    let mut host = Recorder::default();
    let mut store = rig.store_with_ffu();
    {
        let mut flasher = Flasher::new(&mut host, &mut store);
        let phone = rig.take();
        flasher
            .flash_custom_rom(&mut rig.session, phone, &archive)
            .unwrap();
    }
    rig.assert_written(&efiesp);
    // The policy with Secure Boot off goes to the new NV partition.
    let policy = wpi_unlock::secure_boot_policy().unwrap();
    rig.assert_written(&policy[..CHUNK]);
    let gpt = rig.written_gpt().unwrap();
    assert!(gpt.partition("IS_UNLOCKED").is_some());
    let backup = gpt.partition("BACKUP_BS_NV").unwrap();
    assert_eq!(backup.first_sector(), 0x5100);
    let nv = gpt.partition("UEFI_BS_NV").unwrap();
    assert_eq!(nv.first_sector(), 0x5200);
    // The older method, which keeps the flashing status: the restart
    // first, the profile search, and the crash at the end.
    let commands = rig.phone.commands();
    assert!(commands.iter().any(|name| name == "NOKXFFS"));
    assert_eq!(commands.last().map(String::as_str), Some("NOKD"));
}

fn refused_before_writing(files: &[(&str, &[u8])]) -> (Error, FakeLumia) {
    let mut rig = Rig::new(Settings::default());
    let archive = rig.file("rom.zip", &zip(files));
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .flash_custom_rom(&mut rig.session, phone, &archive)
        .unwrap_err();
    assert!(rig.phone.sent("NOKXFS").is_empty(), "nothing was written");
    (error, rig.phone.clone())
}

#[test]
fn bad_archives_are_refused_before_the_phone_is_asked() {
    for files in [
        vec![("PLAT.bin", image(1, 1)), ("plat.img", image(1, 2))],
        vec![("PLAT\u{7}.bin", image(1, 1))],
    ] {
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, data)| (*name, data.as_slice()))
            .collect();
        let (error, phone) = refused_before_writing(&files);
        assert!(matches!(error, Error::BadArchive(_)), "{error:?}");
        // Only what the connection asks.
        assert_eq!(phone.commands(), ["NOKD"]);
    }
    // Not an archive at all.
    let mut rig = Rig::new(Settings::default());
    let path = rig.file("rom.zip", b"PK\x03\x04 but not really");
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let error = flasher
        .flash_custom_rom(&mut rig.session, phone, &path)
        .unwrap_err();
    assert!(matches!(error, Error::BadArchive(_)), "{error:?}");
    assert_eq!(rig.phone.commands(), ["NOKD"]);
}

#[test]
fn an_image_that_unpacks_to_less_than_it_states_is_refused() {
    let mut lying = compressed(&image(1, 5));
    let field = 1 + "CompressedPartition".len() + 1 + 8;
    lying[field..field + 8].copy_from_slice(&(2 * CHUNK as u64).to_le_bytes());
    let (error, _) = refused_before_writing(&[("UEFI.bin", &lying)]);
    assert!(matches!(error, Error::BadArchive(_)), "{error:?}");
}

#[test]
fn archives_that_do_not_fit_the_phone_are_refused() {
    // Longer than the room up to the next partition.
    let (error, _) = refused_before_writing(&[("PLAT.bin", &image(2, 1))]);
    assert!(matches!(error, Error::Gpt(_)), "{error:?}");
    // Nothing for a partition of the phone.
    let (error, _) = refused_before_writing(&[("Nothing.bin", &image(1, 1))]);
    assert_eq!(
        error.to_string(),
        "flash failed! No valid partitions found in the archive"
    );
}

#[test]
fn a_backup_archive_is_flashed_back() {
    // As `backup-archive` writes it: the whole table of the phone, DPP
    // included, and the images as long as their partitions.
    // The backup is of an unlocked phone, the phone was relocked since.
    // It is listed last here, so that the others keep their GUIDs.
    let mut listed = ROM_PARTITIONS.to_vec();
    listed.push(("IS_UNLOCKED", 0x40, 0x40));
    let table = Gpt::parse(common::disk_start(&listed)).unwrap().to_xml();
    let plat = image(1, 1);
    let efiesp = image(1, 2);
    let main_os = image(1, 3);
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    let archive = rig.file(
        "backup.zip",
        &zip(&[
            ("Partitions.xml", table.as_bytes()),
            ("PLAT.bin", &plat),
            ("EFIESP.bin", &efiesp),
            ("MainOS.bin", &main_os),
        ]),
    );
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    {
        let mut flasher = Flasher::new(&mut host, &mut store);
        let phone = rig.take();
        flasher
            .flash_custom_rom(&mut rig.session, phone, &archive)
            .unwrap();
    }
    for image in [&plat, &efiesp, &main_os] {
        rig.assert_written(image);
    }
    // The table of the phone stays as it is.
    assert!(rig.written_gpt().is_none());

    // A list that moves DPP, or comes with an image for it, is refused as
    // before.
    let moved = table.replace("0x0000000000001000", "0x0000000000001001");
    assert_ne!(moved, table);
    let (error, _) =
        refused_before_writing(&[("Partitions.xml", moved.as_bytes()), ("PLAT.bin", &plat)]);
    assert!(matches!(error, Error::Gpt(_)), "{error:?}");
    let (error, _) = refused_before_writing(&[
        ("Partitions.xml", table.as_bytes()),
        ("DPP.bin", &image(1, 4)),
    ]);
    assert!(matches!(error, Error::Gpt(_)), "{error:?}");
}

#[test]
fn main_os_and_data_at_the_end_move_behind_the_other_partitions() {
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    let main_os = image(2, 6);
    let data = image(1, 7);
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut archive = RomArchive::new(Cursor::new(zip(&[
        ("MainOS.bin", &main_os),
        ("Data.bin", &data),
    ])))
    .unwrap();
    {
        let mut flasher = Flasher::new(&mut host, &mut store);
        let phone = rig.take();
        flasher
            .flash_archive(&mut rig.session, phone, &mut archive)
            .unwrap();
    }
    // Without a layout, the partitions at the end of the disk that have an
    // image are put after the others, each on a chunk of its own, with the
    // length of its image (`GPT.MergePartitions`).
    let gpt = rig.written_gpt().unwrap();
    let main_os_partition = gpt.partition("MainOS").unwrap();
    assert_eq!(
        (
            main_os_partition.first_sector(),
            main_os_partition.last_sector()
        ),
        (0x8100, 0x82FF)
    );
    let data_partition = gpt.partition("Data").unwrap();
    assert_eq!(
        (data_partition.first_sector(), data_partition.last_sector()),
        (0x8300, 0x83FF)
    );
    rig.assert_written(&main_os);
    rig.assert_written(&data);
}

#[test]
fn a_phone_that_goes_silent_falls_back_and_one_that_does_not_come_back_ends_it() {
    // The newer method gets no answer: the phone is restarted and the older
    // method writes it, which needs an FFU image of the phone.
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    rig.phone.silent_from("NOKXFS", 1);
    let plat = image(1, 8);
    let archive = rig.file("rom.zip", &zip(&[("PLAT.bin", &plat)]));
    let mut host = Recorder::default();
    let mut store = rig.store_with_ffu();
    {
        let mut flasher = Flasher::new(&mut host, &mut store);
        let phone = rig.take();
        flasher
            .flash_custom_rom(&mut rig.session, phone, &archive)
            .unwrap();
        assert!(
            flasher
                .newer_method_failed_for()
                .contains("Nokia.TEST.P0001")
        );
    }
    rig.assert_written(&plat);
    assert!(rig.phone.commands().iter().any(|name| name == "NOKXFFS"));

    // The phone does not come back after the newer method restarted it:
    // that is no failure of the flash, the phone is gone at the end.
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    rig.phone.restarts(&[Restart::Never]);
    let archive = rig.file("rom.zip", &zip(&[("PLAT.bin", &plat)]));
    let mut host = Recorder::default();
    let mut store = MemoryStore::default();
    let mut flasher = Flasher::new(&mut host, &mut store);
    let phone = rig.take();
    let left = flasher
        .flash_custom_rom(&mut rig.session, phone, &archive)
        .unwrap();
    assert!(left.is_none());
    rig.assert_written(&plat);

    // It does not come back after the restart that the older method makes
    // first: the wait for a manual restart runs out.
    let mut rig = Rig::new(Settings::default());
    rig.phone.restarts(&[Restart::Never]);
    let efiesp = unlocked_efiesp(0x100);
    let archive = rig.file("rom.zip", &zip(&[("EFIESP.bin", &efiesp)]));
    let mut host = Recorder::default();
    let mut store = rig.store_with_ffu();
    let limits = wpi_unlock::Limits {
        manual_reset: Duration::from_secs(60),
        ..wpi_unlock::Limits::default()
    };
    let mut flasher = Flasher::new(&mut host, &mut store).with_limits(limits);
    let phone = rig.take();
    let start = rig.bus.now();
    let error = flasher
        .flash_custom_rom(&mut rig.session, phone, &archive)
        .unwrap_err();
    assert!(
        matches!(
            error,
            Error::Timeout {
                what: Wait::ManualResetReturn,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(rig.bus.now() - start >= Duration::from_secs(60));
    assert!(rig.phone.sent("NOKXFS").is_empty());
}

// ---------------------------------------------------------------------------
// Separate partitions
// ---------------------------------------------------------------------------

fn flash_partitions(
    rig: &mut Rig,
    store: &mut MemoryStore,
    images: &PartitionImages<'_>,
) -> (Recorder, Result<(), Error>) {
    let mut host = Recorder::default();
    let result = {
        let mut flasher = Flasher::new(&mut host, store);
        let phone = rig.take();
        flasher
            .flash_partitions(&mut rig.session, phone, images)
            .map(drop)
    };
    (host, result)
}

#[test]
fn partitions_are_written_with_the_newer_method_and_main_os_grows() {
    let mut rig = Rig::new(Settings {
        write_buffer_size: 0x100000,
        ..Settings::default()
    });
    let main_os = image(2, 9);
    let data = image(1, 10);
    let main_os_path = rig.file("MainOS.bin", &main_os);
    let data_path = rig.file("Data.bin", &data);
    let mut store = MemoryStore::default();
    let (host, result) = flash_partitions(
        &mut rig,
        &mut store,
        &PartitionImages {
            main_os: Some(&main_os_path),
            data: Some(&data_path),
            ..PartitionImages::default()
        },
    );
    result.unwrap();
    rig.assert_written(&main_os);
    rig.assert_written(&data);
    // `MainOS` takes the room it needs; `Data` follows on the next chunk.
    let gpt = rig.written_gpt().unwrap();
    let main_os = gpt.partition("MainOS").unwrap();
    assert_eq!(
        (main_os.first_sector(), main_os.last_sector()),
        (0x10000, 0x101FF)
    );
    let data = gpt.partition("Data").unwrap();
    assert_eq!(
        (data.first_sector(), data.last_sector()),
        (0x10200, 0x102FF)
    );
    assert!(texts(&host, "Flashing partition").is_empty());
    assert!(!rig.phone.commands().iter().any(|name| name == "NOKXFFS"));
}

#[test]
fn partitions_that_do_not_fit_are_refused_before_anything_is_written() {
    let mut rig = Rig::new(Settings::default());
    let efiesp = rig.file("EFIESP.bin", &image(2, 1));
    let mut store = MemoryStore::default();
    let (_, result) = flash_partitions(
        &mut rig,
        &mut store,
        &PartitionImages {
            efiesp: Some(&efiesp),
            ..PartitionImages::default()
        },
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        "flash failed! Size of partition 'EFIESP' is too big."
    );
    assert!(rig.phone.sent("NOKXFS").is_empty());

    let mut rig = Rig::new(Settings::default());
    let main_os = rig.file("MainOS.bin", &image(2, 1));
    let (_, result) = flash_partitions(
        &mut rig,
        &mut store,
        &PartitionImages {
            main_os: Some(&main_os),
            ..PartitionImages::default()
        },
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        "flash failed! Size of partition 'MainOS' is too big."
    );
    assert!(rig.phone.sent("NOKXFS").is_empty());

    let mut rig = Rig::new(Settings::default());
    let missing = Path::new("does-not-exist.bin");
    let (_, result) = flash_partitions(
        &mut rig,
        &mut store,
        &PartitionImages {
            data: Some(missing),
            ..PartitionImages::default()
        },
    );
    assert!(matches!(result, Err(Error::Io { .. })), "{result:?}");
}

#[test]
fn an_old_flash_application_gets_plain_sector_writes() {
    let mut rig = Rig::new(Settings {
        flash_protocol_major: 1,
        flash_protocol_minor: 15,
        ..Settings::default()
    });
    let efiesp = image(1, 11);
    let main_os = image(2, 12);
    let data = image(1, 13);
    let efiesp_path = rig.file("EFIESP.bin", &compressed(&efiesp));
    let main_os_path = rig.file("MainOS.bin", &main_os);
    let data_path = rig.file("Data.bin", &data);
    let mut store = MemoryStore::default();
    let (host, result) = flash_partitions(
        &mut rig,
        &mut store,
        &PartitionImages {
            efiesp: Some(&efiesp_path),
            main_os: Some(&main_os_path),
            data: Some(&data_path),
        },
    );
    result.unwrap();
    let writes = rig.phone.sent("NOKF");
    let at = |entry: &common::Entry| u32::from_be_bytes(entry.data[0x0B..0x0F].try_into().unwrap());
    // The partition table goes to sector 1 first: `MainOS` grew and
    // `Data` follows it right away, without rounding.
    assert_eq!(at(&writes[0]), 1);
    let gpt = Gpt::parse(writes[0].data[0x40..].to_vec()).unwrap();
    let moved = gpt.partition("Data").unwrap();
    assert_eq!(moved.first_sector(), 0x10200);
    // Then the images, unpacked.
    let mut written: Vec<(u32, String)> = writes[1..]
        .iter()
        .map(|entry| (at(entry), sha256(&entry.data[0x40..])))
        .collect();
    written.sort();
    assert_eq!(
        written,
        [
            (0x8000, sha256(&efiesp)),
            (0x10000, sha256(&main_os)),
            (0x10200, sha256(&data)),
        ]
    );
    assert_eq!(
        texts(&host, "Flashing partition"),
        [
            "Flashing partition EFIESP (1/3)",
            "Flashing partition MainOS (2/3)",
            "Flashing partition Data (3/3)"
        ]
    );
    assert!(rig.phone.sent("NOKXFS").is_empty());
}
