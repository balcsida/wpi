//! A Lumia that exists only in memory, and the images it needs.
//!
//! The phone is a port of the one the `wpi-customflash` oracle suite runs
//! the original against (`WpiCustomFlash.Phone` in
//! `rust/tools/oracle/usb/wpi-customflash.ps1`): same answers, same
//! failures. On top it restarts for real (it leaves the bus and comes back),
//! knows the boot manager, can come back in emergency mode or not at all,
//! and can stop answering from a chosen command on.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use wpi_core::sim::{Presence, SimPhone};
use wpi_transport::{Result as TransferResult, TransportError};

/// The partitions of the phone of the oracle suite.
pub const PHONE_PARTITIONS: &[(&str, u64, u64)] = &[
    ("DPP", 0x1000, 0x4FFF),
    ("PLAT", 0x5000, 0x50FF),
    ("UEFI_BS_NV", 0x5100, 0x51FF),
    ("UEFI", 0x6000, 0x6FFF),
    ("Data", 0x100000, 0x03A3DFDE),
];

/// The packet on the diagnostic channel that restarts a newer phone in
/// mass storage mode.
pub const MASS_STORAGE_RESTART: &[u8] = &[0x07, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00];

/// The size of a chunk of the images here.
pub const CHUNK: usize = 0x20000;

fn put_u32(buffer: &mut [u8], offset: usize, value: u32) {
    buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(buffer: &mut [u8], offset: usize, value: u64) {
    buffer[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

/// `New-GptSectors` of the suite: the header and the entries.
pub fn gpt_sectors(partitions: &[(&str, u64, u64)]) -> Vec<u8> {
    let mut sectors = vec![0u8; 0x4200];
    sectors[..8].copy_from_slice(b"EFI PART");
    put_u32(&mut sectors, 0x08, 0x10000);
    put_u32(&mut sectors, 0x0C, 0x5C);
    put_u64(&mut sectors, 0x18, 1);
    put_u64(&mut sectors, 0x20, 0x03A3DFFF);
    put_u64(&mut sectors, 0x28, 0x22);
    put_u64(&mut sectors, 0x30, 0x03A3DFDE);
    put_u64(&mut sectors, 0x48, 2);
    put_u32(&mut sectors, 0x50, 0x80);
    put_u32(&mut sectors, 0x54, 0x80);
    for (index, (name, first, last)) in partitions.iter().enumerate() {
        let entry = 0x200 + index * 0x80;
        sectors[entry..entry + 16].fill(0xA0 + index as u8);
        sectors[entry + 0x10..entry + 0x20].fill(0x10 + index as u8);
        put_u64(&mut sectors, entry + 0x20, *first);
        put_u64(&mut sectors, entry + 0x28, *last);
        for (i, unit) in name.encode_utf16().enumerate() {
            sectors[entry + 0x38 + i * 2..entry + 0x3A + i * 2]
                .copy_from_slice(&unit.to_le_bytes());
        }
    }
    sectors
}

/// `New-DiskStart` of the suite: the sector with the MBR, then the table.
pub fn disk_start(partitions: &[(&str, u64, u64)]) -> Vec<u8> {
    let mut start = vec![0u8; 0x4400];
    start[0] = 0x33;
    start[0x1FE] = 0x55;
    start[0x1FF] = 0xAA;
    start[0x200..].copy_from_slice(&gpt_sectors(partitions));
    start
}

/// The answer to `NOKT` with this start of the disk.
pub fn gpt_answer(disk_start: &[u8]) -> Vec<u8> {
    let mut answer = b"NOKT\0\0\0\0".to_vec();
    answer.extend_from_slice(disk_start);
    answer
}

// ---------------------------------------------------------------------------
// A UEFI partition with a boot manager, and an FFU image around it
// ---------------------------------------------------------------------------

fn sum8(data: &[u8]) -> u8 {
    data.iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte))
        .wrapping_neg()
}

fn sum16(data: &[u8]) -> u16 {
    data.chunks(2)
        .fold(0u16, |sum, pair| {
            sum.wrapping_add(u16::from_le_bytes([pair[0], pair[1]]))
        })
        .wrapping_neg()
}

fn volume_header(size: u32) -> Vec<u8> {
    let mut header = vec![0u8; 0x48];
    header[0x10..0x20].copy_from_slice(&[
        0x78, 0xE5, 0x8C, 0x8C, 0x3D, 0x8A, 0x1C, 0x4F, 0x99, 0x35, 0x89, 0x61, 0x85, 0xC3, 0x2D,
        0xD3,
    ]);
    header[0x20..0x28].copy_from_slice(&u64::from(size).to_le_bytes());
    header[0x28..0x2C].copy_from_slice(b"_FVH");
    header[0x2C..0x30].copy_from_slice(&0x0004_FEFFu32.to_le_bytes());
    header[0x30..0x32].copy_from_slice(&0x48u16.to_le_bytes());
    header[0x37] = 2;
    header[0x38..0x3C].copy_from_slice(&1u32.to_le_bytes());
    header[0x3C..0x40].copy_from_slice(&size.to_le_bytes());
    let checksum = sum16(&header);
    header[0x32..0x34].copy_from_slice(&checksum.to_le_bytes());
    header
}

fn ffs_file(guid: u8, file_type: u8, body: &[u8]) -> Vec<u8> {
    let size = 0x18 + body.len();
    let mut file = vec![0u8; 0x18];
    file[..0x10].fill(guid);
    file[0x12] = file_type;
    file[0x14..0x17].copy_from_slice(&(size as u32).to_le_bytes()[..3]);
    file[0x10] = sum8(&file);
    file[0x11] = 0xAA;
    file[0x17] = 0xF8;
    file.extend_from_slice(body);
    file
}

fn section(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut section = ((4 + body.len()) as u32).to_le_bytes()[..3].to_vec();
    section.push(kind);
    section.extend_from_slice(body);
    section
}

fn pad(buffer: &mut Vec<u8>, base: usize, alignment: usize) {
    while !(buffer.len() - base).is_multiple_of(alignment) {
        buffer.push(0xFF);
    }
}

/// The size of the boot manager in [`uefi_partition`].
pub const BOOT_MANAGER_SIZE: usize = 949_672;

/// A UEFI partition as the phones have it: a Qualcomm header, a volume
/// with an LZMA section that holds a volume with `NokiaBootMgrApp`.
pub fn uefi_partition() -> Vec<u8> {
    // The inner volume, in a volume image section.
    let mut body = section(0x10, &vec![0x42u8; BOOT_MANAGER_SIZE]);
    pad(&mut body, 0, 4);
    let mut name: Vec<u8> = "NokiaBootMgrApp"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    name.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&section(0x15, &name));
    let files_base = 4 + 0x48;
    let mut inner = vec![0u8; files_base];
    inner.extend_from_slice(&ffs_file(0x33, 0x09, &body));
    pad(&mut inner, files_base, 8);
    inner.resize(inner.len() + 0x40, 0xFF);
    let size = (inner.len() - 4) as u32;
    inner[4..files_base].copy_from_slice(&volume_header(size));
    let section_size = inner.len() as u32;
    inner[..3].copy_from_slice(&section_size.to_le_bytes()[..3]);
    inner[3] = 0x17;
    let compressed = wpi_uefi::lzma::compress(&inner).unwrap();

    // The outer volume behind the Qualcomm header.
    let volume_offset = 0x28;
    let files_base = volume_offset + 0x48;
    let mut image = vec![0u8; files_base];
    let mut body = Vec::new();
    body.extend_from_slice(&((0x18 + compressed.len()) as u32).to_le_bytes()[..3]);
    body.push(0x02);
    body.extend_from_slice(&[
        0x98, 0x58, 0x4E, 0xEE, 0x14, 0x39, 0x59, 0x42, 0x9D, 0x6E, 0xDC, 0x7B, 0xD7, 0x94, 0x03,
        0xCF,
    ]);
    body.extend_from_slice(&0x18u16.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&compressed);
    image.extend_from_slice(&ffs_file(0xB2, 0x0B, &body));
    pad(&mut image, files_base, 8);
    image.resize(image.len() + 0x100, 0xFF);
    let volume_size = (image.len() - volume_offset) as u32;
    image[volume_offset..files_base].copy_from_slice(&volume_header(volume_size));
    let load = 0x0FE0_0000u32;
    let header = [
        0x15,
        3,
        0,
        load,
        volume_size + 0x60,
        volume_size,
        load + volume_size,
        0x20,
        load + volume_size + 0x20,
        0x40,
    ];
    for (i, value) in header.iter().enumerate() {
        put_u32(&mut image, i * 4, *value);
    }
    image.extend((0..0x60).map(|i| 0x30 + (i % 10) as u8));
    image
}

/// `New-SyntheticFfu` of the suite: chunks of 128 KiB, the partition table,
/// then `uefi`. `hash_room` is the number of hashes the security header has
/// room for.
pub fn synthetic_ffu(uefi: &[u8], hash_room: usize) -> Vec<u8> {
    synthetic_ffu_with(&[("UEFI", uefi)], hash_room)
}

/// [`synthetic_ffu`] with these partitions one after the other.
pub fn synthetic_ffu_with(images: &[(&str, &[u8])], hash_room: usize) -> Vec<u8> {
    let mut data = Vec::new();
    let mut partitions = Vec::new();
    for (name, image) in images {
        let first = ((CHUNK + data.len()) / 0x200) as u64;
        data.extend_from_slice(image);
        data.resize(data.len().next_multiple_of(CHUNK), 0);
        partitions.push((*name, first, ((CHUNK + data.len()) / 0x200) as u64 - 1));
    }
    let mut file = Vec::new();

    let catalog_size = CHUNK - 0x20 - 0x40 - hash_room * 0x20;
    let mut security = vec![0u8; CHUNK];
    put_u32(&mut security, 0, 0x20);
    security[4..16].copy_from_slice(b"SignedImage ");
    put_u32(&mut security, 0x10, (CHUNK / 1024) as u32);
    put_u32(&mut security, 0x14, 0x800C);
    put_u32(&mut security, 0x18, catalog_size as u32);
    put_u32(&mut security, 0x1C, 0x80);
    for (i, byte) in security.iter_mut().enumerate().skip(0x20) {
        *byte = (i * 7 % 251) as u8;
    }
    file.extend_from_slice(&security);

    let manifest = b"[FullFlash]\r\nDescription = Test image\r\n";
    let mut image = vec![0u8; CHUNK];
    put_u32(&mut image, 0, 0x18);
    image[4..16].copy_from_slice(b"ImageFlash  ");
    put_u32(&mut image, 0x10, manifest.len() as u32);
    put_u32(&mut image, 0x14, (CHUNK / 1024) as u32);
    image[0x18..0x18 + manifest.len()].copy_from_slice(manifest);
    file.extend_from_slice(&image);

    let mut store = vec![0u8; CHUNK];
    store[4] = 1;
    store[8] = 2;
    store[0x0C..0x0C + 16].copy_from_slice(b"Nokia.TEST.P0001");
    put_u32(&mut store, 0xCC, CHUNK as u32);
    put_u32(&mut store, 0xD0, 2);
    put_u32(&mut store, 0xD4, 0x20);
    put_u32(&mut store, 0xEC, 1);
    put_u32(&mut store, 0xF0, 2);
    let descriptors = [[1u32, 1, 0, 0], [1, (data.len() / CHUNK) as u32, 0, 1]];
    let mut at = 0xF8;
    for descriptor in descriptors {
        for value in descriptor {
            put_u32(&mut store, at, value);
            at += 4;
        }
    }
    file.extend_from_slice(&store);

    let mut table = vec![0u8; CHUNK];
    let start = disk_start(&partitions);
    table[..start.len()].copy_from_slice(&start);
    file.extend_from_slice(&table);
    file.extend_from_slice(&data);
    file
}

// ---------------------------------------------------------------------------
// The phone
// ---------------------------------------------------------------------------

/// What the phone does when it is told to restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// Leaves the bus for `away` and comes back in this application
    /// (`'F'`, `'P'` or `'B'`), or in mass storage mode (`'M'`).
    Back { away: Duration, app: char },
    /// Leaves and never comes back.
    Never,
    /// Comes back after `away` in emergency download mode, and restarts
    /// into flash mode by itself after `stay`, if given.
    Emergency {
        away: Duration,
        stay: Option<Duration>,
    },
    /// Does not restart and stays silent.
    Ignore,
}

impl Restart {
    /// The usual restart: away for a second, back in flash mode.
    pub const QUICK: Restart = Restart::Back {
        away: Duration::from_secs(1),
        app: 'F',
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Here,
    Away { left: Duration, then: Arrival },
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Arrival {
    App(char),
    Emergency(Option<Duration>),
    /// The loader that was started in emergency download mode.
    Loader,
}

/// A command the phone got.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Its first seven characters, as the suite names commands.
    pub name: String,
    /// All of it.
    pub data: Vec<u8>,
    /// The question of a newly connected phone for its application
    /// (`NOKV`), which the fake notifier of the suite does not ask.
    pub probe: bool,
    /// When it came.
    pub at: Duration,
    /// Whether the phone was in emergency mode.
    pub emergency: bool,
}

/// The settings of the phone, named as in the suite.
#[derive(Debug, Clone)]
pub struct Settings {
    pub flash_protocol_major: u8,
    pub flash_protocol_minor: u8,
    pub flash_app_major: u8,
    pub flash_app_minor: u8,
    pub write_buffer_size: u32,
    pub emmc_sectors: u32,
    pub platform_id: String,
    pub security: [u8; 8],
    pub mask: u16,
    pub firmware: String,
    pub phone_type: String,
    pub product_code: String,
    pub gpt_answer: Vec<u8>,
    pub fail_gpt_sends: u32,
    pub no_answer_start_async: u32,
    pub fail_payload_v2_number: i64,
    pub fail_ffu_index: i64,
    pub fail_ffu_no_answer: bool,
    pub fail_code: u16,
    /// In emergency mode the phone speaks the download protocol of the
    /// older phones (and a loader started there the streaming download
    /// protocol), with this hash of its root key. `None`: emergency mode
    /// answers nothing.
    pub qualcomm_rkh: Option<[u8; 32]>,
    /// A loader started in emergency download mode never comes back.
    pub qualcomm_loader_hangs: bool,
    /// The boot manager goes on to Windows after this long unless it was
    /// told to wait (`NOKD`). `None`: it waits for ever.
    pub boot_manager_boots_after: Option<Duration>,
    /// In mass storage mode the user holds the power button after this
    /// long: the phone restarts as the plan of restarts says.
    pub mass_storage_reset_after: Option<Duration>,
    /// In mass storage mode the phone drops off the bus once after this
    /// long and is back in mass storage mode a second later, as a Lumia
    /// 640 was seen to do. The time until the user holds the power button
    /// starts again then.
    pub mass_storage_reconnects_after: Option<Duration>,
    /// Mass storage mode is that of the phone itself, which has only a disk
    /// (045E:9006), and an eject changes nothing.
    pub only_a_disk: bool,
    /// The phone goes where its NV variables say: after the image of the
    /// switch to mass storage mode was written, the next restart goes to
    /// mass storage mode, and a restart from there to the boot manager.
    /// Other restarts follow the plan.
    pub follows_nv: bool,
    /// The boot manager is of protocol 1, as on a Lumia 820: it does not
    /// know the mode switch (`NOKXCB`), and the phone restarts to start the
    /// flash application.
    pub old_boot_manager: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            flash_protocol_major: 2,
            flash_protocol_minor: 41,
            flash_app_major: 2,
            flash_app_minor: 27,
            write_buffer_size: 0x60000,
            emmc_sectors: 0x03A3E000,
            platform_id: "Nokia.TEST.P0001".into(),
            security: [0x03, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x01],
            mask: 0x1F,
            firmware: "02540.00019.14522.26003".into(),
            phone_type: "RM-1045".into(),
            product_code: "059V7G0".into(),
            gpt_answer: gpt_answer(&disk_start(PHONE_PARTITIONS)),
            fail_gpt_sends: 0,
            no_answer_start_async: 0,
            fail_payload_v2_number: -1,
            fail_ffu_index: -1,
            fail_ffu_no_answer: false,
            fail_code: 0x1003,
            qualcomm_rkh: None,
            qualcomm_loader_hangs: false,
            boot_manager_boots_after: None,
            mass_storage_reset_after: None,
            mass_storage_reconnects_after: None,
            only_a_disk: false,
            follows_nv: false,
            old_boot_manager: false,
        }
    }
}

struct State {
    settings: Settings,
    app: char,
    place: Place,
    emergency: bool,
    emergency_left: Option<Duration>,
    answers: VecDeque<Vec<u8>>,
    journal: Vec<Entry>,
    clock: Duration,
    fresh: bool,
    ffu_count: i64,
    payload_v2_count: i64,
    after_header: bool,
    restarts: VecDeque<Restart>,
    silence: Option<(String, usize)>,
    silent: bool,
    away_on_reset: Restart,
    /// A loader runs in emergency mode (the streaming download protocol).
    loader: bool,
    /// What the loader wrote: the position in bytes and the data.
    emergency_writes: Vec<(u32, Vec<u8>)>,
    /// Where the phone goes once its last answer is read.
    pending: Option<Pending>,
    /// How long the phone has been in the current application, and
    /// whether the boot manager was told to wait.
    idle: Duration,
    held: bool,
    /// The disk of the phone, which mass storage mode shows and which
    /// takes the partition tables and the writes of the loader.
    disk: Option<Arc<Mutex<Vec<u8>>>>,
    /// The image of the switch to mass storage mode was written.
    to_mass_storage: bool,
    /// The phone has reconnected in mass storage mode.
    reconnected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Pending {
    /// The loader starts.
    Loader,
    /// The phone restarts as the plan says.
    Restart,
}

/// The phone. Clones share it, so a test keeps one while the bus has the
/// other.
#[derive(Clone)]
pub struct FakeLumia(Arc<Mutex<State>>);

impl FakeLumia {
    /// A phone in flash mode with these settings.
    pub fn new(settings: Settings) -> Self {
        FakeLumia(Arc::new(Mutex::new(State {
            settings,
            app: 'F',
            place: Place::Here,
            emergency: false,
            emergency_left: None,
            answers: VecDeque::new(),
            journal: Vec::new(),
            clock: Duration::ZERO,
            fresh: true,
            ffu_count: 0,
            payload_v2_count: 0,
            after_header: false,
            restarts: VecDeque::new(),
            silence: None,
            silent: false,
            away_on_reset: Restart::QUICK,
            loader: false,
            emergency_writes: Vec::new(),
            pending: None,
            idle: Duration::ZERO,
            held: false,
            disk: None,
            to_mass_storage: false,
            reconnected: false,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// What the next restarts do, in order; after them the phone restarts
    /// quickly into flash mode.
    pub fn restarts(&self, plan: &[Restart]) {
        self.lock().restarts.extend(plan.iter().copied());
    }

    /// From the `nth` command (counted from 1) that starts with `prefix` on,
    /// the phone answers nothing until it restarts.
    pub fn silent_from(&self, prefix: &str, nth: usize) {
        self.lock().silence = Some((prefix.to_owned(), nth));
    }

    /// Starts in another application.
    pub fn start_in(&self, app: char) {
        self.lock().app = app;
    }

    /// Forgets the restarts that are still planned.
    pub fn forget_restarts(&self) {
        self.lock().restarts.clear();
    }

    /// From now on the user holds the power button after this long in mass
    /// storage mode, or never (see [`Settings::mass_storage_reset_after`]).
    pub fn reset_mass_storage_after(&self, after: Option<Duration>) {
        self.lock().settings.mass_storage_reset_after = after;
    }

    /// The user holds the buttons: the phone restarts into flash mode,
    /// whatever it does.
    pub fn power_cycle(&self) {
        let mut state = self.lock();
        state.place = Place::Away {
            left: Duration::from_secs(1),
            then: Arrival::App('F'),
        };
        state.silent = false;
        state.answers.clear();
    }

    /// Starts in emergency download mode.
    pub fn start_in_emergency(&self) {
        let mut state = self.lock();
        state.emergency = true;
        state.fresh = true;
    }

    /// Gives the phone a disk: mass storage mode shows it, and the
    /// partition tables written in flash mode and the writes of a loader go
    /// to it.
    pub fn with_disk(&self, disk: Arc<Mutex<Vec<u8>>>) {
        self.lock().disk = Some(disk);
    }

    /// The application the phone is in (`'E'` for emergency mode), or
    /// `None` while it is off the bus.
    pub fn app(&self) -> Option<char> {
        let state = self.lock();
        match state.place {
            Place::Here if state.emergency => Some('E'),
            Place::Here => Some(state.app),
            _ => None,
        }
    }

    /// The answer the phone gives to `NOKT` now.
    pub fn gpt_answer(&self) -> Vec<u8> {
        self.lock().settings.gpt_answer.clone()
    }

    /// What a loader in emergency mode wrote: the position in bytes and the
    /// data.
    pub fn emergency_writes(&self) -> Vec<(u32, Vec<u8>)> {
        self.lock().emergency_writes.clone()
    }

    /// Every command, in order.
    pub fn journal(&self) -> Vec<Entry> {
        self.lock().journal.clone()
    }

    /// The names of the commands, without the probes of new connections.
    pub fn commands(&self) -> Vec<String> {
        self.lock()
            .journal
            .iter()
            .filter(|entry| !entry.probe && !entry.emergency)
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// The commands that start with `prefix`.
    pub fn sent(&self, prefix: &str) -> Vec<Entry> {
        self.lock()
            .journal
            .iter()
            .filter(|entry| entry.name.starts_with(prefix))
            .cloned()
            .collect()
    }
}

fn answer(signature: &str, length: usize, code: u16) -> Vec<u8> {
    let mut answer = vec![0u8; length];
    answer[..signature.len()].copy_from_slice(signature.as_bytes());
    answer[6] = (code >> 8) as u8;
    answer[7] = code as u8;
    answer
}

fn block(answer: &mut Vec<u8>, id: u8, payload: &[u8]) {
    answer.push(id);
    answer.push((payload.len() >> 8) as u8);
    answer.push(payload.len() as u8);
    answer.extend_from_slice(payload);
}

impl State {
    fn info_answer(&self) -> Vec<u8> {
        let mut answer = b"NOKV\0".to_vec();
        match self.app {
            'P' => answer.extend_from_slice(&[3, 2, 0, 2, 0, 0]),
            'B' if self.settings.old_boot_manager => {
                answer.extend_from_slice(&[1, 1, 1, 1, 16, 0]);
            }
            'B' => answer.extend_from_slice(&[1, 2, 0, 2, 0, 0]),
            _ => {
                let s = &self.settings;
                answer.extend_from_slice(&[
                    2,
                    s.flash_protocol_major,
                    s.flash_protocol_minor,
                    s.flash_app_major,
                    s.flash_app_minor,
                    7,
                ]);
                block(&mut answer, 0x01, &0x240000u32.to_be_bytes());
                block(&mut answer, 0x02, &s.write_buffer_size.to_be_bytes());
                block(&mut answer, 0x03, &s.emmc_sectors.to_be_bytes());
                block(&mut answer, 0x05, s.platform_id.as_bytes());
                block(&mut answer, 0x0F, &s.security);
                block(&mut answer, 0x10, &[1, (s.mask >> 8) as u8, s.mask as u8]);
                block(&mut answer, 0x1F, &[1]);
            }
        }
        answer
    }

    fn ffu_answer(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let index = self.ffu_count;
        self.ffu_count += 1;
        let subblock = data
            .get(0x0C..0x10)
            .map_or(0, |bytes| u32::from_be_bytes(bytes.try_into().unwrap()));
        let header = subblock == 0x0B || subblock == 0x21;
        let gpt_send = subblock == 0x0C && self.after_header;
        self.after_header = header;
        let code = self.settings.fail_code;
        if index == self.settings.fail_ffu_index {
            return (!self.settings.fail_ffu_no_answer).then(|| answer("NOKXFS", 8, code));
        }
        if gpt_send && self.settings.fail_gpt_sends > 0 {
            self.settings.fail_gpt_sends -= 1;
            return Some(answer("NOKXFS", 8, code));
        }
        if subblock == 0x1B {
            let number = self.payload_v2_count;
            self.payload_v2_count += 1;
            if number == self.settings.fail_payload_v2_number {
                return Some(answer("NOKXFS", 8, code));
            }
        }
        Some(answer("NOKXFS", 8, 0))
    }

    /// A partition table in a write of the flash application (the sector
    /// with the MBR, then the header and the entries) becomes the one the
    /// phone has. The other writes of the custom flash cannot be placed:
    /// where they go is hidden in the way it works.
    fn keep_partition_table(&mut self, data: &[u8]) {
        let found = data.windows(8).enumerate().rev().find_map(|(at, window)| {
            (window == b"EFI PART"
                && at >= 0x200
                && data.get(at - 2..at) == Some(&[0x55, 0xAA][..])
                && data.get(at + 8..at + 0x10) == Some(&[0, 0, 1, 0, 0x5C, 0, 0, 0][..])
                && at + 0x4200 <= data.len())
            .then(|| at - 0x200)
        });
        if let Some(start) = found {
            let table = &data[start..start + 0x4400];
            self.settings.gpt_answer = gpt_answer(table);
            if let Some(disk) = &self.disk {
                disk.lock().unwrap()[..0x4400].copy_from_slice(table);
            }
        }
    }

    /// The download protocol of emergency mode (framed), and the streaming
    /// download protocol of a loader (commands not framed, answers framed).
    fn qualcomm(&mut self, data: &[u8]) {
        let frame = |payload: &[u8]| qcom_edl::frame::encode_frame(payload).unwrap();
        if !self.loader {
            let Ok(command) = qcom_edl::frame::decode_frame(data) else {
                return;
            };
            match command.first() {
                // NOP and writes to memory.
                Some(0x06 | 0x0F) => self.answers.push_back(frame(&[0x02])),
                // Start what was written.
                Some(0x05) => {
                    self.answers.push_back(frame(&[0x02]));
                    if !self.settings.qualcomm_loader_hangs {
                        self.pending = Some(Pending::Loader);
                    }
                }
                Some(0x18) => {
                    let mut answer = vec![0x18, 0x01, 0x00];
                    answer.extend_from_slice(&self.settings.qualcomm_rkh.unwrap());
                    self.answers.push_back(frame(&answer));
                }
                _ => {}
            }
            return;
        }
        match data.first() {
            Some(0x01) => self
                .answers
                .push_back(frame(&[0x02, b'Q', b'C', b'O', b'M'])),
            Some(0x17) => self.answers.push_back(frame(&[0x18, 0x00])),
            Some(0x1B) => self.answers.push_back(frame(&[0x1C, 0x00])),
            Some(0x15) => self.answers.push_back(frame(&[0x16, 0x00])),
            Some(0x07) if data.len() > 5 => {
                let position = u32::from_le_bytes(data[1..5].try_into().unwrap());
                let written = data[5..].to_vec();
                if let Some(disk) = &self.disk {
                    let mut disk = disk.lock().unwrap();
                    let start = position as usize;
                    if start + written.len() <= disk.len() {
                        disk[start..start + written.len()].copy_from_slice(&written);
                    }
                }
                self.emergency_writes.push((position, written));
                let mut answer = vec![0x08];
                answer.extend_from_slice(&position.to_le_bytes());
                self.answers.push_back(frame(&answer));
            }
            Some(0x0B) => {
                self.answers.push_back(frame(&[0x0C]));
                self.pending = Some(Pending::Restart);
            }
            _ => {}
        }
    }

    fn restart(&mut self) {
        if self.settings.follows_nv {
            let to = if std::mem::take(&mut self.to_mass_storage) {
                Some('M')
            } else if self.app == 'M' && !self.emergency {
                Some('B')
            } else {
                None
            };
            if let Some(app) = to {
                self.answers.clear();
                self.after_header = false;
                self.place = Place::Away {
                    left: Duration::from_secs(1),
                    then: Arrival::App(app),
                };
                return;
            }
        }
        let plan = self.restarts.pop_front().unwrap_or(self.away_on_reset);
        self.answers.clear();
        self.after_header = false;
        match plan {
            Restart::Back { away, app } => {
                self.place = Place::Away {
                    left: away,
                    then: Arrival::App(app),
                };
            }
            Restart::Never => self.place = Place::Off,
            Restart::Emergency { away, stay } => {
                self.place = Place::Away {
                    left: away,
                    then: Arrival::Emergency(stay),
                };
            }
            Restart::Ignore => self.silent = true,
        }
    }

    fn handle(&mut self, data: &[u8]) {
        let name: String = String::from_utf8_lossy(&data[..data.len().min(7)])
            .trim_end_matches('\0')
            .to_owned();
        let probe = self.fresh && name == "NOKV";
        self.fresh = false;
        self.journal.push(Entry {
            name: name.clone(),
            data: data.to_vec(),
            probe,
            at: self.clock,
            emergency: self.emergency,
        });
        if self.app == 'M' && !self.emergency {
            // Mass storage mode: only the diagnostic channel listens, for
            // the restart packet of a newer phone.
            if data == MASS_STORAGE_RESTART {
                self.restart();
            }
            return;
        }
        if self.emergency {
            // No Sahara here: an emergency programmer gets no answer.
            if self.settings.qualcomm_rkh.is_some() {
                self.qualcomm(data);
            }
            return;
        }
        if self.app == 'B' {
            match data {
                b"NOKD" => self.held = true,
                // On to Windows; there is no answer.
                b"NOKA" => {
                    self.answers.clear();
                    self.place = Place::Away {
                        left: Duration::from_secs(10),
                        then: Arrival::App('N'),
                    };
                    return;
                }
                b"NOKS" if self.settings.old_boot_manager => {
                    self.answers.clear();
                    self.place = Place::Away {
                        left: Duration::from_secs(1),
                        then: Arrival::App('F'),
                    };
                    return;
                }
                _ => {}
            }
        }
        if let Some((prefix, nth)) = &mut self.silence
            && name.starts_with(prefix.as_str())
        {
            *nth -= 1;
            if *nth == 0 {
                self.silence = None;
                self.silent = true;
            }
        }
        let text = String::from_utf8_lossy(&data[..data.len().min(16)]).into_owned();
        if self.silent {
            if data == b"NOKR" {
                self.restart();
            }
            return;
        }
        let s = &self.settings;
        let reply = if text.starts_with("NOKXFS") {
            self.keep_partition_table(data);
            if self.settings.follows_nv {
                let image = wpi_core::switch::mass_storage_nv_image().unwrap();
                let first = &image[..CHUNK];
                if data.windows(CHUNK).any(|window| window == first) {
                    self.to_mass_storage = true;
                }
            }
            self.ffu_answer(data)
        } else if text.starts_with("NOKXFR") {
            let param = text.get(7..).unwrap_or("").trim_end_matches('\0');
            let value: Vec<u8> = match param {
                "FVER" => s.firmware.as_bytes().to_vec(),
                "RRKH" => (0..32).map(|i| 0xA0 + i as u8).collect(),
                // The security status, for the plain sector writes of
                // protocol 1: the same flags as in the phone information.
                "SS" => s.security.to_vec(),
                // The versions of the flash protocol and application.
                "FAI" => vec![
                    1,
                    s.flash_protocol_major,
                    s.flash_protocol_minor,
                    s.flash_app_major,
                    s.flash_app_minor,
                    0,
                ],
                _ => Vec::new(),
            };
            let mut reply = vec![0u8; 0x11 + value.len()];
            reply[..6].copy_from_slice(b"NOKXFR");
            reply[0x10] = value.len() as u8;
            reply[0x11..].copy_from_slice(&value);
            Some(reply)
        } else if text.starts_with("NOKXPH") {
            let name = text.get(6..).unwrap_or("").trim_end_matches('\0');
            let value = match name {
                "TYPE" => s.phone_type.clone(),
                "CTR" => s.product_code.clone(),
                "IMEI" => "004401234567890".to_owned(),
                _ => String::new(),
            };
            let mut reply = b"NOKXPH".to_vec();
            reply.push((value.len() >> 8) as u8);
            reply.push(value.len() as u8);
            reply.extend_from_slice(value.as_bytes());
            Some(reply)
        } else if text.starts_with("NOKXCB") && !(self.app == 'B' && s.old_boot_manager) {
            self.app = data.get(6).map_or('F', |letter| *letter as char);
            Some(answer("NOKXCB", 8, 0))
        } else if text.starts_with("NOKXFFS") {
            if self.settings.no_answer_start_async > 0 {
                self.settings.no_answer_start_async -= 1;
                None
            } else {
                Some(answer("NOKXFF", 8, 0))
            }
        } else if text.starts_with("NOKXFF") {
            Some(answer("NOKXFF", 8, 0))
        } else if text.starts_with("NOKXFB") {
            Some(answer("NOKXFB", 8, 0))
        } else if text.starts_with("NOKV") {
            Some(self.info_answer())
        } else if text.starts_with("NOKT") {
            Some(s.gpt_answer.clone())
        } else if text.starts_with("NOKD") {
            Some(answer("NOKD", 8, 0))
        } else if text.starts_with("NOKS") {
            // The boot manager hands over to the flash application. A real
            // phone does not answer (see `reset_phone_to_flash_mode`); the
            // answer is kept for the phone of the oracle suites, which gives
            // one, unless the phone follows its NV variables, which only the
            // tests of the flows ask for.
            self.app = 'F';
            (!self.settings.follows_nv).then(|| answer("NOKS", 8, 0))
        } else if text.starts_with("NOKF") {
            self.keep_partition_table(data);
            Some(answer("NOKF", 8, 0))
        } else if data == b"NOKM" && self.app == 'F' && s.old_boot_manager {
            self.to_mass_storage = true;
            self.pending = Some(Pending::Restart);
            Some(answer("NOKM", 8, 0))
        } else if data == b"NOKR" {
            self.restart();
            None
        } else {
            Some(b"NOKU".to_vec())
        };
        if let Some(reply) = reply {
            self.answers.push_back(reply);
        }
    }
}

impl SimPhone for FakeLumia {
    fn presence(&self) -> Option<Presence> {
        let state = self.lock();
        match state.place {
            Place::Here if state.emergency && state.loader => {
                Some(Presence::new(0x05C6, 0x9008).named("QHSUSB_ARMPRG"))
            }
            Place::Here if state.emergency => {
                Some(Presence::new(0x05C6, 0x9008).named("QHSUSB__BULK"))
            }
            Place::Here if state.app == 'M' && state.settings.only_a_disk => {
                Some(Presence::new(0x045E, 0x9006))
            }
            Place::Here if state.app == 'M' => Some(Presence::new(0x05C6, 0x9006)),
            Place::Here if state.app == 'N' => Some(Presence::new(0x0421, 0x0661)),
            Place::Here => Some(Presence::new(0x0421, 0x066E)),
            _ => None,
        }
    }

    fn write(&mut self, data: &[u8]) -> TransferResult<()> {
        self.lock().handle(data);
        Ok(())
    }

    fn read(&mut self, _max: usize) -> TransferResult<Vec<u8>> {
        self.lock()
            .answers
            .pop_front()
            .ok_or(TransportError::Timeout)
    }

    fn advance(&mut self, by: Duration) {
        let mut state = self.lock();
        state.clock += by;
        if by.is_zero() {
            return;
        }
        // What the phone does once its last answer was read.
        match state.pending.take() {
            Some(Pending::Loader) => {
                state.answers.clear();
                state.place = Place::Away {
                    left: Duration::from_secs(1),
                    then: Arrival::Loader,
                };
            }
            Some(Pending::Restart) => state.restart(),
            None => {}
        }
        if let Place::Away { left, then } = state.place {
            if left > by {
                state.place = Place::Away {
                    left: left - by,
                    then,
                };
            } else {
                state.place = Place::Here;
                state.fresh = true;
                state.silent = false;
                state.answers.clear();
                state.idle = Duration::ZERO;
                state.held = false;
                state.loader = false;
                match then {
                    Arrival::App(app) => {
                        state.app = app;
                        state.emergency = false;
                    }
                    Arrival::Emergency(stay) => {
                        state.emergency = true;
                        state.emergency_left = stay;
                    }
                    Arrival::Loader => {
                        state.emergency = true;
                        state.loader = true;
                    }
                }
            }
        } else if state.place == Place::Here
            && state.emergency
            && let Some(left) = state.emergency_left
        {
            if left > by {
                state.emergency_left = Some(left - by);
            } else {
                state.emergency_left = None;
                state.place = Place::Away {
                    left: Duration::from_secs(1),
                    then: Arrival::App('F'),
                };
            }
        } else if state.place == Place::Here && !state.emergency {
            state.idle += by;
            let idle = state.idle;
            match state.app {
                'B' if !state.held
                    && state
                        .settings
                        .boot_manager_boots_after
                        .is_some_and(|limit| idle >= limit) =>
                {
                    state.answers.clear();
                    state.place = Place::Away {
                        left: Duration::from_secs(10),
                        then: Arrival::App('N'),
                    };
                }
                'M' if !state.reconnected
                    && state
                        .settings
                        .mass_storage_reconnects_after
                        .is_some_and(|limit| idle >= limit) =>
                {
                    state.reconnected = true;
                    state.answers.clear();
                    state.place = Place::Away {
                        left: Duration::from_secs(1),
                        then: Arrival::App('M'),
                    };
                }
                'M' if state
                    .settings
                    .mass_storage_reset_after
                    .is_some_and(|limit| idle >= limit) =>
                {
                    state.restart();
                }
                _ => {}
            }
        }
    }
}
