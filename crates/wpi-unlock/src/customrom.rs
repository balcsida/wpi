//! Flashing a custom ROM and separate partition images:
//! `LumiaV2FlashArchive` and `LumiaV2FlashPartitions` of
//! `LumiaV2UnlockBootViewModel`, and `FlashPartitions` with
//! `FlashPartitionsTask` of `LumiaFlashRomViewModel` for flash applications
//! of protocol 1, with `ReadGPTFromFlashOrBootMgr` that it needs.
//!
//! Both take the partition table of the phone, fit it to the images (a new
//! layout from the archive, `MainOS` and `Data` moved to make room, the
//! `IS_UNLOCKED` marker set or removed to fit the EFIESP image), and write
//! the table and the images in one custom flash. When the marker changes,
//! the NV variables are prepared for the new state of the boot loader and
//! the flashing status is kept, which takes the older method.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use lumia_flashapp::Progress;
use wpi_core::{Bus, Mode, Phone, Session};
use wpi_customflash::payload::FlashPart;
use wpi_ffu::partition_image::PartitionImageReader;
use wpi_gpt::{Gpt, Partition};

use crate::archive::RomArchive;
use crate::error::{Error, Result, Wait};
use crate::flash::{CustomFlash, Flasher, Kept};
use crate::host::{Activity, Event};
use crate::operations::{is_unlocked_efiesp, next_guid, nv_backup_layout, secure_boot_policy};
use crate::tracker::Tracker;

/// The size of the chunk with the partition table that is read and written
/// back.
const GPT_CHUNK_SIZE: u32 = 0x20000;
/// How many zero bytes go over the NV variables when they are cleared.
const CLEARED_NV_SIZE: usize = 0x40000;
const SECTOR: u64 = 0x200;

/// The images of [`Flasher::flash_partitions`]: raw partition images (for
/// protocol 1 also compressed ones), each optional.
#[derive(Debug, Clone, Copy, Default)]
pub struct PartitionImages<'p> {
    /// The image of `EFIESP`.
    pub efiesp: Option<&'p Path>,
    /// The image of `MainOS`.
    pub main_os: Option<&'p Path>,
    /// The image of `Data`.
    pub data: Option<&'p Path>,
}

impl PartitionImages<'_> {
    fn count(&self) -> usize {
        [self.efiesp, self.main_os, self.data]
            .iter()
            .filter(|path| path.is_some())
            .count()
    }
}

fn refused(message: &str) -> Error {
    Error::FlashRefused(message.to_owned())
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn index_of(gpt: &Gpt, name: &str) -> Option<usize> {
    gpt.partitions
        .iter()
        .position(|partition| partition.name.eq_ignore_ascii_case(name))
}

/// `EFIESP` image test of `LumiaV2FlashArchive`, which takes either sign of
/// an unlocked phone where `LumiaV2FlashPartitions` asks for both (`||`
/// against `&&` in the original).
fn is_unlocked_efiesp_either(image: &[u8]) -> bool {
    let half_sectors = image.len() / 0x200 / 2;
    let sectors_field = image
        .get(0x20..0x24)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes);
    let oem = image.get(image.len() / 2 + 3..image.len() / 2 + 11);
    sectors_field == u32::try_from(half_sectors).ok() || oem == Some(b"MSDOS5.0".as_slice())
}

/// The sizes of `MainOS` and `Data` before and after, as the original
/// collects them.
#[derive(Debug, Default, Clone, Copy)]
struct OsSizes {
    main_os_old: u64,
    main_os_new: u64,
    data_old: u64,
    data_new: u64,
    first_main_os: u64,
}

impl OsSizes {
    /// Makes room for `MainOS` and `Data` when one of them grows, or
    /// refuses; returns whether the table changed. With `round`, `Data`
    /// starts on a chunk boundary (as `LumiaV2FlashArchive` and
    /// `LumiaV2FlashPartitions` do it, one chunk on when it is not on one
    /// already); without, it follows `MainOS` right away
    /// (`FlashPartitionsTask`).
    fn realign(&self, gpt: &mut Gpt, round: bool, data_message: &str) -> Result<bool> {
        if self.main_os_new > 0 && self.data_new > 0 {
            if self.main_os_new <= self.main_os_old && self.data_new <= self.data_old {
                return Ok(false);
            }
            let together = "Sizes of partitions 'MainOS' and 'Data' together are too big.";
            let os_space = gpt
                .last_usable_sector()
                .checked_sub(self.first_main_os)
                .map_or(0, |space| space + 1);
            if self.main_os_new.saturating_add(self.data_new) > os_space {
                return Err(refused(together));
            }
            let main_os = index_of(gpt, "MainOS")
                .ok_or_else(|| Error::PartitionNotFound("MainOS".to_owned()))?;
            let data =
                index_of(gpt, "Data").ok_or_else(|| Error::PartitionNotFound("Data".to_owned()))?;
            let main_os_last = gpt.partitions[main_os].first_sector() + self.main_os_new - 1;
            gpt.partitions[main_os].set_last_sector(main_os_last);
            let mut data_first = main_os_last + 1;
            if round && !data_first.is_multiple_of(0x100) {
                data_first = (data_first + 0x100) / 0x100 * 0x100;
            }
            let data_last = data_first + self.data_new - 1;
            // Not checked in the original: the rounding can push the end of
            // `Data` past the end of the disk.
            if data_last > gpt.last_usable_sector() {
                return Err(refused(together));
            }
            gpt.partitions[data].set_first_sector(data_first);
            gpt.partitions[data].set_last_sector(data_last);
            Ok(true)
        } else if self.main_os_new > 0 && self.main_os_new > self.main_os_old {
            Err(refused("Size of partition 'MainOS' is too big."))
        } else if self.data_new > 0 && self.data_new > self.data_old {
            Err(refused(data_message))
        } else {
            Ok(false)
        }
    }
}

impl Flasher<'_> {
    /// `flashcustomrom` of the command line: writes the custom ROM in the
    /// archive at `path` ([`Flasher::flash_archive`]), after switching the
    /// phone to flash mode and logging its information.
    ///
    /// The archive is opened and checked before the phone is asked for
    /// anything; the original opens it after it read the partition table.
    pub fn flash_custom_rom<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        path: &Path,
    ) -> Result<Kept<B::Link>> {
        self.log(&format!("Custom ROM: {}", path.display()));
        let mut archive = RomArchive::open(path)?;
        let mut t = Tracker::new(session, Some(phone));
        self.switch_to(&mut t, Mode::Flash)?;
        let info = t.flash()?.read_phone_info(true)?;
        self.log(&format!(
            "Flash app: {}.{}, protocol {}.{}",
            info.flash_app_version_major,
            info.flash_app_version_minor,
            info.flash_app_protocol_version_major,
            info.flash_app_protocol_version_minor
        ));
        self.log("Preparing to flash Custom ROM");
        self.archive(&mut t, &mut archive)?;
        self.log("Custom ROM flashed successfully");
        Ok(t.into_phone())
    }

    /// `LumiaV2FlashArchive`: writes the partition images of a custom ROM
    /// archive, with the layout of its `Partitions.xml` if it has one.
    ///
    /// `phone` has to be in flash mode (or the boot manager). Every image in
    /// the root of the archive whose name, up to the first dot, is that of a
    /// partition is written there; the others are left out. Compressed
    /// images are unpacked, all of them in memory.
    ///
    /// # Differences from the original
    ///
    /// The original writes no more of a compressed image than its length in
    /// the archive, which cuts it short; here the whole image is written.
    /// Two images for one partition, an image that unpacks to another length
    /// than it states, and a `Data` partition that the rounding to a chunk
    /// would push past the end of the disk are refused. The new GUIDs of a
    /// merged layout are those of `wpi_gpt::merge_partitions`. An archive
    /// of `backup-archive` is taken, which the original refuses for the
    /// partitions up to DPP in its list.
    pub fn flash_archive<B: Bus, R: Read + Seek>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        archive: &mut RomArchive<R>,
    ) -> Result<Kept<B::Link>> {
        let mut t = Tracker::new(session, Some(phone));
        self.archive(&mut t, archive)?;
        Ok(t.into_phone())
    }

    fn archive<B: Bus, R: Read + Seek>(
        &mut self,
        t: &mut Tracker<'_, B>,
        archive: &mut RomArchive<R>,
    ) -> Result<()> {
        let chunk = self.gpt_chunk(t, GPT_CHUNK_SIZE)?;
        let mut gpt = Gpt::parse(chunk)?;
        self.status(Activity::Initializing, Some("Initializing flash..."), None);

        let mut new_partitions = match archive.partitions_xml() {
            Some(xml) => wpi_gpt::partitions_from_xml(xml)?,
            None => Vec::new(),
        };
        // Not in the original, which refuses its own backup archives: such
        // an archive lists the whole table of the phone, and the merge takes
        // no list that names DPP or what lies in front of it. Those are left
        // out when they have no image and are where the phone has them. So
        // is IS_UNLOCKED, which the image of EFIESP decides below.
        if let Some(dpp_end) = gpt.partition("DPP").map(Partition::last_sector) {
            new_partitions.retain(|new| {
                if new.first_sector() > dpp_end
                    || archive
                        .entries()
                        .iter()
                        .any(|entry| entry.partition.eq_ignore_ascii_case(&new.name))
                {
                    return true;
                }
                !new.name.eq_ignore_ascii_case("IS_UNLOCKED")
                    && index_of(&gpt, &new.name).is_none_or(|index| {
                        let old = &gpt.partitions[index];
                        (old.first_sector(), old.last_sector())
                            != (new.first_sector(), new.last_sector())
                    })
            });
        }
        let merge_entries = archive.merge_entries();
        let guids = &mut self.guids;
        gpt.merge_partitions(new_partitions, true, Some(&merge_entries), &mut || {
            next_guid(guids)
        })?;
        let mut gpt_changed = gpt.has_changed;

        let mut clear_flashing_status = true;
        let mut unlocked = false;
        let mut sizes = OsSizes::default();
        let mut partition_count = 0usize;
        let entries = archive.entries().to_vec();
        for entry in &entries {
            let Some(index) = index_of(&gpt, &entry.partition) else {
                continue;
            };
            let partition = &gpt.partitions[index];
            let sectors = entry.size / SECTOR;
            partition_count += 1;
            if entry.partition.eq_ignore_ascii_case("MainOS") {
                sizes.main_os_old = partition.size_in_sectors();
                sizes.main_os_new = sectors;
                sizes.first_main_os = partition.first_sector();
            } else if entry.partition.eq_ignore_ascii_case("Data") {
                sizes.data_old = partition.size_in_sectors();
                sizes.data_new = sectors;
            } else if sectors > partition.size_in_sectors() {
                let message = format!("Size of partition '{}' is too big.", entry.partition);
                self.log(&format!("Flash failed! {message}"));
                return Err(Error::FlashRefused(message));
            } else if entry.partition.eq_ignore_ascii_case("EFIESP") {
                let image = archive.read_prefix(entry, sectors * SECTOR)?;
                unlocked = is_unlocked_efiesp_either(&image);
                if self.set_unlock_marker(&mut gpt, unlocked) {
                    gpt_changed = true;
                    clear_flashing_status = false;
                }
            }
        }

        gpt_changed |= sizes.realign(&mut gpt, true, "Size of partition 'Data' is too big.")?;
        // Not checked in the original: the merge puts the partitions at the
        // end of the disk that have an image after the others, with the
        // length of their image, wherever that ends.
        for entry in &entries {
            if let Some(index) = index_of(&gpt, &entry.partition)
                && gpt.partitions[index].last_sector() > gpt.last_usable_sector()
            {
                let message = format!("Size of partition '{}' is too big.", entry.partition);
                self.log(&format!("Flash failed! {message}"));
                return Err(Error::FlashRefused(message));
            }
        }

        let mut extra: Vec<(u32, Vec<u8>)> = Vec::new();
        if !clear_flashing_status
            && let Some(part) = self.nv_for_new_state(t, &mut gpt, unlocked, &mut gpt_changed)?
        {
            extra.push(part);
        }
        if gpt_changed {
            gpt.rebuild()?;
        }
        if partition_count == 0 {
            self.log("Flash failed! No valid partitions found in the archive.");
            return Err(refused("No valid partitions found in the archive"));
        }

        // The images, unpacked, with their place and the text of the
        // original.
        let mut images: Vec<(u32, Vec<u8>, String)> = Vec::new();
        for entry in &entries {
            let Some(index) = index_of(&gpt, &entry.partition) else {
                continue;
            };
            let target = gpt.partitions[index].clone();
            let data = archive.read(entry)?;
            self.log(&format!(
                "Partition name={}, startsector=0x{:08X}, sectorcount = 0x{:08X}",
                entry.partition,
                target.first_sector(),
                entry.stored_size / SECTOR
            ));
            // The flash application takes 32-bit sectors.
            images.push((
                target.first_sector() as u32,
                data,
                format!("Flashing partition {}", target.name),
            ));
        }

        let chunk = gpt.into_buffer();
        let mut parts: Vec<FlashPart<'_>> = extra
            .iter()
            .map(|(start, data)| FlashPart::new(*start, data))
            .collect();
        if gpt_changed {
            parts.push(FlashPart::new(0, &chunk));
        }
        let mut texts: Vec<String> = Vec::new();
        let mut order: Vec<(u32, Option<usize>, &[u8])> = parts
            .iter()
            .map(|part| (part.start_sector, None, part.data))
            .collect();
        for (number, (start, data, _)) in images.iter().enumerate() {
            order.push((*start, Some(number), data));
        }
        // `OrderBy` keeps the order of equal keys.
        order.sort_by_key(|(start, ..)| *start);
        let mut count = 0usize;
        for (_, image, _) in &order {
            if let Some(image) = image {
                count += 1;
                texts.push(format!("{} ({count}/{partition_count})", images[*image].2));
            }
        }
        let mut text_index = 0usize;
        let mut sorted: Vec<FlashPart<'_>> = Vec::with_capacity(order.len());
        for (start, image, data) in &order {
            let progress_text = if image.is_some() {
                let text = texts.get(text_index).map(String::as_str);
                text_index += 1;
                text
            } else {
                None
            };
            sorted.push(FlashPart {
                start_sector: *start,
                data,
                progress_text,
            });
        }

        let job = CustomFlash {
            parts: Some(&sorted),
            do_reset_first: true,
            clear_flashing_status_at_end: clear_flashing_status,
            check_sector_alignment: false,
            show_progress: true,
            ..CustomFlash::default()
        };
        self.dispatch(t, &job)
    }

    /// `FlashPartitions` of the GUI (`LumiaFlashRomViewModel`): switches the
    /// phone to flash mode and writes the images with
    /// [`Flasher::flash_partitions_v1`] on a flash application of protocol
    /// 1, with [`Flasher::flash_partitions_v2`] on later ones.
    pub fn flash_partitions<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        images: &PartitionImages<'_>,
    ) -> Result<Kept<B::Link>> {
        let mut t = Tracker::new(session, Some(phone));
        self.switch_to(&mut t, Mode::Flash)?;
        let info = t.flash()?.read_phone_info(false)?;
        if info.flash_app_protocol_version_major < 2 {
            self.partitions_v1(&mut t, images)?;
        } else {
            self.partitions_v2(&mut t, images)?;
        }
        Ok(t.into_phone())
    }

    /// `LumiaV2FlashPartitions`: writes raw images of `EFIESP`, `MainOS`
    /// and `Data` with the custom flash. `phone` has to be in flash mode.
    ///
    /// The images are written as they are, also when they are compressed,
    /// as in the original; each is read into memory whole.
    pub fn flash_partitions_v2<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        images: &PartitionImages<'_>,
    ) -> Result<Kept<B::Link>> {
        let mut t = Tracker::new(session, Some(phone));
        self.partitions_v2(&mut t, images)?;
        Ok(t.into_phone())
    }

    fn partitions_v2<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        images: &PartitionImages<'_>,
    ) -> Result<()> {
        let chunk = self.gpt_chunk(t, GPT_CHUNK_SIZE)?;
        let mut gpt = Gpt::parse(chunk)?;
        self.status(Activity::Initializing, Some("Initializing flash..."), None);

        let mut gpt_changed = false;
        let mut clear_flashing_status = true;
        let mut unlocked = false;
        let mut sizes = OsSizes::default();
        let partition_count = images.count();
        let mut efiesp = None;
        if let Some(path) = images.efiesp {
            let length = std::fs::metadata(path).map_err(io(path))?.len() / SECTOR;
            let partition = partition_named(&gpt, "EFIESP")?;
            if partition.size_in_sectors() < length {
                self.log("Flash failed! Size of partition 'EFIESP' is too big.");
                return Err(refused("Size of partition 'EFIESP' is too big."));
            }
            let image = std::fs::read(path).map_err(io(path))?;
            unlocked = is_unlocked_efiesp(&image);
            if self.set_unlock_marker(&mut gpt, unlocked) {
                gpt_changed = true;
                clear_flashing_status = false;
            }
            efiesp = Some(image);
        }
        if let Some(path) = images.main_os {
            let length = std::fs::metadata(path).map_err(io(path))?.len() / SECTOR;
            let partition = partition_named(&gpt, "MainOS")?;
            sizes.main_os_old = partition.size_in_sectors();
            sizes.main_os_new = length;
            sizes.first_main_os = partition.first_sector();
        }
        if let Some(path) = images.data {
            let length = std::fs::metadata(path).map_err(io(path))?.len() / SECTOR;
            let partition = partition_named(&gpt, "Data")?;
            sizes.data_old = partition.size_in_sectors();
            sizes.data_new = length;
        }
        if partition_count == 0 {
            self.log("Flash failed! No valid partitions found in the archive.");
            return Err(refused("No valid partitions found in the archive"));
        }

        gpt_changed |= sizes.realign(&mut gpt, true, "Size of partition 'Data' is too big.")?;
        let mut extra: Vec<(u32, Vec<u8>)> = Vec::new();
        if !clear_flashing_status
            && let Some(part) = self.nv_for_new_state(t, &mut gpt, unlocked, &mut gpt_changed)?
        {
            extra.push(part);
        }
        if gpt_changed {
            gpt.rebuild()?;
        }

        let mut written: Vec<(u32, Vec<u8>, String)> = Vec::new();
        let mut count = 0usize;
        for (name, path) in [
            ("EFIESP", images.efiesp),
            ("MainOS", images.main_os),
            ("Data", images.data),
        ] {
            let (Some(path), Some(index)) = (path, index_of(&gpt, name)) else {
                continue;
            };
            count += 1;
            let first = gpt.partitions[index].first_sector();
            let data = match (name, efiesp.take()) {
                ("EFIESP", Some(image)) => image,
                _ => std::fs::read(path).map_err(io(path))?,
            };
            self.log(&format!(
                "Partition name={name}, startsector=0x{first:08X}, sectorcount = 0x{:08X}",
                data.len() as u64 / SECTOR
            ));
            written.push((
                first as u32,
                data,
                format!("Flashing partition {name} ({count} / {partition_count})"),
            ));
        }

        let chunk = gpt.into_buffer();
        let mut parts: Vec<FlashPart<'_>> = extra
            .iter()
            .map(|(start, data)| FlashPart::new(*start, data))
            .collect();
        if gpt_changed {
            parts.push(FlashPart::new(0, &chunk));
        }
        for (start, data, text) in &written {
            parts.push(FlashPart {
                start_sector: *start,
                data,
                progress_text: Some(text),
            });
        }
        let job = CustomFlash {
            parts: Some(&parts),
            do_reset_first: true,
            clear_flashing_status_at_end: clear_flashing_status,
            check_sector_alignment: false,
            show_progress: true,
            ..CustomFlash::default()
        };
        self.dispatch(t, &job)
    }

    /// `FlashPartitionsTask`: writes images of `EFIESP`, `MainOS` and
    /// `Data` with plain sector writes, for flash applications of the first
    /// protocol. The images may be compressed; they are unpacked on the way.
    /// The boot loader has to be unlocked. `phone` has to be in flash mode.
    ///
    /// The original goes on to the partition table after a size check
    /// failed on an exception, and writes nothing after that; here the
    /// error ends it at once.
    pub fn flash_partitions_v1<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
        images: &PartitionImages<'_>,
    ) -> Result<Kept<B::Link>> {
        let mut t = Tracker::new(session, Some(phone));
        self.partitions_v1(&mut t, images)?;
        Ok(t.into_phone())
    }

    fn partitions_v1<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        images: &PartitionImages<'_>,
    ) -> Result<()> {
        self.status(Activity::Initializing, Some("Initializing flash..."), None);
        let mut gpt = self.read_gpt(t)?;

        let length_of = |path: &Path| -> Result<u64> {
            let file = File::open(path).map_err(io(path))?;
            let stored = file.metadata().map_err(io(path))?.len();
            Ok(PartitionImageReader::new(BufReader::new(file))?
                .decompressed_len()
                .unwrap_or(stored))
        };
        let mut total_sectors = 0u64;
        let mut sizes = OsSizes::default();
        let partition_count = images.count();
        let mut lengths = [None; 3];
        if let Some(path) = images.efiesp {
            let length = length_of(path)?;
            lengths[0] = Some(length);
            total_sectors += length / SECTOR;
            let partition = partition_named(&gpt, "EFIESP")?;
            if length / SECTOR > partition.size_in_sectors() {
                self.log("Flash failed! Size of partition 'EFIESP' is too big.");
                return Err(refused("Size of partition 'EFIESP' is too big."));
            }
        }
        if let Some(path) = images.main_os {
            let length = length_of(path)?;
            lengths[1] = Some(length);
            total_sectors += length / SECTOR;
            let partition = partition_named(&gpt, "MainOS")?;
            sizes.main_os_old = partition.size_in_sectors();
            sizes.main_os_new = length / SECTOR;
            sizes.first_main_os = partition.first_sector();
        }
        if let Some(path) = images.data {
            let length = length_of(path)?;
            lengths[2] = Some(length);
            total_sectors += length / SECTOR;
            let partition = partition_named(&gpt, "Data")?;
            sizes.data_old = partition.size_in_sectors();
            sizes.data_new = length / SECTOR;
        }
        // The original has "together" in the message about `Data` here.
        if sizes.realign(
            &mut gpt,
            false,
            "Size of partition 'Data' together is too big.",
        )? {
            t.flash()?.write_gpt(&mut gpt)?;
        }

        self.status(Activity::Flashing, Some("Flashing..."), None);
        let mut done = 0u64;
        let mut count = 0usize;
        for ((name, path), length) in [
            ("EFIESP", images.efiesp),
            ("MainOS", images.main_os),
            ("Data", images.data),
        ]
        .into_iter()
        .zip(lengths)
        {
            let Some(path) = path else {
                continue;
            };
            count += 1;
            let text = format!("Flashing partition {name} ({count}/{partition_count})");
            self.status(Activity::Flashing, Some(&text), None);
            let file = File::open(path).map_err(io(path))?;
            let reader = PartitionImageReader::new(BufReader::new(file))?;
            let host = self.host();
            let mut progress = Progress::with_report(total_sectors, |done, total| {
                host.event(Event::Progress { done, total });
            });
            progress.set(done);
            t.flash()?
                .flash_raw_partition(&gpt, name, reader, length, Some(&mut progress))?;
            done = progress.done();
        }
        Ok(())
    }

    /// `ReadGPTFromFlashOrBootMgr`: the partition table, from the flash
    /// application, or from the boot manager when the boot loader is
    /// secure; the phone is switched there and back.
    pub fn read_gpt_from_flash_or_boot_manager<B: Bus>(
        &mut self,
        session: &mut Session<B>,
        phone: Phone<B::Link>,
    ) -> Result<(Gpt, Kept<B::Link>)> {
        let mut t = Tracker::new(session, Some(phone));
        let gpt = self.read_gpt(&mut t)?;
        Ok((gpt, t.into_phone()))
    }

    pub(crate) fn read_gpt<B: Bus>(&mut self, t: &mut Tracker<'_, B>) -> Result<Gpt> {
        match t.mode() {
            Some(Mode::BootManager) => Ok(t.boot_manager()?.read_gpt()?),
            Some(Mode::Flash) => {
                let flash = t.flash()?;
                // `CanReadGPT`.
                let secure = match flash.read_phone_info(false) {
                    Ok(info) => info.is_bootloader_secure,
                    Err(lumia_flashapp::Error::BadConnection(_)) => false,
                    Err(error) => return Err(error.into()),
                };
                if !secure {
                    return Ok(flash.read_gpt()?);
                }
                let modern = flash
                    .read_phone_info(false)?
                    .flash_app_protocol_version_major
                    >= 2;
                if modern {
                    let change = flash.switch_to_boot_manager()?;
                    t.follow(change)?;
                } else {
                    let _ = flash.reset_phone();
                    if !t.wait_for_removal(self.limits().app_switch)? {
                        return Err(Error::Timeout {
                            what: Wait::AppSwitch,
                            waited: self.limits().app_switch,
                        });
                    }
                }
                if t.mode() != Some(Mode::BootManager) {
                    t.expect_arrival(self.limits().app_switch, Wait::AppSwitch)?;
                }
                if t.mode() != Some(Mode::BootManager) {
                    return Err(t.unexpected(Mode::BootManager));
                }
                let manager = t.boot_manager()?;
                let gpt = manager.read_gpt()?;
                let change = if modern {
                    manager.switch_to_flash_app()?
                } else {
                    manager.reset_phone_to_flash_mode()?
                };
                t.follow(change)?;
                if t.mode() != Some(Mode::Flash) {
                    t.expect_arrival(self.limits().app_switch, Wait::AppSwitch)?;
                }
                if t.mode() != Some(Mode::Flash) {
                    return Err(t.unexpected(Mode::Flash));
                }
                Ok(gpt)
            }
            _ => Err(t.unexpected(Mode::Flash)),
        }
    }

    /// Sets or removes the `IS_UNLOCKED` marker to fit the EFIESP image.
    /// Returns whether the table changed.
    fn set_unlock_marker(&mut self, gpt: &mut Gpt, unlocked: bool) -> bool {
        match (unlocked, index_of(gpt, "IS_UNLOCKED")) {
            (true, None) => {
                let mut marker = Partition::with_sectors("IS_UNLOCKED", 0x40, 0x40);
                marker.attributes = 0;
                marker.partition_guid = next_guid(&mut self.guids);
                marker.partition_type_guid = next_guid(&mut self.guids);
                gpt.partitions.push(marker);
                true
            }
            (false, Some(index)) => {
                gpt.partitions.remove(index);
                true
            }
            _ => false,
        }
    }

    /// The NV variables for the new state of the boot loader, when the
    /// marker changed. For a locked one: the NV variables that were moved
    /// aside come back (`BACKUP_BS_NV` becomes `UEFI_BS_NV` again); without
    /// them, NV variables with Secure Boot off are cleared. For an unlocked
    /// one: the variables are moved aside and Secure Boot is turned off.
    fn nv_for_new_state<B: Bus>(
        &mut self,
        t: &mut Tracker<'_, B>,
        gpt: &mut Gpt,
        unlocked: bool,
        gpt_changed: &mut bool,
    ) -> Result<Option<(u32, Vec<u8>)>> {
        if !unlocked {
            let had_backup = index_of(gpt, "BACKUP_BS_NV").is_some();
            if let Some(backup) = index_of(gpt, "BACKUP_BS_NV") {
                // A left-over of a boot loader that was half unlocked.
                let nv = index_of(gpt, "UEFI_BS_NV")
                    .ok_or_else(|| Error::PartitionNotFound("UEFI_BS_NV".to_owned()))?;
                let (guid, type_guid) = (
                    gpt.partitions[nv].partition_guid,
                    gpt.partitions[nv].partition_type_guid,
                );
                let restored = &mut gpt.partitions[backup];
                "UEFI_BS_NV".clone_into(&mut restored.name);
                restored.partition_guid = guid;
                restored.partition_type_guid = type_guid;
                gpt.partitions.remove(nv);
                *gpt_changed = true;
            }
            let info = t.flash()?.read_phone_info(false)?;
            if !had_backup && !info.uefi_secure_boot_enabled {
                let target = partition_named(gpt, "UEFI_BS_NV")?;
                return Ok(Some((
                    target.first_sector() as u32,
                    vec![0u8; CLEARED_NV_SIZE],
                )));
            }
            Ok(None)
        } else {
            let guids = &mut self.guids;
            if nv_backup_layout(gpt, &mut || next_guid(guids))? {
                *gpt_changed = true;
            }
            let target = partition_named(gpt, "UEFI_BS_NV")?;
            Ok(Some((target.first_sector() as u32, secure_boot_policy()?)))
        }
    }
}

fn partition_named<'g>(gpt: &'g Gpt, name: &str) -> Result<&'g Partition> {
    index_of(gpt, name)
        .map(|index| &gpt.partitions[index])
        .ok_or_else(|| Error::PartitionNotFound(name.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_archive_takes_either_sign_of_an_unlocked_efiesp() {
        let mut image = vec![0u8; 0x2000];
        // Only the sector count of the first half.
        image[0x20..0x24].copy_from_slice(&8u32.to_le_bytes());
        assert!(is_unlocked_efiesp_either(&image));
        assert!(!is_unlocked_efiesp(&image));
        // Only the boot sector of the second half.
        let mut image = vec![0u8; 0x2000];
        image[0x1003..0x100B].copy_from_slice(b"MSDOS5.0");
        assert!(is_unlocked_efiesp_either(&image));
        assert!(!is_unlocked_efiesp(&image));
        // Both.
        image[0x20..0x24].copy_from_slice(&8u32.to_le_bytes());
        assert!(is_unlocked_efiesp(&image));
        // A tiny image is no unlocked one.
        assert!(!is_unlocked_efiesp_either(&[0u8; 0x10]));
    }
}
