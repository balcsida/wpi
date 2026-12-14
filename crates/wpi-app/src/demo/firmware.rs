//! What the demo downloads: a host in memory that serves a small catalog in
//! the shape of the one of LumiaDB, and files of a few kilobytes of made-up
//! bytes for it.
//!
//! `--demo` must not make a network request, and neither must the tests.
//! [`downloads`] gives the Download page of the demo a [`MemoryHost`] in
//! place of the internet. The files are tiny, but they are what the real
//! ones are: an FFU image that the library can check against its own
//! checksums and that the repository can read the versions of, a zip with
//! emergency files that can be imported, and an engineering SBL3. Nothing
//! in them comes from a real phone.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use wpi_lumiadb::catalog::{self, Hosts};
use wpi_lumiadb::http::{ByteRange, ContentRange, Head, HttpClient, Limits, Response};
use wpi_lumiadb::{Error, Result, search};

use crate::model::Downloads;

/// The catalog of the demo, in the shape of the one of LumiaDB. Every entry
/// is invented. The simulated phone (`RM-976`, product code `059V1R8`) is in
/// it, with a second phone type that has an engineering SBL3 and a third
/// with Windows 10 Mobile, which the unlock can take as its donor.
pub const CATALOG: &str = r#"[
  {
    "manufacturer": "Demo",
    "hardwareModel": "RM-976",
    "phoneModel": "Lumia 630 (simulated)",
    "variant": "Demo",
    "firmwares": [
      { "packageTitle": "RM-976 VAR EURO CV BLACK", "firmware": "3058.50000.1425.0005",
        "os": "Windows Phone 8.1 Update - 8.10.14234.375", "productCode": "059V1R8",
        "ffuFilename": "RM976_3058.50000.1425.0005_demo.ffu", "emergencyFilename": "RM-976.zip" },
      { "packageTitle": "RM-976 VAR EURO CV BLACK", "firmware": "1028.3562.1407.0001",
        "os": "Windows Phone 8.1 - 8.10.12397.895", "productCode": "059V1R8",
        "ffuFilename": "RM976_1028.3562.1407.0001_demo.ffu" },
      { "packageTitle": "RM-976 GLOBAL SWAP", "firmware": "3058.50000.1425.0003",
        "os": "Windows Phone 8.1 Update - 8.10.14234.375", "productCode": "059DEM1",
        "ffuFilename": "RM976_3058.50000.1425.0003_demo_global.ffu" }
    ]
  },
  {
    "manufacturer": "Demo",
    "hardwareModel": "RM-821",
    "phoneModel": "Lumia 920 (simulated)",
    "variant": "Demo",
    "firmwares": [
      { "packageTitle": "RM-821 VAR EURO CV BLACK", "firmware": "3051.50009.1451.1009",
        "os": "Windows Phone 8.1 Update - 8.10.14234.375", "productCode": "059DEM2",
        "ffuFilename": "RM821_3051.50009.1451.1009_demo.ffu", "emergencyFilename": "RM-821.zip",
        "sbl3": "RM821_demo_ENG_SBL3.bin" }
    ]
  },
  {
    "manufacturer": "Demo",
    "hardwareModel": "RM-1104",
    "phoneModel": "Lumia 950 (simulated)",
    "variant": "Demo",
    "firmwares": [
      { "packageTitle": "RM-1104 VAR EURO DS", "firmware": "01078.00053.16236.35018",
        "os": "Windows 10 Mobile - 10.0.10586.107", "productCode": "059DEM3",
        "ffuFilename": "RM1104_01078.00053.16236.35018_demo.ffu" }
    ]
  }
]"#;

/// The addresses of the demo host. The scheme and the reserved top-level
/// domain make sure that none of them could reach a real server.
pub fn hosts() -> Hosts {
    Hosts {
        catalog: "demo://lumiadb.invalid/database.json".to_owned(),
        download: "demo://lumiadb.invalid/files/".to_owned(),
        mirror: "demo://lumiadb.invalid/mirror/".to_owned(),
    }
}

/// How fast the demo host sends: so many bytes at a time, after a pause.
/// With files of a few kilobytes, a download takes a second or two and its
/// progress can be watched.
pub const DEMO_PACE: (usize, Duration) = (1024, Duration::from_millis(80));

/// A web server in memory: addresses and the bytes behind them. It answers
/// `HEAD` and `GET` with and without a range the way the servers of LumiaDB
/// do, and can be taken offline.
pub struct MemoryHost {
    files: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    offline: AtomicBool,
    requests: AtomicU64,
    pace: Mutex<Option<(usize, Duration)>>,
}

impl Default for MemoryHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryHost {
    /// An empty host that sends as fast as it is read.
    pub fn new() -> Self {
        MemoryHost {
            files: Mutex::default(),
            offline: AtomicBool::new(false),
            requests: AtomicU64::new(0),
            pace: Mutex::new(None),
        }
    }

    /// An empty host whose bodies hand out `step` bytes at a time, after
    /// `pause` each.
    pub fn paced(step: usize, pause: Duration) -> Self {
        let host = Self::new();
        host.set_pace(Some((step, pause)));
        host
    }

    /// How fast the answers from now on are sent: so many bytes at a time,
    /// after a pause each, or as fast as they are read.
    pub fn set_pace(&self, pace: Option<(usize, Duration)>) {
        *self
            .pace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            pace.map(|(step, pause)| (step.max(1), pause));
    }

    fn files(&self) -> MutexGuard<'_, HashMap<String, Arc<Vec<u8>>>> {
        // A panic while the lock was held left the files as they were.
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Serves `bytes` at `url` from now on.
    pub fn put(&self, url: &str, bytes: Vec<u8>) {
        self.files().insert(url.to_owned(), Arc::new(bytes));
    }

    /// Stops serving `url`: requests for it are answered with 404.
    pub fn remove(&self, url: &str) {
        self.files().remove(url);
    }

    /// The bytes at `url`.
    pub fn get_bytes(&self, url: &str) -> Option<Vec<u8>> {
        self.files().get(url).map(|bytes| bytes.to_vec())
    }

    /// Offline, every request fails as one to a server that cannot be
    /// reached. Bodies that are being read go on.
    pub fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::SeqCst);
    }

    /// How many requests arrived, the refused ones included.
    pub fn requests(&self) -> u64 {
        self.requests.load(Ordering::SeqCst)
    }

    /// Counts a request and finds its file. `Ok(None)` is a 404.
    fn asked(&self, url: &str) -> Result<Option<Arc<Vec<u8>>>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        if self.offline.load(Ordering::SeqCst) {
            return Err(Error::Unreachable {
                url: url.to_owned(),
                message: "the simulated server is offline".to_owned(),
            });
        }
        Ok(self.files().get(url).cloned())
    }

    fn body(&self, bytes: &Arc<Vec<u8>>, first: usize, end: usize) -> Box<dyn Read + Send> {
        Box::new(Body {
            bytes: Arc::clone(bytes),
            at: first,
            end,
            pace: *self
                .pace
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        })
    }
}

/// The body of an answer: a part of a file, handed out at the pace of the
/// host.
struct Body {
    bytes: Arc<Vec<u8>>,
    at: usize,
    end: usize,
    pace: Option<(usize, Duration)>,
}

impl Read for Body {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let mut count = buffer.len().min(self.end - self.at);
        if count == 0 {
            return Ok(0);
        }
        if let Some((step, pause)) = self.pace {
            std::thread::sleep(pause);
            count = count.min(step);
        }
        buffer[..count].copy_from_slice(&self.bytes[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

impl HttpClient for MemoryHost {
    fn head(&self, url: &str, _limits: Limits) -> Result<Head> {
        let file = self.asked(url)?;
        Ok(Head {
            status: if file.is_some() { 200 } else { 404 },
            content_length: file.as_ref().map(|bytes| bytes.len() as u64),
            accepts_ranges: file.is_some(),
            retry_after: None,
        })
    }

    fn get(&self, url: &str, range: Option<ByteRange>, _limits: Limits) -> Result<Response> {
        let answer = |status: u16, length: usize, range: Option<ContentRange>, body| Response {
            status,
            content_length: Some(length as u64),
            content_range: range,
            retry_after: None,
            body,
        };
        let Some(bytes) = self.asked(url)? else {
            return Ok(answer(404, 0, None, Box::new(std::io::empty())));
        };
        let Some(range) = range else {
            let body = self.body(&bytes, 0, bytes.len());
            return Ok(answer(200, bytes.len(), None, body));
        };
        let length = bytes.len() as u64;
        if range.first >= length || range.last < range.first {
            return Ok(answer(416, 0, None, Box::new(std::io::empty())));
        }
        let last = range.last.min(length - 1);
        let sent = ContentRange {
            first: range.first,
            last,
            complete_length: Some(length),
        };
        // The file is in memory, so its positions fit.
        let (first, end) = (range.first as usize, last as usize + 1);
        Ok(answer(
            206,
            end - first,
            Some(sent),
            self.body(&bytes, first, end),
        ))
    }
}

/// A host with the catalog of the demo and every file that it lists. `pace`
/// slows its bodies down, see [`MemoryHost::paced`].
pub fn host(pace: Option<(usize, Duration)>) -> (MemoryHost, Hosts) {
    let hosts = hosts();
    let host = match pace {
        Some((step, pause)) => MemoryHost::paced(step, pause),
        None => MemoryHost::new(),
    };
    host.put(&hosts.catalog, CATALOG.as_bytes().to_vec());
    // The catalog is a constant of this file; a test reads it.
    let devices = catalog::parse_catalog(CATALOG).unwrap_or_default();
    for (index, device) in devices.iter().enumerate() {
        let platform_id = if device.hardware_model == super::PRODUCT_TYPE {
            IMAGE_PLATFORM
        } else {
            "Nokia.MSM8960.P4301"
        };
        for (number, firmware) in device.firmwares.iter().enumerate() {
            let Some(url) = hosts.ffu_url(device, firmware) else {
                continue;
            };
            let image = ffu_image(&FfuSpec {
                platform_id,
                firmware: firmware.firmware.as_deref().unwrap_or_default(),
                os_version: os_version_in(firmware.os.as_deref().unwrap_or_default()),
                seed: (index * 16 + number) as u8,
            });
            host.put(&url, image);
        }
        if let Some(url) = hosts.emergency_url(device) {
            host.put(&url, emergency_zip(&device.hardware_model));
        }
        if let Some(url) = hosts.sbl3_url(device) {
            host.put(&url, filler(0x3B, 8 * 1024));
        }
    }
    (host, hosts)
}

/// The downloads of the demo: the catalog and the files above, sent slowly
/// enough to watch, into a folder of the demo in the temporary files of the
/// user.
///
/// What an earlier run of the demo left in that folder is removed: a file
/// that is there already is not downloaded again, and the demo would have
/// nothing to show.
pub fn downloads() -> Downloads {
    let folder = std::env::temp_dir().join("wpi-gui-demo-downloads");
    // When it cannot be removed, the demo shows the files as downloaded.
    let _ = std::fs::remove_dir_all(&folder);
    let (host, hosts) = host(Some(DEMO_PACE));
    Downloads::with(Arc::new(host), hosts, folder)
}

/// The platform ID in the FFU images for the simulated phone: the one of
/// the phone without its last two numbers, as in a real image.
const IMAGE_PLATFORM: &str = "Nokia.MSM8226.P6036";

/// The four numbers at the end of an OS text of the catalog, such as
/// `Windows Phone 8.1 Update - 8.10.14234.375`.
fn os_version_in(os: &str) -> [u16; 4] {
    let mut version = [0u16; 4];
    for (number, part) in version.iter_mut().zip(search::short_os(os).split('.')) {
        *number = part.trim().parse().unwrap_or(0);
    }
    version
}

// ----------------------------------------------------------------------
// The files
// ----------------------------------------------------------------------

/// Made-up bytes that differ from seed to seed.
fn filler(seed: u8, length: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9u32 ^ u32::from(seed);
    (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

fn put(buffer: &mut [u8], at: usize, bytes: &[u8]) {
    buffer[at..at + bytes.len()].copy_from_slice(bytes);
}

fn put_u16(buffer: &mut [u8], at: usize, value: u16) {
    put(buffer, at, &value.to_le_bytes());
}

fn put_u32(buffer: &mut [u8], at: usize, value: u32) {
    put(buffer, at, &value.to_le_bytes());
}

/// What a demo FFU image says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfuSpec<'a> {
    /// The platform ID in the store header.
    pub platform_id: &'a str,
    /// The firmware version in the PLAT partition.
    pub firmware: &'a str,
    /// The OS version: the product version of `mobilestartup.efi` on EFIESP.
    pub os_version: [u16; 4],
    /// Makes the made-up bytes of MainOS and Data differ between images.
    pub seed: u8,
}

/// The size of a chunk of a demo image. Real images use 128 KiB.
const CHUNK: usize = 1024;
const SECTOR: usize = 0x200;
/// The disk of a demo image: 4 MiB.
const IMAGE_DISK_SECTORS: u64 = 0x2000;
const PLAT_SECTORS: usize = 2;
const EFIESP_SECTORS: usize = 8;
const MAIN_OS_SECTORS: usize = 8;
/// How much of Data the image holds. The partition itself takes the rest of
/// the disk.
const DATA_SECTORS_STORED: usize = 4;
/// The partitions of a demo image: name and size in sectors, 0 for the rest
/// of the disk. The first starts at [`FIRST_PARTITION_SECTOR`].
const IMAGE_PARTITIONS: [(&str, u64); 4] = [
    ("PLAT", PLAT_SECTORS as u64),
    ("EFIESP", EFIESP_SECTORS as u64),
    ("MainOS", MAIN_OS_SECTORS as u64),
    ("Data", 0),
];
/// Where [`gpt_sectors`](super::gpt_sectors) puts the first partition.
const FIRST_PARTITION_SECTOR: usize = 0x800;

fn pad_to_chunk(data: &mut Vec<u8>) {
    data.resize(data.len().div_ceil(CHUNK) * CHUNK, 0);
}

/// A small but complete FFU image of about 31 KiB: the three headers with a
/// SHA-256 for every chunk, a partition table, a PLAT partition with the
/// firmware version, an EFIESP partition with the file that the OS version
/// is read from, and made-up bytes for MainOS and Data.
pub fn ffu_image(spec: &FfuSpec<'_>) -> Vec<u8> {
    // The disk from its start: the protective MBR and the partition table.
    let mut payload = super::protective_mbr();
    payload.extend(super::gpt_sectors(IMAGE_DISK_SECTORS, &IMAGE_PARTITIONS));
    pad_to_chunk(&mut payload);
    let table_chunks = payload.len() / CHUNK;

    let mut plat = format!("SWVERSION={}\0", spec.firmware).into_bytes();
    plat.resize(PLAT_SECTORS * SECTOR, 0);
    payload.extend(plat);
    payload.extend(efiesp_volume(&startup_file(spec.os_version)));
    payload.extend(filler(spec.seed, MAIN_OS_SECTORS * SECTOR));
    payload.extend(filler(spec.seed ^ 0x5A, DATA_SECTORS_STORED * SECTOR));
    let partition_chunks = payload.len() / CHUNK - table_chunks;

    // Two runs of chunks: the start of the disk, and the partitions.
    let mut descriptors = Vec::new();
    for (disk_chunk, count) in [
        (0, table_chunks),
        (FIRST_PARTITION_SECTOR * SECTOR / CHUNK, partition_chunks),
    ] {
        descriptors.extend(1u32.to_le_bytes());
        descriptors.extend((count as u32).to_le_bytes());
        descriptors.extend(0u32.to_le_bytes());
        descriptors.extend((disk_chunk as u32).to_le_bytes());
    }
    let mut store = vec![0u8; 248];
    put_u16(&mut store, 4, 1);
    put(&mut store, 0x0C, spec.platform_id.as_bytes());
    put_u32(&mut store, 204, CHUNK as u32);
    put_u32(&mut store, 208, 2);
    put_u32(&mut store, 212, descriptors.len() as u32);
    store.extend(descriptors);
    pad_to_chunk(&mut store);

    let manifest = b"[FullFlash]\r\nDescription = Demo image of wpi-gui, not a ROM\r\n";
    let mut image = vec![0u8; 24];
    put_u32(&mut image, 0, 24);
    put(&mut image, 4, b"ImageFlash  ");
    put_u32(&mut image, 0x10, manifest.len() as u32);
    put_u32(&mut image, 0x14, (CHUNK / 1024) as u32);
    image.extend_from_slice(manifest);
    pad_to_chunk(&mut image);

    // Everything after the security header is hashed chunk by chunk.
    let mut hashed = image;
    hashed.extend(store);
    hashed.extend(payload);
    let mut file = vec![0u8; 32];
    put_u32(&mut file, 0, 32);
    put(&mut file, 4, b"SignedImage ");
    put_u32(&mut file, 0x10, (CHUNK / 1024) as u32);
    put_u32(&mut file, 0x14, 0x800C);
    put_u32(&mut file, 0x1C, (hashed.len() / CHUNK * 32) as u32);
    for chunk in hashed.chunks(CHUNK) {
        file.extend(sha256(chunk));
    }
    pad_to_chunk(&mut file);
    file.extend(hashed);
    file
}

/// A PE file that is little more than its version resource (type 16, name
/// 1, US English), with `version` as file and product version. One sector.
fn startup_file(version: [u16; 4]) -> Vec<u8> {
    const PE: usize = 0x40;
    const SECTION: usize = PE + 0x18;
    const RAW: usize = 0x100;
    const RVA: u32 = 0x1000;

    let mut pe = vec![0u8; SECTOR];
    put(&mut pe, 0, b"MZ");
    put_u32(&mut pe, 0x3C, PE as u32);
    put(&mut pe, PE, b"PE\0\0");
    // One section and no optional header.
    put_u16(&mut pe, PE + 0x06, 1);
    put(&mut pe, SECTION, b".rsrc");
    put_u32(&mut pe, SECTION + 0x0C, RVA);
    put_u32(&mut pe, SECTION + 0x10, 0x100);
    put_u32(&mut pe, SECTION + 0x14, RAW as u32);

    // Three directory levels with one entry each, then the data entry.
    for (at, id, next) in [
        (0x00, 16u32, 0x8000_0020u32),
        (0x20, 1, 0x8000_0040),
        (0x40, 1033, 0x60),
    ] {
        put_u16(&mut pe, RAW + at + 0x0E, 1);
        put_u32(&mut pe, RAW + at + 0x10, id);
        put_u32(&mut pe, RAW + at + 0x14, next);
    }
    put_u32(&mut pe, RAW + 0x60, RVA + 0x80);
    put_u32(&mut pe, RAW + 0x64, 0x5C);

    // VS_VERSIONINFO, whose fixed file info starts at 0x28.
    let info = RAW + 0x80 + 0x28;
    put_u32(&mut pe, info, 0xFEEF_04BD);
    for field in [0x08, 0x10] {
        put_u16(&mut pe, info + field + 2, version[0]);
        put_u16(&mut pe, info + field, version[1]);
        put_u16(&mut pe, info + field + 6, version[2]);
        put_u16(&mut pe, info + field + 4, version[3]);
    }
    pe
}

const DIRECTORY: u8 = 0x10;
const ARCHIVE: u8 = 0x20;
/// 1 January 2015, as FAT writes a date.
const FAT_DATE: u16 = ((2015 - 1980) << 9) | (1 << 5) | 1;

fn set_fat12(fat: &mut [u8], cluster: usize, value: u16) {
    let at = cluster + cluster / 2;
    if cluster.is_multiple_of(2) {
        fat[at] = value as u8;
        fat[at + 1] = (fat[at + 1] & 0xF0) | ((value >> 8) as u8 & 0x0F);
    } else {
        fat[at] = (fat[at] & 0x0F) | (((value & 0x0F) as u8) << 4);
        fat[at + 1] = (value >> 4) as u8;
    }
}

fn short_entry(name: &[u8; 11], attributes: u8, cluster: u16, size: u32) -> [u8; 32] {
    let mut entry = [0u8; 32];
    put(&mut entry, 0, name);
    entry[11] = attributes;
    put_u16(&mut entry, 16, FAT_DATE);
    put_u16(&mut entry, 18, FAT_DATE);
    put_u16(&mut entry, 24, FAT_DATE);
    put_u16(&mut entry, 26, cluster);
    put_u32(&mut entry, 28, size);
    entry
}

/// The entries that carry a long name, in the order they are written: the
/// last part of the name first. They come before the entry with `short`.
fn long_name_entries(name: &str, short: &[u8; 11]) -> Vec<[u8; 32]> {
    const PART: usize = 13;
    let checksum = short
        .iter()
        .fold(0u8, |sum, byte| sum.rotate_right(1).wrapping_add(*byte));
    let mut units: Vec<u16> = name.encode_utf16().collect();
    // A name that does not fill its last entry ends with a zero, and the
    // rest of the entry is filled with 0xFFFF.
    if !units.len().is_multiple_of(PART) {
        units.push(0);
        units.resize(units.len().div_ceil(PART) * PART, 0xFFFF);
    }
    let count = units.len() / PART;
    (0..count)
        .rev()
        .map(|index| {
            let mut entry = [0u8; 32];
            entry[0] = (index + 1) as u8 | if index + 1 == count { 0x40 } else { 0 };
            entry[11] = 0x0F;
            entry[13] = checksum;
            let places = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
            for (place, unit) in places.into_iter().zip(&units[index * PART..]) {
                put_u16(&mut entry, place, *unit);
            }
            entry
        })
        .collect()
}

/// A FAT12 volume for the EFIESP partition that holds one file,
/// `\Windows\System32\Boot\mobilestartup.efi`: the file that the OS version
/// of an image is read from.
fn efiesp_volume(startup: &[u8]) -> Vec<u8> {
    // Sector 0 is the boot sector, 1 the FAT, 2 the root directory. The
    // clusters, one sector each, are counted from 2 and start at sector 3.
    const FAT_AT: usize = SECTOR;
    const ROOT_AT: usize = 2 * SECTOR;
    const WINDOWS: u16 = 2;
    const SYSTEM32: u16 = 3;
    const BOOT: u16 = 4;
    const FILE: u16 = 5;
    let cluster_at = |cluster: u16| (usize::from(cluster) + 1) * SECTOR;

    let mut volume = vec![0u8; EFIESP_SECTORS * SECTOR];
    put(&mut volume, 0, &[0xEB, 0x3C, 0x90]);
    put(&mut volume, 3, b"MSDOS5.0");
    put_u16(&mut volume, 11, SECTOR as u16);
    // Sectors per cluster, reserved sectors, FATs, root entries (a sector).
    volume[13] = 1;
    put_u16(&mut volume, 14, 1);
    volume[16] = 1;
    put_u16(&mut volume, 17, (SECTOR / 32) as u16);
    put_u16(&mut volume, 19, EFIESP_SECTORS as u16);
    volume[21] = 0xF8;
    // Sectors per FAT.
    put_u16(&mut volume, 22, 1);
    volume[38] = 0x29;
    put(&mut volume, 43, b"EFIESP     ");
    put(&mut volume, 54, b"FAT12   ");
    put(&mut volume, 510, &[0x55, 0xAA]);

    let file_clusters = startup.len().div_ceil(SECTOR).max(1) as u16;
    let fat = &mut volume[FAT_AT..FAT_AT + SECTOR];
    set_fat12(fat, 0, 0xFF8);
    for cluster in [1, WINDOWS, SYSTEM32, BOOT] {
        set_fat12(fat, usize::from(cluster), 0xFFF);
    }
    for cluster in FILE..FILE + file_clusters {
        let next = if cluster + 1 == FILE + file_clusters {
            0xFFF
        } else {
            cluster + 1
        };
        set_fat12(fat, usize::from(cluster), next);
    }

    let mut write = |at: usize, entries: &[[u8; 32]]| {
        for (index, entry) in entries.iter().enumerate() {
            put(&mut volume, at + index * 32, entry);
        }
    };
    let folder = |name: &[u8; 11], cluster: u16| short_entry(name, DIRECTORY, cluster, 0);
    write(ROOT_AT, &[folder(b"WINDOWS    ", WINDOWS)]);
    write(
        cluster_at(WINDOWS),
        &[
            folder(b".          ", WINDOWS),
            folder(b"..         ", 0),
            folder(b"SYSTEM32   ", SYSTEM32),
        ],
    );
    write(
        cluster_at(SYSTEM32),
        &[
            folder(b".          ", SYSTEM32),
            folder(b"..         ", WINDOWS),
            folder(b"BOOT       ", BOOT),
        ],
    );
    let short = b"MOBILE~1EFI";
    let mut boot = vec![
        folder(b".          ", BOOT),
        folder(b"..         ", SYSTEM32),
    ];
    boot.extend(long_name_entries("mobilestartup.efi", short));
    boot.push(short_entry(short, ARCHIVE, FILE, startup.len() as u32));
    write(cluster_at(BOOT), &boot);
    put(&mut volume, cluster_at(FILE), startup);
    volume
}

/// The zip with the emergency files of a product type, as LumiaDB packs
/// them: a programmer and its payload, with made-up bytes in them.
pub fn emergency_zip(product_type: &str) -> Vec<u8> {
    // What makes a file pass for a signed programmer: an empty header, and
    // after it the start of a certificate.
    let mut programmer = vec![0u8; 0x28];
    programmer.extend([0x30, 0x82, 0x00, 0x04, 0x30, 0x82, 0xAA, 0xBB]);
    programmer.resize(0x400, 0);
    let payload = filler(0xED, 24 * 1024);
    // The payload is named after the product type without its hyphen.
    let payload_name = format!("{}_fh.edp", product_type.replace('-', ""));
    stored_zip(&[("MPRG_demo_fh.ede", &programmer), (&payload_name, &payload)])
}

/// A zip archive whose files are stored without compression.
fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let at = zip.len() as u32;
        // What the header of the file and its entry in the directory share.
        let mut about = Vec::new();
        // Version needed, flags, method (stored), time, date.
        for field in [20u16, 0, 0, 0, FAT_DATE] {
            about.extend(field.to_le_bytes());
        }
        about.extend(wpi_bytes::checksum::crc32(data).to_le_bytes());
        about.extend((data.len() as u32).to_le_bytes());
        about.extend((data.len() as u32).to_le_bytes());
        about.extend((name.len() as u16).to_le_bytes());
        about.extend(0u16.to_le_bytes());

        zip.extend(0x0403_4B50u32.to_le_bytes());
        zip.extend(&about);
        zip.extend(name.as_bytes());
        zip.extend(*data);

        directory.extend(0x0201_4B50u32.to_le_bytes());
        directory.extend(20u16.to_le_bytes());
        directory.extend(&about);
        // Comment length, disk, internal and external attributes.
        directory.extend([0u8; 2 + 2 + 2 + 4]);
        directory.extend(at.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let directory_at = zip.len() as u32;
    zip.extend(&directory);
    zip.extend(0x0605_4B50u32.to_le_bytes());
    zip.extend([0u8; 4]);
    zip.extend((files.len() as u16).to_le_bytes());
    zip.extend((files.len() as u16).to_le_bytes());
    zip.extend((directory.len() as u32).to_le_bytes());
    zip.extend(directory_at.to_le_bytes());
    zip.extend(0u16.to_le_bytes());
    zip
}

/// SHA-256 (FIPS 180-4), for the hash table of the demo images. The program
/// has no hash library among its dependencies, and the few kilobytes of a
/// demo image do not need a fast one.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend((data.len() as u64 * 8).to_be_bytes());

    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (k, word) in K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(*k)
                .wrapping_add(*word);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (sum, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *sum = sum.wrapping_add(add);
        }
    }

    let mut digest = [0u8; 32];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}

#[cfg(test)]
mod tests {
    use wpi_lumiadb::search::{FoundKind, find_files};

    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha256_gives_the_known_digests() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Two blocks.
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn the_demo_image_is_an_ffu_that_the_libraries_accept() {
        let spec = FfuSpec {
            platform_id: "Nokia.MSM8226.P6036",
            firmware: "3058.50000.1425.0005",
            os_version: [8, 10, 14234, 375],
            seed: 1,
        };
        let image = ffu_image(&spec);
        assert_eq!(image.len(), 31 * CHUNK);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("RM976_demo.ffu");
        std::fs::write(&path, &image).unwrap();

        // The checksums in the image fit, as a download checks them.
        assert!(wpi_lumiadb::download::verify_ffu(&path, None, None).unwrap());
        // And what the repository stores about an image can be read.
        let identity = wpi_repo::identify_ffu(path.to_str().unwrap()).unwrap();
        assert_eq!(identity.platform_id, "Nokia.MSM8226.P6036");
        assert_eq!(
            identity.firmware_version.as_deref(),
            Some("3058.50000.1425.0005")
        );
        assert_eq!(identity.os_version, "8.10.14234.375");

        // One changed byte is a damaged download.
        let mut damaged = image.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        std::fs::write(&path, &damaged).unwrap();
        assert!(!wpi_lumiadb::download::verify_ffu(&path, None, None).unwrap());

        // Another seed gives another image.
        assert_ne!(ffu_image(&FfuSpec { seed: 2, ..spec }), image);
    }

    #[test]
    fn the_emergency_zip_unpacks_and_imports() {
        let folder = tempfile::tempdir().unwrap();
        let product = folder.path().join("RM-976");
        std::fs::create_dir_all(&product).unwrap();
        let zip = product.join("RM-976.zip");
        std::fs::write(&zip, emergency_zip("RM-976")).unwrap();
        let written = wpi_lumiadb::store::unpack_zip(&zip, &product).unwrap();
        assert_eq!(written.len(), 2);
        assert!(product.join("RM976_fh.edp").is_file());

        let mut config = wpi_repo::Config::default();
        let import =
            wpi_repo::emergency::import_folder(&mut config, product.to_str().unwrap()).unwrap();
        assert_eq!(import.added_types, ["RM-976"], "{:?}", import.messages());
        assert_eq!(config.emergency_repository.len(), 1);
    }

    #[test]
    fn the_catalog_has_the_simulated_phone() {
        let devices = catalog::parse_catalog(CATALOG).unwrap();
        // The simulated phone, one with an engineering SBL3, and one whose
        // Windows 10 Mobile makes it the donor of the unlock.
        assert_eq!(devices.len(), 3);
        assert_eq!(
            wpi_lumiadb::donor::candidates(&devices)
                .iter()
                .map(|(device, _)| device.hardware_model.as_str())
                .collect::<Vec<_>>(),
            ["RM-1104"]
        );
        let hosts = hosts();
        let found = find_files(
            &devices,
            &hosts,
            Some(super::super::PRODUCT_TYPE),
            Some(super::super::PRODUCT_CODE),
        );
        assert_eq!(found.status, None);
        let names: Vec<&str> = found.files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "RM976_3058.50000.1425.0005_demo.ffu  (8.10.14234.375)",
                "RM976_1028.3562.1407.0001_demo.ffu  (8.10.12397.895)",
                "RM-976 emergency-files",
            ]
        );
        let other = find_files(&devices, &hosts, Some("rm821"), None);
        assert_eq!(other.of_kind(FoundKind::Sbl3).count(), 1);

        // The host has every file that the catalog lists.
        let (host, _) = host(None);
        for file in found.files.iter().chain(&other.files) {
            assert!(host.get_bytes(&file.url).is_some(), "{}", file.url);
        }
        assert_eq!(
            os_version_in("Windows 10 Mobile - 10.0.10586"),
            [10, 0, 10586, 0]
        );
        assert!(super::super::DEMO_PLATFORM.starts_with(IMAGE_PLATFORM));
    }

    #[test]
    fn the_host_answers_like_a_server() {
        let host = MemoryHost::new();
        host.put("demo://h/a.bin", (0u8..100).collect());
        let limits = Limits::default();

        let head = host.head("demo://h/a.bin", limits).unwrap();
        assert_eq!((head.status, head.content_length), (200, Some(100)));
        assert!(head.accepts_ranges);
        assert_eq!(host.head("demo://h/none", limits).unwrap().status, 404);

        let mut whole = Vec::new();
        let mut answer = host.get("demo://h/a.bin", None, limits).unwrap();
        answer.body.read_to_end(&mut whole).unwrap();
        assert_eq!((answer.status, whole.len()), (200, 100));

        let range = ByteRange {
            first: 90,
            last: 500,
        };
        let mut answer = host.get("demo://h/a.bin", Some(range), limits).unwrap();
        let mut part = Vec::new();
        answer.body.read_to_end(&mut part).unwrap();
        assert_eq!(answer.status, 206);
        assert_eq!(
            answer.content_range,
            Some(ContentRange {
                first: 90,
                last: 99,
                complete_length: Some(100)
            })
        );
        assert_eq!(part, (90u8..100).collect::<Vec<u8>>());
        let beyond = ByteRange {
            first: 100,
            last: 100,
        };
        assert_eq!(
            host.get("demo://h/a.bin", Some(beyond), limits)
                .unwrap()
                .status,
            416
        );

        host.set_offline(true);
        assert!(matches!(
            host.head("demo://h/a.bin", limits),
            Err(Error::Unreachable { .. })
        ));
        assert!(matches!(
            host.get("demo://h/a.bin", None, limits),
            Err(Error::Unreachable { .. })
        ));
        assert_eq!(host.requests(), 7);

        // A paced body hands out a few bytes at a time.
        let slow = MemoryHost::paced(8, Duration::ZERO);
        slow.put("demo://h/b.bin", vec![7; 20]);
        let mut answer = slow.get("demo://h/b.bin", None, limits).unwrap();
        let mut buffer = [0u8; 64];
        assert_eq!(answer.body.read(&mut buffer).unwrap(), 8);
    }
}
